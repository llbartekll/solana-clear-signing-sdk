//! Transaction and token transfer records shared with native wallets.
use super::Srf39DisplayFieldFfi;
use crate::IntentSummary;
use crate::MetaIntent;
use crate::PreviewOptions;
use crate::TokenAccountState;
use crate::TokenTransfer;
use crate::ValueFlowPort;
use crate::ValueKind;

#[derive(uniffi::Record)]
pub struct TokenAccountStateFfi {
    pub address: String,
    pub mint: Option<String>,
    pub owner: Option<String>,
    pub pre_balance: Option<u64>,
    pub native_pre_balance: Option<u64>,
}

#[derive(uniffi::Record)]
pub struct PreviewOptionsFfi {
    pub signer: Option<String>,
    pub epoch: Option<u64>,
    pub unix_timestamp: Option<i64>,
    pub token_accounts: Vec<TokenAccountStateFfi>,
}

impl From<PreviewOptionsFfi> for PreviewOptions {
    fn from(options: PreviewOptionsFfi) -> Self {
        Self {
            signer: options.signer,
            epoch: options.epoch,
            unix_timestamp: options.unix_timestamp,
            token_accounts: options
                .token_accounts
                .into_iter()
                .map(|a| TokenAccountState {
                    address: a.address,
                    mint: a.mint,
                    owner: a.owner,
                    pre_balance: a.pre_balance,
                    native_pre_balance: a.native_pre_balance,
                })
                .collect(),
        }
    }
}

#[derive(uniffi::Enum)]
pub enum ValueKindFfi {
    Native,
    SplToken,
    Confidential,
}

#[derive(uniffi::Record)]
pub struct ValueFlowPortFfi {
    pub account: String,
    pub value_kind: ValueKindFfi,
    pub mint: Option<String>,
    pub amount: Option<u64>,
    pub display_amount: String,
    pub is_creation: bool,
}

impl From<ValueFlowPort> for ValueFlowPortFfi {
    fn from(port: ValueFlowPort) -> Self {
        Self {
            account: port.account,
            value_kind: match port.value_kind {
                ValueKind::Native => ValueKindFfi::Native,
                ValueKind::SplToken => ValueKindFfi::SplToken,
                ValueKind::Confidential => ValueKindFfi::Confidential,
            },
            mint: port.mint,
            amount: port.amount,
            display_amount: port.display_amount,
            is_creation: port.is_creation,
        }
    }
}

#[derive(uniffi::Record)]
pub struct MetaIntentFfi {
    pub survivor_index: u32,
    pub instruction_indices: Vec<u32>,
    pub intent: String,
    pub sentence: Option<String>,
    pub fields: Vec<Srf39DisplayFieldFfi>,
    pub inputs: Vec<ValueFlowPortFfi>,
    pub outputs: Vec<ValueFlowPortFfi>,
}

impl From<MetaIntent> for MetaIntentFfi {
    fn from(intent: MetaIntent) -> Self {
        Self {
            survivor_index: intent.survivor_index,
            instruction_indices: intent.instruction_indices,
            intent: intent.intent,
            sentence: intent.sentence,
            fields: intent
                .fields
                .into_iter()
                .map(|f| Srf39DisplayFieldFfi {
                    label: f.label,
                    value: f.value,
                })
                .collect(),
            inputs: intent.inputs.into_iter().map(Into::into).collect(),
            outputs: intent.outputs.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(uniffi::Record)]
pub struct IntentSummaryFfi {
    pub intents: Vec<MetaIntentFfi>,
    pub hidden_indices: Vec<u32>,
}

impl From<IntentSummary> for IntentSummaryFfi {
    fn from(summary: IntentSummary) -> Self {
        Self {
            intents: summary.intents.into_iter().map(Into::into).collect(),
            hidden_indices: summary.hidden_indices,
        }
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct TokenTransferFfi {
    pub mint: String,
    pub gross: u64,
    pub decimals: Option<u8>,
    pub fee: Option<u64>,
    pub recipient_amount: Option<u64>,
    pub fee_is_estimate: bool,
    pub display_gross: String,
    pub display_fee: Option<String>,
    pub display_recipient_amount: Option<String>,
    pub ui_amount_estimate: Option<String>,
    pub transfer_hook: Option<String>,
    pub permanent_delegate: Option<String>,
}

impl From<TokenTransfer> for TokenTransferFfi {
    fn from(t: TokenTransfer) -> Self {
        Self {
            display_gross: t.display(t.gross),
            display_fee: t.fee.map(|fee| t.display(fee)),
            display_recipient_amount: t.recipient_amount.map(|net| t.display(net)),
            mint: t.mint,
            gross: t.gross,
            decimals: t.decimals,
            fee: t.fee,
            recipient_amount: t.recipient_amount,
            fee_is_estimate: t.fee_is_estimate,
            ui_amount_estimate: t.ui_amount_estimate,
            transfer_hook: t.transfer_hook,
            permanent_delegate: t.permanent_delegate,
        }
    }
}

#[uniffi::export]
pub fn token_2022_transfer_fee(
    owner: String,
    data: Vec<u8>,
    gross: u64,
    epoch: u64,
) -> Option<u64> {
    crate::token_2022_transfer_fee(owner, data, gross, epoch)
}
