use std::collections::BTreeMap;
use std::sync::Arc;

use pollster::block_on;
use serde_json::Value;

use super::conformance_tests::fixture_provider;
use super::conformance_tests::load_fixture;
use super::conformance_tests::FixtureAccountData;
use super::conformance_tests::FixtureProvider;
use super::conformance_tests::OwnedInstruction;
use super::extensions;
use crate::AccountData;
use crate::InstructionContext;
use crate::PreviewOptions;
use crate::RenderOutcome;
use crate::RenderedInstruction;
use crate::Srf39Client;
use crate::TransactionCoverage;

const SNAPSHOTS: &str =
    include_str!("../../../../conformance/captures/token-2022/token-2022-snapshots.json");

fn snapshots() -> (Value, FixtureProvider) {
    let capture: Value = serde_json::from_str(SNAPSHOTS).unwrap();
    let mints: BTreeMap<String, FixtureAccountData> =
        serde_json::from_value(capture["mints"].clone()).unwrap();
    (capture, fixture_provider(&mints))
}

fn instruction(name: &str) -> OwnedInstruction {
    let (_, cases, _) = load_fixture("token-2022");
    let case = cases
        .scenarios
        .iter()
        .find(|c| c.name == name)
        .expect("case");
    OwnedInstruction::from_scenario(&cases, case)
}

fn client(provider: FixtureProvider) -> Srf39Client {
    let (json, _, _) = load_fixture("token-2022");
    Srf39Client::from_idl_json(&json, Some(Arc::new(provider)), None).unwrap()
}

fn review(
    client: &Srf39Client,
    input: &OwnedInstruction,
    options: &PreviewOptions,
) -> Box<RenderedInstruction> {
    let metas = input.metas();
    let context = InstructionContext {
        instruction_data: &input.data,
        program_id: &input.program_id,
        accounts: &metas,
        fee_payer: None,
    };
    let mut tx = block_on(client.preview_with_options(&[context], options)).unwrap();
    assert_eq!(tx.coverage(), TransactionCoverage::Complete);
    let RenderOutcome::Rendered(r) = tx.instructions.pop().unwrap() else {
        panic!("no display")
    };
    r
}

fn has(r: &RenderedInstruction, code: &str) -> bool {
    r.diagnostics.iter().any(|d| d.code == code)
}

#[test]
fn transfers_match_finalized_credits_and_explicit_fee_examples() {
    let (snapshots, provider) = snapshots();
    let client = client(provider);
    let mut estimates = 0;
    let mut signed = 0;
    for capture in snapshots["cases"].as_array().unwrap() {
        let name = capture["scenario"]["name"].as_str().unwrap();
        let data = instruction(name);
        let source = &capture["source"];
        let options = PreviewOptions {
            epoch: source["slot"].as_u64().map(|slot| slot / 432_000),
            unix_timestamp: source["blockTime"].as_i64(),
            ..Default::default()
        };
        let r = review(&client, &data, &options);
        assert!(!has(&r, "invalid_mint"), "{name}");
        assert!(!has(&r, "linked_account_layout_mismatch"), "{name}");
        if name.starts_with("bern-burn") {
            assert_eq!(r.presentation.token_amounts[0].decimals, Some(5));
            assert!(has(&r, "transfer_fee"));
        }
        if name.starts_with("pyusd-set") {
            assert!(r
                .diagnostics
                .iter()
                .any(|d| d.code == "authority_change" && d.message.contains("collect its SOL")));
        }
        let Some(t) = r.transfer.as_ref() else {
            continue;
        };
        assert_eq!(t.mint, data.accounts[1].0);
        assert!(t.decimals.is_some());
        assert!(!has(&r, "possible_transfer_fee"));
        if name.ends_with("-example") {
            signed += 1;
            assert!(!t.fee_is_estimate);
            assert_eq!(t.fee, Some((t.gross * 4).div_ceil(100)), "{name}");
            assert_eq!(t.recipient_amount, Some(t.gross - t.fee.unwrap()));
        } else {
            estimates += 1;
            let number = |field: &str| source[field].as_str().unwrap().parse::<u64>().unwrap();
            let received = number("destinationPost") - number("destinationPre");
            assert!(t.fee_is_estimate);
            assert_eq!(t.recipient_amount, Some(received), "{name}");
            assert_eq!(t.fee, Some(t.gross - received));
            assert_eq!(has(&r, "zero_recipient_amount"), received == 0);
            if name.starts_with("pyusd") || name.starts_with("usdg") {
                assert!(has(&r, "permanent_delegate"));
                assert!(t.permanent_delegate.is_some());
            }
        }
    }
    assert_eq!((estimates, signed), (5, 5));
}

#[test]
fn unknown_fee_never_becomes_a_zero_fee_estimate() {
    let (_, provider) = snapshots();
    let input = instruction("bern-transfer-checked-fee-mainnet");
    for provider in [provider, FixtureProvider::default()] {
        let r = review(&client(provider), &input, &PreviewOptions::default());
        let t = r.transfer.as_ref().unwrap();
        assert_eq!(
            (t.gross, t.fee, t.recipient_amount),
            (5_232_797, None, None)
        );
        assert!(has(&r, "possible_transfer_fee"));
    }
}

