use super::*;
use crate::srf39::extensions::ORIGINAL_PROGRAM;
use crate::AccountMeta;
use serde_json::Value;

fn idl() -> Value {
    serde_json::from_slice(include_bytes!("../../../../vendor/idl/jupiter-v6.json")).unwrap()
}

fn definition<'a>(idl: &'a Value, name: &str) -> &'a Value {
    &idl["types"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == name)
        .unwrap()["type"]
}

// Construct nonempty examples independently from the Anchor JSON types,
// including Some, vec, nested candidates and fixed-size arrays.
fn encode(idl: &Value, ty: &Value, out: &mut Vec<u8>) {
    if let Some(name) = ty.as_str() {
        match name {
            "bool" => out.push(1),
            "bytes" => out.extend_from_slice(&[3, 0, 0, 0, 10, 20, 30]),
            _ => out.extend(vec![3; name[1..].parse::<usize>().unwrap() / 8]),
        }
    } else if let Some(name) = ty["defined"]["name"].as_str() {
        let t = definition(idl, name);
        if t["kind"] == "enum" {
            out.push(0);
            encode(idl, &t["variants"][0], out);
        } else {
            encode(idl, t, out);
        }
    } else if let Some(inner) = ty.get("option") {
        out.push(1);
        encode(idl, inner, out);
    } else if let Some(inner) = ty.get("vec") {
        out.extend_from_slice(&1u32.to_le_bytes());
        encode(idl, inner, out);
    } else if let Some(array) = ty.get("array") {
        for _ in 0..array[1].as_u64().unwrap() {
            encode(idl, &array[0], out);
        }
    } else if let Some(fields) = ty["fields"].as_array() {
        for field in fields {
            encode(idl, &field["type"], out);
        }
    } else {
        assert!(ty["name"].is_string());
    }
}

#[test]
fn every_swap_and_candidate_consumes_its_exact_anchor_payload() {
    let idl = idl();
    for (name, table) in [
        ("Swap", layouts::SWAPS),
        ("CandidateSwap", layouts::CANDIDATES),
    ] {
        let variants = definition(&idl, name)["variants"].as_array().unwrap();
        assert_eq!(variants.len(), table.len());
        for (i, v) in variants.iter().enumerate() {
            assert_eq!(table[i].0, v["name"]);
            for v2 in [false, true] {
                let mut packet = 1u32.to_le_bytes().to_vec();
                if name == "CandidateSwap" {
                    // DynamicV1 wraps one CandidateSwap and an optional best position.
                    packet.extend_from_slice(&[111, 1, 0, 0, 0]);
                }
                packet.push(i as u8);
                encode(&idl, v, &mut packet);
                if name == "CandidateSwap" {
                    packet.push(0);
                }
                if v2 {
                    packet.extend(10000u16.to_le_bytes());
                } else {
                    packet.push(100);
                }
                packet.extend([0, 1]);
                let mut r = Reader(&packet);
                let result = plan::read(&mut r, v2).unwrap();
                assert_eq!(result[0].bps, 10000);
                if name == "CandidateSwap" {
                    assert_eq!(result[0].candidates.len(), 1);
                    assert_eq!(result[0].candidates[0].venue, table[i].0);
                    assert!(result[0].candidates[0].bps.is_none());
                }
                assert!(r.0.is_empty());
                for end in 0..packet.len() {
                    assert!(plan::read(&mut Reader(&packet[..end]), v2).is_none());
                }
            }
        }
    }
}

