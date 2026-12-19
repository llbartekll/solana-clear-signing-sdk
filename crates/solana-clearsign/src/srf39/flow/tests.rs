//! Small signed-message shapes. Account indices are named A, B, C ... by byte
//! value. No network, authority inference or transaction simulation involved.
use pollster::block_on;
use serde_json::json;
use serde_json::Value;

use super::PreviewOptions;
use super::TokenAccountState;
use super::ValueKind;
use super::WSOL;
use crate::AccountMeta;
use crate::InstructionContext;
use crate::RenderFailure;
use crate::RenderOutcome;
use crate::Srf39Client;
use crate::Srf39Engine;
use crate::TransactionPreview;

const PROGRAM: &str = "11111111111111111111111111111111";
const A: u8 = 1;
const B: u8 = 2;
const C: u8 = 3;
const D: u8 = 4;
const MINT: u8 = 5;

fn key(index: u8) -> String {
    bs58::encode([index; 32]).into_string()
}

fn port(name: &str) -> Value {
    json!({
        "kind":"valueFlowPortNode", "account": name, "valueKind":"native",
        "amount":{"kind":"argumentAmountNode","argument":"amount"},
        "token":{"kind":"fixedTokenNode","symbol":"native"}
    })
}

fn balance(name: &str) -> Value {
    let mut p = port(name);
    p["amount"] = json!({"kind":"balanceAmountNode"});
    p
}

fn token(mut p: Value) -> Value {
    p["valueKind"] = json!("splToken");
    p["token"] = json!({"kind":"accountMintTokenNode","fallbackAccount":"mint"});
    p
}

fn marker(name: &str) -> Value {
    let mut p = token(port(name));
    p["token"] = json!({"kind":"nullTokenNode"});
    p["amount"] = json!({"kind":"literalAmountNode","value":0});
    p
}

fn rule(name: &str, condition: &str) -> Value {
    json!({"target":{"kind":"accountRefNode", "name":name}, "condition":condition})
}

fn flow(inputs: Vec<Value>, outputs: Vec<Value>) -> Value {
    json!({"version":2, "inputs": inputs, "outputs":outputs})
}

fn relay() -> Value {
    flow(vec![port("from")], vec![port("to")])
}

fn node(i: usize, payload: &Value) -> Value {
    let accounts: Vec<_> = ["from", "to", "mint", "witness"]
        .map(|name| json!({"kind":"instructionAccountNode","name":name}))
        .into_iter()
        .collect();
    json!({
        "kind":"instructionNode", "name": format!("step{i}"), "accounts":accounts,
        "display":{"kind":"instructionDisplayNode","intent":"Move",
            "interpolatedIntent":"Send ${data.amount} from ${accounts.from} to ${accounts.to}"},
        "arguments":[
            {"kind":"instructionArgumentNode","name":"tag",
             "type":{"kind":"numberTypeNode","format":"u8"},
             "defaultValue":{"kind":"numberValueNode","number":i}},
            {"kind":"instructionArgumentNode","name":"amount",
             "type":{"kind":"numberTypeNode","format":"u8","display":{
                "kind":"amountNumberDisplayNode","decimals":{"kind":"numberValueNode","number":9},
                "unit":{"kind":"stringValueNode","string":"SOL"}}}}
        ],
        "discriminators":[{"kind":"fieldDiscriminatorNode","name":"tag","offset":0}],
        "plugins":[{"kind":"pluginNode","name":"srfc41.valueFlow","payload":payload}]
    })
}

fn idl(nodes: &[Value]) -> String {
    json!({"kind":"rootNode","version":"1.0.0","standard":"codama",
        "program":{"kind":"programNode","name":"synthetic","publicKey":PROGRAM,
                   "instructions":nodes}})
    .to_string()
}

struct Step {
    payload: Value,
    keys: Vec<u8>,
    amount: u8,
}

fn step(payload: Value, from: u8, to: u8) -> Step {
    Step {
        payload,
        keys: vec![from, to, MINT, 9],
        amount: 42,
    }
}

fn run(steps: &[Step], options: &PreviewOptions) -> Result<TransactionPreview, RenderFailure> {
    let nodes: Vec<_> = steps
        .iter()
        .enumerate()
        .map(|(i, s)| node(i, &s.payload))
        .collect();
    let client = Srf39Client::from_idl_json(&idl(&nodes), None, None).expect("test descriptor");
    execute(&client, steps, options)
}

