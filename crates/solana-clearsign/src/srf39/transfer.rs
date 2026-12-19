//! Gross is the signed debit. Only TransferCheckedWithFee also commits to
//! a fee. The application supplies the execution epoch for any other estimate.
use super::diagnostics::FormatDiagnostic;
use super::diagnostics::Srf39DiagnosticKind;
use super::extensions;
use super::flow::PreviewOptions;
use super::model::WarningCode;
use super::presentation::PresentationOverlay;
use crate::InstructionContext;

/// Details of a Token-2022 checked transfer. All integer amounts are base
/// units. Neither a fee calculation nor the absence of a hook proves success.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TokenTransfer {
    pub mint: String,
    pub gross: u64,
    /// Absent if the scale could not be verified against available evidence.
    pub decimals: Option<u8>,
    pub fee: Option<u64>,
    /// Gross minus fee if the transfer succeeds. None when not established.
    pub recipient_amount: Option<u64>,
    /// True for a mint-derived fee, including a zero estimate. A supplied
    /// signed fee remains visible even when the schedule contradicts it.
    pub fee_is_estimate: bool,
    /// A time-dependent display of the gross amount, never a signing value.
    pub ui_amount_estimate: Option<String>,
    pub transfer_hook: Option<String>,
    pub permanent_delegate: Option<String>,
}

impl TokenTransfer {
    /// Format an integer leg with the verified scale, falling back to base units.
    pub fn display(&self, amount: u64) -> String {
        match self.decimals {
            Some(d) if d <= 19 => super::display::scale_by_decimals(amount.into(), d.into()),
            _ => format!("{amount} (raw)"),
        }
    }
}

pub(super) fn details(
    input: &InstructionContext<'_>,
    state: Option<&extensions::Mint>,
    presentation: &PresentationOverlay,
    options: &PreviewOptions,
    diagnostics: &mut Vec<FormatDiagnostic>,
) -> Option<TokenTransfer> {
    if !matches!(
        input.program_id,
        extensions::PROGRAM | extensions::ORIGINAL_PROGRAM
    ) {
        return None;
    }
    let add = |code| Srf39DiagnosticKind::Declared(code).diagnostic();
    match (input.instruction_data, input.accounts) {
        ([9, ..], [_, destination, ..])
            if options
                .signer
                .as_deref()
                .is_some_and(|s| s != destination.pubkey)
                && !diagnostics
                    .iter()
                    .any(|d| d.code == "recipient_not_authority") =>
        {
            diagnostics.push(add(WarningCode::RecipientNotSigner));
        }
        ([3, ..], [source, destination, ..]) if source.pubkey == destination.pubkey => {
            diagnostics.push(add(WarningCode::SelfTransfer));
        }
        ([12, ..], [source, _, destination, ..])
            if input.program_id == extensions::ORIGINAL_PROGRAM
                && source.pubkey == destination.pubkey =>
        {
            diagnostics.push(add(WarningCode::SelfTransfer));
        }
        _ => {}
    }
    if input.program_id != extensions::PROGRAM {
        return None;
    }
    let (data, explicit) = match input.instruction_data {
        [12, bytes @ ..] => (bytes, None),
        [26, 1, bytes @ ..] => (
            bytes,
            Some(u64::from_le_bytes(bytes.get(9..17)?.try_into().ok()?)),
        ),
        _ => return None,
    };
    let [source, mint, destination, _, extras @ ..] = input.accounts else {
        return None;
    };
    let gross = u64::from_le_bytes(data.get(..8)?.try_into().ok()?);
    let scale = *data.get(8)?;
    let decimals = (scale <= 19
        && !presentation.token_amounts.is_empty()
        && presentation
            .token_amounts
            .iter()
            .all(|a| a.decimals == Some(scale) && a.mint.as_deref() == Some(mint.pubkey)))
    .then_some(scale);
    let mut warn = |code| diagnostics.push(Srf39DiagnosticKind::Declared(code).diagnostic());
    if extras.iter().any(|a| !a.is_signer) {
        warn(WarningCode::AdditionalTransferAccounts);
    }
    let estimate = state.and_then(|m| m.fee(gross, options.epoch));
    let fee = explicit.or(estimate);
    let self_transfer = source.pubkey == destination.pubkey;
    if self_transfer {
        warn(WarningCode::SelfTransfer);
    }
    let mismatch = explicit.is_some_and(|f| f > gross || estimate.is_some_and(|n| n != f));
    let recipient_amount = if mismatch {
        warn(WarningCode::TransferFeeMismatch);
        None
    } else if self_transfer
        || diagnostics.iter().any(|d| {
            matches!(
                d.code.as_str(),
                "invalid_mint" | "non_transferable" | "token_paused"
            )
        })
    {
        None
    } else {
        fee.and_then(|f| gross.checked_sub(f))
    };
    if gross != 0 && recipient_amount == Some(0) {
        diagnostics
            .push(Srf39DiagnosticKind::Declared(WarningCode::ZeroRecipientAmount).diagnostic());
    }
    if fee.is_some() {
        diagnostics.retain(|d| d.code != "possible_transfer_fee");
    }
    Some(TokenTransfer {
        mint: mint.pubkey.to_owned(),
        gross,
        decimals,
        fee,
        recipient_amount,
        fee_is_estimate: explicit.is_none() && estimate.is_some(),
        ui_amount_estimate: decimals
            .and_then(|_| state?.estimate_ui_amount(gross, options.unix_timestamp?)),
        transfer_hook: state.and_then(|m| m.transfer_hook.clone()),
        permanent_delegate: state.and_then(|m| m.permanent_delegate.clone()),
    })
}
