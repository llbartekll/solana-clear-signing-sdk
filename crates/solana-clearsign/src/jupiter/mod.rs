//! Jupiter v6 instruction-level intent. Decoding the signed route is separate
//! from simulating DEX CPIs, authenticating attestations or resolving token state.
//! This supplemental view never promotes sRFC 39 coverage or hides instructions.
mod assets;
mod layouts;
mod plan;

use crate::reader::Reader;
use crate::AccountData;
use crate::InstructionContext;
use std::collections::HashMap;

pub const PROGRAM_ID: &str = "JUP6LkbZbjS1jKKwapdHNy74zcZ3tLUZoi5QNyVTaV4";
const EVENT_AUTHORITY: &str = "D8cy77BBepLMngZx6ZukaTff5hCt1HrWyKk3Hnd9oitf";

enum Field {
    Skip(usize),
    Tag(u8),
    Bytes,
    Slices,
    OptionalSlices,
    OptionalByte,
    Candidates(bool),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum JupiterMode {
    ExactIn,
    ExactOut,
    TokenLedger,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum JupiterMintSource {
    Unknown,
    Instruction,
    AssociatedAccount,
    TokenAccount,
    Conflict,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct JupiterAsset {
    pub account: String,
    pub mint: Option<String>,
    pub source: JupiterMintSource,
    /// Base mint decimals from validated raw state. No symbol inference.
    pub decimals: Option<u8>,
    pub token_program: Option<String>,
    /// Token account owner, never implicitly the person signing.
    pub owner: Option<String>,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct JupiterCandidate {
    pub venue: String,
    /// Optional raw DynamicV2 hint. Execution selects the actual split.
    pub bps: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct JupiterStep {
    /// Swap enum label, not a verification of the remaining account list.
    pub venue: String,
    /// Fraction of this step's input leg, not necessarily of the whole swap.
    pub bps: u16,
    pub input_index: u8,
    pub output_index: u8,
    /// Possible venues for DynamicV1 and DynamicV2, in encoded order.
    pub candidates: Vec<JupiterCandidate>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct JupiterRoute {
    pub instruction_index: u32,
    pub instruction: String,
    pub mode: JupiterMode,
    pub authority: String,
    pub shared_id: Option<u8>,
    pub input: JupiterAsset,
    pub output: JupiterAsset,
    /// The user's intermediate account when a separate destination is specified.
    pub intermediate_account: Option<String>,
    /// Fixed for ExactIn, quoted for ExactOut, absent for variable input.
    pub input_amount: Option<u64>,
    /// Fixed for ExactOut, otherwise the quoted output.
    pub output_amount: u64,
    pub slippage_bps: u16,
    /// Conservative quote +/- slippage, rounded outwards in base units.
    /// This is a calculated reference, not a guaranteed net balance change.
    pub estimated_threshold: Option<u64>,
    pub platform_fee_bps: u16,
    pub positive_slippage_bps: Option<u16>,
    pub fee_account: Option<String>,
    pub token_ledger: Option<String>,
    pub has_attestation: bool,
    pub steps: Vec<JupiterStep>,
}

// Jupiter's mainnet shared authorities use find_program_address with
// ["authority", id]. Pin the canonical bumps for the 16 IDs in
// jup-ag/jupiter-amm-implementation, jupiter-aggregator-common/src/lib.rs.
fn shared_authority(address: &str, id: u8) -> Option<()> {
    const BUMPS: [u8; 16] = [
        255, 255, 254, 255, 255, 255, 250, 254, 255, 254, 253, 255, 255, 255, 255, 255,
    ];
    let bump = *BUMPS.get(usize::from(id))?;
    let expected = crate::srf39::pda::derive(
        &assets::key(PROGRAM_ID)?,
        &[b"authority".to_vec(), vec![id]],
        bump,
    );
    (assets::key(address)? == expected).then_some(())
}

fn threshold(quote: u64, bps: u16, exact_out: bool) -> Option<u64> {
    if quote == 0 || bps >= 10_000 {
        return None;
    }
    let quote = u128::from(quote);
    let bps = u128::from(bps);
    let amount = if exact_out {
        (quote * (10_000 + bps)).div_ceil(10_000)
    } else {
        quote * (10_000 - bps) / 10_000
    };
    u64::try_from(amount).ok().filter(|n| *n != 0)
}

/// Decode all recognized top-level Jupiter routes, in message order. Inspect
/// all original instructions as well. Unrecognized or malformed data is omitted.
pub fn jupiter_routes(
    inputs: &[InstructionContext<'_>],
    accounts: &HashMap<String, AccountData>,
) -> Vec<JupiterRoute> {
    inputs
        .iter()
        .enumerate()
        .filter_map(|(i, input)| {
            if input.program_id != PROGRAM_ID {
                return None;
            }
            decode(input, &inputs[..i], accounts)
        })
        .collect()
}

fn decode(
    ix: &InstructionContext<'_>,
    prior: &[InstructionContext<'_>],
    accounts: &HashMap<String, AccountData>,
) -> Option<JupiterRoute> {
    if ix.instruction_data.len() > 4096 || ix.accounts.len() > 1232 {
        return None;
    }
    let mut r = Reader(ix.instruction_data);
    let name = layouts::route_name(r.array()?)?;
    let shared = name.starts_with("shared_accounts_");
    let attested = name.ends_with("_with_attestation");
    let v2 = name.ends_with("_v2") || attested;
    let exact_out = name.contains("exact_out");
    let variable_input = name.ends_with("_with_token_ledger");
    let shared_id = if shared { Some(r.byte()?) } else { None };
    // V1 writes the variable-length route first. V2 writes the amounts first.
    // Always consume the entire plan, including nested candidate vectors.
    let early = if v2 {
        None
    } else {
        Some(plan::read(&mut r, false)?)
    };
    let fixed = if variable_input { None } else { Some(r.u64()?) };
    let quote = r.u64()?;
    let slippage_bps = r.u16()?;
    let platform_fee_bps = if v2 { r.u16()? } else { u16::from(r.byte()?) };
    let positive_slippage_bps = if v2 { Some(r.u16()?) } else { None };
    let steps = match early {
        Some(plan) => plan,
        None => plan::read(&mut r, true)?,
    };
    if attested {
        r.take(74)?;
    }
    if !r.0.is_empty()
        || fixed == Some(0)
        || platform_fee_bps > 10_000
        || positive_slippage_bps.is_some_and(|bps| bps > 10_000)
    {
        return None;
    }

    let a = ix.accounts;
    let (authority, src, dst, src_mint, dst_mint, extra, fee, event) = match (shared, v2, exact_out)
    {
        (true, true, _) => (1, 2, 5, Some(6), 7, None, None, 10),
        (true, false, _) => (2, 3, 6, Some(7), 8, None, Some(9), 11),
        (false, true, _) => (0, 1, 2, Some(3), 4, Some(7), None, 8),
        (false, false, true) => (1, 2, 3, Some(5), 6, Some(4), Some(7), 9),
        (false, false, false) => (1, 2, 3, None, 5, Some(4), Some(6), 7),
    };
    let event = event + usize::from(variable_input);
    // Anchor represents an absent optional account with the program id.
    if a.len() <= event + 2
        || a[event + 1].pubkey != PROGRAM_ID
        || !a[authority].is_signer
        || !a[src].is_writable
        || !a[dst].is_writable
        || a[..=event]
            .iter()
            .any(|meta| assets::key(meta.pubkey).is_none())
    {
        return None;
    }
    if let Some(id) = shared_id {
        shared_authority(a[usize::from(!v2)].pubkey, id)?;
    }
    let alternate = shared && v2 && a[event].pubkey == a[0].pubkey;
    if a[event].pubkey != EVENT_AUTHORITY && !alternate {
        return None;
    }
    let (source_program, destination_program) = if v2 {
        let i = if shared { 8 } else { 5 };
        if !assets::token_program(a[i].pubkey) || !assets::token_program(a[i + 1].pubkey) {
            return None;
        }
        (Some(a[i].pubkey), Some(a[i + 1].pubkey))
    } else {
        if !assets::token_program(a[0].pubkey) {
            return None;
        }
        (None, None)
    };
    let extra = extra.filter(|&i| a[i].pubkey != PROGRAM_ID);
    let fee = fee.filter(|&i| a[i].pubkey != PROGRAM_ID);
    if extra.is_some_and(|i| !a[i].is_writable)
        || fee.is_some_and(|i| !a[i].is_writable)
        || (!v2 && platform_fee_bps > 0 && fee.is_none())
    {
        return None;
    }
    let input = JupiterAsset::resolve(
        a[src].pubkey,
        src_mint.map(|i| a[i].pubkey),
        source_program,
        prior,
        accounts,
    );
    let output = JupiterAsset::resolve(
        a[extra.unwrap_or(dst)].pubkey,
        Some(a[dst_mint].pubkey),
        destination_program,
        prior,
        accounts,
    );
    let (mode, input_amount, output_amount) = if exact_out {
        (JupiterMode::ExactOut, Some(quote), fixed?)
    } else if variable_input {
        (JupiterMode::TokenLedger, None, quote)
    } else {
        (JupiterMode::ExactIn, fixed, quote)
    };
    Some(JupiterRoute {
        instruction_index: prior.len().try_into().ok()?,
        instruction: name.into(),
        mode,
        authority: a[authority].pubkey.into(),
        shared_id,
        input,
        output,
        intermediate_account: extra.map(|_| a[dst].pubkey.into()),
        input_amount,
        output_amount,
        slippage_bps,
        estimated_threshold: threshold(quote, slippage_bps, exact_out),
        platform_fee_bps,
        positive_slippage_bps,
        fee_account: fee.map(|i| a[i].pubkey.into()),
        token_ledger: variable_input.then(|| a[event - 1].pubkey.into()),
        has_attestation: attested,
        steps,
    })
}

impl crate::wire::ResolvedSolanaTransaction {
    /// Decode top-level routes directly from a resolved packet.
    pub fn jupiter_routes(&self, accounts: &HashMap<String, AccountData>) -> Vec<JupiterRoute> {
        let metas: Vec<Vec<_>> = self
            .instructions
            .iter()
            .map(|ix| {
                ix.accounts
                    .iter()
                    .map(|a| crate::AccountMeta {
                        pubkey: &a.pubkey,
                        is_signer: a.is_signer,
                        is_writable: a.is_writable,
                    })
                    .collect()
            })
            .collect();
        let inputs: Vec<_> = self
            .instructions
            .iter()
            .zip(&metas)
            .map(|(ix, accounts)| InstructionContext {
                program_id: &ix.program_id,
                instruction_data: &ix.instruction_data,
                accounts,
                fee_payer: Some(&self.fee_payer),
            })
            .collect();
        jupiter_routes(&inputs, accounts)
    }
}

#[cfg(test)]
mod tests;