fn execute(
    client: &Srf39Client,
    steps: &[Step],
    options: &PreviewOptions,
) -> Result<TransactionPreview, RenderFailure> {
    let keys: Vec<_> = (0..=u8::MAX).map(key).collect();
    let metas: Vec<Vec<_>> = steps
        .iter()
        .map(|s| {
            s.keys
                .iter()
                .enumerate()
                .map(|(i, k)| AccountMeta {
                    pubkey: &keys[*k as usize],
                    is_writable: i < 2,
                    is_signer: *k == A,
                })
                .collect()
        })
        .collect();
    let data: Vec<_> = steps
        .iter()
        .enumerate()
        .map(|(i, s)| [i as u8, s.amount])
        .collect();
    let inputs: Vec<_> = data
        .iter()
        .zip(&metas)
        .map(|(bytes, accounts)| InstructionContext {
            program_id: PROGRAM,
            instruction_data: bytes,
            accounts,
            fee_payer: Some(&keys[A as usize]),
        })
        .collect();
    block_on(client.preview_with_options(&inputs, options))
}

fn summary(steps: &[Step], options: &PreviewOptions) -> super::IntentSummary {
    run(steps, options)
        .expect("preview")
        .summary
        .expect("complete review")
}

fn zero(address: u8) -> PreviewOptions {
    PreviewOptions {
        signer: Some(key(A)),
        token_accounts: vec![TokenAccountState {
            address: key(address),
            native_pre_balance: Some(0),
            ..Default::default()
        }],
        ..Default::default()
    }
}

#[test]
fn numeric_chain_keeps_signed_details_and_rebuilds_sentence() {
    let steps = [
        step(relay(), A, B),
        step(relay(), B, C),
        step(relay(), C, D),
    ];
    let tx = run(&steps, &PreviewOptions::default()).unwrap();
    let s = tx.summary.unwrap();
    assert_eq!(s.intents.len(), 1);
    let intent = &s.intents[0];
    assert_eq!(intent.survivor_index, 2);
    assert_eq!(intent.instruction_indices, [0, 1, 2]);
    assert_eq!(intent.inputs[0].account, key(A));
    assert_eq!(intent.outputs[0].account, key(D));
    assert_eq!(intent.inputs[0].amount, Some(42));
    assert_eq!(
        intent.sentence,
        Some(format!(
            "Send 0.000000042 SOL from {} to {}",
            key(A),
            key(D)
        ))
    );
    assert!(s.hidden_indices.is_empty());
    assert_eq!(tx.instructions.len(), 3);
    let RenderOutcome::Rendered(r) = &tx.instructions[2] else {
        panic!("raw outcome")
    };
    assert!(r
        .canonical
        .interpolated_intent
        .as_ref()
        .unwrap()
        .contains(&key(C)));
}

#[test]
fn partial_or_unpinned_transaction_never_folds() {
    use crate::StaticIdlSource;
    use std::sync::Arc;
    let steps = [step(relay(), A, B), step(relay(), B, C)];
    let json = idl(&[node(0, &relay())]);
    let client = Srf39Client::from_idl_json(&json, None, None).unwrap();
    let partial = execute(&client, &steps, &PreviewOptions::default()).unwrap();
    assert!(partial.summary.is_none());
    assert_eq!(partial.coverage(), crate::TransactionCoverage::Partial);
    let source = StaticIdlSource::new([crate::ResolvedSrf39Idl {
        program_id: PROGRAM.to_owned(),
        json: idl(&[node(0, &relay()), node(1, &relay())]),
        provenance: crate::IdlProvenance {
            source_id: "test".into(),
            origin: crate::IdlOrigin::LocalFile,
            expected_sha256_hex: None,
            version: None,
            reference: None,
        },
    }]);
    let client = Srf39Client::new(Arc::new(source), None, None);
    let unpinned = execute(&client, &steps, &PreviewOptions::default()).unwrap();
    assert_eq!(unpinned.coverage(), crate::TransactionCoverage::Complete);
    assert!(unpinned.summary.is_none());
}

