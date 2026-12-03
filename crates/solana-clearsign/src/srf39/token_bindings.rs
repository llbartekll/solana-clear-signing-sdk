//! Account reads for SDK token bindings (`display.x-solana-clearsign`).
//!
//! Runs after the strict render, on the client path only. A binding may name
//! the mint through a field of another account and ask for the decimals stored
//! in the mint account itself; the pinned display model can do neither. Every
//! check that fails leaves the amount raw with a diagnostic; nothing here can
//! fail the render or change the canonical display.

use std::collections::{BTreeMap, HashMap};

use crate::provider::{AccountData, Srf39AccountProvider};

use super::decode::{self, DecodedValue};
use super::diagnostics::{FormatDiagnostic, Srf39DiagnosticKind};
use super::display::fetch_cached;
use super::hints::{InstructionDisplayHints, LinkedAccountRead, LinkedAccountStatus};
use super::model::{
    expectation_holds, fixed_size, DiscriminatorNode, FieldExpectation, InstructionNode,
    LoadedSrf39Idl, PdaCheck, ProgramNode, TokenDecimalsReference, TokenMintReference, TypeNode,
};
use super::pda;

pub(crate) struct BindingContext<'a> {
    pub idl: &'a LoadedSrf39Idl,
    pub program: &'a ProgramNode,
    pub instruction: &'a InstructionNode,
    pub account_addresses: &'a BTreeMap<String, String>,
    pub provider: Option<&'a dyn Srf39AccountProvider>,
}

/// What the reads established for one bound amount.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct BindingResolution {
    /// The mint the binding leads to, once every check on the way passed.
    pub mint: Option<String>,
    /// `Some` when the binding takes its decimals from the mint account.
    pub on_chain: Option<MintAccountRead>,
    /// Emitted with the amount, in the order the checks ran.
    pub diagnostics: Vec<FormatDiagnostic>,
}

/// The outcome of a `mintAccount` decimals source.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct MintAccountRead {
    pub decimals: Option<u8>,
    /// The fetched owner, already checked against the allowed programs.
    pub owner: Option<String>,
    /// The data length contradicts the layout's size discriminator, so the
    /// decimals count only when the host's metadata confirms them.
    pub layout_mismatch: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct BindingOutput {
    /// Keyed by the amount's argument name. Bindings that read no account
    /// have no entry.
    pub resolutions: BTreeMap<String, BindingResolution>,
    /// Every address these reads asked for, sorted by address.
    pub reads: Vec<LinkedAccountRead>,
}

pub(crate) async fn resolve(
    context: BindingContext<'_>,
    hints: &InstructionDisplayHints,
    cache: &mut HashMap<String, Option<AccountData>>,
) -> BindingOutput {
    let mut output = BindingOutput::default();
    let Some(metadata) = context
        .instruction
        .display
        .as_ref()
        .and_then(|display| display.metadata.as_ref())
    else {
        return output;
    };
    let mut reads = BTreeMap::new();
    for binding in &metadata.token_amounts {
        let needs_reads = binding.decimals.is_some()
            || matches!(binding.mint, TokenMintReference::AccountField { .. });
        let Some(hint) = hints
            .amounts
            .iter()
            .chain(&hints.array_amounts)
            .find(|amount| amount.argument == binding.amount && amount.token.is_some())
        else {
            continue;
        };
        if !needs_reads {
            continue;
        }
        let mut resolution = BindingResolution::default();
        resolution.mint = match &binding.mint {
            TokenMintReference::Argument { .. } | TokenMintReference::Account { .. } => {
                hint.token.as_ref().and_then(|token| token.mint.clone())
            }
            TokenMintReference::AccountField {
                account,
                account_link,
                path,
                pda,
                expect,
            } => {
                let link = Link {
                    account_link,
                    path,
                    pda: pda.as_ref(),
                    expect,
                };
                match context.account_addresses.get(account) {
                    Some(address) => {
                        read_mint_field(&context, address, link, cache, &mut reads, &mut resolution)
                            .await
                    }
                    None => None,
                }
            }
        };
        if let Some(TokenDecimalsReference::MintAccount {
            account_link,
            path,
            owners,
            expect,
        }) = &binding.decimals
        {
            let mut read = MintAccountRead::default();
            if let Some(mint) = resolution.mint.clone() {
                let source = DecimalsSource {
                    account_link,
                    path,
                    owners,
                    expect,
                };
                read_decimals(
                    &context,
                    &mint,
                    source,
                    cache,
                    &mut reads,
                    &mut resolution.diagnostics,
                    &mut read,
                )
                .await;
            }
            resolution.on_chain = Some(read);
        }
        output
            .resolutions
            .insert(binding.amount.clone(), resolution);
    }
    output.reads = reads
        .into_iter()
        .map(|(address, status)| LinkedAccountRead { address, status })
        .collect();
    output
}

struct Link<'a> {
    account_link: &'a super::model::AccountLinkNode,
    path: &'a str,
    pda: Option<&'a PdaCheck>,
    expect: &'a [FieldExpectation],
}

struct DecimalsSource<'a> {
    account_link: &'a super::model::AccountLinkNode,
    path: &'a str,
    owners: &'a [String],
    expect: &'a [FieldExpectation],
}

