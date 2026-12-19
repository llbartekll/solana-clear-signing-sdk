use std::collections::BTreeMap;
use std::collections::BTreeSet;

use super::super::decode::DecodedValue;
use super::super::extensions;
use super::render;
use super::schema::Account;
use super::schema::Amount;
use super::schema::Port;
use super::schema::Predicate;
use super::schema::Reference;
use super::schema::Reset;
use super::schema::Scope;
use super::schema::Strategy;
use super::schema::Token;
use super::Item;
use super::Leg;
use super::PreviewOptions;
use super::RenderFailure;
use super::ValueFlowPort;
use super::ValueKind;
use super::View;
use super::WSOL;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Domain {
    pub account: String,
    pub kind: ValueKind,
    pub mint: String,
}

impl Leg {
    pub(super) fn domain(&self) -> Option<Domain> {
        Some(Domain {
            account: self.value.account.clone(),
            kind: self.value.value_kind,
            mint: self.value.mint.clone()?,
        })
    }
}

pub(super) struct Safe {
    pub domain: Domain,
    pub declarer: usize,
    pub scope: Option<Scope>,
}

#[derive(Default)]
pub(super) struct State {
    pub safe: Vec<Safe>,
    pub created: BTreeMap<String, usize>,
    uncertain: BTreeSet<String>,
    mints: BTreeMap<String, String>,
    owners: BTreeMap<String, String>,
    known: BTreeMap<Domain, u64>,
    empty_native: BTreeSet<String>,
    empty_tokens: BTreeSet<String>,
}

fn invalid(detail: impl Into<String>) -> RenderFailure {
    RenderFailure::InvalidInput {
        detail: detail.into(),
    }
}

impl View<'_> {
    fn argument(&self, path: &str) -> Option<&DecodedValue> {
        let mut parts = path.split('.');
        let mut value = self.decoded.arguments.get(parts.next()?)?;
        loop {
            match value {
                DecodedValue::Option(inner) => value = inner.as_deref()?,
                _ => match parts.next() {
                    Some(part) => value = value.field(part)?,
                    None => return Some(value),
                },
            }
        }
    }

    pub(super) fn address(&self, reference: &Reference) -> Option<&str> {
        match reference {
            Reference::Account { name } => self.account(name),
            Reference::Argument { path } => match self.argument(path)? {
                DecodedValue::PublicKey(address) => Some(address),
                _ => None,
            },
        }
    }

    fn amount(&self, amount: &Amount) -> Option<u64> {
        match amount {
            Amount::Argument { argument } => match self.argument(argument)? {
                DecodedValue::Number(n) => u64::try_from(n.value).ok(),
                _ => None,
            },
            Amount::Literal { value } => Some(*value),
            Amount::Balance | Amount::Confidential { .. } => None,
        }
    }

    fn port_account<'a>(&'a self, port: &'a Port) -> Option<(&'a str, &'a str)> {
        let names = match &port.account {
            Account::One(n) => std::slice::from_ref(n),
            Account::Candidates(names) => names.as_slice(),
        };
        let strategy = port
            .optional_account_strategy
            .unwrap_or(Strategy::ProgramId);
        names
            .iter()
            .find_map(|name| Some((name.as_str(), self.slot(name, strategy)?)))
    }
}

fn bind(
    map: &mut BTreeMap<String, String>,
    address: &str,
    value: &str,
    field: &str,
) -> Result<(), RenderFailure> {
    if map
        .insert(address.to_owned(), value.to_owned())
        .is_some_and(|prior| prior != value)
    {
        return Err(invalid(format!(
            "conflicting {field} associations for {address}"
        )));
    }
    Ok(())
}

impl State {
    fn seed(options: &PreviewOptions) -> Self {
        let mut state = Self::default();
        for a in &options.token_accounts {
            if let Some(owner) = &a.owner {
                state.owners.insert(a.address.clone(), owner.clone());
            }
            if let Some(mint) = &a.mint {
                state.mints.insert(a.address.clone(), mint.clone());
            }
            // Pre-balances only confirm conditions on a declared reset.
            // A snapshot by itself does not establish a safe flow junction.
            if a.pre_balance == Some(0) {
                state.empty_tokens.insert(a.address.clone());
            }
            if a.native_pre_balance == Some(0) {
                state.empty_native.insert(a.address.clone());
            }
        }
        state
    }

    fn mint(&self, view: &View<'_>, address: &str, token: Option<&Token>) -> Option<String> {
        match token? {
            Token::Fixed { symbol } if symbol == "native" => Some(WSOL.to_owned()),
            Token::Fixed { symbol } => Some(symbol.clone()),
            Token::Mint {
                account,
                fallback_account,
            } => {
                let source = match account {
                    Some(name) => view.account(name),
                    None => Some(address),
                };
                let known = source.and_then(|a| self.mints.get(a)).map(String::as_str);
                let fallback = fallback_account
                    .as_deref()
                    .and_then(|name| view.account(name));
                // The fallback in a checked transfer is itself a signed mint.
                // Disagreement means there is no safe token identity to pass on.
                match (known, fallback) {
                    (Some(a), Some(b)) if a != b => None,
                    _ => known.or(fallback).map(str::to_owned),
                }
            }
            Token::Null => None,
        }
    }

