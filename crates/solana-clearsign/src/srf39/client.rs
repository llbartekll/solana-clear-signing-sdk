//! The high-level client: IDL lookup, binding verification, engine caching,
//! canonical rendering and presentation enrichment in one call.

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use thiserror::Error;

use crate::provider::Srf39AccountProvider;
use crate::InstructionContext;

use super::binding::{sha256_hex, verify_binding, IdlBinding, IdlRejection};
use super::diagnostics::FormatDiagnostic;
use super::diagnostics::Srf39DiagnosticKind;
use super::flow;
use super::hints::InstructionDisplayHints;
use super::model::WarningCode;
use super::presentation::{
    enrich, EmptyPresentationProvider, PresentationMetadataProvider, PresentationOverlay,
};
use super::source::{IdlOrigin, IdlProvenance, IdlResolution, Srf39IdlSource, StaticIdlSource};
use super::Srf39IdlError;
use super::{DisplayMiss, InstructionDisplay, Srf39DisplayError, Srf39Engine};

/// Upper bound on cached `NotFound` entries. On overflow every `NotFound`
/// entry is dropped; `Ready` and `Rejected` entries are kept.
const NOT_FOUND_CAP: usize = 256;

/// Everything rendered for one instruction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedInstruction {
    /// Byte-for-byte what the strict renderer produced.
    pub canonical: InstructionDisplay,
    pub idl: IdlBinding,
    pub hints: InstructionDisplayHints,
    pub presentation: PresentationOverlay,
    /// Signed amounts and optional estimates for a checked Token-2022 transfer.
    pub transfer: Option<super::TokenTransfer>,
    /// In emission order; branch on `code`, never on `message`.
    pub diagnostics: Vec<FormatDiagnostic>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RenderOutcome {
    Rendered(Box<RenderedInstruction>),
    Unsupported { reason: UnsupportedReason },
}

/// Expected "not mine" outcomes. None of these is a failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnsupportedReason {
    IdlNotFound {
        program_id: String,
    },
    InstructionNotRecognized {
        program_id: String,
    },
    InstructionDecodeFailed {
        program_id: String,
        instruction: String,
    },
}

/// Failures. Hosts should fail closed on every variant.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RenderFailure {
    #[error("invalid input: {detail}")]
    InvalidInput { detail: String },
    #[error("IDL for {program_id} rejected: {rejection}")]
    IdlRejected {
        program_id: String,
        rejection: IdlRejection,
    },
    #[error("IDL source failed: {detail}")]
    IdlSourceFailed { detail: String, retryable: bool },
    #[error("could not decode linked account '{account}': {detail}")]
    AccountDecode { account: String, detail: String },
    #[error("internal error: {detail}")]
    Internal { detail: String },
}

impl From<Srf39DisplayError> for RenderFailure {
    fn from(value: Srf39DisplayError) -> Self {
        match value {
            Srf39DisplayError::AccountDecode { account, detail } => {
                Self::AccountDecode { account, detail }
            }
            Srf39DisplayError::Internal { detail } => Self::Internal { detail },
        }
    }
}

pub(crate) struct LoadedIdl {
    pub(crate) engine: Arc<Srf39Engine>,
    pub(crate) binding: IdlBinding,
}

enum CacheEntry {
    Ready(Arc<LoadedIdl>),
    NotFound,
    Rejected(IdlRejection),
}

enum Loaded {
    Ready(Arc<LoadedIdl>),
    NotFound,
}

impl CacheEntry {
    fn load(&self, program_id: &str) -> Result<Loaded, RenderFailure> {
        match self {
            Self::Ready(loaded) => Ok(Loaded::Ready(Arc::clone(loaded))),
            Self::NotFound => Ok(Loaded::NotFound),
            Self::Rejected(rejection) => Err(RenderFailure::IdlRejected {
                program_id: program_id.to_string(),
                rejection: rejection.clone(),
            }),
        }
    }
}

