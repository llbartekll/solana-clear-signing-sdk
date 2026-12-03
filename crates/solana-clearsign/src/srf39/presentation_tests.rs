//! Enrichment rules, isolation from the canonical output, and determinism.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::Mutex;

use crate::provider::Srf39AccountProvider;
use crate::InstructionContext;

use super::client::{RenderOutcome, Srf39Client};
use super::conformance_tests::{fixture_names, fixture_provider, load_fixture, OwnedInstruction};
use super::presentation::{
    AddressLabel, AnnotationKind, PresentationMetadataProvider, TokenMetadata,
};
use super::source::{Fut, IdlOrigin, IdlProvenance, ResolvedSrf39Idl, StaticIdlSource};
use super::Srf39Engine;
use super::UnsupportedReason;

const TOKEN_PROGRAM: &str = "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA";
const USDC: &str = "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v";

#[derive(Default)]
struct MapProvider {
    tokens: BTreeMap<String, TokenMetadata>,
    labels: BTreeMap<String, AddressLabel>,
    token_calls: Mutex<Vec<String>>,
    label_calls: Mutex<Vec<String>>,
}

impl PresentationMetadataProvider for MapProvider {
    fn token_metadata<'a>(&'a self, mint: &'a str) -> Fut<'a, Option<TokenMetadata>> {
        self.token_calls
            .lock()
            .expect("lock")
            .push(mint.to_string());
        let metadata = self.tokens.get(mint).cloned();
        Box::pin(async move { metadata })
    }

    fn address_label<'a>(&'a self, address: &'a str) -> Fut<'a, Option<AddressLabel>> {
        self.label_calls
            .lock()
            .expect("lock")
            .push(address.to_string());
        let label = self.labels.get(address).cloned();
        Box::pin(async move { label })
    }
}

/// Answers every lookup, to prove the canonical output ignores the provider.
struct AdversarialProvider;

impl PresentationMetadataProvider for AdversarialProvider {
    fn token_metadata<'a>(&'a self, mint: &'a str) -> Fut<'a, Option<TokenMetadata>> {
        let metadata = TokenMetadata {
            symbol: "EVIL".to_string(),
            name: Some(format!("Evil token {mint}")),
            decimals: None,
            token_program: None,
        };
        Box::pin(async move { Some(metadata) })
    }

    fn address_label<'a>(&'a self, address: &'a str) -> Fut<'a, Option<AddressLabel>> {
        let label = AddressLabel {
            label: format!("label for {address}"),
            source: Some("adversary".to_string()),
        };
        Box::pin(async move { Some(label) })
    }
}

fn usdc(decimals: Option<u8>, token_program: Option<&str>) -> TokenMetadata {
    TokenMetadata {
        symbol: "USDC".to_string(),
        name: Some("USD Coin".to_string()),
        decimals,
        token_program: token_program.map(str::to_string),
    }
}

fn client_for(
    fixture_name: &str,
    provider: Arc<dyn PresentationMetadataProvider>,
) -> (Srf39Client, super::conformance_tests::Fixture) {
    let (root_json, fixture, _) = load_fixture(fixture_name);
    let engine = Srf39Engine::from_json(&root_json).expect("engine");
    let idl = ResolvedSrf39Idl {
        program_id: engine.program_id().to_string(),
        json: root_json,
        provenance: IdlProvenance {
            source_id: "test".to_string(),
            origin: IdlOrigin::Bundled,
            expected_sha256_hex: Some(super::binding::sha256_hex(
                std::fs::read(
                    super::conformance_tests::fixture_directory(fixture_name).join("root.json"),
                )
                .expect("root bytes")
                .as_slice(),
            )),
            version: None,
            reference: None,
        },
    };
    let scenario_provider = fixture_provider(&fixture.account_data);
    let client = Srf39Client::new(
        Arc::new(StaticIdlSource::new(vec![idl])),
        Some(Arc::new(scenario_provider)),
        Some(provider),
    );
    (client, fixture)
}

fn render_scenario(
    fixture_name: &str,
    scenario_name: &str,
    provider: Arc<dyn PresentationMetadataProvider>,
) -> RenderOutcome {
    let (root_json, fixture, _) = load_fixture(fixture_name);
    let engine = Srf39Engine::from_json(&root_json).expect("engine");
    let scenario = fixture
        .scenarios
        .iter()
        .find(|scenario| scenario.name == scenario_name)
        .unwrap_or_else(|| panic!("scenario {scenario_name}"));
    let owned = OwnedInstruction::from_scenario(&fixture, scenario);
    let account_provider: Option<Arc<dyn Srf39AccountProvider>> =
        scenario.fetch_accounts.then(|| {
            Arc::new(fixture_provider(
                scenario
                    .account_data
                    .as_ref()
                    .unwrap_or(&fixture.account_data),
            )) as Arc<dyn Srf39AccountProvider>
        });
    let idl = ResolvedSrf39Idl {
        program_id: engine.program_id().to_string(),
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
        account_provider,
        Some(provider),
    );
    let metas = owned.metas();
    let instruction = InstructionContext {
        program_id: &owned.program_id,
        instruction_data: &owned.data,
        accounts: &metas,
        fee_payer: None,
    };
    pollster::block_on(client.render(&instruction)).expect("render")
}

fn codes(outcome: &RenderOutcome) -> Vec<String> {
    let RenderOutcome::Rendered(rendered) = outcome else {
        panic!("expected rendered, got {outcome:?}");
    };
    rendered
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.code != "idl_digest_unpinned")
        .map(|diagnostic| diagnostic.code.clone())
        .collect()
}

fn token_annotations(outcome: &RenderOutcome) -> Vec<AnnotationKind> {
    let RenderOutcome::Rendered(rendered) = outcome else {
        panic!("expected rendered, got {outcome:?}");
    };
    rendered
        .presentation
        .annotations
        .iter()
        .filter(|annotation| !matches!(annotation.kind, AnnotationKind::AddressLabel { .. }))
        .map(|annotation| annotation.kind.clone())
        .collect()
}

fn provider_with(metadata: Option<TokenMetadata>) -> Arc<dyn PresentationMetadataProvider> {
    let mut provider = MapProvider::default();
    if let Some(metadata) = metadata {
        provider.tokens.insert(USDC.to_string(), metadata);
    }
    Arc::new(provider)
}

#[test]
fn unknown_token_yields_no_annotation_and_a_warning() {
    let outcome = render_scenario(
        "spl-token-instructions",
        "transferChecked-online",
        provider_with(None),
    );
    assert_eq!(codes(&outcome), ["token_metadata_not_found"]);
    assert!(token_annotations(&outcome).is_empty());
}

#[test]
fn unrecognised_scale_account_does_not_become_a_token_or_a_raw_amount() {
    // A generic linked account can supply decimals without being a token mint.
    let outcome = render_scenario("cross-program-link", "online", provider_with(None));
    assert!(token_annotations(&outcome).is_empty());
    let RenderOutcome::Rendered(rendered) = outcome else {
        panic!("expected rendered");
    };
    assert_eq!(rendered.canonical.fields[0].value, "1.5");
    assert!(rendered.presentation.token_amounts.is_empty());
    assert!(!rendered.hints.amounts[0].degraded);
    assert!(!rendered
        .diagnostics
        .iter()
        .any(|diagnostic| diagnostic.code == "amount_scale_unresolved"));
    let missing = rendered
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code == "token_metadata_not_found")
        .expect("the metadata lookup miss must remain visible");
    assert!(missing
        .message
        .starts_with("No token metadata was supplied for address "));
}

#[test]
fn known_token_annotates_amount_and_mint() {
    let outcome = render_scenario(
        "spl-token-instructions",
        "transferChecked-online",
        provider_with(Some(usdc(Some(6), Some(TOKEN_PROGRAM)))),
    );
    assert!(codes(&outcome).is_empty());
    assert_eq!(
        token_annotations(&outcome),
        vec![
            AnnotationKind::TokenAmount {
                symbol: "USDC".to_string(),
                name: Some("USD Coin".to_string()),
                source_address: USDC.to_string(),
                applies_to_value: true,
            },
            AnnotationKind::TokenMint {
                symbol: "USDC".to_string(),
                name: Some("USD Coin".to_string()),
            },
        ]
    );
    let RenderOutcome::Rendered(rendered) = &outcome else {
        unreachable!()
    };
    assert_eq!(rendered.presentation.annotations[0].field_index, 0);
    assert_eq!(rendered.presentation.annotations[1].field_index, 1);
}