#[test]
fn supplied_fee_conflict_self_transfer_and_extra_accounts() {
    let (_, provider) = snapshots();
    let client = client(provider);
    let options = PreviewOptions {
        epoch: Some(1115),
        ..Default::default()
    };
    let mut input = instruction("bern-transfer-checked-fee-mainnet");
    input.data.splice(..1, [26, 1]);
    for fee in [140763u64, 140764, u64::MAX] {
        input.data.truncate(11);
        input.data.extend(fee.to_le_bytes());
        let r = review(&client, &input, &options);
        assert_eq!(r.transfer.as_ref().unwrap().fee, Some(fee));
        assert_eq!(has(&r, "transfer_fee_mismatch"), fee != 140763);
        assert_eq!(
            r.transfer.as_ref().unwrap().recipient_amount,
            (fee == 140763).then_some(5092034)
        );
        if fee != 140763 {
            assert!(r.reliable_sentence().is_none());
        }
    }
    let mut input = instruction("transferChecked-extraAccounts");
    let r = review(&client, &input, &options);
    assert!(has(&r, "additional_transfer_accounts"));
    assert!(!r
        .canonical
        .fields
        .iter()
        .any(|f| f.label.contains("Multisig")));
    input.accounts[2].0 = input.accounts[0].0.clone();
    let r = review(&client, &input, &options);
    assert!(has(&r, "self_transfer"));
    assert!(r.reliable_sentence().is_none());
    assert_eq!(r.transfer.unwrap().recipient_amount, None);
}

#[test]
fn owner_layout_and_scale_checks_cover_both_checked_and_account_scaled_instructions() {
    for case in [
        "bern-transfer-checked-fee-mainnet",
        "bern-burn-v1-transaction-mainnet",
    ] {
        let input = instruction(case);
        let mint = &input.accounts[1].0;
        for change in ["owner", "padding", "multisig", "unknown", "scale"] {
            let (_, mut provider) = snapshots();
            let account = provider.accounts.get_mut(mint).unwrap();
            match change {
                "owner" => account.owner = "11111111111111111111111111111111".to_owned(),
                "padding" => account.data[82] = 1,
                "multisig" => account.data.resize(355, 0),
                "unknown" => account.data.extend([200, 0, 0, 0]),
                "scale" => account.data[44] = 255,
                _ => unreachable!(),
            }
            let r = review(
                &client(provider),
                &input,
                &PreviewOptions {
                    epoch: Some(1116),
                    ..Default::default()
                },
            );
            if change == "unknown" {
                assert!(has(&r, "unknown_extension"));
                assert_eq!(r.presentation.token_amounts[0].decimals, Some(5));
            } else {
                assert!(r.reliable_sentence().is_none(), "{case}: {change}");
                assert!(
                    r.presentation.token_amounts[0].value.contains("raw"),
                    "{case}: {change}"
                );
            }
            if let Some(t) = r.transfer.as_ref() {
                assert!(t.recipient_amount.is_none(), "{change}");
            }
        }
    }
}

#[test]
fn hook_delegate_pause_and_scaled_wallet_value_are_separate_from_signed_value() {
    let input = instruction("transferChecked");
    let mut data = vec![0; 166];
    data[44] = 6;
    data[45] = 1;
    data[165] = 1;
    data.extend([12, 0, 32, 0]);
    data.extend([6; 32]);
    data.extend([14, 0, 64, 0]);
    data.extend([0; 32]);
    data.extend([9; 32]);
    data.extend([26, 0, 33, 0]);
    data.extend([0; 32]);
    data.push(1);
    data.extend([25, 0, 56, 0]);
    data.extend([0; 32]);
    data.extend(1.5f64.to_le_bytes());
    data.extend(100i64.to_le_bytes());
    data.extend(2.0f64.to_le_bytes());
    let mut provider = FixtureProvider::default();
    provider.accounts.insert(
        input.accounts[1].0.clone(),
        AccountData {
            owner: extensions::PROGRAM.into(),
            data,
        },
    );
    let client = client(provider);
    for (time, ui) in [
        (None, None),
        (Some(99), Some("2.25")),
        (Some(100), Some("3")),
    ] {
        let options = PreviewOptions {
            unix_timestamp: time,
            ..Default::default()
        };
        let r = review(&client, &input, &options);
        let t = r.transfer.as_ref().unwrap();
        assert_eq!(t.ui_amount_estimate.as_deref(), ui);
        assert_eq!(t.gross, 1_500_000);
        assert_eq!(t.decimals, Some(6));
        assert_eq!(t.recipient_amount, None);
        assert_eq!(t.transfer_hook, Some(bs58::encode([9; 32]).into_string()));
        assert_eq!(
            t.permanent_delegate,
            Some(bs58::encode([6; 32]).into_string())
        );
        for code in [
            "token_paused",
            "transfer_hook",
            "permanent_delegate",
            "scaled_amount",
        ] {
            assert!(has(&r, code), "{code}");
        }
    }
}