pub struct Srf39Client {
    source: Arc<dyn Srf39IdlSource>,
    account_provider: Option<Arc<dyn Srf39AccountProvider>>,
    presentation: Arc<dyn PresentationMetadataProvider>,
    /// IDLs supplied as JSON. There is no source to reload them from, so
    /// invalidation never touches them.
    inline: BTreeMap<String, Arc<LoadedIdl>>,
    cache: Mutex<Cache>,
}

#[derive(Default)]
struct Cache {
    entries: BTreeMap<String, CacheEntry>,
    /// Bumped by every invalidation, so an answer requested before it is
    /// never cached after it.
    generation: u64,
}

impl Srf39Client {
    pub fn new(
        source: Arc<dyn Srf39IdlSource>,
        account_provider: Option<Arc<dyn Srf39AccountProvider>>,
        presentation: Option<Arc<dyn PresentationMetadataProvider>>,
    ) -> Self {
        Self {
            source,
            account_provider,
            presentation: presentation.unwrap_or_else(|| Arc::new(EmptyPresentationProvider)),
            inline: BTreeMap::new(),
            cache: Mutex::default(),
        }
    }

    /// Eagerly parses one IDL and registers it under its primary program id
    /// and every `additionalPrograms` id, sharing a single parsed engine.
    /// The binding is unpinned (`digest_pinned == false`, origin `inline`).
    pub fn from_idl_json(
        json: &str,
        account_provider: Option<Arc<dyn Srf39AccountProvider>>,
        presentation: Option<Arc<dyn PresentationMetadataProvider>>,
    ) -> Result<Self, Srf39IdlError> {
        let engine = Arc::new(Srf39Engine::from_json(json)?);
        let sha256 = sha256_hex(json.as_bytes());
        let provenance = IdlProvenance {
            source_id: "inline".to_string(),
            origin: IdlOrigin::Other("inline".to_string()),
            expected_sha256_hex: None,
            version: None,
            reference: None,
        };
        let mut inline = BTreeMap::new();
        let mut program_ids = vec![engine.program_id().to_string()];
        program_ids.extend(engine.additional_program_ids());
        for program_id in program_ids {
            let loaded = LoadedIdl {
                engine: Arc::clone(&engine),
                binding: IdlBinding {
                    program_id: program_id.clone(),
                    program_name: engine.program_name().to_string(),
                    sha256_hex: sha256.clone(),
                    digest_pinned: false,
                    provenance: provenance.clone(),
                },
            };
            inline.insert(program_id, Arc::new(loaded));
        }
        Ok(Self {
            source: Arc::new(StaticIdlSource::empty()),
            account_provider,
            presentation: presentation.unwrap_or_else(|| Arc::new(EmptyPresentationProvider)),
            inline,
            cache: Mutex::default(),
        })
    }

    pub async fn render(
        &self,
        instruction: &InstructionContext<'_>,
    ) -> Result<RenderOutcome, RenderFailure> {
        let loaded = self.load(instruction.program_id).await?;
        Ok(self
            .render_using(
                instruction,
                &loaded,
                self.account_provider.as_deref(),
                &flow::PreviewOptions::default(),
                &BTreeSet::new(),
            )
            .await?
            .0)
    }

