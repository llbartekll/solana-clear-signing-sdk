//! Native implementation of the sRFC 39 per-instruction display layer.
//!
//! The node schema consumed here is the Codama v1 representation of sRFC 39
//! (`standard: "codama"`, spec major 1, display nodes as published from
//! `@codama/spec` 1.7.0 onwards). Its behavior is locked to the executable
//! fixtures under `conformance/` and can be expanded node-by-node.

mod binding;
mod client;
mod decode;
mod diagnostics;
mod display;
pub(crate) mod extensions;
mod flow;
mod hints;
mod model;
pub(crate) mod pda;
mod presentation;
mod source;
mod text;
mod token_amounts;
mod token_bindings;
mod transfer;

pub use extensions::token_2022_transfer_fee;
pub use flow::{
    IntentSummary, MetaIntent, PreviewOptions, TokenAccountState, ValueFlowPort, ValueKind,
};
pub use transfer::TokenTransfer;

#[cfg(test)]
mod client_tests;
#[cfg(test)]
mod conformance_tests;
#[cfg(test)]
mod hints_tests;
#[cfg(test)]
mod presentation_tests;
#[cfg(test)]
mod reference_tests;
#[cfg(test)]
mod token_bindings_tests;
#[cfg(test)]
mod validation_tests;

use serde::Deserialize;
use serde::Serialize;
use thiserror::Error;

use crate::provider::Srf39AccountProvider;
use crate::InstructionContext;

use model::LoadedSrf39Idl;

