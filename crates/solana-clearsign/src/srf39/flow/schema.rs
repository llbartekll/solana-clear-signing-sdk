//! The sRFC 41 v2 payload is opaque to Codama. Validate its references after
//! inlining defined types, before an instruction can influence another one.
use serde::de::Error;
use serde::Deserialize;
use serde::Deserializer;
use serde_json::Value;

use super::super::model::InstructionNode;
use super::super::model::NumberDisplayNode;
use super::super::model::RootNode;
use super::super::model::TypeNode;
use super::super::Srf39IdlError;
use super::ValueKind;

pub(crate) fn plugins<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Box<Flow>>, D::Error> {
    let mut flow = None;
    for mut plugin in Vec::<Value>::deserialize(d)? {
        if plugin["name"] != "srfc41.valueFlow" {
            continue;
        }
        if plugin["kind"] != "pluginNode" || flow.is_some() {
            return Err(D::Error::custom(
                "invalid or duplicate srfc41.valueFlow plugin",
            ));
        }
        let payload = plugin
            .get_mut("payload")
            .ok_or_else(|| D::Error::custom("missing srfc41.valueFlow payload"))?;
        flow = Some(serde_json::from_value(payload.take()).map_err(D::Error::custom)?);
    }
    Ok(flow)
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Flow {
    version: u8,
    pub inputs: Vec<Port>,
    pub outputs: Vec<Port>,
    #[serde(default)]
    pub account_resets: Vec<Reset>,
    pub mint_association: Option<MintAssociation>,
    pub owner_association: Option<OwnerAssociation>,
    pub hide_conditions: Option<Hide>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Port {
    kind: String,
    pub value_kind: ValueKind,
    pub account: Account,
    pub optional_account_strategy: Option<Strategy>,
    pub amount: Amount,
    pub token: Option<Token>,
    #[serde(default)]
    pub active_when: Vec<Predicate>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
pub(crate) enum Account {
    One(String),
    Candidates(Vec<String>),
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Strategy {
    ProgramId,
    Omitted,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "kind", deny_unknown_fields)]
pub(crate) enum Amount {
    #[serde(rename = "argumentAmountNode")]
    Argument { argument: String },
    #[serde(rename = "balanceAmountNode")]
    Balance,
    #[serde(rename = "literalAmountNode")]
    Literal { value: u64 },
    #[serde(rename = "confidentialAmountNode")]
    Confidential { argument: String },
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "kind", deny_unknown_fields)]
pub(crate) enum Token {
    #[serde(rename = "fixedTokenNode")]
    Fixed { symbol: String },
    #[serde(rename = "accountMintTokenNode", rename_all = "camelCase")]
    Mint {
        account: Option<String>,
        fallback_account: Option<String>,
    },
    #[serde(rename = "nullTokenNode")]
    Null,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub(crate) enum Predicate {
    Created(Created),
    Mint { kind: String, mint: String },
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) enum Created {
    #[serde(rename = "createdInTransaction")]
    InTransaction,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Reset {
    kind: String,
    pub account: String,
    pub value_kind: ValueKind,
    pub token: Option<Token>,
    #[serde(default)]
    pub require_pre_balance_zero: bool,
    #[serde(default)]
    pub require_native_pre_balance_zero: bool,
    pub reset_value: Option<Amount>,
    pub reset_scope: Option<Scope>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Scope {
    kind: String,
    pub program_id: String,
    pub instructions: Option<Vec<String>>,
    pub witness: Option<Witness>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Witness {
    pub reset_account: String,
    pub consumer_account: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct MintAssociation {
    kind: String,
    pub account: String,
    pub mint: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct OwnerAssociation {
    kind: String,
    pub account: String,
    pub owner: Reference,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "kind", deny_unknown_fields)]
pub(crate) enum Reference {
    #[serde(rename = "accountRefNode")]
    Account { name: String },
    #[serde(rename = "argumentRefNode")]
    Argument { path: String },
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Hide {
    kind: String,
    rules: Option<Vec<Rule>>,
    rule_sets: Option<Vec<Vec<Rule>>>,
}

impl Hide {
    pub fn sets(&self) -> impl Iterator<Item = &Vec<Rule>> {
        self.rules.iter().chain(self.rule_sets.iter().flatten())
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Rule {
    kind: Option<String>,
    pub target: Reference,
    pub condition: Condition,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Condition {
    CreatedInTransaction,
    IsSigner,
    IsAnotherSigner,
    AccountUsedElsewhere,
    AccountEffectsDisplayedElsewhere,
}

fn leaf<'a>(ix: &'a InstructionNode, path: &str) -> Option<&'a TypeNode> {
    let mut parts = path.split('.');
    let name = parts.next()?;
    let mut ty = &ix.arguments.iter().find(|a| a.name == name)?.ty;
    loop {
        ty = match ty {
            TypeNode::Option { item, .. } | TypeNode::ZeroableOption { item } => item,
            TypeNode::SizePrefix { ty, .. } | TypeNode::FixedSize { ty, .. } => ty,
            TypeNode::Struct { fields } => {
                let name = parts.next()?;
                &fields.iter().find(|f| f.name == name)?.ty
            }
            _ => return parts.next().is_none().then_some(ty),
        };
    }
}

pub(super) fn key(value: &str) -> bool {
    bs58::decode(value).onto(&mut [0u8; 32]) == Ok(32)
}

impl Flow {
    pub(crate) fn validate(
        &self,
        root: &RootNode,
        ix: &InstructionNode,
        path: &str,
    ) -> Result<(), Srf39IdlError> {
        let invalid = |reason: &str| Srf39IdlError::InvalidSchema {
            detail: format!("{path}.plugins (srfc41.valueFlow): {reason}"),
        };
        let account = |name: &str| ix.accounts.iter().find(|a| a.name == name);
        let reference = |r: &Reference| match r {
            Reference::Account { name } => account(name).is_some(),
            Reference::Argument { path } => matches!(leaf(ix, path), Some(TypeNode::PublicKey)),
        };
        let token = |t: &Token| match t {
            Token::Fixed { symbol } => symbol == "native" || key(symbol),
            Token::Mint {
                account: source,
                fallback_account,
            } => source
                .iter()
                .chain(fallback_account)
                .all(|n| account(n).is_some()),
            Token::Null => true,
        };
        if self.version != 2 {
            return Err(invalid("unsupported version"));
        }
        if !(self.inputs.is_empty() && self.outputs.is_empty())
            && ix
                .display
                .as_ref()
                .and_then(|d| d.intent.as_deref())
                .is_none_or(|s| s.trim().is_empty())
        {
            return Err(invalid("ports require a non-empty display intent"));
        }
        for p in self.inputs.iter().chain(&self.outputs) {
            let valid_account = match &p.account {
                Account::One(n) => account(n).is_some() && p.optional_account_strategy.is_none(),
                Account::Candidates(names) => names.split_last().is_some_and(|(last, others)| {
                    account(last).is_some_and(|a| !a.is_optional)
                        && others
                            .iter()
                            .all(|n| account(n).is_some_and(|a| a.is_optional))
                }),
            };
            if p.kind != "valueFlowPortNode" || !valid_account {
                return Err(invalid("invalid port or account candidates"));
            }
            match &p.amount {
                Amount::Argument { argument } | Amount::Confidential { argument } => {
                    if !matches!(
                        leaf(ix, argument),
                        Some(TypeNode::Number {
                            display: Some(NumberDisplayNode::Amount { .. }),
                            ..
                        })
                    ) {
                        return Err(invalid(&format!(
                            "'{argument}' is not a displayable integer amount"
                        )));
                    }
                }
                Amount::Literal { value: 0 } | Amount::Balance => {}
                Amount::Literal { .. } => return Err(invalid("nonzero literal port amount")),
            }
            if p.token.as_ref().is_some_and(|t| !token(t))
                || (p.value_kind == ValueKind::Native
                    && !matches!(&p.token, Some(Token::Fixed {symbol}) if symbol == "native"))
            {
                return Err(invalid("invalid port token"));
            }
            for predicate in &p.active_when {
                if let Predicate::Mint { kind, mint } = predicate {
                    if kind != "mintPredicate" || !key(mint) {
                        return Err(invalid("invalid mint predicate"));
                    }
                }
            }
        }
        if let Some(m) = &self.mint_association {
            if m.kind != "mintAssociationNode"
                || account(&m.account).is_none()
                || account(&m.mint).is_none()
            {
                return Err(invalid("invalid mint association"));
            }
        }
        if let Some(o) = &self.owner_association {
            if o.kind != "ownerAssociationNode"
                || account(&o.account).is_none()
                || !reference(&o.owner)
            {
                return Err(invalid("invalid owner association"));
            }
        }
        if let Some(h) = &self.hide_conditions {
            if h.kind != "hideConditionsNode"
                || h.rules.is_some() == h.rule_sets.is_some()
                || h.sets().next().is_none()
                || h.sets().any(|set| {
                    set.is_empty()
                        || set.iter().any(|r| {
                            r.kind
                                .as_deref()
                                .is_some_and(|k| k != "hideConditionRuleNode")
                                || !reference(&r.target)
                        })
                })
            {
                return Err(invalid("invalid hide rule set or target"));
            }
        }
        for reset in &self.account_resets {
            let valid_domain = match reset.value_kind {
                ValueKind::Native => reset.token.is_none() && !reset.require_pre_balance_zero,
                ValueKind::SplToken => {
                    !reset.require_native_pre_balance_zero
                        && reset
                            .token
                            .as_ref()
                            .is_some_and(|t| token(t) && !matches!(t, Token::Null))
                }
                ValueKind::Confidential => false,
            };
            if reset.kind != "accountResetNode"
                || account(&reset.account).is_none()
                || !valid_domain
            {
                return Err(invalid("invalid reset domain or account"));
            }
            if let Some(amount) = &reset.reset_value {
                match amount {
                    Amount::Argument { argument }
                        if matches!(leaf(ix, argument), Some(TypeNode::Number { .. })) => {}
                    Amount::Literal { .. } => {}
                    _ => return Err(invalid("invalid reset amount")),
                }
            }
            if let Some(s) = &reset.reset_scope {
                if s.kind != "programInstructionScope"
                    || !key(&s.program_id)
                    || s.witness.as_ref().is_some_and(|w| {
                        account(&w.reset_account).is_none() || w.consumer_account.is_empty()
                    })
                {
                    return Err(invalid("invalid reset scope or witness"));
                }
                if let Some(names) = &s.instructions {
                    let target = root.programs().find(|p| p.public_key == s.program_id);
                    if names.is_empty()
                        || names.iter().any(|name| {
                            name.is_empty()
                                || target.is_some_and(|p| {
                                    !p.instructions.iter().any(|i| {
                                        i.name == *name
                                            && s.witness.as_ref().is_none_or(|w| {
                                                i.accounts
                                                    .iter()
                                                    .any(|a| a.name == w.consumer_account)
                                            })
                                    })
                                })
                        })
                    {
                        return Err(invalid("invalid reset consumer"));
                    }
                }
            }
        }
        Ok(())
    }
}
