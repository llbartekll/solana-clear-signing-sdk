//! Offline pre-sign parsing. Address table bytes must come from a trusted host
//! at one bank slot. Signature slots are consumed, never authenticated here.
use crate::reader::Reader;
use crate::AccountData;
use std::collections::HashMap;
use std::collections::HashSet;

const ALT_PROGRAM: &str = "AddressLookupTab1e1111111111111111111111111";
const ALT_META: usize = 56;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Error))]
pub enum WireError {
    #[error("Invalid serialized Solana transaction")]
    Malformed,
    #[error("Unsupported transaction version")]
    UnsupportedVersion,
    #[error("Missing address lookup table")]
    MissingTable,
    #[error("Invalid address lookup table owner or data")]
    InvalidTable,
    #[error("Address lookup table is deactivating or closed")]
    InactiveTable,
    #[error("Address lookup index is absent or not active at this slot")]
    UnavailableIndex,
    #[error("Duplicate transaction account key")]
    DuplicateKey,
}

/// V1 fees are absolute lamports. Compute Budget instructions in v1 are no-ops.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct WireConfig {
    pub priority_fee: Option<u64>,
    pub compute_unit_limit: Option<u32>,
    pub loaded_accounts_data_size_limit: Option<u32>,
    pub heap_size: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct WireAccount {
    pub pubkey: String,
    pub is_signer: bool,
    pub is_writable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct WireInstruction {
    pub program_id: String,
    pub instruction_data: Vec<u8>,
    pub accounts: Vec<WireAccount>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ResolvedSolanaTransaction {
    /// None denotes legacy.
    pub version: Option<u8>,
    pub config: Option<WireConfig>,
    pub fee_payer: String,
    /// Full message order for token balance indices, including ALT keys.
    pub keys: Vec<WireAccount>,
    pub static_key_count: u16,
    pub instructions: Vec<WireInstruction>,
}

struct Lookup<'a> {
    key: String,
    writable: &'a [u8],
    readonly: &'a [u8],
}

struct Compiled<'a> {
    program: usize,
    accounts: &'a [u8],
    data: &'a [u8],
}

struct Wire<'a> {
    version: Option<u8>,
    config: Option<WireConfig>,
    keys: Vec<WireAccount>,
    lookups: Vec<Lookup<'a>>,
    instructions: Vec<Compiled<'a>>,
}

// A canonical compact-u16 in a 1232-byte packet cannot need a third byte.
fn length(r: &mut Reader<'_>) -> Option<usize> {
    let lo = usize::from(r.byte()?);
    if lo < 128 {
        return Some(lo);
    }
    let hi = usize::from(r.byte()?);
    (1..=9).contains(&hi).then_some((lo & 127) | (hi << 7))
}

fn vector<'a>(r: &mut Reader<'a>) -> Option<&'a [u8]> {
    let n = length(r)?;
    r.take(n)
}

fn config(r: &mut Reader<'_>, mask: u32) -> Option<WireConfig> {
    if mask & !31 != 0 || !matches!(mask & 3, 0 | 3) {
        return None;
    }
    Some(WireConfig {
        priority_fee: if mask & 3 != 0 { Some(r.u64()?) } else { None },
        compute_unit_limit: if mask & 4 != 0 { Some(r.u32()?) } else { None },
        loaded_accounts_data_size_limit: if mask & 8 != 0 { Some(r.u32()?) } else { None },
        heap_size: if mask & 16 != 0 { Some(r.u32()?) } else { None },
    })
}

fn parse(data: &[u8]) -> Result<Wire<'_>, WireError> {
    if data.first().is_some_and(|v| *v > 0x81) {
        return Err(WireError::UnsupportedVersion);
    }
    let mut r = Reader(data);
    let v1 = data.first() == Some(&0x81);
    if data.len() > if v1 { 4096 } else { 1232 } {
        return Err(WireError::Malformed);
    }
    let count = if v1 {
        r.byte();
        None
    } else {
        let n = length(&mut r).ok_or(WireError::Malformed)?;
        r.take(n * 64).ok_or(WireError::Malformed)?;
        if r.0.first().is_some_and(|v| *v > 0x80) {
            return Err(WireError::UnsupportedVersion);
        }
        Some(n)
    };
    let version = if v1 {
        Some(1)
    } else if r.0.first() == Some(&0x80) {
        r.byte();
        Some(0)
    } else {
        None
    };
    let wire = read_message(&mut r, version, count).ok_or(WireError::Malformed)?;
    if !r.0.is_empty() {
        return Err(WireError::Malformed);
    }
    Ok(wire)
}