    async fn render_using<'a>(
        &self,
        instruction: &InstructionContext<'_>,
        loaded: &'a Loaded,
        provider: Option<&dyn Srf39AccountProvider>,
        options: &flow::PreviewOptions,
        previous_writes: &BTreeSet<&str>,
    ) -> Result<(RenderOutcome, Option<flow::Decoded<'a>>), RenderFailure> {
        let program_id = instruction.program_id.to_string();
        let Loaded::Ready(loaded) = loaded else {
            return Ok((
                RenderOutcome::Unsupported {
                    reason: UnsupportedReason::IdlNotFound { program_id },
                },
                None,
            ));
        };
        let result = loaded
            .engine
            .render_with_bindings(instruction, provider)
            .await?;
        let (canonical, hints, bindings, decoded) = match result {
            Ok(rendered) => (
                rendered.display,
                rendered.hints,
                rendered.bindings,
                rendered.decoded,
            ),
            Err(DisplayMiss::ProgramNotInIdl) => {
                return Err(RenderFailure::Internal {
                    detail: format!("cached IDL for {program_id} does not contain the program"),
                })
            }
            Err(DisplayMiss::InstructionNotIdentified) => {
                return Ok((
                    RenderOutcome::Unsupported {
                        reason: UnsupportedReason::InstructionNotRecognized { program_id },
                    },
                    None,
                ))
            }
            Err(DisplayMiss::InstructionDecodeFailed { instruction }) => {
                return Ok((
                    RenderOutcome::Unsupported {
                        reason: UnsupportedReason::InstructionDecodeFailed {
                            program_id,
                            instruction,
                        },
                    },
                    None,
                ))
            }
        };

        let mut diagnostics = Vec::new();
        if !loaded.binding.digest_pinned {
            diagnostics.push(Srf39DiagnosticKind::IdlDigestUnpinned.diagnostic());
        }
        let (presentation, enrichment_diagnostics) =
            enrich(&canonical, &hints, &bindings, self.presentation.as_ref()).await;
        diagnostics.extend(enrichment_diagnostics);
        if decoded
            .node
            .accounts
            .iter()
            .skip(instruction.accounts.len())
            .any(|a| !a.is_optional)
        {
            diagnostics.push(
                Srf39DiagnosticKind::Declared(WarningCode::MissingRequiredAccount).diagnostic(),
            );
        }
        super::diagnostics::describe_authority_change(instruction, &mut diagnostics);
        // Initial account bytes do not establish the state after another
        // program was allowed to write the mint. Preserve only signed fees.
        let state = bindings.mint_state.as_ref().filter(|_| {
            let stale = decoded
                .node
                .accounts
                .iter()
                .zip(instruction.accounts)
                .any(|(node, meta)| node.name == "mint" && previous_writes.contains(meta.pubkey));
            if stale {
                diagnostics.push(
                    Srf39DiagnosticKind::Declared(WarningCode::MintStateMayChange).diagnostic(),
                );
            }
            !stale
        });
        let transfer =
            super::transfer::details(instruction, state, &presentation, options, &mut diagnostics);

        Ok((
            RenderOutcome::Rendered(Box::new(RenderedInstruction {
                canonical,
                idl: loaded.binding.clone(),
                hints,
                presentation,
                transfer,
                diagnostics,
            })),
            Some(decoded),
        ))
    }

    /// Canonical display only. `provider_override` replaces the client's
    /// account provider for this call.
    pub async fn display(
        &self,
        instruction: &InstructionContext<'_>,
        provider_override: Option<&dyn Srf39AccountProvider>,
    ) -> Result<Option<InstructionDisplay>, RenderFailure> {
        let loaded = match self.load(instruction.program_id).await? {
            Loaded::Ready(loaded) => loaded,
            Loaded::NotFound => return Ok(None),
        };
        let provider = provider_override.or(self.account_provider.as_deref());
        loaded
            .engine
            .display_instruction(instruction, provider)
            .await
            .map_err(Into::into)
    }

    /// Parity with the reference `getRequiredAccountsForDisplay`. `None`
    /// when no IDL is known for the program or the instruction is not
    /// recognised.
    pub async fn required_accounts(
        &self,
        instruction: &InstructionContext<'_>,
    ) -> Result<Option<Vec<String>>, RenderFailure> {
        let loaded = match self.load(instruction.program_id).await? {
            Loaded::Ready(loaded) => loaded,
            Loaded::NotFound => return Ok(None),
        };
        Ok(loaded.engine.required_accounts_for_display(instruction))
    }

    /// Drops the cached entry for one program so the source is consulted
    /// again. An IDL supplied inline has no source and is kept. A call already
    /// waiting for the source still uses the answer it gets.
    pub fn invalidate(&self, program_id: &str) {
        let mut cache = self.lock_cache();
        cache.generation += 1;
        cache.entries.remove(program_id);
    }

    /// [`Self::invalidate`] for every program.
    pub fn invalidate_all(&self) {
        let mut cache = self.lock_cache();
        cache.generation += 1;
        cache.entries.clear();
    }

    async fn load(&self, program_id: &str) -> Result<Loaded, RenderFailure> {
        validate_program_id(program_id)?;
        if let Some(loaded) = self.inline.get(program_id) {
            return Ok(Loaded::Ready(Arc::clone(loaded)));
        }
        let generation = {
            let cache = self.lock_cache();
            if let Some(entry) = cache.entries.get(program_id) {
                return entry.load(program_id);
            }
            cache.generation
        };
        let resolved = self
            .source
            .idl_for_program(program_id)
            .await
            .map_err(|error| RenderFailure::IdlSourceFailed {
                detail: error.detail,
                retryable: error.retryable,
            })?;
        let entry = match resolved {
            IdlResolution::NotFound => CacheEntry::NotFound,
            IdlResolution::Found(resolved) => match verify_binding(program_id, &resolved) {
                Ok((engine, binding)) => CacheEntry::Ready(Arc::new(LoadedIdl {
                    engine: Arc::new(engine),
                    binding,
                })),
                Err(rejection) => CacheEntry::Rejected(rejection),
            },
        };
        let mut cache = self.lock_cache();
        if cache.generation != generation {
            return entry.load(program_id);
        }
        // A concurrent call may have cached the program first; share its engine.
        if let Some(entry) = cache.entries.get(program_id) {
            return entry.load(program_id);
        }
        if matches!(entry, CacheEntry::NotFound) {
            let not_found = cache
                .entries
                .values()
                .filter(|entry| matches!(entry, CacheEntry::NotFound))
                .count();
            if not_found >= NOT_FOUND_CAP {
                cache
                    .entries
                    .retain(|_, entry| !matches!(entry, CacheEntry::NotFound));
            }
        }
        let loaded = entry.load(program_id);
        cache.entries.insert(program_id.to_string(), entry);
        loaded
    }

    fn lock_cache(&self) -> std::sync::MutexGuard<'_, Cache> {
        self.cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

