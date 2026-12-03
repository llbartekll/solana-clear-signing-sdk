//! Token bindings that read accounts: a mint named by a field of another
//! account, and decimals taken from the mint account. Every case also checks
//! that the canonical display is the strict renderer's.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use base64::engine::general_purpose::STANDARD;
use base64::Engine;

use crate::provider::{AccountData, Fut, Srf39AccountProvider};
use crate::InstructionContext;

use super::client::{RenderOutcome, RenderedInstruction, Srf39Client};
use super::conformance_tests::{load_fixture, OwnedInstruction};
use super::hints::{LinkedAccountStatus, TokenMintSource};
use super::presentation::{AnnotationKind, PresentationMetadataProvider, TokenMetadata};
use super::source::{IdlOrigin, IdlProvenance, ResolvedSrf39Idl, StaticIdlSource};
use super::Srf39Engine;

const PROGRAM: &str = "De1egAFMkMWZSN5rYXRj9CAdheBamobVNubTsi9avR44";
const AUTHORITY: &str = "14JMZjqE8eia4f2gebqaZoPDyucr4gckMWJhNP81mL9h";
const MINT: &str = "4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU";
const TOKEN_PROGRAM: &str = "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA";
const TOKEN_2022: &str = "TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb";
const OTHER_PROGRAM: &str = "11111111111111111111111111111111";
const RECURRING: &str = "createRecurringDelegation-authority-and-mint";
const FIXED: &str = "createFixedDelegation-authority-and-mint";
const MINT_FIELD_OFFSET: usize = 33;

struct RecordingAccounts {
    accounts: BTreeMap<String, AccountData>,
    calls: Mutex<Vec<String>>,
}

impl Srf39AccountProvider for RecordingAccounts {
    fn resolve_account<'a>(&'a self, address: &'a str) -> Fut<'a, Option<AccountData>> {
        self.calls.lock().expect("lock").push(address.to_string());
        let account = self.accounts.get(address).cloned();
        Box::pin(async move { account })
    }
}

struct OneToken(Option<TokenMetadata>);

impl PresentationMetadataProvider for OneToken {
    fn token_metadata<'a>(&'a self, mint: &'a str) -> Fut<'a, Option<TokenMetadata>> {
        let metadata = self.0.clone().filter(|_| mint == MINT);
        Box::pin(async move { metadata })
    }
}

fn usdc() -> TokenMetadata {
    TokenMetadata {
        symbol: "USDC".to_string(),
        name: Some("USD Coin".to_string()),
        decimals: Some(6),
        token_program: Some(TOKEN_PROGRAM.to_string()),
    }
}

/// The captured authority and the devnet USDC mint.
fn accounts() -> BTreeMap<String, AccountData> {
    let (_, fixture, _) = load_fixture("subscriptions");
    let scenario = fixture
        .scenarios
        .iter()
        .find(|scenario| scenario.name == RECURRING)
        .expect("scenario");
    scenario
        .account_data
        .as_ref()
        .expect("account data")
        .iter()
        .map(|(address, account)| {
            let data = STANDARD.decode(&account.data_base64).expect("base64");
            let owner = account.program_address.clone();
            (address.clone(), AccountData { owner, data })
        })
        .collect()
}

struct Case {
    rendered: RenderedInstruction,
    calls: Vec<String>,
}

impl Case {
    fn codes(&self) -> Vec<&str> {
        self.rendered
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.code.as_str())
            .filter(|code| *code != "idl_digest_unpinned")
            .collect()
    }

    fn amount(&self) -> (&str, Option<u8>, Option<&str>) {
        let amount = &self.rendered.presentation.token_amounts[0];
        assert_eq!(amount.field_index, 0);
        (&amount.value, amount.decimals, amount.mint.as_deref())
    }

    fn symbols(&self) -> Vec<(&str, bool)> {
        self.rendered
            .presentation
            .annotations
            .iter()
            .filter_map(|annotation| match &annotation.kind {
                AnnotationKind::TokenAmount {
                    symbol,
                    applies_to_value,
                    ..
                } => Some((symbol.as_str(), *applies_to_value)),
                _ => None,
            })
            .collect()
    }
}