#[test]
fn all_anchor_route_variants_preserve_accounts_and_amount_semantics() {
    let idl = idl();
    let mut count = 0;
    for ix in idl["instructions"].as_array().unwrap() {
        let name = ix["name"].as_str().unwrap();
        if !name.contains("route") {
            continue;
        }
        count += 1;
        let mut data: Vec<u8> = serde_json::from_value(ix["discriminator"].clone()).unwrap();
        for arg in ix["args"].as_array().unwrap() {
            match arg["name"].as_str().unwrap() {
                "id" => data.push(0),
                "in_amount" | "out_amount" => data.extend(6789u64.to_le_bytes()),
                "quoted_in_amount" | "quoted_out_amount" => data.extend(10001u64.to_le_bytes()),
                "slippage_bps" => data.extend(50u16.to_le_bytes()),
                "platform_fee_bps" if arg["type"] == "u8" => data.push(0),
                "platform_fee_bps" => data.extend(300u16.to_le_bytes()),
                "positive_slippage_bps" => data.extend(123u16.to_le_bytes()),
                "attestation" => encode(&idl, &arg["type"], &mut data),
                "route_plan" => {
                    data.extend([1, 0, 0, 0, 26]);
                    if arg["type"]["vec"]["defined"]["name"] == "RoutePlanStepV2" {
                        data.extend(10000u16.to_le_bytes());
                    } else {
                        data.push(100);
                    }
                    data.extend([0, 1]);
                }
                _ => panic!("new argument"),
            }
        }
        let accounts = ix["accounts"].as_array().unwrap();
        let keys: Vec<_> = accounts
            .iter()
            .enumerate()
            .map(|(i, a)| {
                let field = a["name"].as_str().unwrap();
                if a["optional"] == true || field == "program" {
                    PROGRAM_ID.into()
                } else if field == "program_authority" {
                    "GGztQqQ6pCPaJQnNpXBgELr5cs3WwDakRbh1iEMzjgSJ".into()
                } else if field == "event_authority" {
                    EVENT_AUTHORITY.into()
                } else if field.ends_with("token_program") {
                    ORIGINAL_PROGRAM.into()
                } else {
                    bs58::encode([i as u8 + 1; 32]).into_string()
                }
            })
            .collect();
        let mut metas: Vec<_> = accounts
            .iter()
            .zip(&keys)
            .map(|(a, key)| AccountMeta {
                pubkey: key,
                is_signer: a["signer"] == true,
                is_writable: a["writable"] == true,
            })
            .collect();
        metas.push(AccountMeta {
            pubkey: ORIGINAL_PROGRAM,
            is_signer: false,
            is_writable: false,
        });
        let read = |data: &[u8], metas: &[AccountMeta<'_>]| {
            jupiter_routes(
                &[InstructionContext {
                    program_id: PROGRAM_ID,
                    instruction_data: data,
                    accounts: metas,
                    fee_payer: None,
                }],
                &HashMap::new(),
            )
        };
        let routes = read(&data, &metas);
        assert_eq!(routes.len(), 1, "{name}");
        let r = &routes[0];
        let key = |field: &str| &keys[accounts.iter().position(|a| a["name"] == field).unwrap()];
        assert_eq!(&r.authority, key("user_transfer_authority"));
        assert_eq!(r.output.mint.as_ref().unwrap(), key("destination_mint"));
        let shared = name.starts_with("shared");
        assert_eq!(
            &r.input.account,
            key(if shared {
                "source_token_account"
            } else {
                "user_source_token_account"
            })
        );
        assert_eq!(
            &r.output.account,
            key(if shared {
                "destination_token_account"
            } else {
                "user_destination_token_account"
            })
        );
        if name.contains("exact_out") {
            assert_eq!(r.mode, JupiterMode::ExactOut);
            assert_eq!(
                (r.input_amount, r.output_amount, r.estimated_threshold),
                (Some(10001), 6789, Some(10052))
            );
        } else {
            let variable_input = ix["args"]
                .as_array()
                .unwrap()
                .iter()
                .all(|arg| arg["name"] != "in_amount");
            assert_eq!(r.input_amount, (!variable_input).then_some(6789));
            assert_eq!(r.token_ledger.is_some(), variable_input);
            assert_eq!(
                (r.output_amount, r.estimated_threshold),
                (10001, Some(9950))
            );
        }
        assert_eq!(r.has_attestation, name.ends_with("attestation"));
        if name.ends_with("v2") || r.has_attestation {
            assert_eq!(
                (r.platform_fee_bps, r.positive_slippage_bps),
                (300, Some(123))
            );
        }
        for end in 0..data.len() {
            assert!(read(&data[..end], &metas).is_empty());
        }
        for end in 0..metas.len() {
            assert!(read(&data, &metas[..end]).is_empty());
        }
        let mut appended = data.clone();
        appended.push(0);
        assert!(read(&appended, &metas).is_empty());
        if shared {
            let mut mismatched = data.clone();
            for id in [1, 16, 255] {
                mismatched[8] = id;
                assert!(read(&mismatched, &metas).is_empty());
            }
        }
        for meta in &mut metas {
            meta.is_signer = false;
        }
        assert!(read(&data, &metas).is_empty());
    }
    assert_eq!(count, 12);
}

#[test]
fn bounds_and_unrecognized_payloads_fail_closed() {
    assert_eq!(threshold(0, 0, false), None);
    assert_eq!(threshold(100, 10000, false), None);
    assert_eq!(threshold(1, 1, false), None);
    assert_eq!(threshold(u64::MAX, 0, true), Some(u64::MAX));
    assert_eq!(threshold(u64::MAX, 1, true), None);
    for bytes in [
        &[255, 255, 255, 255][..],
        &[0, 0, 0, 0],
        &[1, 0, 0, 0, 255, 100, 0, 1],
        &[1, 0, 0, 0, 17, 2, 100, 0, 1],
        &[1, 0, 0, 0, 47, 1, 2, 100, 0, 1],
        &[1, 0, 0, 0, 210, 255, 255, 255, 255, 100, 0, 1],
        &[1, 0, 0, 0, 26, 101, 0, 1],
        &[1, 0, 0, 0, 26, 100, 1, 0],
        &[1, 0, 0, 0, 26, 100, 0, 255],
        &[1, 0, 0, 0, 26, 100, 0, 0],
        &[2, 0, 0, 0, 26, 90, 0, 2, 26, 11, 0, 2],
    ] {
        assert!(plan::read(&mut Reader(bytes), false).is_none());
    }
}

#[test]
fn dynamic_steps_list_candidates_without_selecting_the_winner() {
    // DynamicV2 with RaydiumV2 and Whirlpool, then a direct RaydiumClmm leg.
    let mut packet = vec![2, 0, 0, 0, 146, 2, 0, 0, 0, 3];
    packet.extend(7500u32.to_le_bytes());
    packet.extend([5, 1]);
    packet.extend(2500u32.to_le_bytes());
    packet.extend([4, 2, 100, 0, 1, 26, 100, 1, 2]);
    let mut cursor = Reader(&packet);
    let steps = plan::read(&mut cursor, false).unwrap();
    assert!(cursor.0.is_empty());
    assert_eq!(steps[0].venue, "DynamicV2");
    let hints = &steps[0].candidates;
    assert_eq!(hints.len(), 2);
    assert_eq!(hints[0].venue, "RaydiumV2");
    assert_eq!(hints[0].bps, Some(7500));
    assert_eq!(hints[1].venue, "Whirlpool");
    assert_eq!(hints[1].bps, Some(2500));
    assert!(steps[1].candidates.is_empty());
}
