//! Native Solana clear-signing primitives.
//!
//! [`Srf39Engine`] is the native sRFC 39 path. It consumes an app-supplied IDL
//! and renders one raw Solana instruction as an [`InstructionDisplay`].
//!
//! [`Srf39Client::preview_with_options`] reviews the full ordered message,
//! keeping each result alongside optional sRFC 41 meta-intents.
//!
//! For pre-sign review, [`wire::resolve_transaction`] resolves an envelope
//! against trusted lookup tables. [`jupiter::jupiter_routes`] is a separate
//! supplemental view of the top-level Jupiter v6 route intent.
//!
//! The primary engine performs no I/O. Hosts can supply raw linked-account
//! bytes through [`Srf39AccountProvider`]. See `docs/architecture.md` in the
//! repository for the complete trust boundary and supported node subset.

pub mod jupiter;
mod provider;
mod reader;
mod srf39;
pub mod wire;

#[cfg(feature = "uniffi")]
pub mod uniffi_compat;

#[cfg(feature = "uniffi")]
uniffi::setup_scaffolding!();

pub use provider::AccountData;
pub use provider::Srf39AccountProvider;
pub use srf39::{
    symbol_is_acceptable, token_2022_transfer_fee, AccountHint, AddressLabel, AmountHint,
    AnnotationKind, DecimalsSource, DiagnosticSeverity, DisplayField, DisplayMiss, DisplayResult,
    EmptyPresentationProvider, EscapedText, FieldAnnotation, FormatDiagnostic, IdlBinding,
    IdlOrigin, IdlProvenance, IdlRejection, IdlResolution, IdlSourceError, InstructionDisplay,
    InstructionDisplayHints, IntentSummary, LinkedAccountRead, LinkedAccountStatus, MetaIntent,
    PresentationMetadataProvider, PresentationOverlay, PresentedTokenAmount, PreviewOptions,
    PublicKeyArgumentHint, RenderFailure, RenderOutcome, RenderedInstruction, ResolvedSrf39Idl,
    Srf39Client, Srf39DisplayError, Srf39Engine, Srf39IdlError, Srf39IdlSource, StaticIdlSource,
    TimeDisplay, TimeHint, TokenAccountState, TokenHint, TokenMetadata, TokenMintSource,
    TokenTransfer, TransactionCoverage, TransactionPreview, UnitSource, UnsupportedReason,
    ValueFlowPort, ValueKind,
};

/// One compiled instruction, as the host sees it. Account order is
/// **positional and load-bearing**; trailing metas can be consumed by an IDL's
/// remaining-account declarations.
#[derive(Debug, Clone, Copy)]
pub struct InstructionContext<'a> {
    /// Base58 program id.
    pub program_id: &'a str,
    /// Full raw instruction data. The sRFC 39 path derives discriminator layout
    /// from the IDL.
    pub instruction_data: &'a [u8],
    pub accounts: &'a [AccountMeta<'a>],
    /// The message fee payer is a transaction signer. It never substitutes
    /// for the wallet's explicit signing key in a preview.
    pub fee_payer: Option<&'a str>,
}

#[derive(Debug, Clone, Copy)]
pub struct AccountMeta<'a> {
    pub pubkey: &'a str,
    pub is_signer: bool,
    pub is_writable: bool,
}