#[test]
fn numeric_disagreement_and_intervening_writes_are_barriers() {
    let opts = PreviewOptions::default();
    let mut last = step(relay(), B, C);
    last.amount = 43;
    assert_eq!(
        summary(&[step(relay(), A, B), last], &opts).intents.len(),
        2
    );
    for (account, count) in [(B, 3), (D, 2)] {
        let steps = [
            step(relay(), A, B),
            step(flow(vec![], vec![]), account, D),
            step(relay(), B, C),
        ];
        assert_eq!(summary(&steps, &opts).intents.len(), count);
    }
    let transfer = flow(vec![token(port("from"))], vec![token(port("to"))]);
    let mut last = step(transfer.clone(), B, C);
    last.keys[2] = 6;
    assert_eq!(
        summary(&[step(transfer, A, B), last], &opts).intents.len(),
        2
    );
}

#[test]
fn transformer_survives_and_rescans_skip_only_its_own_chain() {
    let swap = flow(vec![port("from")], vec![token(port("to"))]);
    let transfer = flow(vec![token(port("from"))], vec![token(port("to"))]);
    let steps = [
        step(swap, A, B),
        step(transfer.clone(), B, C),
        step(transfer, C, D),
    ];
    let s = summary(&steps, &PreviewOptions::default());
    assert_eq!(s.intents.len(), 1);
    assert_eq!(s.intents[0].survivor_index, 0);
    assert_eq!(s.intents[0].outputs[0].account, key(D));
    assert_eq!(s.intents[0].outputs[0].mint, Some(key(MINT)));
    assert_eq!(s.intents[0].inputs[0].mint.as_deref(), Some(WSOL));
}

#[test]
fn sources_sinks_and_creation_markers_cannot_disappear() {
    let source = flow(vec![], vec![port("to")]);
    let sink = flow(vec![port("from")], vec![]);
    let opts = PreviewOptions::default();
    assert_eq!(
        summary(&[step(source, A, B), step(sink, B, C)], &opts)
            .intents
            .len(),
        2
    );
    let mut second = step(relay(), B, C);
    second.amount = 0;
    let create = flow(vec![], vec![marker("to")]);
    assert_eq!(
        summary(&[step(create, A, B), second], &opts).intents.len(),
        2
    );
}

#[test]
fn whole_balance_checks_deposits_and_far_side_even_at_exact_junction() {
    let drain = flow(vec![balance("from")], vec![port("to")]);
    let steps = [step(drain, A, B), step(relay(), B, C)];
    assert_eq!(summary(&steps, &zero(B)).intents.len(), 2);
    let mut opts = zero(A);
    opts.token_accounts[0].native_pre_balance = None;
    let forwarded = flow(vec![port("from")], vec![balance("to")]);
    let steps = [step(forwarded.clone(), A, B), step(relay(), B, C)];
    assert_eq!(summary(&steps, &opts).intents.len(), 2);
    // Even a checked initial zero does not authorize consuming a whole
    // balance unless the descriptor declares a reset for the domain.
    assert_eq!(summary(&steps, &zero(B)).intents.len(), 2);
    let mut setup = flow(vec![], vec![]);
    setup["accountResets"] = json!([{"kind":"accountResetNode","account":"to",
        "valueKind":"native","requireNativePreBalanceZero":true}]);
    let mut chain = vec![
        step(setup, D, B),
        step(forwarded, A, B),
        step(relay(), B, C),
    ];
    assert_eq!(summary(&chain, &opts).intents.len(), 3);
    assert_eq!(
        summary(&chain, &zero(B)).intents[1].instruction_indices,
        [1, 2]
    );
    chain.insert(1, step(flow(vec![], vec![]), D, B));
    assert_eq!(summary(&chain, &zero(B)).intents.len(), 4);
}

#[test]
fn scoped_balance_requires_matching_witness_and_no_intervening_write() {
    let mut reset = flow(vec![], vec![]);
    reset["accountResets"] = json!([{
        "kind":"accountResetNode","account":"to","valueKind":"native",
        "resetScope":{"kind":"programInstructionScope","programId":PROGRAM,
        "instructions":["step3"],"witness":{"resetAccount":"witness","consumerAccount":"witness"}}
    }]);
    // Two swaps meeting at a scoped balance, as in Appendix A, vector 4.
    // The first has a visible debit field. A tip is reviewed separately.
    reset["hideConditions"] = json!({"kind":"hideConditionsNode",
        "ruleSets":[[rule("to","accountEffectsDisplayedElsewhere")],[rule("to","isSigner")]]});
    let fund = flow(vec![token(port("from"))], vec![port("to")]);
    let spend = flow(vec![balance("from")], vec![token(port("to"))]);
    let mut steps = [
        step(reset, D, B),
        step(fund, A, B),
        step(relay(), D, A),
        step(spend, B, C),
    ];
    let opts = PreviewOptions::default();
    let s = summary(&steps, &opts);
    assert_eq!(s.hidden_indices, [0]);
    assert_eq!(s.intents.len(), 2);
    assert_eq!(s.intents[0].instruction_indices, [1, 3]);
    assert_eq!(s.intents[0].outputs[0].account, key(C));
    assert_eq!(s.intents[1].instruction_indices, [2]);
    steps[3].keys[3] = 8;
    assert_eq!(summary(&steps, &opts).intents.len(), 4);
    steps[3].keys[3] = 9;
    steps[2].keys[0] = 9;
    assert_eq!(summary(&steps, &opts).intents.len(), 4);
}

