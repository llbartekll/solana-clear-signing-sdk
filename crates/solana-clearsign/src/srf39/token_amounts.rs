//! SDK presentation of amounts with an explicit IDL amount/mint binding.
//! Decimals come from the host's token metadata or, when the binding asks for
//! it, from the mint account read in `token_bindings`. The strict display and
//! its required-account planner do not use this path.

use std::collections::BTreeMap;

use super::diagnostics::{FormatDiagnostic, Srf39DiagnosticKind};
use super::display::scale_by_decimals;
use super::hints::{AmountHint, DecimalsSource, InstructionDisplayHints, TokenHint};
use super::presentation::{
    cached_metadata, metadata_conflict, raw_text, rendered_unit, symbol_is_acceptable,
    AnnotationKind, FieldAnnotation, PresentationMetadataProvider, PresentedTokenAmount,
    TokenMetadata, MAX_TOKEN_DECIMALS,
};
use super::token_bindings::{BindingResolution, MintAccountRead};

pub(crate) struct TokenAmountContext<'a> {
    pub hints: &'a InstructionDisplayHints,
    pub provider: &'a dyn PresentationMetadataProvider,
    pub token_cache: &'a mut BTreeMap<String, Option<TokenMetadata>>,
    pub annotations: &'a mut Vec<FieldAnnotation>,
    pub diagnostics: &'a mut Vec<FormatDiagnostic>,
}

pub(crate) async fn present(
    amount: &AmountHint,
    token: &TokenHint,
    field_index: usize,
    resolution: Option<&BindingResolution>,
    context: TokenAmountContext<'_>,
) -> PresentedTokenAmount {
    let TokenAmountContext {
        hints,
        provider,
        token_cache,
        annotations,
        diagnostics,
    } = context;
    let mint = match resolution {
        Some(resolution) => {
            diagnostics.extend(resolution.diagnostics.iter().cloned());
            resolution.mint.clone()
        }
        None => token.mint.clone(),
    };
    let mut result = PresentedTokenAmount {
        field_index,
        value: raw_text(amount),
        mint,
        decimals: None,
    };
    let Some(address) = result.mint.clone() else {
        unresolved(amount, diagnostics);
        return result;
    };
    let address = &address;
    let metadata = cached_metadata(provider, token_cache, diagnostics, address).await;
    if metadata.is_none() {
        diagnostics.push(
            Srf39DiagnosticKind::TokenMetadataNotFound {
                address: address.clone(),
            }
            .diagnostic(),
        );
    }
    let (decimals, identity) = match resolution.and_then(|resolution| resolution.on_chain.as_ref())
    {
        Some(read) => {
            let Some(decimals) = on_chain_decimals(amount, address, read, &metadata, diagnostics)
            else {
                unresolved(amount, diagnostics);
                return result;
            };
            let identity = metadata
                .filter(|metadata| identity_is_usable(amount, address, metadata, diagnostics));
            (Some(decimals), identity)
        }
        None if resolution.is_some_and(|resolution| resolution.argument_scale) => {
            let DecimalsSource::Argument {
                name,
                resolved: Some(decimals),
            } = &amount.decimals
            else {
                unresolved(amount, diagnostics);
                return result;
            };
            if *decimals > MAX_TOKEN_DECIMALS {
                diagnostics.push(
                    Srf39DiagnosticKind::InstructionDecimalsOutOfRange {
                        argument: name.clone(),
                        decimals: *decimals,
                    }
                    .diagnostic(),
                );
                unresolved(amount, diagnostics);
                return result;
            }
            let expected = resolution.and_then(|r| r.checked_program);
            let declared = metadata.as_ref().and_then(|m| m.token_program.as_deref());
            if let (Some(owner), Some(registry)) = (expected, declared) {
                if owner != registry {
                    diagnostics.push(
                        Srf39DiagnosticKind::TokenRegistryOwnerMismatch {
                            address: address.clone(),
                            registry: registry.into(),
                            owner: owner.into(),
                        }
                        .diagnostic(),
                    );
                    unresolved(amount, diagnostics);
                    return result;
                }
            }
            let registry = metadata.as_ref().and_then(|metadata| metadata.decimals);
            if let Some(registry) = registry.filter(|registry| registry != decimals) {
                diagnostics.push(
                    Srf39DiagnosticKind::TokenInstructionDecimalsMismatch {
                        address: address.clone(),
                        registry,
                        instruction: *decimals,
                    }
                    .diagnostic(),
                );
                unresolved(amount, diagnostics);
                return result;
            }
            let identity = metadata
                .filter(|metadata| identity_is_usable(amount, address, metadata, diagnostics));
            (Some(*decimals), identity)
        }
        None => {
            let Some(metadata) = metadata else {
                unresolved(amount, diagnostics);
                return result;
            };
            if metadata_conflict(amount, address, &metadata, hints, diagnostics).is_some() {
                unresolved(amount, diagnostics);
                return result;
            }
            if let Some(decimals) = metadata
                .decimals
                .filter(|value| *value > MAX_TOKEN_DECIMALS)
            {
                out_of_range(address, decimals, diagnostics);
                unresolved(amount, diagnostics);
                return result;
            }
            (metadata.decimals, Some(metadata))
        }
    };
    if let (Some(decimals), Ok(raw)) = (decimals, amount.raw_value.parse::<i128>()) {
        result.value = scale_by_decimals(raw, usize::from(decimals));
        result.decimals = Some(decimals);
    } else {
        unresolved(amount, diagnostics);
    }
    let Some(metadata) = identity else {
        return result;
    };
    annotations.push(FieldAnnotation {
        field_index,
        kind: AnnotationKind::TokenAmount {
            symbol: metadata.symbol.clone(),
            name: metadata.name.clone(),
            source_address: address.clone(),
            applies_to_value: result.decimals.is_some(),
        },
    });
    // A matching mint field may be hidden by the IDL; the amount's resolution
    // never depends on that field being visible.
    let mint_fields = hints
        .accounts
        .iter()
        .filter(|hint| hint.address.as_ref() == Some(address))
        .filter_map(|hint| hint.field_index)
        .chain(
            hints
                .public_key_arguments
                .iter()
                .filter(|hint| hint.address == *address)
                .filter_map(|hint| hint.field_index),
        );
    for field_index in mint_fields {
        annotations.push(FieldAnnotation {
            field_index,
            kind: AnnotationKind::TokenMint {
                symbol: metadata.symbol.clone(),
                name: metadata.name.clone(),
            },
        });
    }
    result
}