fn render(
    scenario_name: &str,
    accounts: Option<BTreeMap<String, AccountData>>,
    metadata: Option<TokenMetadata>,
) -> Case {
    let (root_json, fixture, expected) = load_fixture("subscriptions");
    let scenario = fixture
        .scenarios
        .iter()
        .find(|scenario| scenario.name == scenario_name)
        .expect("scenario");
    let owned = OwnedInstruction::from_scenario(&fixture, scenario);
    let provider = accounts.map(|accounts| {
        Arc::new(RecordingAccounts {
            accounts,
            calls: Mutex::default(),
        })
    });
    let idl = ResolvedSrf39Idl {
        program_id: PROGRAM.to_string(),
        json: root_json,
        provenance: IdlProvenance {
            source_id: "test".to_string(),
            origin: IdlOrigin::Bundled,
            expected_sha256_hex: None,
            version: None,
            reference: None,
        },
    };
    let client = Srf39Client::new(
        Arc::new(StaticIdlSource::new(vec![idl])),
        provider
            .clone()
            .map(|provider| provider as Arc<dyn Srf39AccountProvider>),
        Some(Arc::new(OneToken(metadata))),
    );
    let metas = owned.metas();
    let instruction = InstructionContext {
        program_id: &owned.program_id,
        instruction_data: &owned.data,
        accounts: &metas,
        fee_payer: None,
    };
    let outcome = pollster::block_on(client.render(&instruction)).expect("bindings never fail");
    let RenderOutcome::Rendered(rendered) = outcome else {
        panic!("rendered");
    };
    // Whatever the binding reads, the canonical half is the reference's.
    assert_eq!(
        serde_json::to_value(&rendered.canonical).expect("serialize"),
        expected[scenario_name]
    );
    assert!(rendered.hints.linked_account_reads.is_empty());
    assert!(rendered.hints.amounts[0].degraded);
    assert!(rendered.canonical.fields[0].value.ends_with(" (raw)"));
    let calls = provider
        .map(|provider| provider.calls.lock().expect("lock").clone())
        .unwrap_or_default();
    Case {
        rendered: *rendered,
        calls,
    }
}

fn with_authority(edit: impl FnOnce(&mut AccountData)) -> BTreeMap<String, AccountData> {
    let mut accounts = accounts();
    edit(accounts.get_mut(AUTHORITY).expect("authority"));
    accounts
}

fn with_mint(edit: impl FnOnce(&mut AccountData)) -> BTreeMap<String, AccountData> {
    let mut accounts = accounts();
    edit(accounts.get_mut(MINT).expect("mint"));
    accounts
}

const RAW: (&str, Option<u8>) = ("5000000 (raw)", None);

fn assert_raw(case: &Case, mint: Option<&str>, codes: &[&str]) {
    assert_eq!(case.amount(), (RAW.0, RAW.1, mint));
    assert!(case.symbols().is_empty());
    let mut expected = codes.to_vec();
    expected.extend(["amount_scale_unresolved", "interpolated_intent_unavailable"]);
    assert_eq!(case.codes(), expected);
}