#[test]
fn active_when_excludes_without_renumbering_and_unknown_prevents_hiding() {
    let mut conditional = token(port("to"));
    conditional["token"] = json!({"kind":"accountMintTokenNode"});
    conditional["activeWhen"] = json!([{"kind":"mintPredicate","mint":key(MINT)}]);
    let mut first = flow(vec![port("from")], vec![conditional, port("to")]);
    first["hideConditions"] =
        json!({"kind":"hideConditionsNode","rules":[rule("from","isSigner")]});
    let steps = [step(first, A, B), step(relay(), B, C)];
    let mut opts = zero(B);
    assert_eq!(summary(&steps, &opts).intents.len(), 2);
    opts.signer = None;
    opts.token_accounts[0].mint = Some(key(6));
    let s = summary(&steps, &opts);
    assert_eq!(s.intents.len(), 2);
    assert_eq!(s.intents[0].outputs.len(), 1);
    opts.token_accounts[0].mint = Some(key(MINT));
    assert_eq!(summary(&steps, &opts).intents[0].outputs.len(), 2);
}

#[test]
fn checked_mint_conflict_never_uses_an_unrelated_scale_or_asset() {
    let t = flow(vec![token(port("from"))], vec![token(port("to"))]);
    let mut opts = zero(B);
    opts.token_accounts[0].mint = Some(key(6));
    let s = summary(&[step(t.clone(), A, B), step(t, B, C)], &opts);
    assert_eq!(s.intents.len(), 2);
    assert!(s.intents[0].outputs.is_empty());
}

#[test]
fn mixed_junctions_do_not_merge_even_with_safe_balances() {
    let pay = flow(
        vec![port("from"), port("from")],
        vec![port("to"), balance("to")],
    );
    let spend = flow(
        vec![port("from"), port("from")],
        vec![port("to"), port("to")],
    );
    assert_eq!(
        summary(&[step(pay, A, B), step(spend, B, C)], &zero(B))
            .intents
            .len(),
        2
    );
}

#[test]
fn only_earlier_markers_activate_creation_and_owner_does_not_make_signer() {
    let mut setup = flow(vec![], vec![marker("to")]);
    setup["ownerAssociation"] = json!({"kind":"ownerAssociationNode","account":"to",
        "owner":{"kind":"accountRefNode","name":"from"}});
    let mut cleanup = flow(vec![], vec![]);
    cleanup["hideConditions"] = json!({"kind":"hideConditionsNode","ruleSets":[
        [rule("from","createdInTransaction"),rule("to","isSigner")],
        [rule("from","isSigner")]
    ]});
    let opts = zero(B);
    let backwards = summary(
        &[step(cleanup.clone(), B, A), step(setup.clone(), A, B)],
        &opts,
    );
    assert!(backwards.hidden_indices.is_empty());
    let owner = summary(
        &[step(setup.clone(), A, B), step(cleanup.clone(), B, C)],
        &opts,
    );
    assert!(owner.hidden_indices.is_empty());
    let forward = summary(&[step(setup.clone(), A, B), step(cleanup, B, A)], &opts);
    assert_eq!(forward.hidden_indices, [1]);
    let mut conflicting = zero(B);
    conflicting.token_accounts[0].owner = Some(key(C));
    assert!(matches!(
        run(&[step(setup, A, B)], &conflicting),
        Err(RenderFailure::InvalidInput { .. })
    ));
}