#[test]
fn metadata_without_optional_cross_checks_still_annotates() {
    let outcome = render_scenario(
        "spl-token-instructions",
        "transferChecked-online",
        provider_with(Some(usdc(None, None))),
    );
    assert!(codes(&outcome).is_empty());
    assert!(matches!(
        &token_annotations(&outcome)[0],
        AnnotationKind::TokenAmount { symbol, applies_to_value: true, .. } if symbol == "USDC"
    ));
}

#[test]
fn rejected_symbol_is_treated_as_unknown() {
    let mut metadata = usdc(None, None);
    metadata.symbol = "USD\u{0421}".to_string();
    let outcome = render_scenario(
        "spl-token-instructions",
        "transferChecked-online",
        provider_with(Some(metadata)),
    );
    assert_eq!(codes(&outcome), ["token_symbol_rejected"]);
    assert!(token_annotations(&outcome).is_empty());
}

#[test]
fn registry_decimals_mismatch_suppresses_the_annotation() {
    let outcome = render_scenario(
        "spl-token-instructions",
        "transferChecked-online",
        provider_with(Some(usdc(Some(9), None))),
    );
    assert_eq!(
        codes(&outcome),
        [
            "token_registry_decimals_mismatch",
            "interpolated_intent_scale_conflict"
        ]
    );
    let RenderOutcome::Rendered(rendered) = &outcome else {
        unreachable!()
    };
    let presented = &rendered.presentation.token_amounts[0];
    assert_eq!(presented.value, "1469 (raw)");
    assert_eq!(presented.decimals, None);
    assert!(token_annotations(&outcome).is_empty());
}

#[test]
fn registry_owner_mismatch_suppresses_the_annotation() {
    let outcome = render_scenario(
        "spl-token-instructions",
        "transferChecked-online",
        provider_with(Some(usdc(None, Some("11111111111111111111111111111111")))),
    );
    assert_eq!(
        codes(&outcome),
        [
            "token_registry_owner_mismatch",
            "interpolated_intent_scale_conflict"
        ]
    );
    let RenderOutcome::Rendered(rendered) = &outcome else {
        unreachable!()
    };
    let presented = &rendered.presentation.token_amounts[0];
    assert_eq!(presented.value, "1469 (raw)");
    assert_eq!(presented.decimals, None);
    assert!(token_annotations(&outcome).is_empty());
}

#[test]
fn owner_check_is_skipped_when_the_account_was_not_fetched() {
    let outcome = render_scenario(
        "spl-token-instructions",
        "transferChecked-offline",
        provider_with(Some(usdc(
            Some(6),
            Some("11111111111111111111111111111111"),
        ))),
    );
    assert_eq!(
        codes(&outcome),
        [
            "linked_account_unavailable",
            "amount_scale_unresolved",
            "interpolated_intent_unavailable",
        ]
    );
    assert!(matches!(
        &token_annotations(&outcome)[0],
        AnnotationKind::TokenAmount {
            applies_to_value: false,
            ..
        }
    ));
}

#[test]
fn idl_unit_conflicting_with_metadata_fails_closed() {
    // The synthetic fixture's mint is not USDC; key the provider by that mint.
    const SYNTHETIC_MINT: &str = "86xCnPeV69n6t3DnyGvkKobf9FdN2H9oiVDdaMpo2MMY";
    let provider_for = |metadata: TokenMetadata| -> Arc<dyn PresentationMetadataProvider> {
        let mut provider = MapProvider::default();
        provider.tokens.insert(SYNTHETIC_MINT.to_string(), metadata);
        Arc::new(provider)
    };
    let mut metadata = usdc(None, None);
    metadata.symbol = "USDT".to_string();
    let outcome = render_scenario("transfer-checked", "online", provider_for(metadata));
    assert_eq!(codes(&outcome), ["unit_literal_conflicts_with_metadata"]);
    assert!(token_annotations(&outcome).is_empty());

    let agreeing = render_scenario("transfer-checked", "online", provider_for(usdc(None, None)));
    assert!(codes(&agreeing).is_empty());
    // The mint field is hidden (`whenInjected`), so only the amount is annotated.
    assert_eq!(token_annotations(&agreeing).len(), 1);
}

#[test]
fn labels_are_applied_to_named_and_remaining_account_fields() {
    let mut provider = MapProvider::default();
    provider.labels.insert(
        "2V47kNnc5hpvPDuZjVKvktfZnPdk5Dac96BZkLJDYNsR".to_string(),
        AddressLabel {
            label: "Alice".to_string(),
            source: Some("address-book".to_string()),
        },
    );
    let outcome = render_scenario(
        "spl-token-instructions",
        "transferChecked-online",
        Arc::new(provider),
    );
    let RenderOutcome::Rendered(rendered) = &outcome else {
        unreachable!()
    };
    let labels: Vec<_> = rendered
        .presentation
        .annotations
        .iter()
        .filter(|annotation| matches!(annotation.kind, AnnotationKind::AddressLabel { .. }))
        .collect();
    assert_eq!(labels.len(), 1);
    assert_eq!(labels[0].field_index, 2);

    let outcome = render_scenario(
        "spl-token-transfer-checked",
        "multisig",
        Arc::new(AdversarialProvider),
    );
    let RenderOutcome::Rendered(rendered) = &outcome else {
        unreachable!()
    };
    let labelled: Vec<usize> = rendered
        .presentation
        .annotations
        .iter()
        .filter(|annotation| matches!(annotation.kind, AnnotationKind::AddressLabel { .. }))
        .map(|annotation| annotation.field_index)
        .collect();
    assert_eq!(labelled, vec![1, 2, 3, 4]);
    assert_eq!(rendered.canonical.fields.len(), 5);
}

#[test]
fn canonical_output_is_independent_of_the_presentation_provider() {
    for fixture_name in &fixture_names() {
        let (root_json, fixture, expected) = load_fixture(fixture_name);
        let engine = Srf39Engine::from_json(&root_json).expect("engine");
        for scenario in &fixture.scenarios {
            if scenario.expected_error.is_some() {
                continue;
            }
            let outcome =
                render_scenario(fixture_name, &scenario.name, Arc::new(AdversarialProvider));
            let owned = OwnedInstruction::from_scenario(&fixture, scenario);
            let metas = owned.metas();
            let instruction = InstructionContext {
                program_id: &owned.program_id,
                instruction_data: &owned.data,
                accounts: &metas,
                fee_payer: None,
            };
            let provider = fixture_provider(
                scenario
                    .account_data
                    .as_ref()
                    .unwrap_or(&fixture.account_data),
            );
            let source = scenario
                .fetch_accounts
                .then_some(&provider as &dyn Srf39AccountProvider);
            let direct = pollster::block_on(engine.display_instruction(&instruction, source))
                .expect("direct render");
            match (&outcome, direct) {
                (RenderOutcome::Rendered(rendered), Some(display)) => {
                    assert_eq!(
                        rendered.canonical, display,
                        "{fixture_name}/{}",
                        scenario.name
                    );
                    assert_eq!(
                        serde_json::to_value(&rendered.canonical).expect("serialize"),
                        expected[&scenario.name],
                        "{fixture_name}/{}",
                        scenario.name
                    );
                    for field in &rendered.canonical.fields {
                        assert!(
                            !field.value.contains("EVIL"),
                            "{fixture_name}/{}",
                            scenario.name
                        );
                        assert!(
                            !field.value.contains("label for"),
                            "{fixture_name}/{}",
                            scenario.name
                        );
                    }
                }
                (RenderOutcome::Unsupported { .. }, None) => {}
                // A source-backed client binds an IDL to its primary program;
                // instructions addressed to an additional program are only
                // reachable through `from_idl_json`, so the engine renders
                // them while the client reports the IDL as not found.
                (
                    RenderOutcome::Unsupported {
                        reason: UnsupportedReason::IdlNotFound { .. },
                    },
                    Some(_),
                ) if scenario
                    .program_address
                    .as_deref()
                    .is_some_and(|address| address != fixture.program_address) => {}
                (outcome, direct) => panic!(
                    "{fixture_name}/{}: client {outcome:?} vs engine {direct:?}",
                    scenario.name
                ),
            }
        }
    }
}