#[test]
fn delegation_amounts_scale_through_the_authority_and_its_mint() {
    for (scenario, value) in [(RECURRING, "5"), (FIXED, "25")] {
        let case = render(scenario, Some(accounts()), Some(usdc()));
        assert_eq!(case.amount(), (value, Some(6), Some(MINT)), "{scenario}");
        assert_eq!(case.symbols(), vec![("USDC", true)]);
        assert_eq!(case.codes(), vec!["interpolated_intent_unavailable"]);
        assert_eq!(
            case.calls,
            vec![AUTHORITY, MINT],
            "authority first, each once"
        );
        let reads = &case.rendered.presentation.binding_account_reads;
        assert_eq!(
            reads
                .iter()
                .map(|read| read.address.as_str())
                .collect::<Vec<_>>(),
            vec![AUTHORITY, MINT]
        );
        assert_eq!(
            reads[0].status,
            LinkedAccountStatus::Fetched {
                owner: PROGRAM.to_string(),
                length: 106
            }
        );
        let token = case.rendered.hints.amounts[0]
            .token
            .as_ref()
            .expect("token");
        assert_eq!(token.mint, None, "hints never read accounts");
        assert_eq!(
            token.source,
            TokenMintSource::AccountField {
                account: "subscriptionAuthority".to_string(),
                address: Some(AUTHORITY.to_string()),
                linked_account: "subscriptionAuthority".to_string(),
                path: "tokenMint".to_string(),
            }
        );
    }
}

#[test]
fn an_unknown_token_is_scaled_without_a_symbol() {
    let case = render(RECURRING, Some(accounts()), None);
    assert_eq!(case.amount(), ("5", Some(6), Some(MINT)));
    assert!(case.symbols().is_empty());
    assert_eq!(
        case.codes(),
        vec![
            "token_metadata_not_found",
            "interpolated_intent_unavailable"
        ]
    );

    let mut spoofed = usdc();
    spoofed.symbol = "USD\u{0421}".to_string();
    let case = render(RECURRING, Some(accounts()), Some(spoofed));
    assert_eq!(case.amount(), ("5", Some(6), Some(MINT)));
    assert!(case.symbols().is_empty());
    assert_eq!(
        case.codes(),
        vec!["token_symbol_rejected", "interpolated_intent_unavailable"]
    );
}

#[test]
fn a_missing_account_leaves_the_amount_raw() {
    let offline = render(RECURRING, None, Some(usdc()));
    assert_raw(&offline, None, &["linked_account_unavailable"]);
    assert_eq!(
        offline.rendered.presentation.binding_account_reads[0].status,
        LinkedAccountStatus::Missing
    );

    let mut no_authority = accounts();
    no_authority.remove(AUTHORITY);
    let case = render(RECURRING, Some(no_authority), Some(usdc()));
    assert_raw(&case, None, &["linked_account_unavailable"]);
    assert_eq!(case.calls, vec![AUTHORITY]);

    let mut no_mint = accounts();
    no_mint.remove(MINT);
    let case = render(RECURRING, Some(no_mint), Some(usdc()));
    assert_raw(&case, Some(MINT), &["linked_account_unavailable"]);
    assert_eq!(case.calls, vec![AUTHORITY, MINT]);
}

#[test]
fn an_authority_that_fails_a_check_is_never_followed() {
    let foreign = with_authority(|account| account.owner = OTHER_PROGRAM.to_string());
    let longer = with_authority(|account| account.data.push(0));
    let shorter = with_authority(|account| account.data.truncate(105));
    // Another mint the provider also knows: only the PDA check can tell.
    let mut substituted = with_authority(|account| {
        let other = bs58::decode(TOKEN_2022).into_vec().expect("base58");
        account.data[MINT_FIELD_OFFSET..MINT_FIELD_OFFSET + 32].copy_from_slice(&other);
    });
    let mint = substituted.get(MINT).expect("mint").clone();
    substituted.insert(TOKEN_2022.to_string(), mint);
    let wrong_bump = with_authority(|account| account.data[97] ^= 1);
    for (accounts, code) in [
        (foreign, "token_binding_owner_mismatch"),
        (longer, "linked_account_layout_mismatch"),
        (shorter, "linked_account_layout_mismatch"),
        (substituted, "token_binding_pda_mismatch"),
        (wrong_bump, "token_binding_pda_mismatch"),
    ] {
        let case = render(RECURRING, Some(accounts), Some(usdc()));
        assert_raw(&case, None, &[code]);
        assert_eq!(case.calls, vec![AUTHORITY], "{code}");
    }
}