fn read_message<'a>(
    r: &mut Reader<'a>,
    version: Option<u8>,
    count: Option<usize>,
) -> Option<Wire<'a>> {
    let v1 = version == Some(1);
    let required = usize::from(r.byte()?);
    let signed = usize::from(r.byte()?);
    let unsigned = usize::from(r.byte()?);
    if count.is_some_and(|n| n != required) || required <= signed {
        return None;
    }
    let (mask, n, key_count) = if v1 {
        let mask = r.u32()?;
        r.take(32)?;
        (mask, usize::from(r.byte()?), usize::from(r.byte()?))
    } else {
        (0, 0, length(r)?)
    };
    if required + unsigned > key_count || key_count > 96 {
        return None;
    }
    let mut keys = Vec::new();
    for i in 0..key_count {
        keys.push(WireAccount {
            pubkey: bs58::encode(r.take(32)?).into_string(),
            is_signer: i < required,
            is_writable: if i < required {
                i < required - signed
            } else {
                i < key_count - unsigned
            },
        });
    }
    let mut instructions = Vec::new();
    let mut lookups = Vec::new();
    let mut total = key_count;
    let config = if v1 {
        let cfg = config(r, mask)?;
        if n > 64 {
            return None;
        }
        let mut headers = Reader(r.take(n * 4)?);
        for _ in 0..n {
            let program = usize::from(headers.byte()?);
            let accounts = r.take(usize::from(headers.byte()?))?;
            let data = r.take(usize::from(headers.u16()?))?;
            instructions.push(Compiled {
                program,
                accounts,
                data,
            });
        }
        r.take(required * 64)?;
        Some(cfg)
    } else {
        r.take(32)?;
        for _ in 0..length(r)? {
            instructions.push(Compiled {
                program: usize::from(r.byte()?),
                accounts: vector(r)?,
                data: vector(r)?,
            });
        }
        if version == Some(0) {
            for _ in 0..length(r)? {
                let key = bs58::encode(r.take(32)?).into_string();
                let writable = vector(r)?;
                let readonly = vector(r)?;
                if writable.is_empty() && readonly.is_empty() {
                    return None;
                }
                total += writable.len() + readonly.len();
                lookups.push(Lookup {
                    key,
                    writable,
                    readonly,
                });
            }
        }
        None
    };
    if total > 256
        || instructions.is_empty()
        || instructions.iter().any(|ix| {
            ix.program == 0
                || ix.program >= key_count
                || ix.accounts.iter().any(|&a| usize::from(a) >= total)
        })
    {
        return None;
    }
    Some(Wire {
        version,
        config,
        keys,
        lookups,
        instructions,
    })
}

/// Clear every outer signature slot, keeping the message byte-for-byte intact.
/// This does not redact instruction data, which can itself contain signatures.
pub fn transaction_without_signatures(data: &[u8]) -> Result<Vec<u8>, WireError> {
    let wire = parse(data)?;
    let len = wire.keys.iter().take_while(|k| k.is_signer).count() * 64;
    let start = if wire.version == Some(1) {
        data.len() - len
    } else {
        // At most 19 signatures fit in legacy or v0, so the count is one byte.
        1
    };
    let mut packet = data.to_owned();
    packet[start..start + len].fill(0);
    Ok(packet)
}

/// Keys for a single getMultipleAccounts call. No transaction data needs to
/// leave the device. Equal table addresses can be fetched once.
pub fn transaction_lookup_tables(data: &[u8]) -> Result<Vec<String>, WireError> {
    let mut keys = Vec::new();
    for lookup in parse(data)?.lookups {
        if !keys.contains(&lookup.key) {
            keys.push(lookup.key);
        }
    }
    Ok(keys)
}

fn active_addresses(account: &AccountData, slot: u64) -> Result<&[u8], WireError> {
    let data = account.data.as_slice();
    if account.owner != ALT_PROGRAM
        || data.len() < ALT_META
        || data.len() > ALT_META + 256 * 32
        || !(data.len() - ALT_META).is_multiple_of(32)
        || data[..4] != 1u32.to_le_bytes()
        || data[21] > 1
    {
        return Err(WireError::InvalidTable);
    }
    let mut meta = Reader(&data[4..]);
    // Reject even cooling-down tables. A slot alone cannot establish
    // membership in SlotHashes, and these may expire before execution.
    if meta.u64() != Some(u64::MAX) {
        return Err(WireError::InactiveTable);
    }
    let extension = meta.u64().ok_or(WireError::InvalidTable)?;
    let start = usize::from(data[20]) * 32;
    let addresses = &data[ALT_META..];
    if extension > slot || start > addresses.len() {
        return Err(WireError::InvalidTable);
    }
    Ok(if slot == extension {
        &addresses[..start]
    } else {
        addresses
    })
}

/// Resolve in runtime order: static, all writable lookups, then all readonly.
/// The slot must be the bank context of the table snapshots, not a local clock.
pub fn resolve_transaction(
    data: &[u8],
    tables: &HashMap<String, AccountData>,
    slot: u64,
) -> Result<ResolvedSolanaTransaction, WireError> {
    let mut wire = parse(data)?;
    let static_key_count = wire.keys.len() as u16;
    for writable in [true, false] {
        for lookup in &wire.lookups {
            let table = tables.get(&lookup.key).ok_or(WireError::MissingTable)?;
            let addresses = active_addresses(table, slot)?;
            for &index in if writable {
                lookup.writable
            } else {
                lookup.readonly
            } {
                let start = usize::from(index) * 32;
                let key = addresses
                    .get(start..start + 32)
                    .ok_or(WireError::UnavailableIndex)?;
                wire.keys.push(WireAccount {
                    pubkey: bs58::encode(key).into_string(),
                    is_signer: false,
                    is_writable: writable,
                });
            }
        }
    }
    let mut seen = HashSet::new();
    if wire.keys.iter().any(|key| !seen.insert(&key.pubkey)) {
        return Err(WireError::DuplicateKey);
    }
    // read_message already validated all indices against the exact count.
    Ok(ResolvedSolanaTransaction {
        version: wire.version,
        config: wire.config,
        fee_payer: wire.keys[0].pubkey.clone(),
        instructions: wire
            .instructions
            .into_iter()
            .map(|ix| WireInstruction {
                program_id: wire.keys[ix.program].pubkey.clone(),
                instruction_data: ix.data.to_vec(),
                accounts: ix
                    .accounts
                    .iter()
                    .map(|&i| wire.keys[usize::from(i)].clone())
                    .collect(),
            })
            .collect(),
        static_key_count,
        keys: wire.keys,
    })
}