/// The first expectation the decoded account does not meet, as a diagnostic.
fn failed_expectation(
    address: &str,
    layout: &TypeNode,
    decoded: &DecodedValue,
    expect: &[FieldExpectation],
) -> Option<FormatDiagnostic> {
    let failed = expect
        .iter()
        .find(|expectation| !expectation_holds(layout, decoded, expectation))?;
    Some(
        Srf39DiagnosticKind::TokenBindingExpectationFailed {
            address: address.to_string(),
            field: failed.path.clone(),
        }
        .diagnostic(),
    )
}

async fn fetch(
    context: &BindingContext<'_>,
    address: &str,
    cache: &mut HashMap<String, Option<AccountData>>,
    reads: &mut BTreeMap<String, LinkedAccountStatus>,
    diagnostics: &mut Vec<FormatDiagnostic>,
) -> Option<AccountData> {
    let account = fetch_cached(context.provider, cache, address)
        .await
        .cloned();
    let status = match &account {
        Some(account) => LinkedAccountStatus::Fetched {
            owner: account.owner.clone(),
            length: account.data.len(),
        },
        None => {
            diagnostics.push(
                Srf39DiagnosticKind::LinkedAccountUnavailable {
                    address: address.to_string(),
                }
                .diagnostic(),
            );
            LinkedAccountStatus::Missing
        }
    };
    reads.insert(address.to_string(), status);
    account
}

/// Reads the intermediate account and returns the mint it names. The account
/// must be owned by the program whose layout decodes it, have exactly the
/// layout's size and, when the binding asks, be the PDA its own fields derive.
async fn read_mint_field(
    context: &BindingContext<'_>,
    address: &str,
    link: Link<'_>,
    cache: &mut HashMap<String, Option<AccountData>>,
    reads: &mut BTreeMap<String, LinkedAccountStatus>,
    resolution: &mut BindingResolution,
) -> Option<String> {
    let diagnostics = &mut resolution.diagnostics;
    let (program, layout) = context
        .idl
        .root
        .linked_account(context.program, link.account_link)?;
    let account = fetch(context, address, cache, reads, diagnostics).await?;
    let address = address.to_string();
    if account.owner != program.public_key {
        diagnostics.push(
            Srf39DiagnosticKind::TokenBindingOwnerMismatch {
                address,
                owner: account.owner,
            }
            .diagnostic(),
        );
        return None;
    }
    if fixed_size(&layout.data) != Some(account.data.len())
        || !sizes_match(&layout.discriminators, account.data.len())
    {
        diagnostics.push(Srf39DiagnosticKind::LinkedAccountLayoutMismatch { address }.diagnostic());
        return None;
    }
    let Some(decoded) = decode::decode_account(&layout.data, &account.data) else {
        diagnostics
            .push(Srf39DiagnosticKind::TokenBindingAccountUndecodable { address }.diagnostic());
        return None;
    };
    // A failed expectation means this is not the account the binding
    // describes, so the mint it names is never requested.
    if let Some(diagnostic) = failed_expectation(&address, &layout.data, &decoded, link.expect) {
        diagnostics.push(diagnostic);
        return None;
    }
    if let Some(check) = link.pda {
        let derived = pda::seeds(program, layout)
            .is_ok_and(|seeds| pda::matches(&address, program, &seeds, &decoded, &check.bump));
        if !derived {
            diagnostics.push(Srf39DiagnosticKind::TokenBindingPdaMismatch { address }.diagnostic());
            return None;
        }
    }
    match decoded.field(link.path) {
        Some(DecodedValue::PublicKey(mint)) => Some(mint.clone()),
        _ => None,
    }
}

async fn read_decimals(
    context: &BindingContext<'_>,
    mint: &str,
    source: DecimalsSource<'_>,
    cache: &mut HashMap<String, Option<AccountData>>,
    reads: &mut BTreeMap<String, LinkedAccountStatus>,
    diagnostics: &mut Vec<FormatDiagnostic>,
    read: &mut MintAccountRead,
) {
    let Some((program, layout)) = context
        .idl
        .root
        .linked_account(context.program, source.account_link)
    else {
        return;
    };
    let Some(account) = fetch(context, mint, cache, reads, diagnostics).await else {
        return;
    };
    let address = mint.to_string();
    let allowed = if source.owners.is_empty() {
        account.owner == program.public_key
    } else {
        source.owners.contains(&account.owner)
    };
    if !allowed {
        diagnostics.push(
            Srf39DiagnosticKind::TokenBindingOwnerMismatch {
                address,
                owner: account.owner,
            }
            .diagnostic(),
        );
        return;
    }
    let Some(decoded) = decode::decode_account(&layout.data, &account.data) else {
        diagnostics
            .push(Srf39DiagnosticKind::TokenBindingAccountUndecodable { address }.diagnostic());
        return;
    };
    if let Some(diagnostic) = failed_expectation(&address, &layout.data, &decoded, source.expect) {
        diagnostics.push(diagnostic);
        return;
    }
    if !sizes_match(&layout.discriminators, account.data.len()) {
        diagnostics.push(Srf39DiagnosticKind::LinkedAccountLayoutMismatch { address }.diagnostic());
        read.layout_mismatch = true;
    }
    read.owner = Some(account.owner);
    read.decimals = match decoded.field(source.path) {
        Some(DecodedValue::Number(number)) => u8::try_from(number.value).ok(),
        _ => None,
    };
}

fn sizes_match(discriminators: &[DiscriminatorNode], length: usize) -> bool {
    discriminators.iter().all(
        |discriminator| !matches!(discriminator, DiscriminatorNode::Size { size } if *size != length),
    )
}