#[test]
fn the_mint_account_must_belong_to_a_token_program_and_decode() {
    let foreign = with_mint(|account| account.owner = OTHER_PROGRAM.to_string());
    let case = render(RECURRING, Some(foreign), Some(usdc()));
    assert_raw(&case, Some(MINT), &["token_binding_owner_mismatch"]);

    let truncated = with_mint(|account| account.data.truncate(40));
    let case = render(RECURRING, Some(truncated), Some(usdc()));
    assert_raw(&case, Some(MINT), &["token_binding_account_undecodable"]);

    // A Token-2022 mint without extensions has the same 82 bytes.
    let token_2022 = with_mint(|account| account.owner = TOKEN_2022.to_string());
    let mut metadata = usdc();
    metadata.token_program = Some(TOKEN_2022.to_string());
    let case = render(RECURRING, Some(token_2022.clone()), Some(metadata));
    assert_eq!(case.amount(), ("5", Some(6), Some(MINT)));
    assert_eq!(case.symbols(), vec![("USDC", true)]);

    let case = render(RECURRING, Some(token_2022), Some(usdc()));
    assert_raw(&case, Some(MINT), &["token_registry_owner_mismatch"]);
}

#[test]
fn an_unexpected_mint_size_needs_the_hosts_confirmation() {
    let extended = with_mint(|account| account.data.resize(170, 0));
    let unknown = render(RECURRING, Some(extended.clone()), None);
    assert_raw(
        &unknown,
        Some(MINT),
        &["linked_account_layout_mismatch", "token_metadata_not_found"],
    );

    let mut no_decimals = usdc();
    no_decimals.decimals = None;
    let unconfirmed = render(RECURRING, Some(extended.clone()), Some(no_decimals));
    assert_raw(
        &unconfirmed,
        Some(MINT),
        &["linked_account_layout_mismatch"],
    );

    let confirmed = render(RECURRING, Some(extended), Some(usdc()));
    assert_eq!(confirmed.amount(), ("5", Some(6), Some(MINT)));
    assert_eq!(
        confirmed.codes(),
        vec![
            "linked_account_layout_mismatch",
            "interpolated_intent_unavailable"
        ]
    );
}

#[test]
fn host_decimals_that_contradict_the_mint_leave_the_amount_raw() {
    let mut nine = usdc();
    nine.decimals = Some(9);
    let case = render(RECURRING, Some(accounts()), Some(nine));
    assert_raw(&case, Some(MINT), &["token_registry_decimals_mismatch"]);

    // The mint's own bytes decide when the host has no opinion.
    let changed = with_mint(|account| account.data[44] = 2);
    let mut silent = usdc();
    silent.decimals = None;
    let case = render(RECURRING, Some(changed), Some(silent));
    assert_eq!(case.amount(), ("50000", Some(2), Some(MINT)));
}

#[test]
fn mint_decimals_no_token_amount_can_use_leave_the_amount_raw() {
    // The host knows the symbol but has no opinion on the scale.
    let mut silent = usdc();
    silent.decimals = None;
    for decimals in [20, 255] {
        let absurd = with_mint(|account| account.data[44] = decimals);
        let case = render(RECURRING, Some(absurd), Some(silent.clone()));
        assert_raw(&case, Some(MINT), &["token_decimals_out_of_range"]);
    }
    let largest = with_mint(|account| account.data[44] = 19);
    let case = render(RECURRING, Some(largest), Some(silent));
    assert_eq!(
        case.amount(),
        ("0.0000000000005", Some(19), Some(MINT)),
        "19 decimals is the last usable scale"
    );
    assert_eq!(case.symbols(), vec![("USDC", true)]);
}