fn validate_program_id(program_id: &str) -> Result<(), RenderFailure> {
    let decoded = bs58::decode(program_id)
        .into_vec()
        .map_err(|_| RenderFailure::InvalidInput {
            detail: format!("program id '{program_id}' is not base58"),
        })?;
    if decoded.len() != 32 {
        return Err(RenderFailure::InvalidInput {
            detail: format!(
                "program id '{program_id}' decodes to {} bytes, expected 32",
                decoded.len()
            ),
        });
    }
    Ok(())
}

impl RenderedInstruction {
    /// Returns only sentences consistent with the presentation overlay.
    pub fn reliable_sentence(&self) -> Option<&str> {
        if self.diagnostics.iter().any(|d| {
            matches!(
                d.code.as_str(),
                "interpolated_intent_scale_conflict"
                    | "amount_unit_from_instruction"
                    | "instruction_decimals_out_of_range"
                    | "token_instruction_decimals_mismatch"
                    | "decoded_text_altered"
                    | "unsafe_display_text"
                    | "invalid_mint"
                    | "transfer_fee_mismatch"
                    | "self_transfer"
                    | "missing_required_account"
                    | "mint_state_may_change"
                    | "amount_scale_unresolved"
            )
        }) {
            None
        } else {
            self.canonical.interpolated_intent.as_deref()
        }
    }
}

/// A single transaction's reads. Negative answers are cached too. The snapshot
/// is discarded before processing another transaction.
struct Snapshot<'a> {
    provider: Option<&'a dyn Srf39AccountProvider>,
    data: Mutex<BTreeMap<String, Option<crate::AccountData>>>,
}

impl Srf39AccountProvider for Snapshot<'_> {
    fn resolve_account<'a>(
        &'a self,
        address: &'a str,
    ) -> crate::provider::Fut<'a, Option<crate::AccountData>> {
        Box::pin(async move {
            if let Some(value) = self
                .data
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .get(address)
                .cloned()
            {
                return value;
            }
            let value = match self.provider {
                Some(provider) => provider.resolve_account(address).await,
                None => None,
            };
            self.data
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .insert(address.to_owned(), value.clone());
            value
        })
    }
}