    fn port(&self, view: &View<'_>, port: &Port, input: bool) -> Activation {
        let Some((name, address)) = view.port_account(port) else {
            return Activation::Unresolved(None);
        };
        let mut amount = view.amount(&port.amount);
        // Missing figures pin the instruction even when a predicate is
        // false. The SDK has no decryption context for confidential legs.
        if (amount.is_none() && !matches!(port.amount, Amount::Balance))
            || port.value_kind == ValueKind::Confidential
        {
            return Activation::Unresolved(Some(address.to_owned()));
        }
        let mint = self.mint(view, address, port.token.as_ref());
        let mut unknown = false;
        for predicate in &port.active_when {
            let test = match predicate {
                Predicate::Created(_) if self.created.contains_key(address) => Some(true),
                Predicate::Created(_) if self.uncertain.contains(address) => None,
                Predicate::Created(_) => Some(false),
                Predicate::Mint { mint: expected, .. } => mint.as_ref().map(|m| m == expected),
            };
            match test {
                Some(false) => return Activation::Inactive,
                None => unknown = true,
                Some(true) => {}
            }
        }
        if unknown || (mint.is_none() && matches!(port.token, Some(Token::Mint { .. }))) {
            return Activation::Unresolved(Some(address.to_owned()));
        }
        if !view
            .rendered
            .hints
            .accounts
            .iter()
            .any(|a| a.name == name && a.field_index.is_some())
        {
            return Activation::Unresolved(Some(address.to_owned()));
        }
        let marker = matches!(port.amount, Amount::Literal { value: 0 })
            && matches!(port.token, Some(Token::Null) | None);
        let argument = match &port.amount {
            Amount::Argument { argument } => {
                let (root, member) = argument
                    .split_once('.')
                    .map_or((argument.as_str(), None), |(root, m)| (root, Some(m)));
                // A skipped or nested argument may decode successfully without
                // ever appearing in the review. Do not fold its value away.
                let visible = view.rendered.hints.amounts.iter().any(|a| {
                    a.argument == root && a.member.as_deref() == member && a.field_index.is_some()
                });
                if !visible {
                    return Activation::Unresolved(Some(address.to_owned()));
                }
                Some(argument.clone())
            }
            _ => None,
        };
        if input && amount.is_none() {
            if let Some(mint) = &mint {
                amount = self
                    .known
                    .get(&Domain {
                        account: address.to_owned(),
                        kind: port.value_kind,
                        mint: mint.clone(),
                    })
                    .copied();
            }
        }
        let display_amount = render::amount(
            view,
            argument.as_deref(),
            amount,
            port.value_kind,
            mint.as_deref(),
        );
        Activation::Active(Leg {
            account_name: name.to_owned(),
            mint_account_name: match &port.token {
                Some(Token::Mint {
                    fallback_account, ..
                }) => fallback_account.clone(),
                _ => None,
            },
            argument,
            value: ValueFlowPort {
                account: address.to_owned(),
                value_kind: port.value_kind,
                mint,
                amount,
                display_amount,
                is_creation: marker,
            },
        })
    }

    fn forget(&mut self, address: &str) {
        self.known.retain(|d, _| d.account != address);
        self.empty_native.remove(address);
        self.empty_tokens.remove(address);
    }

    fn resets(
        &mut self,
        view: &View<'_>,
        index: usize,
        resets: &[Reset],
    ) -> Result<(), RenderFailure> {
        // Evaluate preconditions against the old state. Then forget *all*
        // domains affected by writes before installing any new ones.
        let mut pending = BTreeMap::new();
        for r in resets {
            let Some(address) = view.account(&r.account) else {
                continue;
            };
            if r.value_kind == ValueKind::Native
                && !r.require_native_pre_balance_zero
                && (self.mints.contains_key(address)
                    || view
                        .decoded
                        .node
                        .flow
                        .as_ref()
                        .and_then(|f| f.mint_association.as_ref())
                        .is_some_and(|m| view.account(&m.account) == Some(address)))
            {
                continue;
            }
            let mint = match r.value_kind {
                ValueKind::Native => WSOL.to_owned(),
                _ => match self.mint(view, address, r.token.as_ref()) {
                    Some(m) => m,
                    None => continue,
                },
            };
            let d = Domain {
                account: address.to_owned(),
                kind: r.value_kind,
                mint,
            };
            if (r.require_pre_balance_zero && !self.empty_tokens.contains(address))
                || (r.require_native_pre_balance_zero && !self.empty_native.contains(address))
                || (r.value_kind == ValueKind::SplToken
                    && self
                        .mints
                        .get(address)
                        .is_some_and(|known| *known != d.mint))
            {
                continue;
            }
            let value = match &r.reset_value {
                Some(v) if r.reset_scope.is_none() => match view.amount(v) {
                    Some(value) => value,
                    None => continue,
                },
                _ => 0,
            };
            if pending.insert(d, (value, r.reset_scope.clone())).is_some() {
                return Err(invalid("duplicate reset for a balance domain"));
            }
        }
        for account in view.input.accounts.iter().filter(|a| a.is_writable) {
            self.forget(account.pubkey);
        }
        for r in resets {
            if let Some(address) = view.account(&r.account) {
                self.forget(address);
            }
        }
        for (domain, (amount, scope)) in pending {
            if scope.is_none() {
                self.known.insert(domain.clone(), amount);
            }
            if amount == 0 {
                self.safe.push(Safe {
                    domain,
                    declarer: index,
                    scope,
                });
            }
        }
        Ok(())
    }
}