/// The mint account's decimals, unless something the render knows contradicts
/// them: an IDL literal scale, the host's decimals or token program, or an
/// unexpected account size the host's decimals do not confirm.
fn on_chain_decimals(
    amount: &AmountHint,
    address: &str,
    read: &MintAccountRead,
    metadata: &Option<TokenMetadata>,
    diagnostics: &mut Vec<FormatDiagnostic>,
) -> Option<u8> {
    let decimals = read.decimals?;
    if decimals > MAX_TOKEN_DECIMALS {
        out_of_range(address, decimals, diagnostics);
        return None;
    }
    let idl_scale = match &amount.decimals {
        DecimalsSource::ImplicitZero => Some(0),
        DecimalsSource::Literal { value } => Some(*value),
        DecimalsSource::AccountField { resolved, .. }
        | DecimalsSource::Argument { resolved, .. } => resolved.map(u64::from),
        DecimalsSource::Unsatisfied => None,
    };
    if let Some(idl) = idl_scale.filter(|idl| *idl != u64::from(decimals)) {
        diagnostics.push(
            Srf39DiagnosticKind::TokenAmountScaleConflict {
                address: address.to_string(),
                metadata: decimals,
                idl,
            }
            .diagnostic(),
        );
        return None;
    }
    let registry = metadata.as_ref().and_then(|metadata| metadata.decimals);
    if let Some(registry) = registry.filter(|registry| *registry != decimals) {
        diagnostics.push(
            Srf39DiagnosticKind::TokenRegistryDecimalsMismatch {
                address: address.to_string(),
                registry,
                on_chain: decimals,
            }
            .diagnostic(),
        );
        return None;
    }
    if read.layout_mismatch && registry.is_none() {
        return None;
    }
    let token_program = metadata
        .as_ref()
        .and_then(|metadata| metadata.token_program.as_ref());
    if let (Some(registry), Some(owner)) = (token_program, &read.owner) {
        if registry != owner {
            diagnostics.push(
                Srf39DiagnosticKind::TokenRegistryOwnerMismatch {
                    address: address.to_string(),
                    registry: registry.clone(),
                    owner: owner.clone(),
                }
                .diagnostic(),
            );
            return None;
        }
    }
    Some(decimals)
}

/// Whether the host's symbol may be shown next to an amount whose scale came
/// from the chain. A rejected identity drops the annotation, not the scale.
fn identity_is_usable(
    amount: &AmountHint,
    address: &str,
    metadata: &TokenMetadata,
    diagnostics: &mut Vec<FormatDiagnostic>,
) -> bool {
    if !symbol_is_acceptable(&metadata.symbol) {
        diagnostics.push(
            Srf39DiagnosticKind::TokenSymbolRejected {
                address: address.to_string(),
            }
            .diagnostic(),
        );
        return false;
    }
    if let Some(unit) = rendered_unit(amount).filter(|unit| *unit != metadata.symbol) {
        diagnostics.push(
            Srf39DiagnosticKind::UnitLiteralConflictsWithMetadata {
                address: address.to_string(),
                unit,
                symbol: metadata.symbol.clone(),
            }
            .diagnostic(),
        );
        return false;
    }
    true
}

fn out_of_range(address: &str, decimals: u8, diagnostics: &mut Vec<FormatDiagnostic>) {
    diagnostics.push(
        Srf39DiagnosticKind::TokenDecimalsOutOfRange {
            address: address.to_string(),
            decimals,
        }
        .diagnostic(),
    );
}

fn unresolved(amount: &AmountHint, diagnostics: &mut Vec<FormatDiagnostic>) {
    diagnostics.push(
        Srf39DiagnosticKind::AmountScaleUnresolved {
            argument: amount.argument.clone(),
        }
        .diagnostic(),
    );
}