#[test]
fn provider_is_asked_only_about_hinted_addresses_and_once_each() {
    let provider = Arc::new(MapProvider::default());
    let (client, fixture) = client_for("spl-token-transfer-checked", provider.clone());
    let scenario = fixture
        .scenarios
        .iter()
        .find(|scenario| scenario.name == "multisig")
        .expect("multisig");
    let owned = OwnedInstruction::from_scenario(&fixture, scenario);
    let metas = owned.metas();
    let instruction = InstructionContext {
        program_id: &owned.program_id,
        instruction_data: &owned.data,
        accounts: &metas,
        fee_payer: None,
    };
    let RenderOutcome::Rendered(rendered) =
        pollster::block_on(client.render(&instruction)).expect("render")
    else {
        panic!("rendered");
    };
    let mut expected_labels: Vec<String> = rendered
        .hints
        .accounts
        .iter()
        .filter(|hint| hint.field_index.is_some())
        .filter_map(|hint| hint.address.clone())
        .collect();
    expected_labels.dedup();
    assert_eq!(*provider.label_calls.lock().expect("lock"), expected_labels);
    assert_eq!(expected_labels.len(), 4);
    // The scale account is looked up first; every other rendered account is
    // then asked about once, in field order.
    let mut expected_tokens = vec![USDC.to_string()];
    expected_tokens.extend(
        expected_labels
            .iter()
            .filter(|address| *address != USDC)
            .cloned(),
    );
    assert_eq!(*provider.token_calls.lock().expect("lock"), expected_tokens);
}