/// Decoding coverage only. No assertion about safety, simulation or CPI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransactionCoverage {
    Complete,
    Partial,
    Unsupported,
}

#[derive(Debug, Clone)]
pub struct TransactionPreview {
    pub instructions: Vec<RenderOutcome>,
    /// Optional reduced review. The unmodified results above are always available.
    pub summary: Option<flow::IntentSummary>,
    pub required_accounts: Vec<String>,
    pub missing_accounts: Vec<String>,
}

impl TransactionPreview {
    pub fn coverage(&self) -> TransactionCoverage {
        let n = self
            .instructions
            .iter()
            .filter(|x| matches!(x, RenderOutcome::Rendered(_)))
            .count();
        if n == 0 {
            TransactionCoverage::Unsupported
        } else if n == self.instructions.len() {
            TransactionCoverage::Complete
        } else {
            TransactionCoverage::Partial
        }
    }

    pub fn warnings(&self) -> impl Iterator<Item = (usize, &FormatDiagnostic)> {
        self.instructions
            .iter()
            .enumerate()
            .filter_map(|(i, outcome)| match outcome {
                RenderOutcome::Rendered(r) => Some((i, r)),
                _ => None,
            })
            .flat_map(|(i, r)| {
                r.diagnostics
                    .iter()
                    .filter(|d| d.severity == crate::DiagnosticSeverity::Warning)
                    .map(move |d| (i, d))
            })
    }
}

impl Srf39Client {
    pub async fn preview(
        &self,
        inputs: &[InstructionContext<'_>],
    ) -> Result<TransactionPreview, RenderFailure> {
        self.preview_with_options(inputs, &flow::PreviewOptions::default())
            .await
    }

    pub async fn preview_with_options(
        &self,
        inputs: &[InstructionContext<'_>],
        options: &flow::PreviewOptions,
    ) -> Result<TransactionPreview, RenderFailure> {
        options.validate()?;
        let snapshot = Snapshot {
            provider: self.account_provider.as_deref(),
            data: Mutex::default(),
        };
        let mut instructions = Vec::with_capacity(inputs.len());
        let mut required = std::collections::BTreeSet::new();
        // Pin one IDL answer per program for this entire message, even if a
        // concurrent caller invalidates the client's long-lived cache.
        let mut programs = BTreeMap::new();
        for input in inputs {
            if !programs.contains_key(input.program_id) {
                programs.insert(input.program_id, self.load(input.program_id).await?);
            }
        }
        let mut decoded = Vec::with_capacity(inputs.len());
        let mut trusted = true;
        let mut previous_writes = BTreeSet::new();
        for input in inputs {
            let loaded = &programs[input.program_id];
            let (outcome, data) = self
                .render_using(input, loaded, Some(&snapshot), options, &previous_writes)
                .await?;
            previous_writes.extend(
                input
                    .accounts
                    .iter()
                    .filter(|a| a.is_writable)
                    .map(|a| a.pubkey),
            );
            if let Some(d) = &data {
                required.extend(super::display::required_accounts(d.node, input));
            }
            if let Loaded::Ready(idl) = loaded {
                trusted &= idl.binding.digest_pinned || self.inline.contains_key(input.program_id);
            }
            instructions.push(outcome);
            decoded.push(data);
        }
        let summary = if trusted {
            flow::summarize(inputs, &decoded, &instructions, options)?
        } else {
            None
        };
        let data = snapshot
            .data
            .into_inner()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        required.extend(data.keys().cloned());
        let missing_accounts = data
            .into_iter()
            .filter_map(|(k, v)| v.is_none().then_some(k))
            .collect();
        Ok(TransactionPreview {
            summary,
            instructions,
            required_accounts: required.into_iter().collect(),
            missing_accounts,
        })
    }
}
