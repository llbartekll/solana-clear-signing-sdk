//! Token-2022 base layouts and mint TLVs, pinned to the interface used by
//! vendor/idl/token-2022.json. Never interpret a multisig as an extension.
use std::collections::BTreeSet;

use super::model::WarningCode;

pub(crate) const ORIGINAL_PROGRAM: &str = "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA";
pub(crate) const PROGRAM: &str = "TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb";

fn base(data: &[u8], kind: u8) -> Option<&[u8]> {
    let size = if kind == 1 { 82 } else { 165 };
    if data.len() == size {
        return Some(&[]);
    }
    if data.len() == 355 || *data.get(165)? != kind || data[size..165].iter().any(|b| *b != 0) {
        return None;
    }
    Some(&data[166..])
}

fn records(mut rest: &[u8], mut visit: impl FnMut(u16, &[u8]) -> Option<()>) -> Option<()> {
    let mut seen = BTreeSet::new();
    while !rest.is_empty() {
        let kind = u16::from_le_bytes(rest.get(..2)?.try_into().ok()?);
        if kind == 0 {
            return rest.iter().all(|v| *v == 0).then_some(());
        }
        if !seen.insert(kind) {
            return None;
        }
        let size = u16::from_le_bytes(rest.get(2..4)?.try_into().ok()?) as usize;
        visit(kind, rest.get(4..4 + size)?)?;
        rest = &rest[4 + size..];
    }
    Some(())
}

