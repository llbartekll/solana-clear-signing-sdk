use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use serde_json::Value;
use solana_clearsign::jupiter::jupiter_routes;
use solana_clearsign::jupiter::JupiterMintSource;
use solana_clearsign::jupiter::JupiterMode;
use solana_clearsign::wire::resolve_transaction;
use solana_clearsign::wire::transaction_lookup_tables;
use solana_clearsign::wire::transaction_without_signatures;
use solana_clearsign::wire::WireError;
use solana_clearsign::AccountData;
use solana_clearsign::AccountMeta;
use solana_clearsign::InstructionContext;
use std::collections::HashMap;

fn corpus() -> Value {
    serde_json::from_str(include_str!(
        "../../../conformance/captures/jupiter-mainnet.json"
    ))
    .unwrap()
}

fn bytes(value: &Value) -> Vec<u8> {
    STANDARD.decode(value.as_str().unwrap()).unwrap()
}

fn snapshots(map: &Value) -> HashMap<String, AccountData> {
    map.as_object()
        .unwrap()
        .iter()
        .map(|(key, obj)| {
            (
                key.clone(),
                AccountData {
                    owner: obj["owner"].as_str().unwrap().into(),
                    data: bytes(&obj["data"]),
                },
            )
        })
        .collect()
}

#[test]
fn mainnet_presign_matches_signed_messages_and_independent_anchor_decoding() {
    let corpus = corpus();
    let tables = snapshots(&corpus["tables"]);
    let tokens = snapshots(&corpus["tokens"]);
    let slot = corpus["tableSlot"].as_u64().unwrap();
    let cases = corpus["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 100);
    let mut missing = 0;
    for case in cases {
        let label = &case["signature"];
        let mut wire = bytes(&case["wire"]);
        let addresses = transaction_lookup_tables(&wire).unwrap();
        assert_eq!(
            case["lookupTables"],
            serde_json::json!(addresses),
            "{label}"
        );
        let resolved = resolve_transaction(&wire, &tables, slot);
        if case.get("historical").is_some() {
            assert_eq!(resolved, Err(WireError::MissingTable), "{label}");
            let unsigned = transaction_without_signatures(&wire).unwrap();
            assert_eq!(
                resolve_transaction(&unsigned, &tables, slot),
                Err(WireError::MissingTable)
            );
            missing += 1;
            continue;
        }
        let signed = resolved.unwrap();
        if signed.version == Some(1) {
            let start = wire.len() - usize::from(wire[1]) * 64;
            wire[start..].fill(0);
            assert_eq!(
                signed.config.as_ref().unwrap().priority_fee,
                case["priorityFee"].as_u64()
            );
        } else {
            if !addresses.is_empty() {
                assert_eq!(
                    resolve_transaction(&wire, &HashMap::new(), slot),
                    Err(WireError::MissingTable)
                );
            }
            let end = 1 + usize::from(wire[0]) * 64;
            wire[1..end].fill(0);
        }
        assert_eq!(
            transaction_without_signatures(&bytes(&case["wire"])).unwrap(),
            wire
        );
        assert_eq!(transaction_without_signatures(&wire).unwrap(), wire);
        let tx = resolve_transaction(&wire, &tables, slot).unwrap();
        let loaded = &tx.keys[usize::from(tx.static_key_count)..];
        for (role, writable) in [("writable", true), ("readonly", false)] {
            let keys: Vec<_> = loaded
                .iter()
                .filter(|a| a.is_writable == writable)
                .map(|a| &a.pubkey)
                .collect();
            assert_eq!(case["loaded"][role], serde_json::json!(keys));
        }
        assert_eq!(signed, tx);
        let metas: Vec<Vec<_>> = tx
            .instructions
            .iter()
            .map(|ix| {
                ix.accounts
                    .iter()
                    .map(|a| AccountMeta {
                        pubkey: &a.pubkey,
                        is_signer: a.is_signer,
                        is_writable: a.is_writable,
                    })
                    .collect()
            })
            .collect();
        let inputs: Vec<_> = tx
            .instructions
            .iter()
            .zip(&metas)
            .map(|(ix, accounts)| InstructionContext {
                program_id: &ix.program_id,
                accounts,
                instruction_data: &ix.instruction_data,
                fee_payer: Some(&tx.fee_payer),
            })
            .collect();
        let routes = tx.jupiter_routes(&tokens);
        assert_eq!(routes, jupiter_routes(&inputs, &tokens));
        let expected = case["routes"].as_array().unwrap();
        assert_eq!(routes.len(), expected.len(), "{label}");
        for (r, e) in routes.iter().zip(expected) {
            assert_eq!(r.instruction_index, e["index"], "{label}");
            assert_eq!(r.instruction, e["name"], "{label}");
            assert_eq!(r.input.account, e["input"], "{label}");
            assert_eq!(r.output.account, e["output"], "{label}");
            if e["unresolvedInputMint"] == true {
                assert_eq!(r.input.source, JupiterMintSource::Unknown);
                assert!(r.input.mint.is_none() && r.input.decimals.is_none());
            } else {
                assert_eq!(r.input.mint.as_deref(), e["inputMint"].as_str(), "{label}");
            }
            assert_eq!(
                r.output.mint.as_deref(),
                e["outputMint"].as_str(),
                "{label}"
            );
            assert_ne!(r.input.source, JupiterMintSource::Conflict, "{label}");
            assert_ne!(r.output.source, JupiterMintSource::Conflict, "{label}");
            assert_eq!(r.input_amount, e["inputAmount"].as_u64(), "{label}");
            assert_eq!(r.output_amount, e["outputAmount"], "{label}");
            assert_eq!(r.slippage_bps, e["slippageBps"], "{label}");
            assert_eq!(r.platform_fee_bps, e["platformFeeBps"], "{label}");
            let steps = e["steps"].as_array().unwrap();
            assert_eq!(r.steps.len(), steps.len());
            for (step, want) in r.steps.iter().zip(steps) {
                assert_eq!(step.venue, want["venue"]);
                assert_eq!(step.bps, want["bps"]);
                assert_eq!(step.input_index, want["inputIndex"]);
                assert_eq!(step.output_index, want["outputIndex"]);
            }
            // Compare inner token and WSOL movements only for distinct accounts.
            // A cycle reuses the same account, so its net flow isn't the input.
            if r.input.account != r.output.account {
                let bound = r.estimated_threshold.unwrap();
                if r.mode == JupiterMode::ExactOut {
                    assert_eq!(r.output_amount, e["innerCredit"]);
                    assert!(e["innerDebit"].as_u64().unwrap() <= bound);
                } else {
                    assert_eq!(r.input_amount, e["innerDebit"].as_u64());
                    assert!(e["innerCredit"].as_u64().unwrap() >= bound);
                }
            }
        }
    }
    assert_eq!(missing, 9);
}

#[test]
fn invalid_tables_and_stale_or_partial_packets_fail_closed() {
    let data = corpus();
    let mut tables = snapshots(&data["tables"]);
    let wire = bytes(&data["cases"][0]["wire"]);
    let slot = data["tableSlot"].as_u64().unwrap();
    let key = &transaction_lookup_tables(&wire).unwrap()[0];
    let original = tables[key].clone();
    for (error, edit) in [
        (WireError::InvalidTable, 0),
        (WireError::InvalidTable, 1),
        (WireError::InactiveTable, 2),
        (WireError::UnavailableIndex, 3),
        (WireError::UnavailableIndex, 4),
        (WireError::DuplicateKey, 5),
        (WireError::InvalidTable, 6),
        (WireError::InvalidTable, 7),
    ] {
        let mut bad = original.clone();
        match edit {
            0 => bad.owner = "11111111111111111111111111111111".into(),
            1 => {
                bad.data.pop();
            }
            2 => bad.data[4..12].copy_from_slice(&slot.to_le_bytes()),
            3 => {
                bad.data[12..20].copy_from_slice(&slot.to_le_bytes());
                bad.data[20] = 0;
            }
            4 => {
                bad.data.truncate(56);
                bad.data[20] = 0;
            }
            5 => bad.data[56..].fill(0),
            6 => bad.data[0] = 0,
            _ => bad.data[12..20].copy_from_slice(&(slot + 1).to_le_bytes()),
        }
        tables.insert(key.clone(), bad);
        assert_eq!(
            resolve_transaction(&wire, &tables, slot),
            Err(error),
            "{edit}"
        );
    }
    for i in [0, 10] {
        let mut packet = bytes(&data["cases"][i]["wire"]);
        for end in 0..packet.len() {
            assert!(transaction_lookup_tables(&packet[..end]).is_err(), "{end}");
        }
        packet.push(0);
        assert!(transaction_lookup_tables(&packet).is_err());
    }
    for mask in [1u32, 2, 32, u32::MAX] {
        let mut packet = bytes(&data["cases"][10]["wire"]);
        packet[4..8].copy_from_slice(&mask.to_le_bytes());
        assert!(transaction_lookup_tables(&packet).is_err());
    }
}

#[test]
fn manipulated_program_roles_and_mint_state_cannot_produce_a_trusted_quote() {
    let corpus = corpus();
    let tables = snapshots(&corpus["tables"]);
    let tokens = snapshots(&corpus["tokens"]);
    let tx = resolve_transaction(
        &bytes(&corpus["cases"][0]["wire"]),
        &tables,
        corpus["tableSlot"].as_u64().unwrap(),
    )
    .unwrap();
    let route = &tx.jupiter_routes(&tokens)[0];
    assert_eq!(route.instruction, "route");
    assert_eq!(route.output.decimals, Some(6));
    let index = route.instruction_index as usize;
    for change in 0..8 {
        let mut tampered = tx.clone();
        let ix = &mut tampered.instructions[index];
        match change {
            0 => ix.program_id = tx.fee_payer.clone(),
            1 => ix.accounts[1].is_signer = false,
            2 => ix.accounts[2].is_writable = false,
            3 => ix.accounts[3].is_writable = false,
            4 => ix.accounts[0].pubkey = tx.fee_payer.clone(),
            5 => ix.accounts[7].pubkey = tx.fee_payer.clone(),
            6 => ix.accounts[8].pubkey = tx.fee_payer.clone(),
            _ => ix.instruction_data.push(0),
        }
        assert!(tampered.jupiter_routes(&tokens).is_empty(), "{change}");
    }
    let mint = route.output.mint.as_ref().unwrap();
    let original = &tokens[mint];
    for change in 0..4 {
        let mut tampered = tokens.clone();
        let mut bad = original.clone();
        match change {
            0 => bad.owner = tx.fee_payer.clone(),
            1 => bad.data[45] = 0,
            2 => bad.data[0] = 2,
            _ => bad.data.push(0),
        }
        tampered.insert(mint.clone(), bad);
        let output = &tx.jupiter_routes(&tampered)[0].output;
        assert_eq!(output.source, JupiterMintSource::Conflict);
        assert!(output.decimals.is_none() && !output.warnings.is_empty());
    }
    let mut tampered = tokens;
    tampered.get_mut(&route.input.account).unwrap().data[108] = 0;
    let input = &tx.jupiter_routes(&tampered)[0].input;
    assert_eq!(input.source, JupiterMintSource::Conflict);
    assert!(input.decimals.is_none());
}

#[test]
fn unsigned_copy_requires_a_complete_canonical_envelope() {
    let db = corpus();
    let original = bytes(&db["cases"][0]["wire"]);
    assert_eq!(original[0], 1);
    let mut wrong_count = original.clone();
    wrong_count[66] = 0;
    let mut duplicate_encoding = vec![0x81, 0];
    duplicate_encoding.extend_from_slice(&original[1..]);
    let mut future = original.clone();
    future[65] = 0x82;
    for packet in [
        vec![],
        vec![0],
        vec![1; 65],
        vec![0x81; 4097],
        wrong_count,
        duplicate_encoding,
        future,
    ] {
        assert!(transaction_without_signatures(&packet).is_err());
    }
    let v1 = bytes(&db["cases"][10]["wire"]);
    for end in 0..v1.len() {
        assert!(transaction_without_signatures(&v1[..end]).is_err());
    }
}