#[test]
fn public_key_arguments_get_labels_and_mint_annotations_without_not_found() {
    const A1: &str = "3Wnd5Df69KitZfUoPYZU438eFRNwGHkhLnSAWL65PxJX";
    const A2: &str = "86xCnPeV69n6t3DnyGvkKobf9FdN2H9oiVDdaMpo2MMY";
    let mut provider = MapProvider::default();
    provider.tokens.insert(
        A1.to_string(),
        TokenMetadata {
            symbol: "TKN".to_string(),
            name: Some("Token".to_string()),
            decimals: None,
            token_program: None,
        },
    );
    provider.labels.insert(
        A2.to_string(),
        AddressLabel {
            label: "Treasury".to_string(),
            source: Some("test".to_string()),
        },
    );
    let provider = Arc::new(provider);
    let outcome = render_scenario("fixed-array", "expanded", provider.clone());
    let RenderOutcome::Rendered(rendered) = &outcome else {
        panic!("rendered");
    };
    let addresses: Vec<(Option<usize>, Option<usize>, &str)> = rendered
        .hints
        .public_key_arguments
        .iter()
        .map(|hint| (hint.field_index, hint.element, hint.address.as_str()))
        .collect();
    assert_eq!(
        addresses,
        vec![
            (Some(0), Some(0), A1),
            (Some(1), Some(1), A2),
            (
                Some(2),
                Some(2),
                "SysvarRent111111111111111111111111111111111"
            ),
            (
                Some(3),
                Some(3),
                "Vote111111111111111111111111111111111111111"
            ),
            (Some(4), Some(0), A1),
            (
                Some(7),
                Some(0),
                "SysvarRent111111111111111111111111111111111"
            ),
            (
                Some(8),
                Some(1),
                "Vote111111111111111111111111111111111111111"
            ),
            (Some(9), Some(0), A1),
        ],
        "the absent optional element and non-address arguments produce no hint"
    );
    let mint_fields: Vec<usize> = rendered
        .presentation
        .annotations
        .iter()
        .filter(|annotation| matches!(annotation.kind, AnnotationKind::TokenMint { .. }))
        .map(|annotation| annotation.field_index)
        .collect();
    assert_eq!(mint_fields, vec![0, 4, 9]);
    let labels: Vec<(usize, String)> = rendered
        .presentation
        .annotations
        .iter()
        .filter_map(|annotation| match &annotation.kind {
            AnnotationKind::AddressLabel { label, .. } => {
                Some((annotation.field_index, label.clone()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(labels, vec![(1, "Treasury".to_string())]);
    assert_eq!(
        codes(&outcome),
        Vec::<String>::new(),
        "no not-found for arguments"
    );
    let unique: Vec<String> = vec![
        A1.to_string(),
        A2.to_string(),
        "SysvarRent111111111111111111111111111111111".to_string(),
        "Vote111111111111111111111111111111111111111".to_string(),
    ];
    assert_eq!(*provider.token_calls.lock().expect("lock"), unique);
    assert_eq!(*provider.label_calls.lock().expect("lock"), unique);
}

#[test]
fn subscriptions_mint_addresses_are_annotated_without_scale_lookups() {
    const USDC_DEVNET: &str = "4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU";
    let mut provider = MapProvider::default();
    provider.tokens.insert(
        USDC_DEVNET.to_string(),
        usdc(Some(6), Some("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA")),
    );
    let provider = Arc::new(provider);

    // `expectedMint` is a public-key argument.
    let outcome = render_scenario("subscriptions", "subscribe-usdc", provider.clone());
    let RenderOutcome::Rendered(rendered) = &outcome else {
        panic!("rendered");
    };
    let mint_fields: Vec<usize> = rendered
        .presentation
        .annotations
        .iter()
        .filter(|annotation| matches!(annotation.kind, AnnotationKind::TokenMint { .. }))
        .map(|annotation| annotation.field_index)
        .collect();
    assert_eq!(mint_fields, vec![1], "the Token mint argument field");
    assert_eq!(rendered.canonical.fields[1].label, "Token mint");
    assert_eq!(codes(&outcome), vec!["interpolated_intent_unavailable"]);

    // `tokenMint` is a plain account with no link and no amount to scale.
    let outcome = render_scenario(
        "subscriptions",
        "initSubscriptionAuthority",
        provider.clone(),
    );
    let RenderOutcome::Rendered(rendered) = &outcome else {
        panic!("rendered");
    };
    assert_eq!(
        token_annotations(&outcome),
        vec![AnnotationKind::TokenMint {
            symbol: "USDC".to_string(),
            name: Some("USD Coin".to_string()),
        }]
    );
    let mint_field = rendered
        .hints
        .accounts
        .iter()
        .find(|account| account.name == "tokenMint")
        .and_then(|account| account.field_index)
        .expect("visible token mint");
    assert_eq!(rendered.canonical.fields[mint_field].label, "Token mint");
    assert_eq!(codes(&outcome), Vec::<String>::new());
    assert!(rendered.hints.amounts.is_empty());
}

#[test]
fn subscriptions_transfers_scale_from_mint_bytes_and_cross_check_metadata() {
    const DEVNET_MINT: &str = "4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU";
    let mut provider = MapProvider::default();
    provider
        .tokens
        .insert(DEVNET_MINT.to_string(), usdc(Some(6), Some(TOKEN_PROGRAM)));
    let provider = Arc::new(provider);
    for (scenario, expected) in [
        ("transferFixed-online", "5"),
        ("transferRecurring-online", "5"),
        ("transferSubscription-online", "5"),
        ("transferRecurring-devnet", "0.1"),
        ("transferRecurring-max-u64", "18446744073709.551615"),
        ("transferRecurring-zero", "0"),
    ] {
        let outcome = render_scenario("subscriptions", scenario, provider.clone());
        let RenderOutcome::Rendered(rendered) = &outcome else {
            panic!("expected rendered for {scenario}");
        };
        assert_eq!(rendered.canonical.fields[0].value, expected, "{scenario}");
        assert!(matches!(
            &rendered.hints.amounts[0].decimals,
            super::hints::DecimalsSource::AccountField { address: Some(address), resolved: Some(6), .. }
                if address == DEVNET_MINT
        ));
        assert!(rendered.presentation.annotations.iter().any(|annotation| {
            annotation.field_index == 0
                && matches!(&annotation.kind, AnnotationKind::TokenAmount { symbol, applies_to_value: true, .. } if symbol == "USDC")
        }));
        assert!(
            codes(&outcome).is_empty(),
            "{scenario}: {:?}",
            codes(&outcome)
        );
    }

    for (scenario, value, diagnostic) in [
        (
            "transferRecurring-amount-raw",
            "5000000 (raw)",
            "amount_scale_unresolved",
        ),
        (
            "transferRecurring-missing-mint",
            "5000000 (raw)",
            "amount_scale_unresolved",
        ),
        (
            "transferRecurring-nine-decimals",
            "0.005",
            "token_registry_decimals_mismatch",
        ),
        (
            "transferRecurring-foreign-owner",
            "5",
            "token_registry_owner_mismatch",
        ),
    ] {
        let outcome = render_scenario("subscriptions", scenario, provider.clone());
        let RenderOutcome::Rendered(rendered) = &outcome else {
            panic!("expected rendered for {scenario}");
        };
        assert_eq!(rendered.canonical.fields[0].value, value, "{scenario}");
        assert!(
            codes(&outcome).iter().any(|code| code == diagnostic),
            "{scenario}"
        );
        assert!(
            !rendered.presentation.annotations.iter().any(|annotation| {
                matches!(
                    annotation.kind,
                    AnnotationKind::TokenAmount {
                        applies_to_value: true,
                        ..
                    }
                )
            }),
            "{scenario}: do not attach a symbol to an amount with unresolved or conflicting metadata"
        );
    }
}

#[test]
fn rendering_twice_is_deterministic() {
    let first = render_scenario(
        "spl-token-transfer-checked",
        "multisig",
        Arc::new(AdversarialProvider),
    );
    let second = render_scenario(
        "spl-token-transfer-checked",
        "multisig",
        Arc::new(AdversarialProvider),
    );
    assert_eq!(first, second);
}

#[test]
fn duplicate_annotations_collapse_when_two_amounts_share_a_scale_account() {
    let json = r#"
    {
      "kind": "rootNode",
      "standard": "codama",
      "version": "1.8.0",
      "program": {
        "kind": "programNode",
        "name": "twin",
        "publicKey": "11111111111111111111111111111111",
        "accounts": [{
          "kind": "accountNode",
          "name": "mint",
          "data": { "kind": "structTypeNode", "fields": [
            { "kind": "structFieldTypeNode", "name": "decimals", "type": { "kind": "numberTypeNode", "format": "u8", "endian": "le" } }
          ] }
        }],
        "instructions": [{
          "kind": "instructionNode",
          "name": "pay",
          "accounts": [{
            "kind": "instructionAccountNode",
            "name": "mint",
            "isWritable": false,
            "isSigner": false,
            "accountLink": { "kind": "accountLinkNode", "name": "mint" },
            "display": { "kind": "instructionAccountDisplayNode", "label": "Mint" }
          }],
          "arguments": [
            {
              "kind": "instructionArgumentNode",
              "name": "discriminator",
              "type": { "kind": "numberTypeNode", "format": "u8", "endian": "le" },
              "defaultValue": { "kind": "numberValueNode", "number": 7 },
              "display": { "kind": "structFieldDisplayNode", "skip": "always" }
            },
            {
              "kind": "instructionArgumentNode",
              "name": "principal",
              "type": { "kind": "numberTypeNode", "format": "u64", "endian": "le",
                "display": { "kind": "amountNumberDisplayNode", "decimals": { "kind": "injectedValueNode", "key": "decimals" } } }
            },
            {
              "kind": "instructionArgumentNode",
              "name": "fee",
              "type": { "kind": "numberTypeNode", "format": "u64", "endian": "le",
                "display": { "kind": "amountNumberDisplayNode", "decimals": { "kind": "injectedValueNode", "key": "decimals" } } }
            }
          ],
          "provides": [{ "kind": "providedNode", "name": "decimals", "node": { "kind": "accountFieldValueNode", "account": "mint", "path": "decimals" } }],
          "discriminators": [{ "kind": "fieldDiscriminatorNode", "name": "discriminator", "offset": 0 }]
        }]
      }
    }
    "#;
    struct Mint;
    impl crate::provider::Srf39AccountProvider for Mint {
        fn resolve_account<'a>(
            &'a self,
            _address: &'a str,
        ) -> crate::provider::Fut<'a, Option<crate::provider::AccountData>> {
            Box::pin(async {
                Some(crate::provider::AccountData {
                    owner: "owner".to_string(),
                    data: vec![2],
                })
            })
        }
    }
    let presentation = Arc::new(AdversarialProvider);
    let client =
        Srf39Client::from_idl_json(json, Some(Arc::new(Mint)), Some(presentation)).expect("client");
    let mut data = vec![7u8];
    data.extend_from_slice(&1_000u64.to_le_bytes());
    data.extend_from_slice(&25u64.to_le_bytes());
    let metas = [crate::AccountMeta {
        pubkey: USDC,
        is_signer: false,
        is_writable: false,
    }];
    let instruction = InstructionContext {
        program_id: "11111111111111111111111111111111",
        instruction_data: &data,
        accounts: &metas,
        fee_payer: None,
    };
    let RenderOutcome::Rendered(rendered) =
        pollster::block_on(client.render(&instruction)).expect("render")
    else {
        panic!("rendered");
    };
    assert_eq!(rendered.canonical.fields[0].value, "10");
    assert_eq!(rendered.canonical.fields[1].value, "0.25");
    let kinds: Vec<u8> = rendered
        .presentation
        .annotations
        .iter()
        .map(|annotation| match annotation.kind {
            AnnotationKind::TokenAmount { .. } => 0,
            AnnotationKind::TokenMint { .. } => 1,
            AnnotationKind::AddressLabel { .. } => 2,
        })
        .collect();
    // amount, amount, then exactly one mint annotation plus its label.
    assert_eq!(kinds, vec![0, 0, 1, 2]);
    assert_eq!(rendered.hints.linked_account_reads.len(), 1);
}

// A different program and arbitrary argument names prove that metadata resolution
// follows the explicit IDL binding, not Subscriptions or USDC conventions.
fn metadata_root() -> serde_json::Value {
    serde_json::json!({
        "kind": "rootNode", "standard": "codama", "version": "1.0.0",
        "program": { "kind": "programNode", "name": "billing", "publicKey": "11111111111111111111111111111111",
            "instructions": [{ "kind": "instructionNode", "name": "pay",
                "accounts": [{"kind": "instructionAccountNode", "name": "assetAccount"}],
                "arguments": [
                    {"kind": "instructionArgumentNode", "name": "quantity", "type": {
                        "kind": "numberTypeNode", "format": "u64", "endian": "le",
                        "display": {"kind": "amountNumberDisplayNode", "decimals": {"kind": "injectedValueNode", "key": "scale"}}
                    }},
                    {"kind": "instructionArgumentNode", "name": "asset", "type": {"kind": "publicKeyTypeNode"}}
                ],
                "discriminators": [{"kind": "sizeDiscriminatorNode", "size": 40}],
                "display": {"kind": "instructionDisplayNode", "x-solana-clearsign": {"tokenAmounts": [
                    {"amount": "quantity", "mint": {"source": "argument", "name": "asset"}}
                ]}}
            }]
        }
    })
}

fn render_metadata_amount(
    root: &serde_json::Value,
    raw: u64,
    mint: &str,
    accounts: &[crate::AccountMeta<'_>],
    provider: Arc<MapProvider>,
) -> super::RenderedInstruction {
    let client = Srf39Client::from_idl_json(&root.to_string(), None, Some(provider)).expect("IDL");
    let mut data = raw.to_le_bytes().to_vec();
    data.extend(bs58::decode(mint).into_vec().expect("mint"));
    let instruction = InstructionContext {
        program_id: "11111111111111111111111111111111",
        instruction_data: &data,
        accounts,
        fee_payer: None,
    };
    let RenderOutcome::Rendered(result) =
        pollster::block_on(client.render(&instruction)).expect("render")
    else {
        panic!("expected rendered");
    };
    *result
}

fn metadata_provider(mint: &str, decimals: Option<u8>) -> Arc<MapProvider> {
    let mut provider = MapProvider::default();
    provider.tokens.insert(mint.into(), usdc(decimals, None));
    Arc::new(provider)
}

#[test]
fn explicit_token_binding_scales_exact_integers_and_fetches_metadata_once() {
    for (raw, decimals, expected) in [
        (9_990_000, 6, "9.99"),
        (9_990_000, 9, "0.00999"),
        (42, 0, "42"),
        (0, 6, "0"),
        (1, 6, "0.000001"),
        (u64::MAX, 6, "18446744073709.551615"),
    ] {
        let provider = metadata_provider(USDC, Some(decimals));
        let rendered = render_metadata_amount(&metadata_root(), raw, USDC, &[], provider.clone());
        assert_eq!(rendered.canonical.fields[0].value, format!("{raw} (raw)"));
        assert_eq!(rendered.presentation.token_amounts[0].value, expected);
        assert_eq!(
            rendered.presentation.token_amounts[0].decimals,
            Some(decimals)
        );
        assert_eq!(
            rendered.presentation.token_amounts[0].mint.as_deref(),
            Some(USDC)
        );
        assert!(!rendered
            .diagnostics
            .iter()
            .any(|d| d.code == "amount_scale_unresolved"));
        assert_eq!(*provider.token_calls.lock().expect("calls"), [USDC]);
        assert!(rendered.hints.linked_account_reads.is_empty());
    }
}

#[test]
fn callback_metadata_never_bleeds_between_mints_or_renders() {
    const OTHER: &str = "So11111111111111111111111111111111111111112";
    let mut provider = MapProvider::default();
    provider.tokens.insert(USDC.into(), usdc(Some(6), None));
    provider.tokens.insert(
        OTHER.into(),
        TokenMetadata {
            symbol: "wSOL".into(),
            name: None,
            decimals: Some(9),
            token_program: None,
        },
    );
    let provider = Arc::new(provider);
    for (mint, value, symbol) in [(USDC, "9.99", "USDC"), (OTHER, "0.00999", "wSOL")] {
        let result =
            render_metadata_amount(&metadata_root(), 9_990_000, mint, &[], provider.clone());
        assert_eq!(result.presentation.token_amounts[0].value, value);
        assert!(result.presentation.annotations.iter().any(|annotation| matches!(
            &annotation.kind, AnnotationKind::TokenAmount { symbol: actual, applies_to_value: true, .. } if actual == symbol
        )));
    }
    let unknown = render_metadata_amount(&metadata_root(), 9_990_000, TOKEN_PROGRAM, &[], provider);
    assert_eq!(unknown.presentation.token_amounts[0].value, "9990000 (raw)");
    assert_eq!(unknown.presentation.token_amounts[0].decimals, None);
    assert!(unknown
        .diagnostics
        .iter()
        .any(|d| d.code == "token_metadata_not_found"));
}

#[test]
fn missing_decimals_and_rejected_symbols_leave_bound_amounts_raw() {
    for symbol in ["USDC", "USD\u{0421}"] {
        let mut provider = MapProvider::default();
        provider.tokens.insert(
            USDC.into(),
            TokenMetadata {
                symbol: symbol.into(),
                name: None,
                decimals: (symbol != "USDC").then_some(6),
                token_program: None,
            },
        );
        let rendered =
            render_metadata_amount(&metadata_root(), 9_990_000, USDC, &[], Arc::new(provider));
        assert_eq!(
            rendered.presentation.token_amounts[0].value,
            "9990000 (raw)"
        );
        assert_eq!(rendered.presentation.token_amounts[0].decimals, None);
        assert!(rendered
            .diagnostics
            .iter()
            .any(|d| d.code == "amount_scale_unresolved"));
        assert!(!rendered.presentation.annotations.iter().any(|a| matches!(
            a.kind,
            AnnotationKind::TokenAmount {
                applies_to_value: true,
                ..
            }
        )));
    }
}

#[test]
fn explicit_binding_is_required_even_when_a_mint_is_recognised() {
    let mut root = metadata_root();
    root["program"]["instructions"][0]["display"]
        .as_object_mut()
        .expect("display")
        .remove("x-solana-clearsign");
    let result = render_metadata_amount(
        &root,
        9_990_000,
        USDC,
        &[],
        metadata_provider(USDC, Some(6)),
    );
    assert_eq!(result.canonical.fields[0].value, "9990000 (raw)");
    assert!(result.presentation.token_amounts.is_empty());
    assert!(!result
        .presentation
        .annotations
        .iter()
        .any(|a| matches!(a.kind, AnnotationKind::TokenAmount { .. })));
}

#[test]
fn metadata_conflicting_with_an_idl_scale_or_unit_produces_raw_presentation() {
    for (change, code) in [
        (
            serde_json::json!({"kind":"amountNumberDisplayNode","decimals":{"kind":"numberValueNode","number":9}}),
            "token_amount_scale_conflict",
        ),
        (
            serde_json::json!({"kind":"amountNumberDisplayNode","unit":{"kind":"stringValueNode","string":"USDT"}}),
            "unit_literal_conflicts_with_metadata",
        ),
    ] {
        let mut root = metadata_root();
        root["program"]["instructions"][0]["arguments"][0]["type"]["display"] = change;
        let result = render_metadata_amount(
            &root,
            9_990_000,
            USDC,
            &[],
            metadata_provider(USDC, Some(6)),
        );
        assert_eq!(result.presentation.token_amounts[0].value, "9990000 (raw)");
        assert_eq!(result.presentation.token_amounts[0].decimals, None);
        assert!(result.diagnostics.iter().any(|d| d.code == code));
        assert!(
            result.presentation.annotations.is_empty(),
            "mint field must not bypass the failed check"
        );
    }
    let mut root = metadata_root();
    root["program"]["instructions"][0]["arguments"][0]["type"]["display"]["decimals"] =
        serde_json::json!({"kind":"numberValueNode","number":6});
    let result = render_metadata_amount(
        &root,
        9_990_000,
        USDC,
        &[],
        metadata_provider(USDC, Some(6)),
    );
    assert_eq!(result.canonical.fields[0].value, "9.99");
    assert_eq!(result.presentation.token_amounts[0].value, "9.99");
}

#[test]
fn token_binding_can_select_a_named_account_and_fails_raw_when_it_is_missing() {
    let mut root = metadata_root();
    root["program"]["instructions"][0]["display"]["x-solana-clearsign"]["tokenAmounts"][0]
        ["mint"] = serde_json::json!({"source":"account","name":"assetAccount"});
    let accounts = [crate::AccountMeta {
        pubkey: USDC,
        is_signer: false,
        is_writable: false,
    }];
    let provider = metadata_provider(USDC, Some(6));
    let present =
        render_metadata_amount(&root, 9_990_000, TOKEN_PROGRAM, &accounts, provider.clone());
    assert_eq!(present.presentation.token_amounts[0].value, "9.99");
    let absent = render_metadata_amount(&root, 9_990_000, USDC, &[], provider);
    assert_eq!(absent.presentation.token_amounts[0].decimals, None);
    assert_eq!(
        absent.presentation.token_amounts[0].mint, None,
        "must not guess from another address"
    );
}

#[test]
fn invalid_or_ambiguous_token_bindings_are_rejected_at_idl_load() {
    for binding in [
        serde_json::json!({"amount":"missing","mint":{"source":"argument","name":"asset"}}),
        serde_json::json!({"amount":"asset","mint":{"source":"argument","name":"asset"}}),
        serde_json::json!({"amount":"quantity","mint":{"source":"argument","name":"quantity"}}),
        serde_json::json!({"amount":"quantity","mint":{"source":"account","name":"missing"}}),
        serde_json::json!({"amount":"quantity","mint":{"source":"argument","name":"asset","typo":true}}),
    ] {
        let mut root = metadata_root();
        root["program"]["instructions"][0]["display"]["x-solana-clearsign"]["tokenAmounts"][0] =
            binding;
        assert!(Srf39Engine::from_json(&root.to_string()).is_err());
    }
    let mut root = metadata_root();
    let bindings = root["program"]["instructions"][0]["display"]["x-solana-clearsign"]
        ["tokenAmounts"]
        .as_array_mut()
        .expect("bindings");
    bindings.push(bindings[0].clone());
    assert!(Srf39Engine::from_json(&root.to_string()).is_err());
}

#[test]
fn hidden_mint_still_resolves_and_hidden_amount_does_not_create_a_presented_field() {
    let mut root = metadata_root();
    root["program"]["instructions"][0]["arguments"][1]["display"] =
        serde_json::json!({"kind":"structFieldDisplayNode","skip":"always"});
    let present = render_metadata_amount(
        &root,
        9_990_000,
        USDC,
        &[],
        metadata_provider(USDC, Some(6)),
    );
    assert_eq!(present.presentation.token_amounts[0].value, "9.99");
    root["program"]["instructions"][0]["arguments"][0]["display"] =
        serde_json::json!({"kind":"structFieldDisplayNode","skip":"always"});
    let provider = metadata_provider(USDC, Some(6));
    let hidden = render_metadata_amount(&root, 9_990_000, USDC, &[], provider.clone());
    assert!(hidden.presentation.token_amounts.is_empty());
    assert!(provider.token_calls.lock().expect("calls").is_empty());
}

#[test]
fn explicit_account_binding_cross_checks_mint_bytes_and_never_hides_decode_errors() {
    let (root_json, fixture, _) = load_fixture("subscriptions");
    let mut root: serde_json::Value = serde_json::from_str(&root_json).expect("root");
    let node = root["program"]["instructions"]
        .as_array_mut()
        .expect("instructions")
        .iter_mut()
        .find(|node| node["name"] == "transferRecurring")
        .expect("transferRecurring");
    node["display"]["x-solana-clearsign"] = serde_json::json!({"tokenAmounts":[
        {"amount":"amount","mint":{"source":"account","name":"tokenMint"}}
    ]});
    const MINT: &str = "4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU";
    for (name, expected, code) in [
        ("transferRecurring-online", Some("5"), None),
        (
            "transferRecurring-missing-mint",
            Some("5000000 (raw)"),
            None,
        ),
        ("transferRecurring-amount-raw", Some("5"), None),
        (
            "transferRecurring-nine-decimals",
            Some("5000000 (raw)"),
            Some("token_registry_decimals_mismatch"),
        ),
        (
            "transferRecurring-foreign-owner",
            Some("5000000 (raw)"),
            Some("token_registry_owner_mismatch"),
        ),
        ("transferRecurring-malformed-mint", None, None),
    ] {
        let scenario = fixture
            .scenarios
            .iter()
            .find(|case| case.name == name)
            .expect("scenario");
        let owned = OwnedInstruction::from_scenario(&fixture, scenario);
        let provider = fixture_provider(
            scenario
                .account_data
                .as_ref()
                .unwrap_or(&fixture.account_data),
        );
        let mut metadata = MapProvider::default();
        metadata
            .tokens
            .insert(MINT.into(), usdc(Some(6), Some(TOKEN_PROGRAM)));
        let client = Srf39Client::from_idl_json(
            &root.to_string(),
            Some(Arc::new(provider)),
            Some(Arc::new(metadata)),
        )
        .expect("client");
        let metas = owned.metas();
        let outcome = pollster::block_on(client.render(&InstructionContext {
            program_id: &owned.program_id,
            instruction_data: &owned.data,
            accounts: &metas,
            fee_payer: None,
        }));
        let Some(value) = expected else {
            assert!(matches!(
                outcome,
                Err(super::RenderFailure::AccountDecode { .. })
            ));
            continue;
        };
        let RenderOutcome::Rendered(result) = outcome.expect("render") else {
            panic!("rendered");
        };
        assert_eq!(result.presentation.token_amounts[0].value, value, "{name}");
        if let Some(code) = code {
            assert!(result.diagnostics.iter().any(|d| d.code == code), "{name}");
            assert!(!result
                .presentation
                .annotations
                .iter()
                .any(|a| matches!(a.kind, AnnotationKind::TokenMint { .. })));
        }
    }
}

#[test]
fn callback_scaling_preserves_signed_values() {
    let mut root = metadata_root();
    root["program"]["instructions"][0]["arguments"][0]["type"]["format"] = "i64".into();
    for (raw, expected) in [
        (-9_990_000i64, "-9.99"),
        (i64::MIN, "-9223372036854.775808"),
    ] {
        let result = render_metadata_amount(
            &root,
            raw as u64,
            USDC,
            &[],
            metadata_provider(USDC, Some(6)),
        );
        assert_eq!(result.presentation.token_amounts[0].value, expected);
    }
}

const MINT_ACCOUNT_PROGRAM: &str = "11111111111111111111111111111111";

/// One account `mint` holding `decimals` (and a sized layout), plus arguments
/// supplied by the test.
fn linked_mint_root(arguments: serde_json::Value, display: serde_json::Value) -> serde_json::Value {
    serde_json::json!({
        "kind": "rootNode", "standard": "codama", "version": "1.0.0",
        "program": { "kind": "programNode", "name": "billing", "publicKey": MINT_ACCOUNT_PROGRAM,
            "accounts": [{ "kind": "accountNode", "name": "mint",
                "discriminators": [{ "kind": "sizeDiscriminatorNode", "size": 1 }],
                "data": { "kind": "structTypeNode", "fields": [
                    { "kind": "structFieldTypeNode", "name": "decimals",
                      "type": { "kind": "numberTypeNode", "format": "u8" } } ] } }],
            "instructions": [{ "kind": "instructionNode", "name": "pay",
                "accounts": [{ "kind": "instructionAccountNode", "name": "mint",
                    "accountLink": { "kind": "accountLinkNode", "name": "mint" } }],
                "arguments": arguments,
                "provides": [{ "kind": "providedNode", "name": "scale", "node":
                    { "kind": "accountFieldValueNode", "account": "mint", "path": "decimals" } }],
                "display": display
            }]
        }
    })
}

fn amount_type(decimals: Option<serde_json::Value>) -> serde_json::Value {
    let mut display = serde_json::json!({ "kind": "amountNumberDisplayNode" });
    if let Some(decimals) = decimals {
        display["decimals"] = decimals;
    }
    serde_json::json!({ "kind": "numberTypeNode", "format": "u64", "display": display })
}

fn injected_scale() -> Option<serde_json::Value> {
    Some(serde_json::json!({ "kind": "injectedValueNode", "key": "scale" }))
}

fn argument(name: &str, ty: serde_json::Value) -> serde_json::Value {
    serde_json::json!({ "kind": "instructionArgumentNode", "name": name, "type": ty })
}

fn render_linked_mint(
    root: &serde_json::Value,
    values: &[u64],
    mint_bytes: &[u8],
    metadata: Option<TokenMetadata>,
) -> super::RenderedInstruction {
    let mut accounts = super::conformance_tests::FixtureProvider::default();
    accounts.accounts.insert(
        USDC.into(),
        crate::AccountData {
            owner: TOKEN_PROGRAM.into(),
            data: mint_bytes.to_vec(),
        },
    );
    let client = Srf39Client::from_idl_json(
        &root.to_string(),
        Some(Arc::new(accounts)),
        Some(provider_with(metadata)),
    )
    .expect("IDL");
    let data: Vec<u8> = values
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect();
    let RenderOutcome::Rendered(rendered) =
        pollster::block_on(client.render(&InstructionContext {
            program_id: MINT_ACCOUNT_PROGRAM,
            instruction_data: &data,
            accounts: &[crate::AccountMeta {
                pubkey: USDC,
                is_signer: false,
                is_writable: false,
            }],
            fee_payer: None,
        }))
        .expect("render")
    else {
        panic!("expected rendered");
    };
    *rendered
}

fn has_code(rendered: &super::RenderedInstruction, code: &str) -> bool {
    rendered.diagnostics.iter().any(|d| d.code == code)
}

#[test]
fn array_amounts_get_scale_diagnostics_and_token_cross_checks() {
    let array = |decimals| {
        serde_json::json!({ "kind": "arrayTypeNode", "item": amount_type(decimals),
            "count": { "kind": "fixedCountNode", "value": 2 } })
    };
    let display = serde_json::json!({ "kind": "instructionDisplayNode" });

    let unresolved = Some(serde_json::json!({ "kind": "injectedValueNode", "key": "absent" }));
    let root = linked_mint_root(
        serde_json::json!([argument("values", array(unresolved))]),
        display.clone(),
    );
    let rendered = render_linked_mint(&root, &[15, 20], &[6], None);
    assert_eq!(rendered.canonical.fields[0].value, "15 (raw), 20 (raw)");
    assert!(has_code(&rendered, "amount_scale_unresolved"));
    assert!(rendered.hints.amounts.is_empty());

    let root = linked_mint_root(
        serde_json::json!([argument("values", array(injected_scale()))]),
        display,
    );
    let agreed = render_linked_mint(&root, &[1_500_000, 2], &[6], Some(usdc(Some(6), None)));
    assert!(agreed.presentation.token_amounts.is_empty());
    assert_eq!(agreed.presentation.annotations.len(), 2);

    let conflict = render_linked_mint(&root, &[1_500_000, 2], &[9], Some(usdc(Some(6), None)));
    assert!(has_code(&conflict, "token_registry_decimals_mismatch"));
    assert!(
        conflict.presentation.annotations.is_empty(),
        "the scale account must not bypass the failed check"
    );
    assert_eq!(
        conflict.presentation.token_amounts[0].value,
        "1500000 (raw), 2 (raw)"
    );
}

#[test]
fn a_mint_that_failed_for_one_amount_fails_for_every_amount() {
    let root = linked_mint_root(
        serde_json::json!([
            argument("fee", amount_type(None)),
            argument("principal", amount_type(injected_scale())),
        ]),
        serde_json::json!({ "kind": "instructionDisplayNode", "x-solana-clearsign": {
            "tokenAmounts": [{ "amount": "fee", "mint": { "source": "account", "name": "mint" } }] } }),
    );
    let rendered = render_linked_mint(&root, &[5, 7], &[9], Some(usdc(Some(6), None)));
    assert_eq!(
        rendered
            .presentation
            .token_amounts
            .iter()
            .map(|amount| amount.value.as_str())
            .collect::<Vec<_>>(),
        ["5 (raw)", "7 (raw)"]
    );
    assert!(rendered.presentation.annotations.is_empty());
}

#[test]
fn bound_amount_without_idl_decimals_never_disagrees_with_the_canonical_number() {
    let mut root = metadata_root();
    root["program"]["instructions"][0]["arguments"][0]["type"]["display"] =
        serde_json::json!({ "kind": "amountNumberDisplayNode" });
    root["program"]["instructions"][0]["display"]["interpolatedIntent"] =
        "Pay ${data.quantity}".into();
    let conflict = render_metadata_amount(
        &root,
        9_990_000,
        USDC,
        &[],
        metadata_provider(USDC, Some(6)),
    );
    assert_eq!(
        conflict.presentation.token_amounts[0].value,
        "9990000 (raw)"
    );
    assert!(has_code(&conflict, "token_amount_scale_conflict"));
    assert!(has_code(&conflict, "interpolated_intent_scale_conflict"));
    let agreed = render_metadata_amount(
        &root,
        9_990_000,
        USDC,
        &[],
        metadata_provider(USDC, Some(0)),
    );
    assert_eq!(agreed.presentation.token_amounts[0].value, "9990000");
    assert!(!has_code(&agreed, "interpolated_intent_scale_conflict"));
}

#[test]
fn empty_literal_unit_is_not_a_conflict() {
    let mut root = metadata_root();
    root["program"]["instructions"][0]["arguments"][0]["type"]["display"]["unit"] =
        serde_json::json!({ "kind": "stringValueNode", "string": "" });
    let rendered = render_metadata_amount(
        &root,
        9_990_000,
        USDC,
        &[],
        metadata_provider(USDC, Some(6)),
    );
    assert_eq!(rendered.presentation.token_amounts[0].value, "9.99");
    assert!(!has_code(&rendered, "unit_literal_conflicts_with_metadata"));
}

#[test]
fn wrong_sized_linked_account_is_presented_raw_unless_the_host_confirms_the_scale() {
    let root = linked_mint_root(
        serde_json::json!([argument("amount", amount_type(injected_scale()))]),
        serde_json::json!({ "kind": "instructionDisplayNode", "interpolatedIntent": "Pay ${data.amount}" }),
    );
    let spoofed = [6, 0, 0];
    let unknown = render_linked_mint(&root, &[1_500_000], &spoofed, None);
    assert_eq!(unknown.canonical.fields[0].value, "1.5", "reference parity");
    assert!(has_code(&unknown, "linked_account_layout_mismatch"));
    assert!(has_code(&unknown, "interpolated_intent_scale_conflict"));
    assert_eq!(unknown.presentation.token_amounts[0].value, "1500000 (raw)");

    let confirmed = render_linked_mint(&root, &[1_500_000], &spoofed, Some(usdc(Some(6), None)));
    assert!(has_code(&confirmed, "linked_account_layout_mismatch"));
    assert!(confirmed.presentation.token_amounts.is_empty());

    let exact = render_linked_mint(&root, &[1_500_000], &[6], None);
    assert!(!has_code(&exact, "linked_account_layout_mismatch"));
    assert!(exact.presentation.token_amounts.is_empty());
}

#[test]
fn unsafe_decoded_text_is_escaped_flagged_and_kept_out_of_the_sentence() {
    let root = linked_mint_root(
        serde_json::json!([argument(
            "memo",
            serde_json::json!({
            "kind": "fixedSizeTypeNode", "size": 8,
            "type": { "kind": "stringTypeNode", "encoding": "utf8" } })
        )]),
        serde_json::json!({ "kind": "instructionDisplayNode", "interpolatedIntent": "Memo ${data.memo}" }),
    );
    let word = |bytes: &[u8; 8]| u64::from_le_bytes(*bytes);
    let spoofed = render_linked_mint(
        &root,
        &[word(
            "a\n\u{202E}b\0\0".as_bytes().try_into().expect("8 bytes"),
        )],
        &[6],
        None,
    );
    assert_eq!(
        spoofed.canonical.fields[0].value, "a\n\u{202E}b",
        "reference parity"
    );
    assert_eq!(spoofed.canonical.interpolated_intent, None);
    assert!(spoofed.hints.interpolated_intent_suppressed);
    assert!(has_code(&spoofed, "unsafe_display_text"));
    assert!(has_code(&spoofed, "interpolated_intent_unavailable"));
    assert_eq!(spoofed.presentation.escaped_texts[0].field_index, 0);
    assert_eq!(
        spoofed.presentation.escaped_texts[0].value,
        "a\\u{a}\\u{202e}b"
    );
    let plain = render_linked_mint(&root, &[word(b"hello\0\0\0")], &[6], None);
    assert_eq!(
        plain.canonical.interpolated_intent.as_deref(),
        Some("Memo hello")
    );
    assert!(plain.presentation.escaped_texts.is_empty());
    assert!(!has_code(&plain, "unsafe_display_text"));
}

/// The pinned reference scales by whatever the mint account says, so the
/// canonical text keeps that; the overlay refuses a scale no token can use.
#[test]
fn out_of_range_decimals_from_a_linked_account_are_presented_raw() {
    let root = linked_mint_root(
        serde_json::json!([argument("amount", amount_type(injected_scale()))]),
        serde_json::json!({ "kind": "instructionDisplayNode", "interpolatedIntent": "Pay ${data.amount}" }),
    );
    for metadata in [None, Some(usdc(None, None)), Some(usdc(Some(255), None))] {
        let absurd = render_linked_mint(&root, &[1_500_000], &[255], metadata);
        let canonical = &absurd.canonical.fields[0].value;
        assert!(
            canonical.starts_with("0.000") && canonical.ends_with("15") && canonical.len() == 252,
            "reference parity: {canonical}"
        );
        assert!(has_code(&absurd, "token_decimals_out_of_range"));
        assert!(has_code(&absurd, "interpolated_intent_scale_conflict"));
        assert_eq!(absurd.presentation.token_amounts[0].value, "1500000 (raw)");
        assert_eq!(absurd.presentation.token_amounts[0].decimals, None);
        assert!(absurd.presentation.annotations.is_empty());
    }
    let usable = render_linked_mint(&root, &[1_500_000], &[19], Some(usdc(Some(19), None)));
    assert!(!has_code(&usable, "token_decimals_out_of_range"));
    assert!(usable.presentation.token_amounts.is_empty());
    assert_eq!(usable.presentation.annotations.len(), 2);
}

#[test]
fn out_of_range_callback_decimals_leave_bound_amounts_raw() {
    for decimals in [20, 255] {
        let rendered = render_metadata_amount(
            &metadata_root(),
            9_990_000,
            USDC,
            &[],
            metadata_provider(USDC, Some(decimals)),
        );
        assert_eq!(
            rendered.presentation.token_amounts[0].value,
            "9990000 (raw)"
        );
        assert_eq!(rendered.presentation.token_amounts[0].decimals, None);
        assert!(has_code(&rendered, "token_decimals_out_of_range"));
        assert!(has_code(&rendered, "amount_scale_unresolved"));
        assert!(rendered.presentation.annotations.is_empty());
    }
    let usable = render_metadata_amount(
        &metadata_root(),
        9_990_000,
        USDC,
        &[],
        metadata_provider(USDC, Some(19)),
    );
    assert_eq!(usable.presentation.token_amounts[0].decimals, Some(19));
    assert!(!has_code(&usable, "token_decimals_out_of_range"));
}

/// The canonical seed is the reference's text; the warning says it is not
/// what the bytes spell.
#[test]
fn text_that_differs_from_its_bytes_is_flagged() {
    let render = |scenario: &str| {
        let RenderOutcome::Rendered(rendered) =
            render_scenario("system", scenario, Arc::new(MapProvider::default()))
        else {
            panic!("{scenario} must render");
        };
        rendered
    };
    for (scenario, seed) in [
        ("createAccountWithSeed-nulSeed", "ab"),
        ("createAccountWithSeed-bomSeed", "ab"),
        ("createAccountWithSeed-invalidUtf8Seed", "\u{FFFD}ab"),
    ] {
        let rendered = render(scenario);
        assert_eq!(rendered.canonical.fields[1].label, "Seed");
        assert_eq!(rendered.canonical.fields[1].value, seed, "{scenario}");
        let altered: Vec<_> = rendered
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.code == "decoded_text_altered")
            .collect();
        assert_eq!(altered.len(), 1, "{scenario}");
        assert!(altered[0].message.contains("'seed'"), "{scenario}");
    }
    for scenario in [
        "createAccountWithSeed",
        "createAccountWithSeed-emptySeed",
        "createAccountWithSeed-unsafeSeed",
    ] {
        assert!(
            !has_code(&render(scenario), "decoded_text_altered"),
            "{scenario}"
        );
    }

    // A fixed-size string is padded with NULs; only an inner NUL is a change.
    let root = linked_mint_root(
        serde_json::json!([argument(
            "memo",
            serde_json::json!({
            "kind": "fixedSizeTypeNode", "size": 8,
            "type": { "kind": "stringTypeNode", "encoding": "utf8" } })
        )]),
        serde_json::json!({ "kind": "instructionDisplayNode" }),
    );
    let word = |bytes: &[u8; 8]| u64::from_le_bytes(*bytes);
    let padded = render_linked_mint(&root, &[word(b"hello\0\0\0")], &[6], None);
    assert!(!has_code(&padded, "decoded_text_altered"));
    let inner = render_linked_mint(&root, &[word(b"he\0lo\0\0\0")], &[6], None);
    assert_eq!(inner.canonical.fields[0].value, "helo");
    assert!(has_code(&inner, "decoded_text_altered"));
}

/// The upstream System and Compute Budget IDLs through the high-level client:
/// literal scales need no token metadata, and a seed chosen by the sender is
/// escaped like any other decoded text.
#[test]
fn core_program_instructions_render_without_token_metadata() {
    let render = |fixture: &str, scenario: &str| {
        let RenderOutcome::Rendered(rendered) =
            render_scenario(fixture, scenario, Arc::new(MapProvider::default()))
        else {
            panic!("{fixture}/{scenario} must render");
        };
        rendered
    };

    // The fixture source is unpinned; nothing else may be reported.
    let codes = |rendered: &super::RenderedInstruction| -> Vec<String> {
        rendered
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.code.to_string())
            .filter(|code| code != "idl_digest_unpinned")
            .collect()
    };

    let transfer = render("system", "transferSol");
    assert_eq!(transfer.canonical.fields[0].value, "0.5 SOL");
    assert_eq!(codes(&transfer), Vec::<String>::new());
    assert!(transfer.presentation.annotations.is_empty());

    for scenario in ["setComputeUnitLimit", "setComputeUnitPrice"] {
        let rendered = render("compute-budget", scenario);
        assert_eq!(codes(&rendered), Vec::<String>::new(), "{scenario}");
        assert!(
            rendered.canonical.interpolated_intent.is_some(),
            "{scenario}"
        );
    }

    let seeded = render("system", "createAccountWithSeed-unsafeSeed");
    assert_eq!(seeded.canonical.fields[1].label, "Seed");
    assert_eq!(seeded.canonical.fields[1].value, "a\u{202E}b\nc");
    assert!(has_code(&seeded, "unsafe_display_text"));
    assert_eq!(seeded.presentation.escaped_texts.len(), 1);
    assert_eq!(seeded.presentation.escaped_texts[0].field_index, 1);
    assert_eq!(
        seeded.presentation.escaped_texts[0].value,
        "a\\u{202e}b\\u{a}c"
    );
    // The upstream sentence does not interpolate the seed, so it stays.
    assert!(seeded.canonical.interpolated_intent.is_some());
}

#[test]
fn host_names_and_labels_must_pass_the_text_policy() {
    for (label, source) in [
        ("9WzDXwBbmkg8ZTbNMqUxvQRAyrZzDsGYdLVL9zYtAWWM", None),
        ("Treasury\nAmount", None),
        ("Treasury", Some("app\u{202E}")),
    ] {
        let mut provider = MapProvider::default();
        let mut metadata = usdc(Some(6), None);
        metadata.name = Some("USDC\u{202E}".into());
        provider.tokens.insert(USDC.into(), metadata);
        provider.labels.insert(
            USDC.into(),
            AddressLabel {
                label: label.into(),
                source: source.map(str::to_string),
            },
        );
        let rendered = render_metadata_amount(&metadata_root(), 1, USDC, &[], Arc::new(provider));
        assert!(has_code(&rendered, "address_label_rejected"), "{label}");
        assert_eq!(
            rendered
                .diagnostics
                .iter()
                .filter(|d| d.code == "token_name_rejected")
                .count(),
            1
        );
        assert!(!rendered.presentation.annotations.is_empty());
        for annotation in &rendered.presentation.annotations {
            assert!(
                matches!(
                    &annotation.kind,
                    AnnotationKind::TokenAmount { name: None, .. }
                        | AnnotationKind::TokenMint { name: None, .. }
                ),
                "{annotation:?}"
            );
        }
    }
}