#[test]
fn an_account_that_fails_an_expectation_is_not_used() {
    // Another account type of the program: the PDA check alone still passes.
    let other_type = with_authority(|account| account.data[0] = 7);
    let case = render(RECURRING, Some(other_type), Some(usdc()));
    assert_raw(&case, None, &["token_binding_expectation_failed"]);
    assert_eq!(case.calls, vec![AUTHORITY], "the mint is never requested");
    assert!(case
        .rendered
        .diagnostics
        .iter()
        .any(|diagnostic| diagnostic.message.contains("'discriminator'")));

    let uninitialized = with_mint(|account| account.data[45] = 0);
    let case = render(RECURRING, Some(uninitialized), Some(usdc()));
    assert_raw(&case, Some(MINT), &["token_binding_expectation_failed"]);
    assert!(case
        .rendered
        .diagnostics
        .iter()
        .any(|diagnostic| diagnostic.message.contains("'isInitialized'")));
}

#[test]
fn expectations_are_validated_at_idl_load() {
    type Edit = fn(&mut serde_json::Value);
    let rejected: [(Edit, &str); 8] = [
        (
            |b| b["mint"]["expect"][0]["path"] = "nothing".into(),
            "expect 'nothing'",
        ),
        (
            |b| b["mint"]["expect"][0]["value"] = "subscriptionAuthority".into(),
            "expect 'discriminator'",
        ),
        (
            |b| b["mint"]["expect"][0]["value"] = true.into(),
            "expect 'discriminator'",
        ),
        (
            |b| b["mint"]["expect"][0]["value"] = 256.into(),
            "expect 'discriminator'",
        ),
        (
            |b| b["mint"]["expect"][0]["path"] = "tokenMint".into(),
            "expect 'tokenMint'",
        ),
        (
            |b| b["decimals"]["expect"][0]["value"] = 1.into(),
            "expect 'isInitialized'",
        ),
        (
            |b| {
                let again = b["mint"]["expect"][0].clone();
                b["mint"]["expect"]
                    .as_array_mut()
                    .expect("expect")
                    .push(again);
            },
            "more than once",
        ),
        (
            |b| {
                b["mint"]["expect"] = (0..9)
                    .map(|_| serde_json::json!({ "path": "discriminator", "value": 0 }))
                    .collect();
            },
            "at most 8",
        ),
    ];
    for (edit, expected) in rejected {
        let mut root = root();
        edit(binding(&mut root));
        let error = load_error(&root);
        assert!(error.contains(expected), "{expected}: {error}");
    }
    for value in [
        serde_json::json!(-1),
        serde_json::json!(0.5),
        serde_json::json!(null),
    ] {
        let mut root = root();
        binding(&mut root)["mint"]["expect"][0]["value"] = value;
        assert!(Srf39Engine::from_json(&root.to_string()).is_err());
    }
    let mut unknown_key = root();
    binding(&mut unknown_key)["mint"]["expect"][0]["typo"] = true.into();
    assert!(load_error(&unknown_key).contains("unknown field"));

    // Expectations are optional.
    let mut without = root();
    for source in ["mint", "decimals"] {
        binding(&mut without)[source]
            .as_object_mut()
            .expect("source")
            .remove("expect");
    }
    assert!(Srf39Engine::from_json(&without.to_string()).is_ok());
}

#[test]
fn an_enum_field_is_expected_by_variant_name() {
    use super::decode::DecodedValue;
    use super::model::{expectation_holds, FieldExpectation, TypeNode};
    let layout: TypeNode = serde_json::from_value(serde_json::json!({
        "kind": "structTypeNode", "fields": [{ "kind": "structFieldTypeNode", "name": "state",
            "type": { "kind": "enumTypeNode", "size": { "kind": "numberTypeNode", "format": "u8" },
                "variants": [
                    { "kind": "enumEmptyVariantTypeNode", "name": "closed" },
                    { "kind": "enumEmptyVariantTypeNode", "name": "open" }
                ] } }]
    }))
    .expect("layout");
    let decoded =
        DecodedValue::Struct(vec![("state".to_string(), DecodedValue::Enum { index: 1 })]);
    let expect = |value: serde_json::Value| -> FieldExpectation {
        serde_json::from_value(serde_json::json!({ "path": "state", "value": value }))
            .expect("expectation")
    };
    assert!(expectation_holds(&layout, &decoded, &expect("open".into())));
    assert!(!expectation_holds(
        &layout,
        &decoded,
        &expect("closed".into())
    ));
    assert!(!expectation_holds(&layout, &decoded, &expect(1.into())));
}