pub use binding::{IdlBinding, IdlRejection};
pub use client::{
    RenderFailure, RenderOutcome, RenderedInstruction, Srf39Client, TransactionCoverage,
    TransactionPreview, UnsupportedReason,
};
pub use diagnostics::DiagnosticSeverity;
pub use diagnostics::FormatDiagnostic;
pub use hints::{
    AccountHint, AmountHint, DecimalsSource, InstructionDisplayHints, LinkedAccountRead,
    LinkedAccountStatus, PublicKeyArgumentHint, TimeDisplay, TimeHint, TokenHint, TokenMintSource,
    UnitSource,
};
pub use presentation::{
    symbol_is_acceptable, AddressLabel, AnnotationKind, EmptyPresentationProvider, EscapedText,
    FieldAnnotation, PresentationMetadataProvider, PresentationOverlay, PresentedTokenAmount,
    TokenMetadata,
};
pub use source::{
    IdlOrigin, IdlProvenance, IdlResolution, IdlSourceError, ResolvedSrf39Idl, Srf39IdlSource,
    StaticIdlSource,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisplayField {
    pub label: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstructionDisplay {
    pub intent: String,
    pub interpolated_intent: Option<String>,
    pub fields: Vec<DisplayField>,
}

#[derive(Debug, Clone, Error, PartialEq, Eq)]
pub enum Srf39IdlError {
    #[error("invalid sRFC 39 IDL JSON: {detail}")]
    InvalidJson { detail: String },

    #[error("invalid sRFC 39 IDL root: {detail}")]
    InvalidRoot { detail: String },

    #[error("unsupported sRFC 39 IDL node at {path}: {kind}")]
    UnsupportedIdlNode { path: String, kind: String },

    #[error("invalid sRFC 39 IDL schema: {detail}")]
    InvalidSchema { detail: String },
}

#[derive(Debug, Clone, Error, PartialEq, Eq)]
pub enum Srf39DisplayError {
    #[error("could not decode linked account '{account}': {detail}")]
    AccountDecode { account: String, detail: String },

    #[error("sRFC 39 display invariant failed: {detail}")]
    Internal { detail: String },
}

/// Why an instruction produced no display. All three are expected outcomes,
/// never errors: they are how the renderer says "not mine".
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DisplayMiss {
    /// The instruction's program id matches neither the primary program nor
    /// any additional program of the loaded IDL.
    ProgramNotInIdl,
    /// No instruction node's discriminators matched the instruction bytes.
    InstructionNotIdentified,
    /// An instruction node matched but its arguments could not be decoded
    /// from the supplied bytes.
    InstructionDecodeFailed { instruction: String },
}

/// The detailed result of rendering: either the canonical display together
/// with its structural hints, or the reason for a miss.
// Short-lived; boxing would change the public shape for no benefit.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DisplayResult {
    Rendered {
        display: InstructionDisplay,
        hints: InstructionDisplayHints,
    },
    Miss(DisplayMiss),
}

/// A validated, reusable sRFC 39 display engine.
#[derive(Debug, Clone)]
pub struct Srf39Engine {
    idl: LoadedSrf39Idl,
}

impl Srf39Engine {
    /// Parses and validates the supported sRFC 39 IDL subset once.
    pub fn from_json(json: &str) -> Result<Self, Srf39IdlError> {
        LoadedSrf39Idl::from_json(json).map(|idl| Self { idl })
    }

    /// Base58 public key of the IDL's primary program (`root.program.publicKey`).
    pub fn program_id(&self) -> &str {
        &self.idl.primary_program().public_key
    }

    /// Name of the IDL's primary program (`root.program.name`).
    pub fn program_name(&self) -> &str {
        &self.idl.primary_program().name
    }

    /// Public keys of `root.additionalPrograms`, in declaration order.
    pub fn additional_program_ids(&self) -> Vec<String> {
        self.idl
            .additional_programs()
            .iter()
            .map(|program| program.public_key.clone())
            .collect()
    }

    /// Renders one raw instruction. Identification and instruction-data decode
    /// misses return `Ok(None)`.
    pub async fn display_instruction(
        &self,
        instruction: &InstructionContext<'_>,
        provider: Option<&dyn Srf39AccountProvider>,
    ) -> Result<Option<InstructionDisplay>, Srf39DisplayError> {
        self.display_instruction_detailed(instruction, provider)
            .await
            .map(|result| match result {
                DisplayResult::Rendered { display, .. } => Some(display),
                DisplayResult::Miss(_) => None,
            })
    }

    /// Renders one raw instruction and reports the miss reason or the
    /// structural hints next to the canonical display. The display half is
    /// identical to [`Self::display_instruction`].
    pub async fn display_instruction_detailed(
        &self,
        instruction: &InstructionContext<'_>,
        provider: Option<&dyn Srf39AccountProvider>,
    ) -> Result<DisplayResult, Srf39DisplayError> {
        get_instruction_display(&self.idl, instruction, provider).await
    }

    /// [`Self::display_instruction_detailed`] followed by the SDK's token
    /// binding reads. The canonical display and hints are produced first and
    /// are identical to the strict path; the extra account reads only feed the
    /// presentation overlay.
    pub(crate) async fn render_with_bindings(
        &self,
        instruction: &InstructionContext<'_>,
        provider: Option<&dyn Srf39AccountProvider>,
    ) -> Result<Result<BoundRender<'_>, DisplayMiss>, Srf39DisplayError> {
        let (program, instruction_node, mut output, arguments) =
            match render_instruction(&self.idl, instruction, provider).await? {
                Ok(rendered) => rendered,
                Err(miss) => return Ok(Err(miss)),
            };
        let bindings = token_bindings::resolve(
            token_bindings::BindingContext {
                idl: &self.idl,
                program,
                instruction: instruction_node,
                account_addresses: &output.account_addresses,
                provider,
            },
            &output.hints,
            &mut output.account_cache,
        )
        .await;
        Ok(Ok(BoundRender {
            decoded: flow::Decoded {
                node: instruction_node,
                arguments,
            },
            display: output.display,
            hints: output.hints,
            bindings,
        }))
    }

    /// The addresses whose account state the display would read, computed
    /// statically from the IDL and the instruction (parity with the reference
    /// `getRequiredAccountsForDisplay`). `None` when the instruction cannot
    /// be identified or decoded.
    pub fn required_accounts_for_display(
        &self,
        instruction: &InstructionContext<'_>,
    ) -> Option<Vec<String>> {
        let program = self.idl.program_by_address(instruction.program_id)?;
        let instruction_node = decode::identify_instruction(program, instruction.instruction_data)?;
        decode::decode_instruction(instruction_node, instruction.instruction_data)?;
        Some(display::required_accounts(instruction_node, instruction))
    }
}