#[test]
fn effect_hiding_needs_a_later_handoff_and_retracts_if_the_witness_hides() {
    let mut funding = flow(vec![], vec![port("to")]);
    funding["hideConditions"] = json!({"kind":"hideConditionsNode",
        "rules":[rule("to","accountEffectsDisplayedElsewhere")]});
    // Two asymmetric items cannot merge. A survivor that spends the funds
    // can still cover the output in the lifecycle pass.
    let mut spend = flow(vec![port("from")], vec![]);
    let opts = zero(A);
    let covered = summary(
        &[step(funding.clone(), C, B), step(spend.clone(), B, A)],
        &opts,
    );
    assert_eq!(covered.hidden_indices, [0]);
    let backwards = summary(
        &[step(spend.clone(), B, A), step(funding.clone(), C, B)],
        &opts,
    );
    assert!(backwards.hidden_indices.is_empty());
    spend["hideConditions"] = json!({"kind":"hideConditionsNode","rules":[rule("to","isSigner")]});
    let s = summary(&[step(funding, C, B), step(spend, B, A)], &opts);
    assert_eq!(s.hidden_indices, [1]);
    assert_eq!(s.intents[0].survivor_index, 0);
}

#[test]
fn merged_survivor_never_hides_and_another_signer_requires_two_signers() {
    let mut hide = relay();
    hide["hideConditions"] = json!({"kind":"hideConditionsNode","rules":[rule("to","isSigner")]});
    let s = summary(&[step(relay(), C, B), step(hide, B, A)], &zero(A));
    assert!(s.hidden_indices.is_empty());
    assert_eq!(s.intents[0].instruction_indices, [0, 1]);
    let mut setup = flow(vec![], vec![]);
    setup["hideConditions"] =
        json!({"kind":"hideConditionsNode","rules":[rule("from","isAnotherSigner")]});
    let steps = [step(setup, A, B), step(relay(), B, C)];
    assert!(summary(&steps, &zero(B)).hidden_indices.is_empty());
    let mut options = zero(B);
    options.signer = Some(key(C));
    assert_eq!(summary(&steps, &options).hidden_indices, [0]);
}

#[test]
fn optional_override_resolution_respects_both_encodings() {
    for (strategy, candidate, expected) in [
        ("programId", Some(0), B),
        ("programId", Some(C), C),
        ("omitted", None, B),
        ("omitted", Some(0), 0),
    ] {
        let mut f = relay();
        f["outputs"][0]["account"] = json!(["override", "to"]);
        f["outputs"][0]["optionalAccountStrategy"] = json!(strategy);
        let mut ix = node(0, &f);
        ix["accounts"].as_array_mut().unwrap().push(json!({
            "kind":"instructionAccountNode","name":"override","isOptional":true
        }));
        let client = Srf39Client::from_idl_json(&idl(&[ix]), None, None).unwrap();
        let mut s = step(f, A, B);
        s.keys.extend(candidate);
        let tx = execute(&client, &[s], &PreviewOptions::default()).unwrap();
        let summary = tx.summary.unwrap();
        assert_eq!(summary.intents[0].outputs[0].account, key(expected));
    }
}

#[test]
fn plugin_validation_fails_closed_at_load_time() {
    let base = node(0, &relay());
    for (path, bad) in [
        ("/version", json!(1)),
        ("/inputs/0/valueKind", json!("unknown")),
        ("/inputs/0/account", json!("typo")),
        ("/inputs/0/account", json!(["to", "from"])),
        ("/outputs/0/amount/argument", json!("tag")),
        ("/outputs/0/amount/argument", json!("amount.typo")),
        (
            "/outputs/0/amount",
            json!({"kind":"literalAmountNode","value":2}),
        ),
        (
            "/inputs/0/token",
            json!({"kind":"fixedTokenNode","symbol":"SOL"}),
        ),
    ] {
        let mut ix = base.clone();
        *ix["plugins"][0]["payload"].pointer_mut(path).unwrap() = bad;
        assert!(Srf39Engine::from_json(&idl(&[ix])).is_err(), "{path}");
    }
    let mut ix = base.clone();
    ix["display"]["intent"] = json!(" ");
    assert!(Srf39Engine::from_json(&idl(&[ix])).is_err());
    let mut ix = base.clone();
    ix["plugins"]
        .as_array_mut()
        .unwrap()
        .push(base["plugins"][0].clone());
    assert!(Srf39Engine::from_json(&idl(&[ix])).is_err());
    let mut ix = base;
    ix["plugins"][0]["payload"]["hideConditions"] = json!({"kind":"hideConditionsNode","rules":[]});
    assert!(Srf39Engine::from_json(&idl(&[ix])).is_err());
}