pub(crate) fn token_account(data: &[u8]) -> bool {
    matches!(data.get(108), Some(1 | 2))
        && base(data, 2).is_some_and(|tail| records(tail, |_, _| Some(())).is_some())
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Mint {
    pub decimals: u8,
    pub warnings: Vec<WarningCode>,
    pub(super) fees: Option<[Fee; 2]>,
    pub transfer_hook: Option<String>,
    pub permanent_delegate: Option<String>,
    scale: Option<UiScale>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Fee {
    epoch: u64,
    cap: u64,
    bps: u16,
}
impl Fee {
    fn parse(data: &[u8]) -> Option<Self> {
        let epoch = u64::from_le_bytes(data.get(..8)?.try_into().ok()?);
        let cap = u64::from_le_bytes(data.get(8..16)?.try_into().ok()?);
        let bps = u16::from_le_bytes(data.get(16..18)?.try_into().ok()?);
        (bps <= 10000).then_some(Self { epoch, cap, bps })
    }
    fn amount(self, gross: u64) -> u64 {
        (u128::from(gross) * u128::from(self.bps))
            .div_ceil(10000)
            .min(u128::from(self.cap)) as u64
    }
}

/// Only the secondary wallet estimate uses floating point. Never feed an
/// estimate back into signed quantities, fee calculations or flow matching.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UiScale {
    Scaled {
        multiplier_bits: u64,
        changes_at: i64,
        next_bits: u64,
    },
    Interest {
        start: i64,
        previous_bps: i16,
        updated: i64,
        current_bps: i16,
    },
}

impl Mint {
    pub fn estimate_ui_amount(&self, gross: u64, timestamp: i64) -> Option<String> {
        if self.decimals > 19 || self.warnings.contains(&WarningCode::UnknownExtension) {
            return None;
        }
        let divisor = 10_f64.powi(i32::from(self.decimals));
        let amount = match self.scale? {
            UiScale::Scaled {
                multiplier_bits,
                changes_at,
                next_bits,
            } => {
                let multiplier = f64::from_bits(if timestamp >= changes_at {
                    next_bits
                } else {
                    multiplier_bits
                });
                if !multiplier.is_finite() || multiplier <= 0.0 {
                    return None;
                }
                (gross as f64 * multiplier).trunc() / divisor
            }
            UiScale::Interest {
                start,
                previous_bps,
                updated,
                current_bps,
            } => {
                if timestamp < updated || updated < start {
                    return None;
                }
                let growth = |seconds: i64, bps: i16| {
                    let numerator = i128::from(seconds) * i128::from(bps);
                    libm::exp(numerator as f64 / (365.24 * 86400.0) / 10000.0)
                };
                let before = growth(updated.checked_sub(start)?, previous_bps);
                let after = growth(timestamp.checked_sub(updated)?, current_bps);
                gross as f64 * (before * after / divisor)
            }
        };
        if !amount.is_finite() || amount >= 1e30 {
            return None;
        }
        let formatted = format!("{amount:.*}", usize::from(self.decimals));
        Some(if self.decimals > 0 {
            formatted
                .trim_end_matches('0')
                .trim_end_matches('.')
                .to_owned()
        } else {
            formatted
        })
    }

    pub fn fee(&self, gross: u64, epoch: Option<u64>) -> Option<u64> {
        if self.warnings.contains(&WarningCode::UnknownExtension) {
            return None;
        }
        let Some([old, new]) = self.fees else {
            return Some(0);
        };
        let fee = if epoch? >= new.epoch { new } else { old };
        Some(fee.amount(gross))
    }

    pub fn parse(data: &[u8]) -> Option<Self> {
        let tail = base(data, 1)?;
        if data[45] != 1
            || ![0, 46]
                .into_iter()
                .all(|i| matches!(&data[i..i + 4], [0 | 1, 0, 0, 0]))
        {
            return None;
        }
        let mut mint = Self {
            decimals: data[44],
            ..Default::default()
        };
        records(tail, |tag, value| {
            use WarningCode::*;
            let warning = match (tag, value.len()) {
                (1, 108) => {
                    mint.fees = Some([Fee::parse(&value[72..90])?, Fee::parse(&value[90..])?]);
                    TransferFee
                }
                (6, 1) if value[0] == 2 => MintFrozen,
                (6, 1) if value[0] == 1 => return Some(()),
                (9, 0) => NonTransferable,
                (10, 52) if mint.scale.is_none() => {
                    mint.scale = Some(UiScale::Interest {
                        start: i64::from_le_bytes(value[32..40].try_into().ok()?),
                        previous_bps: i16::from_le_bytes(value[40..42].try_into().ok()?),
                        updated: i64::from_le_bytes(value[42..50].try_into().ok()?),
                        current_bps: i16::from_le_bytes(value[50..52].try_into().ok()?),
                    });
                    InterestBearing
                }
                (12, 32) if value.iter().any(|b| *b != 0) => {
                    mint.permanent_delegate = Some(bs58::encode(value).into_string());
                    PermanentDelegate
                }
                (12, 32) => return Some(()),
                (14, 64) if value[32..].iter().any(|b| *b != 0) => {
                    mint.transfer_hook = Some(bs58::encode(&value[32..]).into_string());
                    TransferHook
                }
                (14, 64) => return Some(()),
                (25, 56) if mint.scale.is_none() => {
                    mint.scale = Some(UiScale::Scaled {
                        multiplier_bits: u64::from_le_bytes(value[32..40].try_into().ok()?),
                        changes_at: i64::from_le_bytes(value[40..48].try_into().ok()?),
                        next_bits: u64::from_le_bytes(value[48..56].try_into().ok()?),
                    });
                    ScaledAmount
                }
                (26, 33) if value[32] == 1 => TokenPaused,
                (26, 33) if value[32] == 0 => return Some(()),
                (28, 32) if value.iter().any(|b| *b != 0) => PermissionedBurn,
                // Mint close authority, confidential configuration and
                // metadata do not change the ordinary checked-transfer fee.
                // Never use the mint's own name or symbol as an identity.
                (3 | 28, 32) | (4, 65) | (16, 129) | (18, 64) | (19, 80..) => return Some(()),
                (1 | 3 | 4 | 6 | 9 | 10 | 12 | 14 | 16 | 18 | 19 | 25 | 26 | 28, _) => return None,
                _ => UnknownExtension,
            };
            if !mint.warnings.contains(&warning) {
                mint.warnings.push(warning);
            }
            Some(())
        })?;
        Some(mint)
    }
}

/// Estimate the transfer fee in raw units for an explicit execution epoch.
/// A missing or malformed mint never implies zero fees.
pub fn token_2022_transfer_fee(
    owner: String,
    data: Vec<u8>,
    gross: u64,
    epoch: u64,
) -> Option<u64> {
    if owner != PROGRAM {
        return None;
    }
    Mint::parse(&data)?.fee(gross, Some(epoch))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn base() -> Vec<u8> {
        let mut data = vec![0; 166];
        data[45] = 1;
        data[165] = 1;
        data
    }

    #[test]
    fn interest_is_only_an_estimate_and_uses_both_signed_rates() {
        const YEAR: i64 = 31_556_736;
        let mut data = base();
        data[44] = 10;
        data.extend([10, 0, 52, 0]);
        data.extend([0; 32]);
        data.extend(0i64.to_le_bytes());
        data.extend(500i16.to_le_bytes());
        data.extend(YEAR.to_le_bytes());
        data.extend((-500i16).to_le_bytes());
        let mint = Mint::parse(&data).unwrap();
        assert_eq!(mint.warnings, [WarningCode::InterestBearing]);
        let estimate = |now| mint.estimate_ui_amount(10_000_000_000, now);
        assert!(estimate(YEAR - 1).is_none());
        assert_eq!(estimate(YEAR).as_deref(), Some("1.0512710964"));
        assert_eq!(estimate(2 * YEAR).as_deref(), Some("1"));
        assert_eq!(mint.fee(u64::MAX, None), Some(0));
        data.extend([25, 0, 56, 0]);
        data.extend([0; 56]);
        assert!(Mint::parse(&data).is_none(), "contradictory UI scales");
    }

    #[test]
    fn large_interest_estimate_matches_spl_token_2022_interface() {
        // With the system exp() on macOS, one ULP in the rate calculation
        // changes the last displayed digits for this amount.
        let mut data = base();
        data.extend([10, 0, 52, 0]);
        data.extend([0; 32]);
        let now = 1_787_568_000_i64;
        data.extend((now - 59_000_000).to_le_bytes());
        data.extend(500i16.to_le_bytes());
        data.extend((now - 31_000_000).to_le_bytes());
        data.extend((-250i16).to_le_bytes());
        let mint = Mint::parse(&data).unwrap();
        assert_eq!(
            mint.estimate_ui_amount(u64::MAX, now + 1).as_deref(),
            Some("18815734819827720192")
        );
    }

    #[test]
    fn disabled_hooks_invalid_multipliers_and_unknown_extensions() {
        let mut data = base();
        data.extend([14, 0, 64, 0]);
        data.extend([1; 32]);
        data.extend([0; 32]);
        data.extend([12, 0, 32, 0]);
        data.extend([0; 32]);
        let mint = Mint::parse(&data).unwrap();
        assert!(mint.warnings.is_empty());
        assert_eq!((mint.permanent_delegate, mint.transfer_hook), (None, None));
        data.extend([6, 0, 1, 0, 2]);
        data.extend([28, 0, 32, 0]);
        data.extend([2; 32]);
        assert_eq!(
            Mint::parse(&data).unwrap().warnings,
            [WarningCode::MintFrozen, WarningCode::PermissionedBurn]
        );
        data.extend([25, 0, 56, 0]);
        data.extend([0; 32]);
        data.extend(f64::NAN.to_le_bytes());
        data.extend(10i64.to_le_bytes());
        data.extend(f64::INFINITY.to_le_bytes());
        let mint = Mint::parse(&data).unwrap();
        assert!(mint.estimate_ui_amount(500, 9).is_none());
        assert!(mint.estimate_ui_amount(500, 10).is_none());
        data.extend([244, 1, 0, 0]);
        let unknown = Mint::parse(&data).unwrap();
        assert!(unknown.warnings.contains(&WarningCode::UnknownExtension));
        assert_eq!(unknown.fee(100, Some(10)), None);
    }

    #[test]
    fn maximum_fee_and_invalid_basis_points() {
        let mut data = base();
        data.extend([1, 0, 108, 0]);
        data.extend([0; 72]);
        for epoch in [0u64, 1] {
            data.extend(epoch.to_le_bytes());
            data.extend(u64::MAX.to_le_bytes());
            data.extend(10_000u16.to_le_bytes());
        }
        let mint = Mint::parse(&data).unwrap();
        assert_eq!(mint.fee(1, None), None);
        for amount in [0, 1, u64::MAX] {
            assert_eq!(mint.fee(amount, Some(10)), Some(amount));
        }
        let end = data.len();
        data[end - 2..].copy_from_slice(&10_001u16.to_le_bytes());
        assert!(Mint::parse(&data).is_none());
    }

    #[test]
    fn extension_warnings_and_malformed_tlvs() {
        let mut data = base();
        data.extend([9, 0, 0, 0]);
        assert_eq!(
            Mint::parse(&data).unwrap().warnings,
            [WarningCode::NonTransferable]
        );
        data.extend([9, 0, 0, 0]);
        assert!(Mint::parse(&data).is_none(), "duplicate extension");
        for (tag, size) in [(6u16, 1usize), (12, 32), (14, 64), (25, 56), (26, 33)] {
            let mut data = base();
            data.extend(tag.to_le_bytes());
            data.extend((size as u16).to_le_bytes());
            data.extend(vec![0; size - 1]);
            assert!(Mint::parse(&data).is_none(), "truncated extension {tag}");
        }
        let mut data = base();
        data.extend([231, 3, 0, 0]);
        assert_eq!(
            Mint::parse(&data).unwrap().warnings,
            [WarningCode::UnknownExtension]
        );
        let mut data = base();
        data.extend([0, 0, 1]);
        assert!(Mint::parse(&data).is_none(), "nonzero padding");
    }

    #[test]
    fn fee_schedule_rounding_and_invalid_layouts() {
        let mut data = vec![0; 166];
        data[45] = 1;
        data[165] = 1;
        data.extend([1, 0, 108, 0]);
        data.extend([0; 72]);
        for (epoch, cap, bps) in [(0u64, 100u64, 1u16), (3, 200, 100)] {
            data.extend(epoch.to_le_bytes());
            data.extend(cap.to_le_bytes());
            data.extend(bps.to_le_bytes());
        }
        let fee = |n, e| token_2022_transfer_fee(PROGRAM.into(), data.clone(), n, e);
        assert_eq!(fee(1000, 2), Some(1));
        assert_eq!(fee(1000, 3), Some(10));
        assert_eq!(fee(u64::MAX, 3), Some(200));
        assert_eq!(fee(0, 4), Some(0));
        assert!(Mint::parse(&data[..data.len() - 1]).is_none());
        assert!(!token_account(&data));
        data.resize(355, 0);
        assert!(Mint::parse(&data).is_none());
        data.truncate(166);
        data[100] = 1;
        assert!(Mint::parse(&data).is_none());
        data[108] = 1;
        data[165] = 2;
        assert!(token_account(&data));
        data.resize(355, 0);
        assert!(!token_account(&data));
    }
}
