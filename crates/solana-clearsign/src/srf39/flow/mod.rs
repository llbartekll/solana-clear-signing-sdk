//! Transaction-only reduction. Everything signed stays available in the
//! original per-instruction results, including the diagnostics of hidden steps.
mod annotate;
mod hide;
mod merge;
mod render;
pub(crate) mod schema;

use serde::Deserialize;

use super::decode::DecodedArguments;
use super::model::InstructionNode;
use super::RenderFailure;
use super::RenderOutcome;
use super::RenderedInstruction;
use crate::InstructionContext;

const WSOL: &str = "So11111111111111111111111111111111111111112";

/// State the wallet has independently checked for this message. Absence of
/// a record is not evidence that an address is empty. No ownership labels
/// or signing privileges are inferred from `owner`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TokenAccountState {
    pub address: String,
    pub mint: Option<String>,
    pub owner: Option<String>,
    pub pre_balance: Option<u64>,
    /// Unsynced wrappable excess, excluding rent and already wrapped SOL.
    pub native_pre_balance: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PreviewOptions {
    /// This user's signing key. Never inferred from the fee payer.
    pub signer: Option<String>,
    /// Execution epoch for Token-2022 fee estimates.
    pub epoch: Option<u64>,
    /// Unix time for the optional, approximate interest or scaled UI amount.
    pub unix_timestamp: Option<i64>,
    pub token_accounts: Vec<TokenAccountState>,
}

impl PreviewOptions {
    /// Validate before the first provider call, regardless of descriptor coverage.
    pub(super) fn validate(&self) -> Result<(), RenderFailure> {
        if self.signer.as_ref().is_some_and(|s| !schema::key(s)) {
            return Err(RenderFailure::InvalidInput {
                detail: "invalid signing key".into(),
            });
        }
        let mut seen = std::collections::BTreeSet::new();
        for a in &self.token_accounts {
            if !seen.insert(&a.address)
                || !schema::key(&a.address)
                || a.mint.iter().chain(&a.owner).any(|s| !schema::key(s))
            {
                return Err(RenderFailure::InvalidInput {
                    detail: "invalid or duplicate token account state".into(),
                });
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ValueKind {
    Native,
    SplToken,
    Confidential,
}

/// One visible leg of the reduced flow. Addresses are never shortened here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValueFlowPort {
    pub account: String,
    pub value_kind: ValueKind,
    pub mint: Option<String>,
    /// Base units, or None for a whole balance. Never a floating-point estimate.
    pub amount: Option<u64>,
    pub display_amount: String,
    pub is_creation: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MetaIntent {
    /// Index of the instruction whose display definition survives.
    pub survivor_index: u32,
    /// All instructions in this chain, including the survivor, in message order.
    pub instruction_indices: Vec<u32>,
    pub intent: String,
    /// Omitted if the survivor template cannot faithfully express the result.
    pub sentence: Option<String>,
    /// The survivor's fields after port substitution and presentation checks.
    pub fields: Vec<crate::DisplayField>,
    pub inputs: Vec<ValueFlowPort>,
    pub outputs: Vec<ValueFlowPort>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IntentSummary {
    pub intents: Vec<MetaIntent>,
    /// Lifecycle-only hides and intent-less removals. Absorbed instructions
    /// are listed under their survivor instead.
    pub hidden_indices: Vec<u32>,
}

pub(super) struct Decoded<'a> {
    pub node: &'a InstructionNode,
    pub arguments: DecodedArguments,
}

struct View<'a> {
    input: &'a InstructionContext<'a>,
    decoded: &'a Decoded<'a>,
    rendered: &'a RenderedInstruction,
}

impl View<'_> {
    fn account(&self, name: &str) -> Option<&str> {
        self.slot(name, schema::Strategy::ProgramId)
    }

    fn slot(&self, name: &str, strategy: schema::Strategy) -> Option<&str> {
        let (slot, meta) = self
            .decoded
            .node
            .accounts
            .iter()
            .enumerate()
            .find(|(_, a)| a.name == name)?;
        let address = self.input.accounts.get(slot)?.pubkey;
        if meta.is_optional
            && strategy == schema::Strategy::ProgramId
            && address == self.input.program_id
        {
            return None;
        }
        Some(address)
    }

    fn writes(&self, address: &str) -> bool {
        self.input
            .accounts
            .iter()
            .any(|a| a.is_writable && a.pubkey == address)
    }

    fn uses(&self, address: &str) -> bool {
        self.input.accounts.iter().any(|a| a.pubkey == address)
    }
}

#[derive(Clone, Debug)]
struct Leg {
    // Keep the survivor's bindings separate from the value that flows into them.
    account_name: String,
    mint_account_name: Option<String>,
    argument: Option<String>,
    value: ValueFlowPort,
}

impl Leg {
    fn agrees(&self, other: &Self) -> bool {
        self.value.is_creation
            || other.value.is_creation
            || (self.value.mint.is_some() && self.value.mint == other.value.mint)
    }

    fn symbolic(&self) -> bool {
        self.value.amount.is_none()
    }
}

#[derive(Debug, Default)]
struct Item {
    inputs: Vec<Leg>,
    outputs: Vec<Leg>,
    members: Vec<usize>,
    excluded: bool,
    pinned: bool,
    consumed: bool,
    hidden: bool,
}

impl Item {
    fn legs(&self) -> impl Iterator<Item = &Leg> {
        self.inputs.iter().chain(&self.outputs)
    }
}

pub(super) fn summarize(
    inputs: &[InstructionContext<'_>],
    decoded: &[Option<Decoded<'_>>],
    outcomes: &[RenderOutcome],
    options: &PreviewOptions,
) -> Result<Option<IntentSummary>, RenderFailure> {
    // Stay on the raw path for an incomplete transaction, a missing display,
    // or a message outside the bounds of a Solana transaction.
    if inputs.len() > 256 || !decoded.iter().flatten().any(|d| d.node.flow.is_some()) {
        return Ok(None);
    }
    let mut views = Vec::with_capacity(inputs.len());
    for ((input, d), outcome) in inputs.iter().zip(decoded).zip(outcomes) {
        let (Some(d), RenderOutcome::Rendered(rendered)) = (d, outcome) else {
            return Ok(None);
        };
        if d.node.display.is_none()
            || d.node
                .accounts
                .iter()
                .skip(input.accounts.len())
                .any(|a| !a.is_optional)
            || input.accounts.iter().any(|a| !schema::key(a.pubkey))
        {
            return Ok(None);
        }
        views.push(View {
            input,
            decoded: d,
            rendered,
        });
    }
    let (mut items, state) = annotate::annotate(&views, options)?;
    merge::scan(&views, &mut items, &state);
    hide::apply(&views, &mut items, &state, options);
    let mut intents = Vec::new();
    let mut hidden_indices = Vec::new();
    for (i, item) in items.into_iter().enumerate() {
        if item.hidden {
            hidden_indices.push(i as u32);
        } else if !item.consumed {
            intents.push(render::intent(&views[i], i, item));
        }
    }
    // Never return an empty review for a nonempty message.
    Ok((!intents.is_empty()).then_some(IntentSummary {
        intents,
        hidden_indices,
    }))
}

#[cfg(test)]
mod tests;