#[test]
fn conditional_resets_are_separate_and_unresolved_reset_does_not_bind_zero() {
    let mut setup = flow(vec![], vec![marker("to")]);
    setup["accountResets"] = json!([
        {"kind":"accountResetNode","account":"to","valueKind":"native","requireNativePreBalanceZero":true},
        {"kind":"accountResetNode","account":"to","valueKind":"splToken",
        "token":{"kind":"accountMintTokenNode","fallbackAccount":"mint"},"requirePreBalanceZero":true}
    ]);
    let wrap = flow(vec![balance("from")], vec![token(balance("to"))]);
    let swap = flow(vec![token(port("from"))], vec![port("to")]);
    let steps = [
        step(setup, D, B),
        step(relay(), A, B),
        step(wrap, B, B),
        step(swap, B, C),
    ];
    let mut opts = zero(B);
    opts.token_accounts[0].mint = Some(key(MINT));
    opts.token_accounts[0].pre_balance = Some(0);
    // MINT is not wrapped SOL. A numeric SOL amount may not be retained
    // across a symbolic transformation to another token.
    let s = summary(&steps, &opts);
    assert!(!s.intents.iter().any(|i| i.instruction_indices == [1, 2, 3]));
    opts.token_accounts[0].pre_balance = None;
    opts.token_accounts[0].native_pre_balance = None;
    assert_eq!(summary(&steps, &opts).intents.len(), 4);
}

#[test]
fn explicit_reset_value_is_not_silently_zeroed() {
    let mut setup = flow(vec![], vec![]);
    setup["accountResets"] = json!([{"kind":"accountResetNode","account":"to","valueKind":"native",
        "resetValue":{"kind":"argumentAmountNode","argument":"amount"}}]);
    let spend = flow(vec![balance("from")], vec![]);
    let s = summary(
        &[step(setup, A, B), step(spend, B, C)],
        &PreviewOptions::default(),
    );
    let leg = &s.intents[1].inputs[0];
    assert_eq!(leg.value_kind, ValueKind::Native);
    assert_eq!(leg.amount, Some(42));
    assert_eq!(leg.display_amount, "0.000000042 SOL");
}

#[test]
fn fee_taking_relay_shows_full_debit_even_if_both_legs_share_a_survivor_field() {
    // Sender pays 200 units, junction receives 100, final payment uses one
    // argument for both legs. Substituting "100" everywhere understates cost.
    let mut pay = relay();
    pay["inputs"][0]["amount"]["argument"] = json!("debit");
    let mut first = node(0, &pay);
    let mut debit = first["arguments"][1].clone();
    debit["name"] = json!("debit");
    first["arguments"].as_array_mut().unwrap().push(debit);
    let client = Srf39Client::from_idl_json(&idl(&[first, node(1, &relay())]), None, None).unwrap();
    let addresses = [key(A), key(B), key(C), key(MINT), key(D)];
    let metas = |slots: [usize; 4]| {
        slots.map(|n| AccountMeta {
            pubkey: addresses[n].as_str(),
            is_signer: n == 0,
            is_writable: n < 3,
        })
    };
    let payment = metas([0, 1, 3, 4]);
    let relay = metas([1, 2, 3, 4]);
    let tx = block_on(client.preview(&[
        InstructionContext {
            program_id: PROGRAM,
            instruction_data: &[0, 100, 200],
            accounts: &payment,
            fee_payer: None,
        },
        InstructionContext {
            program_id: PROGRAM,
            instruction_data: &[1, 100],
            accounts: &relay,
            fee_payer: None,
        },
    ]))
    .unwrap();
    let summary = tx.summary.unwrap();
    let intent = &summary.intents[0];
    assert_eq!(intent.instruction_indices, [0, 1]);
    assert!(intent.sentence.is_none());
    assert_eq!(intent.inputs[0].amount, Some(200));
    assert_eq!(intent.outputs[0].amount, Some(100));
    assert!(intent.fields.iter().any(|f| f.value == "0.0000002 SOL"));
    assert!(intent.fields.iter().any(|f| f.value == "0.0000001 SOL"));
    assert!(!intent.fields.iter().any(|f| f.value == key(B)));
}