fn root() -> serde_json::Value {
    let (root_json, _, _) = load_fixture("subscriptions");
    serde_json::from_str(&root_json).expect("root")
}

fn binding(root: &mut serde_json::Value) -> &mut serde_json::Value {
    let instruction = root["program"]["instructions"]
        .as_array_mut()
        .expect("instructions")
        .iter_mut()
        .find(|instruction| instruction["name"] == "createFixedDelegation")
        .expect("instruction");
    &mut instruction["display"]["x-solana-clearsign"]["tokenAmounts"][0]
}

fn load_error(root: &serde_json::Value) -> String {
    Srf39Engine::from_json(&root.to_string())
        .expect_err("rejected at load")
        .to_string()
}

#[test]
fn account_field_bindings_are_validated_at_idl_load() {
    assert!(Srf39Engine::from_json(&root().to_string()).is_ok());
    type Edit = fn(&mut serde_json::Value);
    let cases: [(Edit, &str); 9] = [
        (
            |b| b["mint"]["account"] = "nobody".into(),
            "unknown instruction account",
        ),
        (
            |b| b["mint"]["accountLink"]["name"] = "nothing".into(),
            "does not resolve",
        ),
        (|b| b["mint"]["path"] = "bump".into(), "public-key field"),
        (|b| b["mint"]["pda"]["bump"] = "initId".into(), "u8 field"),
        (|b| b["mint"]["typo"] = true.into(), "unknown field"),
        (
            |b| {
                b.as_object_mut().expect("binding").remove("decimals");
            },
            "requires a decimals source",
        ),
        (
            |b| b["decimals"]["path"] = "mintAuthority".into(),
            "number field",
        ),
        (
            |b| b["decimals"]["accountLink"]["program"]["name"] = "nothing".into(),
            "does not resolve",
        ),
        (
            |b| b["decimals"]["owners"][0] = "not-a-key".into(),
            "base58",
        ),
    ];
    for (edit, expected) in cases {
        let mut root = root();
        edit(binding(&mut root));
        let error = load_error(&root);
        assert!(error.contains(expected), "{expected}: {error}");
    }

    // The PDA check needs a PDA whose variable seeds are fields of the account.
    let mut without_pda = root();
    let accounts = without_pda["program"]["accounts"]
        .as_array_mut()
        .expect("accounts");
    let authority = accounts
        .iter_mut()
        .find(|account| account["name"] == "subscriptionAuthority")
        .expect("authority");
    authority.as_object_mut().expect("account").remove("pda");
    assert!(load_error(&without_pda).contains("declares no PDA"));

    let mut foreign_seed = root();
    let pdas = foreign_seed["program"]["pdas"]
        .as_array_mut()
        .expect("pdas");
    let pda = pdas
        .iter_mut()
        .find(|pda| pda["name"] == "subscriptionAuthority")
        .expect("pda");
    pda["seeds"][1]["name"] = "delegatee".into();
    assert!(load_error(&foreign_seed).contains("PDA seed 'delegatee'"));

    // Without the check the same documents load: PDAs stay inert otherwise.
    for mut root in [without_pda, foreign_seed] {
        binding(&mut root)["mint"]
            .as_object_mut()
            .expect("mint")
            .remove("pda");
        for instruction in root["program"]["instructions"]
            .as_array_mut()
            .expect("instructions")
        {
            if instruction["name"] == "createRecurringDelegation" {
                instruction["display"]["x-solana-clearsign"]["tokenAmounts"][0]["mint"]
                    .as_object_mut()
                    .expect("mint")
                    .remove("pda");
            }
        }
        assert!(Srf39Engine::from_json(&root.to_string()).is_ok());
    }
}