enum Activation {
    Active(Leg),
    Inactive,
    Unresolved(Option<String>),
}

pub(super) fn annotate(
    views: &[View<'_>],
    options: &PreviewOptions,
) -> Result<(Vec<Item>, State), RenderFailure> {
    let mut state = State::seed(options);
    let mut items = Vec::with_capacity(views.len());
    for (i, view) in views.iter().enumerate() {
        let node = view.decoded.node;
        let mut item = Item {
            members: vec![i],
            ..Item::default()
        };
        // Never fold a security warning away. A missing ticker alone doesn't
        // change a transfer's raw amount or its exact mint identity.
        item.pinned = view.rendered.diagnostics.iter().any(|d| {
            d.severity == crate::DiagnosticSeverity::Warning
                && !matches!(
                    d.code.as_str(),
                    "token_metadata_not_found" | "idl_digest_unpinned"
                )
        });
        let Some(flow) = node.flow.as_deref() else {
            state.resets(view, i, &[])?;
            items.push(item);
            continue;
        };
        // A gross transfer is never an exact or lower-bound recipient
        // amount. Even a custom descriptor must not relay it as one.
        if view.input.program_id == extensions::PROGRAM
            && matches!(view.input.instruction_data, [12, ..] | [26, 1, ..])
        {
            item.pinned = true;
            state.resets(view, i, &[])?;
            items.push(item);
            continue;
        }
        // Closing a WSOL account returns its entire lamport balance, including
        // unsynced SOL. An idempotent create alone proves neither balance was
        // empty. Require independent evidence for both before reducing a close.
        if view.input.program_id == extensions::ORIGINAL_PROGRAM
            && matches!(view.input.instruction_data, [9, ..])
        {
            if let Some(address) = view.account("account") {
                if state.mints.get(address).is_some_and(|mint| mint == WSOL) {
                    let proven_empty = |kind| {
                        state.safe.iter().any(|s| {
                            s.scope.is_none()
                                && s.domain.account == address
                                && s.domain.kind == kind
                                && s.domain.mint == WSOL
                                && Some(&s.declarer) == state.created.get(address)
                        })
                    };
                    item.pinned |=
                        !proven_empty(ValueKind::Native) || !proven_empty(ValueKind::SplToken);
                }
            }
        }
        let mut uncertain = Vec::new();
        for (input, ports) in [(true, &flow.inputs), (false, &flow.outputs)] {
            for port in ports {
                match state.port(view, port, input) {
                    Activation::Active(leg) => {
                        if !leg.value.is_creation && leg.value.mint.is_none() {
                            item.pinned = true;
                            if leg.value.amount == Some(0) {
                                uncertain.push(leg.value.account.clone());
                            }
                        }
                        if input {
                            item.inputs.push(leg)
                        } else {
                            item.outputs.push(leg)
                        }
                    }
                    Activation::Inactive => item.excluded = true,
                    Activation::Unresolved(address) => {
                        item.excluded = true;
                        item.pinned = true;
                        uncertain.extend(address);
                    }
                }
            }
        }
        for leg in &item.outputs {
            if leg.value.is_creation {
                state.created.entry(leg.value.account.clone()).or_insert(i);
            }
        }
        state.uncertain.extend(uncertain);
        state.resets(view, i, &flow.account_resets)?;
        if let Some(m) = &flow.mint_association {
            match (view.account(&m.account), view.account(&m.mint)) {
                (Some(a), Some(mint)) => bind(&mut state.mints, a, mint, "mint")?,
                _ => item.pinned = true,
            }
        }
        if let Some(o) = &flow.owner_association {
            match (view.account(&o.account), view.address(&o.owner)) {
                (Some(a), Some(owner)) => bind(&mut state.owners, a, owner, "owner")?,
                _ => item.pinned = true,
            }
        }
        items.push(item);
    }
    Ok((items, state))
}