/// A strict render plus what the SDK's token bindings read afterwards.
pub(crate) struct BoundRender<'a> {
    decoded: flow::Decoded<'a>,
    pub(crate) display: InstructionDisplay,
    pub(crate) hints: InstructionDisplayHints,
    pub(crate) bindings: token_bindings::BindingOutput,
}

type Rendered<'a> = (
    &'a model::ProgramNode,
    &'a model::InstructionNode,
    display::RenderOutput,
    decode::DecodedArguments,
);

async fn render_instruction<'a>(
    idl: &'a LoadedSrf39Idl,
    instruction: &InstructionContext<'_>,
    provider: Option<&dyn Srf39AccountProvider>,
) -> Result<Result<Rendered<'a>, DisplayMiss>, Srf39DisplayError> {
    let Some(program) = idl.program_by_address(instruction.program_id) else {
        return Ok(Err(DisplayMiss::ProgramNotInIdl));
    };
    let Some(instruction_node) =
        decode::identify_instruction(program, instruction.instruction_data)
    else {
        return Ok(Err(DisplayMiss::InstructionNotIdentified));
    };
    let Some(data) = decode::decode_instruction(instruction_node, instruction.instruction_data)
    else {
        return Ok(Err(DisplayMiss::InstructionDecodeFailed {
            instruction: instruction_node.name.clone(),
        }));
    };

    let mut display_input = *instruction;
    let aligned;
    if let Some((index, count)) = stake_legacy_prefix(instruction, &instruction_node.name) {
        let accounts = instruction.accounts;
        if accounts.len() < index + count
            || accounts.len()
                < count
                    + instruction_node
                        .accounts
                        .iter()
                        .filter(|a| !a.is_optional)
                        .count()
        {
            return Ok(Err(DisplayMiss::InstructionDecodeFailed {
                instruction: instruction_node.name.clone(),
            }));
        }
        aligned = [&accounts[..index], &accounts[index + count..]].concat();
        display_input.accounts = &aligned;
    }
    let output = display::render(
        idl,
        program,
        instruction_node,
        &data,
        &display_input,
        provider,
    )
    .await?;
    Ok(Ok((program, instruction_node, output, data)))
}

/// Legacy Stake messages include sysvars before authority accounts. Mirror
/// the branch keys in stake/program/src/processor.rs (5df06a8). Only the
/// display projection changes. Message metas stay in their original order.
fn stake_legacy_prefix(input: &InstructionContext<'_>, name: &str) -> Option<(usize, usize)> {
    if input.program_id != "Stake11111111111111111111111111111111111111" {
        return None;
    }
    let (index, count) = match name {
        "authorize" | "authorizeChecked" | "deactivate" | "initializeChecked" => (1, 1),
        "authorizeWithSeed" | "authorizeCheckedWithSeed" => (2, 1),
        "withdraw" | "merge" => (2, 2),
        "delegateStake" => (2, 3),
        _ => return None,
    };
    let key = if name == "initializeChecked" {
        "SysvarRent111111111111111111111111111111111"
    } else {
        "SysvarC1ock11111111111111111111111111111111"
    };
    (input.accounts.get(index)?.pubkey == key).then_some((index, count))
}

pub(crate) async fn get_instruction_display(
    idl: &LoadedSrf39Idl,
    instruction: &InstructionContext<'_>,
    provider: Option<&dyn Srf39AccountProvider>,
) -> Result<DisplayResult, Srf39DisplayError> {
    Ok(
        match render_instruction(idl, instruction, provider).await? {
            Ok((_, _, output, _)) => DisplayResult::Rendered {
                display: output.display,
                hints: output.hints,
            },
            Err(miss) => DisplayResult::Miss(miss),
        },
    )
}

#[cfg(test)]
mod transfer_tests;