#[test]
fn finalized_token_accounts_are_not_mints_or_multisigs() {
    let capture: Value = serde_json::from_str(SNAPSHOTS).unwrap();
    let accounts: BTreeMap<String, FixtureAccountData> =
        serde_json::from_value(capture["tokenAccounts"].clone()).unwrap();
    let provider = fixture_provider(&accounts);
    assert_eq!(provider.accounts.len(), 8);
    for (_, mut account) in provider.accounts {
        assert_eq!(account.owner, extensions::PROGRAM);
        assert!(extensions::token_account(&account.data));
        assert!(extensions::Mint::parse(&account.data).is_none());
        let mint = bs58::encode(&account.data[..32]).into_string();
        assert!(capture["mints"].get(mint).is_some());
        account.data[165] = 1;
        assert!(!extensions::token_account(&account.data));
        account.data[165] = 2;
        account.data[108] = 0;
        assert!(!extensions::token_account(&account.data));
    }
}

#[test]
fn an_earlier_writable_mint_invalidates_estimates_but_not_signed_fees() {
    let (_, provider) = snapshots();
    let client = client(provider);
    let transfer = instruction("bern-transfer-checked-fee-mainnet");
    let mut metas = transfer.metas();
    let options = PreviewOptions {
        epoch: Some(1115),
        ..Default::default()
    };
    let mut explicit = vec![26, 1];
    explicit.extend(&transfer.data[1..]);
    explicit.extend(7u64.to_le_bytes());
    for writable in [false, true] {
        // Effective privileges are shared by all uses of a key in a message.
        metas[1].is_writable = writable;
        let mint = metas[1];
        let before = InstructionContext {
            program_id: extensions::PROGRAM,
            accounts: std::slice::from_ref(&mint),
            instruction_data: &[255],
            fee_payer: None,
        };
        let checked = InstructionContext {
            program_id: extensions::PROGRAM,
            accounts: &metas,
            instruction_data: &transfer.data,
            fee_payer: None,
        };
        let with_fee = InstructionContext {
            instruction_data: &explicit,
            ..checked
        };
        let tx =
            block_on(client.preview_with_options(&[before, checked, with_fee], &options)).unwrap();
        let [_, RenderOutcome::Rendered(t), RenderOutcome::Rendered(s)] = &tx.instructions[..]
        else {
            panic!("missing transfer")
        };
        let estimate = t.transfer.as_ref().unwrap();
        let signed = s.transfer.as_ref().unwrap();
        assert_eq!(estimate.fee, (!writable).then_some(140_763));
        assert_eq!(estimate.recipient_amount, (!writable).then_some(5_092_034));
        assert_eq!(has(t, "mint_state_may_change"), writable);
        assert_eq!(has(t, "possible_transfer_fee"), writable);
        assert_eq!(signed.fee, Some(7));
        assert_eq!(has(s, "transfer_fee_mismatch"), !writable);
        assert!(!signed.fee_is_estimate);
    }
}

#[test]
fn a_custom_flow_cannot_treat_token_2022_gross_as_the_recipient_amount() {
    // A wallet may source IDLs separately. Even copying the valid, fee-free
    // Token plugin onto both Token-2022 transfers must not enable a relay.
    let descriptor = |name| serde_json::from_str::<Value>(&load_fixture(name).0).unwrap();
    let classic = descriptor("token");
    let plugin = &classic["program"]["instructions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|ix| ix["name"] == "transferChecked")
        .unwrap()["plugins"];
    let mut extended = descriptor("token-2022");
    for ix in extended["program"]["instructions"].as_array_mut().unwrap() {
        if ix["name"] == "transferChecked" || ix["name"] == "transferCheckedWithFee" {
            ix["plugins"] = plugin.clone();
        }
    }
    let (_, provider) = snapshots();
    let client =
        Srf39Client::from_idl_json(&extended.to_string(), Some(Arc::new(provider)), None).unwrap();
    for case in [
        "bern-transfer-checked-fee-mainnet",
        "transfer-checked-with-fee-1-example",
    ] {
        let transfer = instruction(case);
        let mut first = transfer.metas();
        // Keep the mint read-only in this synthetic relay. A preceding
        // writable mint independently suppresses the estimated receipt.
        first[1].is_writable = false;
        let mut next = first.clone();
        next[0] = first[2];
        next[2] = first[0];
        let leg = InstructionContext {
            program_id: extensions::PROGRAM,
            accounts: &first,
            instruction_data: &transfer.data,
            fee_payer: None,
        };
        let tx = block_on(client.preview_with_options(
            &[
                leg,
                InstructionContext {
                    accounts: &next,
                    ..leg
                },
            ],
            &PreviewOptions {
                epoch: Some(1115),
                ..Default::default()
            },
        ))
        .unwrap();
        let summary = tx.summary.unwrap();
        assert_eq!(summary.intents.len(), 2);
        for (intent, step) in summary.intents.iter().zip(tx.instructions) {
            assert!(intent.inputs.is_empty() && intent.outputs.is_empty());
            let RenderOutcome::Rendered(r) = step else {
                panic!("no display")
            };
            let details = r.transfer.unwrap();
            assert!(details.recipient_amount.unwrap() < details.gross);
        }
    }
}
