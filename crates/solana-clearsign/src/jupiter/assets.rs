use super::JupiterAsset;
use super::JupiterMintSource;
use crate::srf39::extensions;
use crate::srf39::pda;
use crate::AccountData;
use crate::InstructionContext;
use std::collections::HashMap;

const ATA: &str = "ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL";
const SYSTEM: &str = "11111111111111111111111111111111";

pub(super) fn token_program(key: &str) -> bool {
    matches!(key, extensions::ORIGINAL_PROGRAM | extensions::PROGRAM)
}

pub(super) fn key(s: &str) -> Option<[u8; 32]> {
    let mut result = [0; 32];
    (s.len() <= 44 && bs58::decode(s).onto(&mut result).ok()? == 32).then_some(result)
}

// Verify the hash commitment to the owner, program and mint. The instruction
// declares the creation. Only a snapshot establishes an existing account.
fn creation<'a>(ix: &InstructionContext<'a>, address: &str) -> Option<(&'a str, &'a str, &'a str)> {
    if ix.program_id != ATA || !matches!(ix.instruction_data, [] | [0] | [1]) {
        return None;
    }
    let [payer, account, owner, mint, system, program, ..] = ix.accounts else {
        return None;
    };
    if account.pubkey != address
        || !account.is_writable
        || !payer.is_signer
        || system.pubkey != SYSTEM
        || !token_program(program.pubkey)
    {
        return None;
    }
    let program_id = key(ATA)?;
    let target = key(address)?;
    let seeds = [
        key(owner.pubkey)?.to_vec(),
        key(program.pubkey)?.to_vec(),
        key(mint.pubkey)?.to_vec(),
    ];
    (0..=u8::MAX)
        .rev()
        .any(|bump| pda::derive(&program_id, &seeds, bump) == target)
        .then_some((mint.pubkey, owner.pubkey, program.pubkey))
}

fn read_account(account: &AccountData) -> Option<(String, String)> {
    let data = &account.data;
    if !token_program(&account.owner)
        || (account.owner == extensions::ORIGINAL_PROGRAM && data.len() != 165)
        || !extensions::token_account(data)
        || [72, 109, 129]
            .iter()
            .any(|&i| !matches!(&data[i..i + 4], [0 | 1, 0, 0, 0]))
    {
        return None;
    }
    Some((
        bs58::encode(&data[..32]).into_string(),
        bs58::encode(&data[32..64]).into_string(),
    ))
}

impl JupiterAsset {
    pub(super) fn resolve(
        address: &str,
        declared: Option<&str>,
        program: Option<&str>,
        prior: &[InstructionContext<'_>],
        accounts: &HashMap<String, AccountData>,
    ) -> Self {
        use JupiterMintSource::*;
        let mut asset = Self {
            account: address.to_string(),
            mint: declared.map(str::to_owned),
            decimals: None,
            token_program: program.map(str::to_owned),
            owner: None,
            warnings: Vec::new(),
            source: if declared.is_some() {
                Instruction
            } else {
                Unknown
            },
        };
        if let Some((mint, owner, program)) =
            prior.iter().rev().find_map(|ix| creation(ix, address))
        {
            if asset.conflicts(mint, program) {
                return asset.conflict();
            }
            asset.mint = Some(mint.into());
            asset.owner = Some(owner.into());
            asset.token_program = Some(program.into());
            asset.source = AssociatedAccount;
        }
        if let Some(account) = accounts.get(address) {
            if let Some((mint, owner)) = read_account(account) {
                if asset.conflicts(&mint, &account.owner) {
                    return asset.conflict();
                }
                asset.mint = Some(mint);
                asset.owner = Some(owner);
                asset.token_program = Some(account.owner.clone());
                asset.source = TokenAccount;
                if account.data[108] == 2 {
                    asset.warnings.push("Token account is frozen.".into());
                }
            } else if account.owner != SYSTEM || !account.data.is_empty() {
                return asset.conflict();
            }
        }
        let Some(mint) = asset.mint.as_deref() else {
            return asset;
        };
        if let Some(account) = accounts.get(mint) {
            if !token_program(&account.owner)
                || asset.conflicts(mint, &account.owner)
                || (account.owner == extensions::ORIGINAL_PROGRAM && account.data.len() != 82)
            {
                return asset.conflict();
            }
            let Some(state) = extensions::Mint::parse(&account.data) else {
                return asset.conflict();
            };
            asset.token_program = Some(account.owner.clone());
            asset.decimals = (state.decimals <= 19).then_some(state.decimals);
            asset
                .warnings
                .extend(state.warnings.iter().map(|w| w.details().1.to_string()));
        }
        asset
    }

    fn conflicts(&self, mint: &str, program: &str) -> bool {
        self.mint.as_deref().is_some_and(|m| m != mint)
            || self.token_program.as_deref().is_some_and(|p| p != program)
    }

    fn conflict(mut self) -> Self {
        self.source = JupiterMintSource::Conflict;
        self.decimals = None;
        self.owner = None;
        self.warnings
            .push("Account or mint data is invalid or disagrees with the instruction.".into());
        self
    }
}