#[test]
fn incomplete_account_lists_and_skipped_amounts_never_collapse() {
    let mut first = step(relay(), A, B);
    first.keys.pop();
    let result = run(&[first, step(relay(), B, C)], &zero(A)).unwrap();
    assert!(result.summary.is_none());
    let mut ix = node(0, &relay());
    ix["arguments"][1]["display"] = json!({"kind":"structFieldDisplayNode","skip":"always"});
    let client = Srf39Client::from_idl_json(&idl(&[ix, node(1, &relay())]), None, None).unwrap();
    let result = execute(
        &client,
        &[step(relay(), A, B), step(relay(), B, C)],
        &zero(A),
    )
    .unwrap();
    assert_eq!(result.summary.unwrap().intents.len(), 2);
}

#[test]
fn an_owner_effect_requires_a_visible_binding_and_predicates_are_strict() {
    let mut association = flow(vec![], vec![]);
    association["ownerAssociation"] = json!({"kind":"ownerAssociationNode",
        "account":"to","owner":{"kind":"accountRefNode","name":"from"}});
    let mut hidden = association.clone();
    hidden["hideConditions"] = json!({"kind":"hideConditionsNode",
        "rules":[rule("to","accountEffectsDisplayedElsewhere")]});
    let single = summary(&[step(hidden.clone(), A, B), step(relay(), B, C)], &zero(A));
    assert!(single.hidden_indices.is_empty());
    let duplicate = summary(&[step(hidden, A, B), step(association, A, B)], &zero(A));
    assert_eq!(duplicate.hidden_indices, [0]);
    let mut f = relay();
    f["inputs"][0]["activeWhen"] = json!([{"kind":"mintPredicate","mint":WSOL,"unknown":true}]);
    assert!(Srf39Engine::from_json(&idl(&[node(0, &f)])).is_err());
}

#[test]
fn chained_swaps_replace_the_intermediate_mint_only_in_the_summary() {
    let mut output = token(port("to"));
    output["token"]["fallbackAccount"] = json!("witness");
    let swap = flow(vec![token(port("from"))], vec![output]);
    let mut a = step(swap.clone(), A, B);
    let mut b = step(swap, B, C);
    a.keys[2..].copy_from_slice(&[21, 22]);
    b.keys[2..].copy_from_slice(&[22, 23]);
    let tx = run(&[a, b], &PreviewOptions::default()).unwrap();
    let summary = tx.summary.unwrap();
    assert_eq!(summary.intents.len(), 1);
    let intent = &summary.intents[0];
    assert_eq!(intent.inputs[0].mint, Some(key(21)));
    assert!(intent.fields.iter().any(|f| f.value == key(21)));
    assert!(intent.fields.iter().any(|f| f.value == key(23)));
    assert!(!intent.fields.iter().any(|f| f.value == key(22)));
    let RenderOutcome::Rendered(original) = &tx.instructions[1] else {
        panic!("no display")
    };
    assert!(original.canonical.fields.iter().any(|f| f.value == key(22)));
}

#[test]
fn missing_amount_beats_a_false_predicate_and_blocks_hide() {
    let mut unknown = relay();
    unknown["inputs"][0]["amount"] = json!({"kind":"confidentialAmountNode","argument":"amount"});
    unknown["inputs"][0]["activeWhen"] = json!(["createdInTransaction"]);
    unknown["hideConditions"] =
        json!({"kind":"hideConditionsNode","rules":[rule("from","isSigner")]});
    let display = summary(&[step(unknown, A, B), step(relay(), B, C)], &zero(A));
    assert!(display.hidden_indices.is_empty());
    assert_eq!(display.intents.len(), 2);
}

#[test]
fn a_concrete_debit_must_have_a_field_on_the_surviving_swap() {
    let mut reset = flow(vec![], vec![]);
    reset["accountResets"] = json!([{
        "kind":"accountResetNode","account":"to","valueKind":"native"
    }]);
    // The second move transforms the asset, so its balance-only input
    // would survive. Its only amount field is the output, in another mint.
    let mut swap = step(flow(vec![balance("from")], vec![token(port("to"))]), B, C);
    swap.amount = 7;
    let s = summary(
        &[step(reset, D, B), step(relay(), A, B), swap],
        &PreviewOptions::default(),
    );
    assert_eq!(s.intents.len(), 3);
    assert_eq!(s.intents[1].inputs[0].amount, Some(42));
    assert_eq!(s.intents[2].inputs[0].amount, None);
    assert_eq!(s.intents[2].outputs[0].amount, Some(7));
}
