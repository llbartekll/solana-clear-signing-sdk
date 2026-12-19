//! Program-derived address checks for SDK token bindings.
//!
//! The display runtime never derives PDAs. A token binding may ask the SDK to
//! confirm that an account it reads is the PDA its layout declares, with the
//! variable seeds taken from the account's own fields. A matching digest ties
//! those fields to the address, whoever supplied the bytes. The off-curve rule
//! is not checked: it constrains which bumps a program may use, not which
//! fields an address commits to.

use serde_json::Value;
use sha2::Digest;

use super::decode::{DecodedValue, NumberFormat};
use super::model::{AccountNode, ProgramNode};

const MAX_SEEDS: usize = 15;
const MAX_SEED_LEN: usize = 32;
const MARKER: &[u8] = b"ProgramDerivedAddress";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Seed {
    Constant(Vec<u8>),
    /// A variable seed read from the account field of the same name.
    Field(String),
}

/// The seeds of the PDA an account layout links to, or why they cannot be used.
pub(crate) fn seeds(program: &ProgramNode, account: &AccountNode) -> Result<Vec<Seed>, String> {
    let link = account
        .pda
        .as_ref()
        .ok_or_else(|| format!("account '{}' declares no PDA", account.name))?;
    if link["kind"] != "pdaLinkNode" || !link["program"].is_null() {
        return Err(format!(
            "account '{}' has an unsupported PDA link",
            account.name
        ));
    }
    let name = link["name"].as_str().unwrap_or_default();
    let node = program
        .pdas
        .iter()
        .find(|pda| pda["kind"] == "pdaNode" && pda["name"] == name)
        .ok_or_else(|| format!("PDA '{name}' is not defined in program '{}'", program.name))?;
    if !node["programId"].is_null() {
        return Err(format!("PDA '{name}' overrides its program id"));
    }
    let declared = node["seeds"]
        .as_array()
        .ok_or_else(|| format!("PDA '{name}' has no seeds"))?;
    if declared.len() > MAX_SEEDS {
        return Err(format!("PDA '{name}' has more than {MAX_SEEDS} seeds"));
    }
    declared
        .iter()
        .map(|seed| {
            parse_seed(seed, program).ok_or_else(|| format!("PDA '{name}' has an unsupported seed"))
        })
        .collect()
}

fn parse_seed(seed: &Value, program: &ProgramNode) -> Option<Seed> {
    match seed["kind"].as_str()? {
        "variablePdaSeedNode" => {
            let supported = match seed["type"]["kind"].as_str()? {
                "publicKeyTypeNode" => true,
                "numberTypeNode" => number_format(&seed["type"]).is_some(),
                _ => false,
            };
            supported.then(|| Seed::Field(seed["name"].as_str().unwrap_or_default().to_string()))
        }
        "constantPdaSeedNode" => {
            let value = &seed["value"];
            let bytes = match value["kind"].as_str()? {
                "stringValueNode" => {
                    let ty = &seed["type"];
                    if ty["kind"] != "stringTypeNode" || ty["encoding"] != "utf8" {
                        return None;
                    }
                    value["string"].as_str()?.as_bytes().to_vec()
                }
                "publicKeyValueNode" => decode_key(value["publicKey"].as_str()?)?.to_vec(),
                "programIdValueNode" => decode_key(&program.public_key)?.to_vec(),
                "numberValueNode" => {
                    let format = number_format(&seed["type"])?;
                    number_bytes(i128::from(value["number"].as_u64()?), format)?
                }
                _ => return None,
            };
            (bytes.len() <= MAX_SEED_LEN).then_some(Seed::Constant(bytes))
        }
        _ => None,
    }
}

fn number_format(ty: &Value) -> Option<NumberFormat> {
    let format = NumberFormat::parse(ty["format"].as_str()?)?;
    let little_endian = ty["endian"].is_null() || ty["endian"] == "le";
    (little_endian || format == NumberFormat::U8).then_some(format)
}

fn number_bytes(value: i128, format: NumberFormat) -> Option<Vec<u8>> {
    Some(match format {
        NumberFormat::U8 => vec![u8::try_from(value).ok()?],
        NumberFormat::U16 => u16::try_from(value).ok()?.to_le_bytes().to_vec(),
        NumberFormat::I8 => i8::try_from(value).ok()?.to_le_bytes().to_vec(),
        NumberFormat::I16 => i16::try_from(value).ok()?.to_le_bytes().to_vec(),

        NumberFormat::U32 => u32::try_from(value).ok()?.to_le_bytes().to_vec(),
        NumberFormat::U64 => u64::try_from(value).ok()?.to_le_bytes().to_vec(),
        NumberFormat::I64 => i64::try_from(value).ok()?.to_le_bytes().to_vec(),
    })
}

fn decode_key(address: &str) -> Option<[u8; 32]> {
    bs58::decode(address).into_vec().ok()?.try_into().ok()
}

/// `sha256(seeds ‖ bump ‖ program id ‖ marker)`, as the runtime derives it.
pub(crate) fn derive(program_id: &[u8; 32], seeds: &[Vec<u8>], bump: u8) -> [u8; 32] {
    let mut hasher = sha2::Sha256::new();
    for seed in seeds {
        hasher.update(seed);
    }
    hasher.update([bump]);
    hasher.update(program_id);
    hasher.update(MARKER);
    hasher.finalize().into()
}

/// Whether `address` is the PDA of `program` for the seeds found in `decoded`.
pub(crate) fn matches(
    address: &str,
    program: &ProgramNode,
    seeds: &[Seed],
    decoded: &DecodedValue,
    bump_field: &str,
) -> bool {
    let (Some(expected), Some(program_id)) = (decode_key(address), decode_key(&program.public_key))
    else {
        return false;
    };
    let Some(DecodedValue::Number(bump)) = decoded.field(bump_field) else {
        return false;
    };
    let Ok(bump) = u8::try_from(bump.value) else {
        return false;
    };
    let mut bytes = Vec::with_capacity(seeds.len());
    for seed in seeds {
        let seed = match seed {
            Seed::Constant(bytes) => Some(bytes.clone()),
            Seed::Field(name) => match decoded.field(name) {
                Some(DecodedValue::PublicKey(key)) => decode_key(key).map(|key| key.to_vec()),
                Some(DecodedValue::Number(number)) => number_bytes(number.value, number.format),
                _ => None,
            },
        };
        let Some(seed) = seed else {
            return false;
        };
        bytes.push(seed);
    }
    derive(&program_id, &bytes, bump) == expected
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(address: &str) -> [u8; 32] {
        decode_key(address).unwrap()
    }

    /// The authority captured in `vendor/fixtures/recurring_delegation_devnet.json`.
    #[test]
    fn derives_the_captured_subscription_authority() {
        let program = key("De1egAFMkMWZSN5rYXRj9CAdheBamobVNubTsi9avR44");
        let user = key("DACvfJe1M1iba8iujuRPyQbsqsAFGfYACtoNUioNDpLx").to_vec();
        let mint = key("4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU").to_vec();
        let expected = key("14JMZjqE8eia4f2gebqaZoPDyucr4gckMWJhNP81mL9h");
        let seeds = vec![
            b"SubscriptionAuthority".to_vec(),
            user.clone(),
            mint.clone(),
        ];
        assert_eq!(derive(&program, &seeds, 255), expected);
        assert_ne!(derive(&program, &seeds, 254), expected);
        let swapped = vec![b"SubscriptionAuthority".to_vec(), mint, user];
        assert_ne!(derive(&program, &swapped, 255), expected);
    }
}
