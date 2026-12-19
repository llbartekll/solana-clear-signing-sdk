use std::collections::{HashMap, HashSet};

use serde::Deserialize;
use serde_json::Value;

use super::Srf39IdlError;

// A host-side resource limit, not a Codama schema rule. Count containers as
// well as leaves so nested arrays of zero-byte values cannot amplify work.
const MAX_DECODED_VALUES: usize = 65_536;

/// Deepest type tree accepted once links are followed. Loading, decoding and
/// formatting recurse per level, and hosts may run on 512 KB stacks.
const MAX_TYPE_DEPTH: usize = 32;

/// Total JSON bytes of defined types that links may copy while inlining one
/// document. Bounds the expansion before the decoded-value limit can run.
const MAX_INLINED_BYTES: usize = 16 * 1024 * 1024;

/// Struct field names are repeated per decoded value, so names longer than
/// this count as additional values.
const FIELD_NAME_BYTES_PER_VALUE: usize = 64;

const SUPPORTED_KINDS: &[&str] = &[
    "accountFieldValueNode",
    "accountLinkNode",
    "accountNode",
    "amountNumberDisplayNode",
    "argumentValueNode",
    "arrayTypeNode",
    "booleanTypeNode",
    "dateTimeNumberDisplayNode",
    "definedTypeLinkNode",
    "definedTypeNode",
    "durationNumberDisplayNode",
    "enumEmptyVariantTypeNode",
    "enumTypeNode",
    "enumVariantDisplayNode",
    "fieldDiscriminatorNode",
    "fixedCountNode",
    "fixedSizeTypeNode",
    "identityValueNode",
    "injectedValueNode",
    "instructionAccountDisplayNode",
    "instructionAccountNode",
    "instructionArgumentNode",
    "instructionDisplayNode",
    "instructionNode",
    "instructionRemainingAccountsNode",
    "numberTypeNode",
    "numberValueNode",
    "optionTypeNode",
    "pluginNode",
    "programLinkNode",
    "programNode",
    "providedNode",
    "publicKeyTypeNode",
    "rootNode",
    "sizeDiscriminatorNode",
    "sizePrefixTypeNode",
    "stringTypeNode",
    "stringValueNode",
    "structFieldDisplayNode",
    "structFieldTypeNode",
    "zeroableOptionTypeNode",
    "structTypeNode",
];

/// `(enclosing node kind, key)` pairs whose subtree the reference display
/// runtime never consults (PDA derivation, program errors, client-side account
/// defaults, account-size deltas). The engine keeps these opaque, so any node kind may appear there.
const INERT_POSITIONS: &[(&str, &str)] = &[
    ("programNode", "errors"),
    ("programNode", "pdas"),
    ("accountNode", "pda"),
    ("instructionAccountNode", "defaultValue"),
    ("instructionNode", "byteDeltas"),
    ("instructionNode", "extraArguments"),
    ("instructionArgumentNode", "defaultValue"),
    ("pluginNode", "payload"),
];

#[derive(Debug, Clone)]
pub struct LoadedSrf39Idl {
    pub(crate) root: RootNode,
}

impl LoadedSrf39Idl {
    pub fn from_json(json: &str) -> Result<Self, Srf39IdlError> {
        let value: Value =
            serde_json::from_str(json).map_err(|error| Srf39IdlError::InvalidJson {
                detail: error.to_string(),
            })?;
        validate_known_kinds(&value, "$")?;
        let type_sizes = defined_type_sizes(&value);
        let mut root: RootNode =
            serde_json::from_value(value).map_err(|error| Srf39IdlError::InvalidSchema {
                detail: error.to_string(),
            })?;
        check_links(&root)?;
        validate_definitions(&root)?;
        resolve_links(&mut root, &type_sizes)?;
        validate_root(&root)?;
        Ok(Self { root })
    }

    pub(crate) fn primary_program(&self) -> &ProgramNode {
        &self.root.program
    }

    pub(crate) fn additional_programs(&self) -> &[ProgramNode] {
        &self.root.additional_programs
    }

    pub(crate) fn program_by_address(&self, address: &str) -> Option<&ProgramNode> {
        self.root
            .programs()
            .find(|program| program.public_key == address)
    }
}

impl RootNode {
    /// The primary program followed by the additional programs.
    pub(crate) fn programs(&self) -> impl Iterator<Item = &ProgramNode> {
        std::iter::once(&self.program).chain(self.additional_programs.iter())
    }

    /// Link targets are addressed by program *name*, as in the reference
    /// `LinkableDictionary`.
    pub(crate) fn program_by_name(&self, name: &str) -> Option<&ProgramNode> {
        self.programs().find(|program| program.name == name)
    }

    /// The program and `accountNode` an account link names; `scope` is the
    /// program the link appears in.
    pub(crate) fn linked_account<'a>(
        &'a self,
        scope: &'a ProgramNode,
        link: &AccountLinkNode,
    ) -> Option<(&'a ProgramNode, &'a AccountNode)> {
        let program = match &link.program {
            Some(program) => self.program_by_name(&program.name)?,
            None => scope,
        };
        let account = program
            .accounts
            .iter()
            .find(|account| account.name == link.name)?;
        Some((program, account))
    }

    fn defined_type(&self, program_name: &str, type_name: &str) -> Option<&DefinedTypeNode> {
        self.program_by_name(program_name)?
            .defined_types
            .iter()
            .find(|defined| defined.name == type_name)
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RootNode {
    pub kind: String,
    pub standard: String,
    pub version: String,
    pub program: ProgramNode,
    #[serde(default)]
    pub additional_programs: Vec<ProgramNode>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProgramNode {
    pub kind: String,
    pub name: String,
    pub public_key: String,
    #[serde(default)]
    pub accounts: Vec<AccountNode>,
    #[serde(default)]
    pub instructions: Vec<InstructionNode>,
    #[serde(default)]
    pub defined_types: Vec<DefinedTypeNode>,
    /// Kept as raw JSON: the display runtime never reads PDAs. Only an SDK
    /// token binding that asks for a PDA check parses the one it names.
    #[serde(default)]
    pub pdas: Vec<Value>,
}

/// A named reusable type. Links to it are inlined by [`resolve_links`] when
/// the IDL is loaded, so the renderer never sees a `definedTypeLinkNode`.
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct DefinedTypeNode {
    pub kind: String,
    pub name: String,
    #[serde(rename = "type")]
    pub ty: TypeNode,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct ProgramLinkNode {
    pub kind: String,
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct AccountNode {
    pub kind: String,
    pub name: String,
    pub data: TypeNode,
    #[serde(default)]
    pub discriminators: Vec<DiscriminatorNode>,
    /// Raw `pdaLinkNode`; see [`ProgramNode::pdas`].
    pub pda: Option<Value>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct InstructionNode {
    pub kind: String,
    pub name: String,
    #[serde(default)]
    pub accounts: Vec<InstructionAccountNode>,
    #[serde(default)]
    pub arguments: Vec<InstructionArgumentNode>,
    #[serde(default)]
    pub discriminators: Vec<DiscriminatorNode>,
    #[serde(default)]
    pub remaining_accounts: Vec<InstructionRemainingAccountsNode>,
    #[serde(default)]
    pub provides: Vec<ProvidedNode>,
    pub display: Option<InstructionDisplayNode>,
    #[serde(
        default,
        rename = "plugins",
        deserialize_with = "super::flow::schema::plugins"
    )]
    pub flow: Option<Box<super::flow::schema::Flow>>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct InstructionAccountNode {
    #[serde(default)]
    pub is_optional: bool,
    pub kind: String,
    pub name: String,
    pub account_link: Option<AccountLinkNode>,
    /// Client-side resolution hint (identity, PDA, constant address). The
    /// display never substitutes it for a missing meta, so it is kept opaque.
    #[allow(dead_code)]
    pub default_value: Option<Value>,
    pub display: Option<InstructionAccountDisplayNode>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct AccountLinkNode {
    pub kind: String,
    pub name: String,
    /// Names an additional program whose `accountNode` this link targets;
    /// absent means the surrounding program. A link that resolves to nothing
    /// simply never yields a value, as in the reference.
    pub program: Option<ProgramLinkNode>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct InstructionArgumentNode {
    pub kind: String,
    pub name: String,
    #[serde(rename = "type")]
    pub ty: TypeNode,
    #[serde(default, deserialize_with = "number_default")]
    pub default_value: Option<ValueNode>,
    pub display: Option<StructFieldDisplayNode>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct InstructionRemainingAccountsNode {
    pub kind: String,
    pub value: RemainingAccountsValueNode,
    pub is_signer: Option<SignerRule>,
    pub display: Option<InstructionAccountDisplayNode>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind")]
pub(crate) enum RemainingAccountsValueNode {
    #[serde(rename = "argumentValueNode")]
    Argument { name: String },
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub(crate) enum SignerRule {
    Boolean(bool),
    Named(String),
}

impl SignerRule {
    pub(crate) fn matches(&self, is_signer: bool) -> bool {
        match self {
            Self::Boolean(expected) => *expected == is_signer,
            Self::Named(value) => value == "either",
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind")]
pub(crate) enum TypeNode {
    #[serde(rename = "booleanTypeNode")]
    Boolean { size: Box<TypeNode> },
    #[serde(rename = "numberTypeNode")]
    Number {
        format: String,
        endian: Option<String>,
        display: Option<NumberDisplayNode>,
    },
    #[serde(rename = "optionTypeNode")]
    Option {
        item: Box<TypeNode>,
        prefix: Box<TypeNode>,
        #[serde(default)]
        fixed: bool,
    },
    #[serde(rename = "zeroableOptionTypeNode")]
    ZeroableOption { item: Box<TypeNode> },
    #[serde(rename = "publicKeyTypeNode")]
    PublicKey,
    #[serde(rename = "structTypeNode")]
    Struct {
        #[serde(default)]
        fields: Vec<StructFieldTypeNode>,
    },
    /// Present only between parsing and [`resolve_links`]; `program` names an
    /// additional program, otherwise the surrounding program is assumed.
    #[serde(rename = "definedTypeLinkNode")]
    DefinedTypeLink {
        name: String,
        program: Option<ProgramLinkNode>,
    },
    /// A scalar enum: the wire value is the variant index in `size`.
    #[serde(rename = "enumTypeNode")]
    Enum {
        size: Box<TypeNode>,
        #[serde(default)]
        variants: Vec<EnumVariantNode>,
    },
    /// Exactly `size` bytes of the inner type; only a UTF-8 string is accepted.
    #[serde(rename = "fixedSizeTypeNode")]
    FixedSize {
        size: usize,
        #[serde(rename = "type")]
        ty: Box<TypeNode>,
    },
    /// Variable-size on its own; accepted only inside `fixedSizeTypeNode`.
    #[serde(rename = "stringTypeNode")]
    String { encoding: String },
    /// A number `prefix` holding the byte length of the value that follows;
    /// only a UTF-8 string is accepted.
    #[serde(rename = "sizePrefixTypeNode")]
    SizePrefix {
        #[serde(rename = "type")]
        ty: Box<TypeNode>,
        prefix: Box<TypeNode>,
    },
    /// A fixed-count sequence of `item`.
    #[serde(rename = "arrayTypeNode")]
    Array {
        item: Box<TypeNode>,
        count: CountNode,
    },
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind")]
pub(crate) enum CountNode {
    #[serde(rename = "fixedCountNode")]
    Fixed { value: usize },
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct EnumVariantNode {
    pub kind: String,
    pub name: String,
    /// When present it must equal the variant's index; the pinned reference
    /// decoder addresses variants by position.
    pub discriminator: Option<u64>,
    pub display: Option<EnumVariantDisplayNode>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct EnumVariantDisplayNode {
    pub kind: String,
    pub label: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct StructFieldTypeNode {
    pub kind: String,
    pub name: String,
    #[serde(rename = "type")]
    pub ty: TypeNode,
    pub display: Option<StructFieldDisplayNode>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind")]
pub(crate) enum NumberDisplayNode {
    #[serde(rename = "amountNumberDisplayNode")]
    Amount {
        decimals: Option<ValueNode>,
        unit: Option<ValueNode>,
    },
    /// Ticks since the Unix epoch; `ticksPerSecond` defaults to `1`.
    #[serde(rename = "dateTimeNumberDisplayNode", rename_all = "camelCase")]
    DateTime {
        ticks_per_second: Option<serde_json::Number>,
    },
    /// Elapsed ticks; `ticksPerSecond` defaults to `1`.
    #[serde(rename = "durationNumberDisplayNode", rename_all = "camelCase")]
    Duration {
        ticks_per_second: Option<serde_json::Number>,
    },
}

/// The effective `ticksPerSecond` of a validated time display: absent means
/// the value already counts seconds.
pub(crate) fn ticks_per_second(number: Option<&serde_json::Number>) -> u32 {
    number
        .and_then(serde_json::Number::as_u64)
        .and_then(|value| u32::try_from(value).ok())
        .unwrap_or(1)
}

/// The engine accepts only an absent or positive-integer `ticksPerSecond`.
/// The reference also divides by fractions and renders raw for `<= 0`; that
/// corner is refused at load time rather than replicated.
fn validate_ticks_per_second(
    number: Option<&serde_json::Number>,
    path: &str,
    kind: &str,
) -> Result<(), Srf39IdlError> {
    let Some(number) = number else {
        return Ok(());
    };
    let valid = number
        .as_u64()
        .is_some_and(|value| value >= 1 && u32::try_from(value).is_ok());
    if valid {
        Ok(())
    } else {
        Err(Srf39IdlError::UnsupportedIdlNode {
            path: format!("{path}.display.ticksPerSecond"),
            kind: format!("{kind}(ticksPerSecond)"),
        })
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind")]
pub(crate) enum ValueNode {
    #[serde(rename = "argumentValueNode")]
    Argument { name: String },
    #[serde(rename = "identityValueNode")]
    Identity,
    #[serde(rename = "numberValueNode")]
    Number { number: u64 },
    #[serde(rename = "stringValueNode")]
    String { string: String },
    #[serde(rename = "injectedValueNode")]
    Injected {
        key: String,
        fallback: Option<Box<ValueNode>>,
    },
    #[serde(rename = "accountFieldValueNode")]
    AccountField { account: String, path: String },
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind")]
pub(crate) enum DiscriminatorNode {
    #[serde(rename = "fieldDiscriminatorNode")]
    Field {
        name: String,
        #[serde(default)]
        offset: usize,
    },
    #[serde(rename = "sizeDiscriminatorNode")]
    Size { size: usize },
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct ProvidedNode {
    pub kind: String,
    pub name: String,
    pub node: ValueNode,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct InstructionDisplayNode {
    pub kind: String,
    pub intent: Option<String>,
    pub interpolated_intent: Option<String>,
    /// SDK extension. Ignored by the pinned Codama renderer.
    #[serde(rename = "x-solana-clearsign")]
    pub metadata: Option<MetadataDisplay>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct MetadataDisplay {
    #[serde(default)]
    pub token_amounts: Vec<TokenAmountBinding>,
    #[serde(default)]
    pub warnings: Vec<WarningRule>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WarningRule {
    pub code: WarningCode,
    /// Two named accounts; the warning is dropped when both hold one address.
    pub unless_same: Option<[String; 2]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum WarningCode {
    TokenApproval,
    UnlimitedApproval,
    PossibleTransferFee,
    TransferHook,
    PermanentDelegate,
    TokenPaused,
    NonTransferable,
    InterestBearing,
    ScaledAmount,
    UnknownExtension,
    MintFrozen,
    TransferFee,
    InvalidMint,
    AuthorityChange,
    EntireBalance,
    RecipientNotAuthority,
    CpiGuardDisabled,
    PermissionedBurn,
    AdditionalTransferAccounts,
    TransferFeeMismatch,
    SelfTransfer,
    ZeroRecipientAmount,
    MissingRequiredAccount,
    MintStateMayChange,
    RecipientNotSigner,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TokenAmountBinding {
    pub amount: String,
    pub mint: TokenMintReference,
    /// Absent: the host's token metadata supplies the decimals.
    pub decimals: Option<TokenDecimalsReference>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "source", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum TokenMintReference {
    Argument {
        name: String,
    },
    Account {
        name: String,
    },
    /// The mint is a public-key field of the account bound to instruction
    /// account `account`, decoded with the layout `account_link` names.
    AccountField {
        account: String,
        #[serde(rename = "accountLink")]
        account_link: AccountLinkNode,
        path: String,
        pda: Option<PdaCheck>,
        /// Field values the account must hold before its mint is followed.
        #[serde(default)]
        expect: Vec<FieldExpectation>,
    },
}

/// A top-level field of a decoded account and the value it must hold.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FieldExpectation {
    pub path: String,
    pub value: ExpectedValue,
}

/// `true`/`false` for a boolean field, a non-negative integer for a number
/// field, a variant name for a scalar enum field.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub(crate) enum ExpectedValue {
    Boolean(bool),
    Number(u64),
    Variant(String),
}

/// Expectations per account source.
pub(crate) const MAX_FIELD_EXPECTATIONS: usize = 8;

/// Load-time check that every expectation names a top-level field whose type
/// can hold the expected value.
fn validate_expectations(layout: &TypeNode, expect: &[FieldExpectation]) -> Result<(), String> {
    if expect.len() > MAX_FIELD_EXPECTATIONS {
        return Err(format!(
            "at most {MAX_FIELD_EXPECTATIONS} expect entries are allowed per account"
        ));
    }
    let mut paths = HashSet::new();
    for expectation in expect {
        let name = &expectation.path;
        if !paths.insert(name) {
            return Err(format!("expect names field '{name}' more than once"));
        }
        let fits = match (top_level_field(layout, name), &expectation.value) {
            (Some(TypeNode::Boolean { .. }), ExpectedValue::Boolean(_)) => true,
            (Some(TypeNode::Number { format, .. }), ExpectedValue::Number(value)) => {
                match format.as_str() {
                    "u8" => u8::try_from(*value).is_ok(),
                    "u32" => u32::try_from(*value).is_ok(),
                    "u64" => true,
                    "i64" => i64::try_from(*value).is_ok(),
                    _ => false,
                }
            }
            (Some(TypeNode::Enum { variants, .. }), ExpectedValue::Variant(variant)) => {
                variants.iter().any(|candidate| candidate.name == *variant)
            }
            _ => false,
        };
        if !fits {
            return Err(format!(
                "expect '{name}' must name a top-level boolean, number or enum field and a value of that type"
            ));
        }
    }
    Ok(())
}

/// Whether a decoded account holds the expected value. `layout` is the struct
/// the account was decoded with.
pub(crate) fn expectation_holds(
    layout: &TypeNode,
    decoded: &super::decode::DecodedValue,
    expectation: &FieldExpectation,
) -> bool {
    use super::decode::DecodedValue;
    match (decoded.field(&expectation.path), &expectation.value) {
        (Some(DecodedValue::Boolean(actual)), ExpectedValue::Boolean(expected)) => {
            actual == expected
        }
        (Some(DecodedValue::Number(actual)), ExpectedValue::Number(expected)) => {
            actual.value == i128::from(*expected)
        }
        (Some(DecodedValue::Enum { index }), ExpectedValue::Variant(expected)) => {
            matches!(
                top_level_field(layout, &expectation.path),
                Some(TypeNode::Enum { variants, .. })
                    if variants.get(*index).is_some_and(|variant| variant.name == *expected)
            )
        }
        _ => false,
    }
}

/// Requires the account's address to be the PDA its `accountNode` links to,
/// derived from the account's own fields and the bump stored in `bump`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PdaCheck {
    pub bump: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "source", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum TokenDecimalsReference {
    /// The argument that already scales the amount; the author states that the
    /// program rejects a value the mint contradicts.
    Argument { name: String },
    /// Read `path` from the mint account's bytes, decoded with `account_link`.
    /// `owners` defaults to the linked program.
    MintAccount {
        #[serde(rename = "accountLink")]
        account_link: AccountLinkNode,
        path: String,
        #[serde(default)]
        owners: Vec<String>,
        /// Field values the mint account must hold before its decimals count.
        #[serde(default)]
        expect: Vec<FieldExpectation>,
    },
}

/// Bindings per instruction that read an intermediate account. Each costs at
/// most two account requests.
pub(crate) const MAX_ACCOUNT_FIELD_BINDINGS: usize = 4;

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct InstructionAccountDisplayNode {
    pub kind: String,
    pub label: Option<String>,
    pub skip: Option<DisplaySkip>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StructFieldDisplayNode {
    pub kind: String,
    pub label: Option<String>,
    pub skip: Option<DisplaySkip>,
    #[serde(default)]
    pub flatten: bool,
    pub flatten_prefix: Option<String>,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
pub(crate) enum DisplaySkip {
    #[serde(rename = "always")]
    Always,
    #[serde(rename = "never")]
    Never,
    #[serde(rename = "whenInjected")]
    WhenInjected,
}

/// Walks the JSON tree outside [`INERT_POSITIONS`] and rejects any `kind`
/// outside the implemented set.
fn validate_known_kinds(value: &Value, path: &str) -> Result<(), Srf39IdlError> {
    match value {
        Value::Array(values) => {
            for (index, child) in values.iter().enumerate() {
                validate_known_kinds(child, &format!("{path}[{index}]"))?;
            }
        }
        Value::Object(object) => {
            let kind = object.get("kind").and_then(Value::as_str);
            if let Some(kind) = kind {
                if !SUPPORTED_KINDS.contains(&kind) {
                    return Err(Srf39IdlError::UnsupportedIdlNode {
                        path: path.to_string(),
                        kind: kind.to_string(),
                    });
                }
            }
            for (key, child) in object {
                if kind.is_some_and(|kind| INERT_POSITIONS.contains(&(kind, key.as_str()))) {
                    continue;
                }
                validate_known_kinds(child, &format!("{path}.{key}"))?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// JSON size of every defined type, keyed by `(program name, type name)`.
type TypeSizes = HashMap<(String, String), usize>;

fn defined_type_sizes(root: &Value) -> TypeSizes {
    let additional = root["additionalPrograms"].as_array().into_iter().flatten();
    let mut sizes = TypeSizes::new();
    for program in std::iter::once(&root["program"]).chain(additional) {
        let defined_types = program["definedTypes"].as_array().into_iter().flatten();
        for defined in defined_types {
            if let (Some(program), Some(name)) =
                (program["name"].as_str(), defined["name"].as_str())
            {
                sizes.insert(
                    (program.to_string(), name.to_string()),
                    defined["type"].to_string().len(),
                );
            }
        }
    }
    sizes
}

/// `(program, JSON path)` for the primary and every additional program.
fn programs_with_paths(root: &RootNode) -> Vec<(&ProgramNode, String)> {
    std::iter::once((&root.program, "$.program".to_string()))
        .chain(
            root.additional_programs
                .iter()
                .enumerate()
                .map(|(index, program)| (program, format!("$.additionalPrograms[{index}]"))),
        )
        .collect()
}

/// Names address nodes; the reference and this engine would pick different
/// winners for a repeated one.
fn ensure_unique<'a>(
    names: impl IntoIterator<Item = &'a str>,
    what: &str,
    path: &str,
) -> Result<(), Srf39IdlError> {
    let mut seen = HashSet::new();
    for (index, name) in names.into_iter().enumerate() {
        if !seen.insert(name) {
            return Err(Srf39IdlError::InvalidSchema {
                detail: format!("duplicate {what} name '{name}' at {path}[{index}]"),
            });
        }
    }
    Ok(())
}

/// Structural checks that must hold before links are followed: unique program
/// and defined-type names, and every `definedTypeLinkNode` naming an existing
/// program and type.
fn check_links(root: &RootNode) -> Result<(), Srf39IdlError> {
    let mut program_names = HashSet::new();
    for (program, path) in programs_with_paths(root) {
        ensure_kind(&program.kind, "programNode", &path)?;
        if !program_names.insert(program.name.as_str()) {
            return Err(Srf39IdlError::InvalidSchema {
                detail: format!("duplicate program name '{}' at {path}", program.name),
            });
        }
        let mut type_names = HashSet::new();
        for (index, defined) in program.defined_types.iter().enumerate() {
            let defined_path = format!("{path}.definedTypes[{index}]");
            ensure_kind(&defined.kind, "definedTypeNode", &defined_path)?;
            if !type_names.insert(defined.name.as_str()) {
                return Err(Srf39IdlError::InvalidSchema {
                    detail: format!(
                        "duplicate defined type name '{}' at {defined_path}",
                        defined.name
                    ),
                });
            }
            check_type_links(
                root,
                &program.name,
                &defined.ty,
                &format!("{defined_path}.type"),
            )?;
        }
        for (index, account) in program.accounts.iter().enumerate() {
            check_type_links(
                root,
                &program.name,
                &account.data,
                &format!("{path}.accounts[{index}].data"),
            )?;
        }
        for (index, instruction) in program.instructions.iter().enumerate() {
            for (argument_index, argument) in instruction.arguments.iter().enumerate() {
                check_type_links(
                    root,
                    &program.name,
                    &argument.ty,
                    &format!("{path}.instructions[{index}].arguments[{argument_index}].type"),
                )?;
            }
        }
    }
    Ok(())
}

fn check_type_links(
    root: &RootNode,
    scope: &str,
    node: &TypeNode,
    path: &str,
) -> Result<(), Srf39IdlError> {
    match node {
        TypeNode::Boolean { size } | TypeNode::Enum { size, .. } => {
            check_type_links(root, scope, size, &format!("{path}.size"))
        }
        TypeNode::FixedSize { ty, .. } => {
            check_type_links(root, scope, ty, &format!("{path}.type"))
        }
        TypeNode::SizePrefix { ty, prefix } => {
            check_type_links(root, scope, ty, &format!("{path}.type"))?;
            check_type_links(root, scope, prefix, &format!("{path}.prefix"))
        }
        TypeNode::Array { item, .. } => {
            check_type_links(root, scope, item, &format!("{path}.item"))
        }
        TypeNode::Number { .. } | TypeNode::PublicKey | TypeNode::String { .. } => Ok(()),
        TypeNode::ZeroableOption { item } => {
            check_type_links(root, scope, item, &format!("{path}.item"))
        }
        TypeNode::Option { item, prefix, .. } => {
            check_type_links(root, scope, item, &format!("{path}.item"))?;
            check_type_links(root, scope, prefix, &format!("{path}.prefix"))
        }
        TypeNode::Struct { fields } => {
            for (index, field) in fields.iter().enumerate() {
                check_type_links(
                    root,
                    scope,
                    &field.ty,
                    &format!("{path}.fields[{index}].type"),
                )?;
            }
            Ok(())
        }
        TypeNode::DefinedTypeLink { name, program } => {
            if let Some(link) = program {
                ensure_kind(&link.kind, "programLinkNode", &format!("{path}.program"))?;
            }
            let program_name = program.as_ref().map_or(scope, |link| link.name.as_str());
            if root.program_by_name(program_name).is_none() {
                return Err(Srf39IdlError::UnsupportedIdlNode {
                    path: format!("{path}.program"),
                    kind: "programLinkNode(unresolved)".to_string(),
                });
            }
            if root.defined_type(program_name, name).is_none() {
                return Err(Srf39IdlError::UnsupportedIdlNode {
                    path: path.to_string(),
                    kind: "definedTypeLinkNode(unresolved)".to_string(),
                });
            }
            Ok(())
        }
    }
}

/// Replaces every `definedTypeLinkNode` with a copy of its target, scoping
/// nested links to the target's own program (the reference rebases the owner
/// path the same way). Defined types are inlined first, each with itself on
/// the expansion stack, so a recursive type is reported at its own definition.
fn resolve_links(root: &mut RootNode, sizes: &TypeSizes) -> Result<(), Srf39IdlError> {
    let source = root.clone();
    let mut inliner = Inliner::new(&source, sizes);
    let mut programs: Vec<(&mut ProgramNode, String)> =
        vec![(&mut root.program, "$.program".to_string())];
    programs.extend(
        root.additional_programs
            .iter_mut()
            .enumerate()
            .map(|(index, program)| (program, format!("$.additionalPrograms[{index}]"))),
    );
    for (program, path) in programs {
        let scope = program.name.clone();
        for (index, defined) in program.defined_types.iter_mut().enumerate() {
            inliner.stack = vec![(scope.clone(), defined.name.clone())];
            defined.ty = inliner.inline(
                &scope,
                &defined.ty,
                &format!("{path}.definedTypes[{index}].type"),
                1,
            )?;
        }
        inliner.stack.clear();
        for (index, account) in program.accounts.iter_mut().enumerate() {
            account.data = inliner.inline(
                &scope,
                &account.data,
                &format!("{path}.accounts[{index}].data"),
                1,
            )?;
        }
        for (index, instruction) in program.instructions.iter_mut().enumerate() {
            for (argument_index, argument) in instruction.arguments.iter_mut().enumerate() {
                argument.ty = inliner.inline(
                    &scope,
                    &argument.ty,
                    &format!("{path}.instructions[{index}].arguments[{argument_index}].type"),
                    1,
                )?;
            }
        }
    }
    Ok(())
}

struct Inliner<'a> {
    targets: HashMap<(&'a str, &'a str), (&'a TypeNode, usize)>,
    stack: Vec<(String, String)>,
    remaining_bytes: usize,
}

impl<'a> Inliner<'a> {
    fn new(source: &'a RootNode, sizes: &TypeSizes) -> Self {
        let mut targets = HashMap::new();
        for program in source.programs() {
            for defined in &program.defined_types {
                let size = sizes
                    .get(&(program.name.clone(), defined.name.clone()))
                    .copied()
                    .unwrap_or(0);
                targets.insert(
                    (program.name.as_str(), defined.name.as_str()),
                    (&defined.ty, size),
                );
            }
        }
        Self {
            targets,
            stack: Vec::new(),
            remaining_bytes: MAX_INLINED_BYTES,
        }
    }

    fn inline(
        &mut self,
        scope: &str,
        node: &TypeNode,
        path: &str,
        depth: usize,
    ) -> Result<TypeNode, Srf39IdlError> {
        if depth > MAX_TYPE_DEPTH {
            return Err(Srf39IdlError::InvalidSchema {
                detail: format!("type nesting exceeds the SDK limit of {MAX_TYPE_DEPTH} at {path}"),
            });
        }
        let mut child = |node: &TypeNode, key: &str| {
            self.inline(scope, node, &format!("{path}.{key}"), depth + 1)
                .map(Box::new)
        };
        Ok(match node {
            TypeNode::Number { .. } | TypeNode::PublicKey | TypeNode::String { .. } => node.clone(),
            TypeNode::Boolean { size } => TypeNode::Boolean {
                size: child(size, "size")?,
            },
            TypeNode::FixedSize { size, ty } => TypeNode::FixedSize {
                size: *size,
                ty: child(ty, "type")?,
            },
            TypeNode::SizePrefix { ty, prefix } => TypeNode::SizePrefix {
                ty: child(ty, "type")?,
                prefix: child(prefix, "prefix")?,
            },
            TypeNode::Array { item, count } => TypeNode::Array {
                item: child(item, "item")?,
                count: count.clone(),
            },
            TypeNode::Enum { size, variants } => TypeNode::Enum {
                size: child(size, "size")?,
                variants: variants.clone(),
            },
            TypeNode::ZeroableOption { item } => TypeNode::ZeroableOption {
                item: child(item, "item")?,
            },
            TypeNode::Option {
                item,
                prefix,
                fixed,
            } => TypeNode::Option {
                item: child(item, "item")?,
                prefix: child(prefix, "prefix")?,
                fixed: *fixed,
            },
            TypeNode::Struct { fields } => {
                let mut inlined = Vec::with_capacity(fields.len());
                for (index, field) in fields.iter().enumerate() {
                    inlined.push(StructFieldTypeNode {
                        kind: field.kind.clone(),
                        name: field.name.clone(),
                        ty: *child(&field.ty, &format!("fields[{index}].type"))?,
                        display: field.display.clone(),
                    });
                }
                TypeNode::Struct { fields: inlined }
            }
            TypeNode::DefinedTypeLink { name, program } => {
                let program_name = program.as_ref().map_or(scope, |link| link.name.as_str());
                let key = (program_name.to_string(), name.clone());
                if self.stack.contains(&key) {
                    return Err(Srf39IdlError::UnsupportedIdlNode {
                        path: path.to_string(),
                        kind: "definedTypeLinkNode(cycle)".to_string(),
                    });
                }
                let Some((target, size)) =
                    self.targets.get(&(program_name, name.as_str())).copied()
                else {
                    return Err(Srf39IdlError::UnsupportedIdlNode {
                        path: path.to_string(),
                        kind: "definedTypeLinkNode(unresolved)".to_string(),
                    });
                };
                self.remaining_bytes = self.remaining_bytes.checked_sub(size).ok_or_else(|| {
                    Srf39IdlError::InvalidSchema {
                        detail: format!(
                            "defined type expansion exceeds the SDK limit of {MAX_INLINED_BYTES} bytes at {path}"
                        ),
                    }
                })?;
                self.stack.push(key);
                let inlined = self.inline(program_name, target, path, depth + 1)?;
                self.stack.pop();
                inlined
            }
        })
    }
}

/// Validates every defined type at its own location, before inlining copies it
/// to the places that link to it, so errors cite a path that exists.
fn validate_definitions(root: &RootNode) -> Result<(), Srf39IdlError> {
    for (program, path) in programs_with_paths(root) {
        for (index, defined) in program.defined_types.iter().enumerate() {
            validate_type_tree(
                &defined.ty,
                &format!("{path}.definedTypes[{index}].type"),
                true,
            )?;
        }
    }
    Ok(())
}

fn validate_root(root: &RootNode) -> Result<(), Srf39IdlError> {
    if root.kind != "rootNode" || root.standard != "codama" {
        return Err(Srf39IdlError::InvalidRoot {
            detail: "expected an sRFC 39 rootNode".to_string(),
        });
    }
    let major = root.version.split('.').next();
    if major != Some("1") {
        return Err(Srf39IdlError::InvalidRoot {
            detail: format!("unsupported sRFC 39 IDL version '{}'", root.version),
        });
    }

    for (program, path) in programs_with_paths(root) {
        validate_program(root, program, &path)?;
    }
    Ok(())
}

fn validate_program(
    root: &RootNode,
    program: &ProgramNode,
    path: &str,
) -> Result<(), Srf39IdlError> {
    ensure_kind(&program.kind, "programNode", path)?;
    ensure_unique(
        program.accounts.iter().map(|account| account.name.as_str()),
        "account",
        &format!("{path}.accounts"),
    )?;
    for (index, defined) in program.defined_types.iter().enumerate() {
        validate_type(&defined.ty, &format!("{path}.definedTypes[{index}].type"))?;
    }
    for (index, account) in program.accounts.iter().enumerate() {
        let account_path = format!("{path}.accounts[{index}]");
        ensure_kind(&account.kind, "accountNode", &account_path)?;
        validate_type(&account.data, &format!("{account_path}.data"))?;
        for (discriminator_index, discriminator) in account.discriminators.iter().enumerate() {
            let discriminator_path =
                format!("{account_path}.discriminators[{discriminator_index}]");
            if matches!(discriminator, DiscriminatorNode::Field { .. }) {
                return Err(Srf39IdlError::UnsupportedIdlNode {
                    path: discriminator_path,
                    kind: "fieldDiscriminatorNode(account)".to_string(),
                });
            }
        }
    }
    for (index, instruction) in program.instructions.iter().enumerate() {
        validate_instruction(
            root,
            program,
            instruction,
            &format!("{path}.instructions[{index}]"),
        )?;
    }
    Ok(())
}

fn validate_instruction(
    root: &RootNode,
    program: &ProgramNode,
    instruction: &InstructionNode,
    path: &str,
) -> Result<(), Srf39IdlError> {
    ensure_kind(&instruction.kind, "instructionNode", path)?;
    if let Some(flow) = &instruction.flow {
        flow.validate(root, instruction, path)?;
    }
    ensure_unique(
        instruction.accounts.iter().map(|node| node.name.as_str()),
        "instruction account",
        &format!("{path}.accounts"),
    )?;
    ensure_unique(
        instruction.arguments.iter().map(|node| node.name.as_str()),
        "argument",
        &format!("{path}.arguments"),
    )?;
    if let Some(display) = &instruction.display {
        ensure_kind(
            &display.kind,
            "instructionDisplayNode",
            &format!("{path}.display"),
        )?;
        if let Some(metadata) = &display.metadata {
            validate_token_amounts(root, program, instruction, metadata, path)?;
        }
    }
    for (index, account) in instruction.accounts.iter().enumerate() {
        let account_path = format!("{path}.accounts[{index}]");
        ensure_kind(&account.kind, "instructionAccountNode", &account_path)?;
        if let Some(link) = &account.account_link {
            ensure_kind(
                &link.kind,
                "accountLinkNode",
                &format!("{account_path}.accountLink"),
            )?;
            if let Some(program) = &link.program {
                ensure_kind(
                    &program.kind,
                    "programLinkNode",
                    &format!("{account_path}.accountLink.program"),
                )?;
            }
        }
        if let Some(display) = &account.display {
            ensure_kind(
                &display.kind,
                "instructionAccountDisplayNode",
                &format!("{account_path}.display"),
            )?;
        }
    }
    let mut decoded_values = 0usize;
    for (index, argument) in instruction.arguments.iter().enumerate() {
        let argument_path = format!("{path}.arguments[{index}]");
        ensure_kind(&argument.kind, "instructionArgumentNode", &argument_path)?;
        // A terminal UTF-8 argument consumes the remaining instruction data (Memo).
        let count = match &argument.ty {
            TypeNode::String { encoding }
                if encoding == "utf8" && index + 1 == instruction.arguments.len() =>
            {
                1
            }
            ty => validate_type(ty, &format!("{argument_path}.type"))?,
        };
        decoded_values = check_decoded_values(
            decoded_values.checked_add(count),
            &format!("{path}.arguments"),
        )?;
        if let Some(display) = &argument.display {
            validate_field_display(
                display,
                &format!("{argument_path}.display"),
                &argument.ty,
                false,
            )?;
        }
    }
    for (index, discriminator) in instruction.discriminators.iter().enumerate() {
        let discriminator_path = format!("{path}.discriminators[{index}]");
        match discriminator {
            DiscriminatorNode::Field { name, .. } => {
                let Some((argument_index, argument)) = instruction
                    .arguments
                    .iter()
                    .enumerate()
                    .find(|(_, argument)| argument.name == *name)
                else {
                    return Err(Srf39IdlError::InvalidSchema {
                        detail: format!(
                            "field discriminator at {discriminator_path} references missing argument '{name}'"
                        ),
                    });
                };
                let Some(ValueNode::Number { number }) = argument.default_value.as_ref() else {
                    return Err(Srf39IdlError::InvalidSchema {
                        detail: format!(
                            "field discriminator at {discriminator_path} requires a numeric default value"
                        ),
                    });
                };
                let TypeNode::Number { format, .. } = &argument.ty else {
                    return Err(Srf39IdlError::UnsupportedIdlNode {
                        path: discriminator_path,
                        kind: "fieldDiscriminatorNode(non-number argument)".to_string(),
                    });
                };
                let maximum = match format.as_str() {
                    "u8" => u64::from(u8::MAX),
                    "u16" => u64::from(u16::MAX),
                    "i8" => i8::MAX as u64,
                    "i16" => i16::MAX as u64,
                    "u32" => u64::from(u32::MAX),
                    "i64" => i64::MAX as u64,
                    _ => u64::MAX,
                };
                if *number > maximum {
                    return Err(Srf39IdlError::InvalidSchema {
                        detail: format!(
                            "discriminator default {number} does not fit {format} at {path}.arguments[{argument_index}].defaultValue"
                        ),
                    });
                }
            }
            DiscriminatorNode::Size { .. } => {}
        }
    }
    for (index, remaining) in instruction.remaining_accounts.iter().enumerate() {
        let remaining_path = format!("{path}.remainingAccounts[{index}]");
        ensure_kind(
            &remaining.kind,
            "instructionRemainingAccountsNode",
            &remaining_path,
        )?;
        match &remaining.value {
            RemainingAccountsValueNode::Argument { .. } => {}
        }
        if let Some(SignerRule::Named(value)) = &remaining.is_signer {
            if value != "either" {
                return Err(Srf39IdlError::InvalidSchema {
                    detail: format!(
                        "expected true, false, or 'either' at {remaining_path}.isSigner"
                    ),
                });
            }
        }
        if let Some(display) = &remaining.display {
            ensure_kind(
                &display.kind,
                "instructionAccountDisplayNode",
                &format!("{remaining_path}.display"),
            )?;
        }
    }
    for (index, provided) in instruction.provides.iter().enumerate() {
        ensure_kind(
            &provided.kind,
            "providedNode",
            &format!("{path}.provides[{index}]"),
        )?;
        if let ValueNode::Argument { name } = &provided.node {
            if !instruction.arguments.iter().any(|a| a.name == *name) {
                return Err(Srf39IdlError::InvalidSchema {
                    detail: format!("unknown provided argument at {path}"),
                });
            }
        }
        validate_value(&provided.node, &format!("{path}.provides[{index}].node"))?;
    }
    Ok(())
}

fn validate_token_amounts(
    root: &RootNode,
    program: &ProgramNode,
    instruction: &InstructionNode,
    metadata: &MetadataDisplay,
    path: &str,
) -> Result<(), Srf39IdlError> {
    let mut amounts = HashSet::new();
    let mut account_field_bindings = 0usize;
    for rule in &metadata.warnings {
        if let Some(names) = &rule.unless_same {
            if names
                .iter()
                .any(|name| !instruction.accounts.iter().any(|a| a.name == *name))
            {
                return Err(Srf39IdlError::InvalidSchema {
                    detail: format!("warning at {path} names an unknown account"),
                });
            }
        }
    }
    for binding in &metadata.token_amounts {
        let invalid = |reason: &str| {
            Srf39IdlError::InvalidSchema {
            detail: format!(
                "invalid or duplicate token amount binding for '{}' at {path}.display.x-solana-clearsign: {reason}",
                binding.amount
            ),
        }
        };
        let valid_amount = instruction.arguments.iter().any(|argument| {
            argument.name == binding.amount
                && matches!(
                    display_type(&argument.ty),
                    TypeNode::Number {
                        format,
                        display: Some(NumberDisplayNode::Amount { .. }),
                        ..
                    } if format == "u64" || format == "i64"
                )
        });
        if !valid_amount || !amounts.insert(&binding.amount) {
            return Err(invalid(
                "requires an amount u64/i64 and a public-key argument or named account",
            ));
        }
        if let Some(TokenDecimalsReference::Argument { name }) = &binding.decimals {
            let is_byte = instruction.arguments.iter().any(|a| {
                a.name == *name && matches!(&a.ty,TypeNode::Number{format,..} if format=="u8")
            });
            let uses_scale = instruction.arguments.iter().any(|a| {
                if a.name != binding.amount {
                    return false;
                }
                let TypeNode::Number {
                    display: Some(NumberDisplayNode::Amount {
                        decimals: Some(ValueNode::Injected { key, .. }), ..
                    }), ..
                } = display_type(&a.ty) else { return false };
                let mut providers = instruction.provides.iter().filter(|p| p.name == *key);
                matches!(providers.next().map(|p| &p.node), Some(ValueNode::Argument {name:n}) if n == name)
                    && providers.next().is_none()
            });
            if !is_byte
                || !uses_scale
                || !matches!(binding.mint, TokenMintReference::Account { .. })
            {
                return Err(invalid("argument must be the u8 provider scaling this amount with a named mint account"));
            }
        }
        let has_account = |name: &str| {
            instruction
                .accounts
                .iter()
                .any(|account| account.name == name)
        };
        match &binding.mint {
            TokenMintReference::Argument { name } => {
                let valid = instruction.arguments.iter().any(|argument| {
                    argument.name == *name
                        && matches!(display_type(&argument.ty), TypeNode::PublicKey)
                });
                if !valid {
                    return Err(invalid(
                        "requires an amount u64/i64 and a public-key argument or named account",
                    ));
                }
            }
            TokenMintReference::Account { name } => {
                if !has_account(name) {
                    return Err(invalid(
                        "requires an amount u64/i64 and a public-key argument or named account",
                    ));
                }
            }
            TokenMintReference::AccountField {
                account,
                account_link,
                path: field,
                pda,
                expect,
            } => {
                account_field_bindings += 1;
                if account_field_bindings > MAX_ACCOUNT_FIELD_BINDINGS {
                    return Err(invalid(&format!(
                        "at most {MAX_ACCOUNT_FIELD_BINDINGS} accountField bindings are allowed per instruction"
                    )));
                }
                if !has_account(account) {
                    return Err(invalid("the mint names an unknown instruction account"));
                }
                if binding.decimals.is_none() {
                    return Err(invalid("an accountField mint requires a decimals source"));
                }
                let (linked_program, layout) = resolve_binding_link(root, program, account_link)
                    .ok_or_else(|| invalid("the mint accountLink does not resolve"))?;
                if fixed_size(&layout.data).is_none() {
                    return Err(invalid("the mint account layout must have a fixed size"));
                }
                if !matches!(
                    top_level_field(&layout.data, field),
                    Some(TypeNode::PublicKey)
                ) {
                    return Err(invalid(
                        "the mint path must be a top-level public-key field",
                    ));
                }
                validate_expectations(&layout.data, expect).map_err(|reason| invalid(&reason))?;
                if let Some(check) = pda {
                    let seeds = super::pda::seeds(linked_program, layout)
                        .map_err(|reason| invalid(&reason))?;
                    for seed in &seeds {
                        let super::pda::Seed::Field(name) = seed else {
                            continue;
                        };
                        if !matches!(
                            top_level_field(&layout.data, name),
                            Some(TypeNode::PublicKey | TypeNode::Number { .. })
                        ) {
                            return Err(invalid(&format!(
                                "PDA seed '{name}' is not a public-key or number field of the account"
                            )));
                        }
                    }
                    let bump_is_u8 = matches!(
                        top_level_field(&layout.data, &check.bump),
                        Some(TypeNode::Number { format, .. }) if format == "u8"
                    );
                    if !bump_is_u8 {
                        return Err(invalid("the PDA bump must be a top-level u8 field"));
                    }
                }
            }
        }
        if let Some(TokenDecimalsReference::MintAccount {
            account_link,
            path: field,
            owners,
            expect,
        }) = &binding.decimals
        {
            let (_, layout) = resolve_binding_link(root, program, account_link)
                .ok_or_else(|| invalid("the decimals accountLink does not resolve"))?;
            if !matches!(
                top_level_field(&layout.data, field),
                Some(TypeNode::Number { .. })
            ) {
                return Err(invalid(
                    "the decimals path must be a top-level number field",
                ));
            }
            validate_expectations(&layout.data, expect).map_err(|reason| invalid(&reason))?;
            if owners.iter().any(|owner| !is_public_key(owner)) {
                return Err(invalid("owners must be base58 32-byte addresses"));
            }
        }
    }
    Ok(())
}

fn resolve_binding_link<'a>(
    root: &'a RootNode,
    scope: &'a ProgramNode,
    link: &AccountLinkNode,
) -> Option<(&'a ProgramNode, &'a AccountNode)> {
    if link.kind != "accountLinkNode"
        || link
            .program
            .as_ref()
            .is_some_and(|program| program.kind != "programLinkNode")
    {
        return None;
    }
    root.linked_account(scope, link)
}

/// The type of a direct field of a struct layout.
pub(crate) fn top_level_field<'a>(layout: &'a TypeNode, name: &str) -> Option<&'a TypeNode> {
    let TypeNode::Struct { fields } = layout else {
        return None;
    };
    fields
        .iter()
        .find(|field| field.name == name)
        .map(|field| &field.ty)
}

pub(crate) fn is_public_key(address: &str) -> bool {
    bs58::decode(address)
        .into_vec()
        .is_ok_and(|bytes| bytes.len() == 32)
}

fn validate_type(node: &TypeNode, path: &str) -> Result<usize, Srf39IdlError> {
    validate_type_tree(node, path, false)?;
    check_decoded_values(decoded_value_count(node), path)
}

fn check_decoded_values(count: Option<usize>, path: &str) -> Result<usize, Srf39IdlError> {
    count
        .filter(|count| *count <= MAX_DECODED_VALUES)
        .ok_or_else(|| Srf39IdlError::InvalidSchema {
            detail: format!(
                "decoded value count exceeds the SDK limit of {MAX_DECODED_VALUES} at {path}"
            ),
        })
}

/// `allow_links` is set only for the pre-inlining pass over definitions.
fn validate_type_tree(node: &TypeNode, path: &str, allow_links: bool) -> Result<(), Srf39IdlError> {
    match node {
        TypeNode::Boolean { size } => {
            if !matches!(
                size.as_ref(),
                TypeNode::Number {
                    format,
                    endian,
                    display: None,
                } if format == "u8" && endian.as_deref().unwrap_or("le") == "le"
            ) {
                return Err(Srf39IdlError::UnsupportedIdlNode {
                    path: format!("{path}.size"),
                    kind: "booleanTypeNode(non-u8 size)".to_string(),
                });
            }
            validate_type_tree(size, &format!("{path}.size"), allow_links)?;
        }
        TypeNode::Number {
            format,
            endian,
            display,
        } => {
            if !matches!(
                format.as_str(),
                "u8" | "u16" | "u32" | "u64" | "i8" | "i16" | "i64"
            ) || endian.as_deref().unwrap_or("le") != "le"
            {
                return Err(Srf39IdlError::UnsupportedIdlNode {
                    path: path.to_string(),
                    kind: format!(
                        "numberTypeNode(format={format}, endian={})",
                        endian.as_deref().unwrap_or("le")
                    ),
                });
            }
            match display {
                Some(NumberDisplayNode::Amount { decimals, unit }) => {
                    if let Some(value) = decimals {
                        if !matches!(value, ValueNode::Number { .. } | ValueNode::Injected { .. }) {
                            return Err(Srf39IdlError::UnsupportedIdlNode {
                                path: format!("{path}.display.decimals"),
                                kind: "non-numeric amount decimals".to_string(),
                            });
                        }
                        validate_value(value, &format!("{path}.display.decimals"))?;
                        validate_literal_scale(value, &format!("{path}.display.decimals"))?;
                    }
                    if let Some(value) = unit {
                        if !matches!(value, ValueNode::String { .. } | ValueNode::Injected { .. }) {
                            return Err(Srf39IdlError::UnsupportedIdlNode {
                                path: format!("{path}.display.unit"),
                                kind: "non-string amount unit".to_string(),
                            });
                        }
                        validate_value(value, &format!("{path}.display.unit"))?;
                    }
                }
                Some(NumberDisplayNode::DateTime { ticks_per_second }) => {
                    validate_ticks_per_second(
                        ticks_per_second.as_ref(),
                        path,
                        "dateTimeNumberDisplayNode",
                    )?;
                }
                Some(NumberDisplayNode::Duration { ticks_per_second }) => {
                    validate_ticks_per_second(
                        ticks_per_second.as_ref(),
                        path,
                        "durationNumberDisplayNode",
                    )?;
                }
                None => {}
            }
        }
        TypeNode::Option {
            item,
            prefix,
            fixed,
        } => {
            validate_type_tree(item, &format!("{path}.item"), allow_links)?;
            validate_type_tree(prefix, &format!("{path}.prefix"), allow_links)?;
            let _ = fixed;
            if !matches!(
                prefix.as_ref(),
                TypeNode::Number {
                    format,
                    endian,
                    display: None,
                } if matches!(format.as_str(), "u8" | "u32") && endian.as_deref().unwrap_or("le") == "le"
            ) {
                return Err(Srf39IdlError::UnsupportedIdlNode {
                    path: format!("{path}.prefix"),
                    kind: "optionTypeNode(unsupported prefix)".to_string(),
                });
            }
            if !allow_links && fixed_size(item).is_none() {
                return Err(Srf39IdlError::UnsupportedIdlNode {
                    path: format!("{path}.item"),
                    kind: "optionTypeNode(variable-size item)".to_string(),
                });
            }
        }
        TypeNode::PublicKey => {}
        TypeNode::ZeroableOption { item } => {
            validate_type_tree(item, &format!("{path}.item"), allow_links)?;
            if !matches!(item.as_ref(), TypeNode::PublicKey) {
                return Err(Srf39IdlError::UnsupportedIdlNode {
                    path: path.to_string(),
                    kind: "zeroableOptionTypeNode(non-public-key item)".to_string(),
                });
            }
        }
        TypeNode::Struct { fields } => {
            ensure_unique(
                fields.iter().map(|field| field.name.as_str()),
                "struct field",
                &format!("{path}.fields"),
            )?;
            for (index, field) in fields.iter().enumerate() {
                let field_path = format!("{path}.fields[{index}]");
                ensure_kind(&field.kind, "structFieldTypeNode", &field_path)?;
                validate_type_tree(&field.ty, &format!("{field_path}.type"), allow_links)?;
                if let Some(display) = &field.display {
                    validate_field_display(
                        display,
                        &format!("{field_path}.display"),
                        &field.ty,
                        true,
                    )?;
                }
            }
        }
        TypeNode::DefinedTypeLink { .. } if allow_links => {}
        TypeNode::DefinedTypeLink { .. } => {
            // `resolve_links` runs first and inlines every link.
            return Err(Srf39IdlError::InvalidSchema {
                detail: format!("unresolved definedTypeLinkNode at {path}"),
            });
        }
        TypeNode::String { .. } => {
            // The reference decodes a bare string as "the rest of the bytes";
            // only the fixed-size form has a layout this engine will vouch for.
            return Err(Srf39IdlError::UnsupportedIdlNode {
                path: path.to_string(),
                kind: "stringTypeNode(variable size)".to_string(),
            });
        }
        TypeNode::FixedSize { ty, .. } => match ty.as_ref() {
            TypeNode::String { encoding } if encoding == "utf8" => {}
            TypeNode::String { encoding } => {
                return Err(Srf39IdlError::UnsupportedIdlNode {
                    path: format!("{path}.type"),
                    kind: format!("stringTypeNode(encoding={encoding})"),
                });
            }
            _ => {
                return Err(Srf39IdlError::UnsupportedIdlNode {
                    path: path.to_string(),
                    kind: "fixedSizeTypeNode(non-string)".to_string(),
                });
            }
        },
        TypeNode::SizePrefix { ty, prefix } => {
            match ty.as_ref() {
                TypeNode::String { encoding } if encoding == "utf8" => {}
                TypeNode::String { encoding } => {
                    return Err(Srf39IdlError::UnsupportedIdlNode {
                        path: format!("{path}.type"),
                        kind: format!("stringTypeNode(encoding={encoding})"),
                    });
                }
                _ => {
                    return Err(Srf39IdlError::UnsupportedIdlNode {
                        path: path.to_string(),
                        kind: "sizePrefixTypeNode(non-string)".to_string(),
                    });
                }
            }
            if !matches!(
                prefix.as_ref(),
                TypeNode::Number {
                    format,
                    endian,
                    display: None,
                } if matches!(format.as_str(), "u32" | "u64")
                    && endian.as_deref().unwrap_or("le") == "le"
            ) {
                return Err(Srf39IdlError::UnsupportedIdlNode {
                    path: format!("{path}.prefix"),
                    kind: "sizePrefixTypeNode(prefix other than u32/u64)".to_string(),
                });
            }
        }
        TypeNode::Array { item, count } => {
            let CountNode::Fixed { value } = count;
            if *value == 0 {
                return Err(Srf39IdlError::UnsupportedIdlNode {
                    path: format!("{path}.count"),
                    kind: "arrayTypeNode(zero count)".to_string(),
                });
            }
            validate_type_tree(item, &format!("{path}.item"), allow_links)?;
            // The decoder checks an array's whole wire span up front, which
            // needs every item to have a known size.
            if !allow_links && fixed_size(item).is_none() {
                return Err(Srf39IdlError::UnsupportedIdlNode {
                    path: format!("{path}.item"),
                    kind: "arrayTypeNode(variable-size item)".to_string(),
                });
            }
        }
        TypeNode::Enum { size, variants } => {
            if !matches!(
                size.as_ref(),
                TypeNode::Number {
                    format,
                    endian,
                    display: None,
                } if matches!(format.as_str(), "u8" | "u32")
                    && endian.as_deref().unwrap_or("le") == "le"
            ) {
                return Err(Srf39IdlError::UnsupportedIdlNode {
                    path: format!("{path}.size"),
                    kind: "enumTypeNode(size other than u8/u32)".to_string(),
                });
            }
            if variants.is_empty() {
                return Err(Srf39IdlError::UnsupportedIdlNode {
                    path: path.to_string(),
                    kind: "enumTypeNode(no variants)".to_string(),
                });
            }
            let mut names = HashSet::new();
            for (index, variant) in variants.iter().enumerate() {
                let variant_path = format!("{path}.variants[{index}]");
                ensure_kind(&variant.kind, "enumEmptyVariantTypeNode", &variant_path)?;
                if variant
                    .discriminator
                    .is_some_and(|discriminator| discriminator != index as u64)
                {
                    return Err(Srf39IdlError::UnsupportedIdlNode {
                        path: variant_path,
                        kind: "enumTypeNode(discriminator mismatch)".to_string(),
                    });
                }
                if !names.insert(variant.name.as_str()) {
                    return Err(Srf39IdlError::UnsupportedIdlNode {
                        path: variant_path,
                        kind: "enumTypeNode(duplicate variant)".to_string(),
                    });
                }
                if let Some(display) = &variant.display {
                    ensure_kind(
                        &display.kind,
                        "enumVariantDisplayNode",
                        &format!("{variant_path}.display"),
                    )?;
                }
            }
        }
    }
    Ok(())
}

/// Upper bound on the value tree allocated when decoding one type.
fn decoded_value_count(node: &TypeNode) -> Option<usize> {
    let children = match node {
        TypeNode::Array { item, count } => {
            let CountNode::Fixed { value } = count;
            decoded_value_count(item)?.checked_mul(*value)?
        }
        TypeNode::Struct { fields } => fields.iter().try_fold(0usize, |total, field| {
            total
                .checked_add(decoded_value_count(&field.ty)?)?
                .checked_add(field.name.len() / FIELD_NAME_BYTES_PER_VALUE)
        })?,
        TypeNode::Option { item, .. } | TypeNode::ZeroableOption { item } => {
            decoded_value_count(item)?
        }
        _ => 0,
    };
    children.checked_add(1)
}

pub(crate) fn fixed_size(node: &TypeNode) -> Option<usize> {
    match node {
        TypeNode::Boolean { size } => fixed_size(size),
        TypeNode::Number { format, .. } => match format.as_str() {
            "u8" | "i8" => Some(1),
            "u16" | "i16" => Some(2),
            "u32" => Some(4),
            "u64" | "i64" => Some(8),
            _ => None,
        },
        TypeNode::Option {
            item,
            prefix,
            fixed: true,
        } => fixed_size(prefix)?.checked_add(fixed_size(item)?),
        TypeNode::Option { fixed: false, .. } => None,
        TypeNode::PublicKey => Some(32),
        TypeNode::ZeroableOption { item } => fixed_size(item),
        TypeNode::Struct { fields } => fields.iter().try_fold(0usize, |total, field| {
            total.checked_add(fixed_size(&field.ty)?)
        }),
        TypeNode::DefinedTypeLink { .. } => None,
        TypeNode::Enum { size, .. } => fixed_size(size),
        TypeNode::FixedSize { size, .. } => Some(*size),
        TypeNode::String { .. } | TypeNode::SizePrefix { .. } => None,
        TypeNode::Array { item, count } => {
            let CountNode::Fixed { value } = count;
            fixed_size(item)?.checked_mul(*value)
        }
    }
}

/// Scales above 255 render raw; a literal one can never scale, so it is refused.
fn validate_literal_scale(node: &ValueNode, path: &str) -> Result<(), Srf39IdlError> {
    match node {
        ValueNode::Number { number } if *number > u64::from(u8::MAX) => {
            Err(Srf39IdlError::UnsupportedIdlNode {
                path: path.to_string(),
                kind: "numberValueNode(amount decimals above 255)".to_string(),
            })
        }
        ValueNode::Injected {
            fallback: Some(fallback),
            ..
        } => validate_literal_scale(fallback, &format!("{path}.fallback")),
        _ => Ok(()),
    }
}

fn validate_value(node: &ValueNode, path: &str) -> Result<(), Srf39IdlError> {
    match node {
        ValueNode::Identity => {
            return Err(Srf39IdlError::UnsupportedIdlNode {
                path: path.to_string(),
                kind: "identityValueNode(display value)".to_string(),
            });
        }
        ValueNode::Injected {
            fallback: Some(fallback),
            ..
        } => validate_value(fallback, &format!("{path}.fallback"))?,
        ValueNode::AccountField {
            path: field_path, ..
        } if field_path.contains('.') => {
            return Err(Srf39IdlError::UnsupportedIdlNode {
                path: path.to_string(),
                kind: "accountFieldValueNode(nested path)".to_string(),
            });
        }
        _ => {}
    }
    Ok(())
}

/// `flatten` is honoured one level deep on a top-level argument whose display
/// type is a struct (the reference ignores it elsewhere; this engine refuses
/// to load such metadata rather than silently drop it).
fn validate_field_display(
    display: &StructFieldDisplayNode,
    path: &str,
    ty: &TypeNode,
    nested: bool,
) -> Result<(), Srf39IdlError> {
    ensure_kind(&display.kind, "structFieldDisplayNode", path)?;
    if nested && (display.flatten || display.flatten_prefix.is_some()) {
        return Err(Srf39IdlError::UnsupportedIdlNode {
            path: path.to_string(),
            kind: "structFieldDisplayNode(nested flatten)".to_string(),
        });
    }
    if display.flatten_prefix.is_some() && !display.flatten {
        return Err(Srf39IdlError::UnsupportedIdlNode {
            path: path.to_string(),
            kind: "structFieldDisplayNode(flattenPrefix without flatten)".to_string(),
        });
    }
    if display.flatten && !matches!(display_type(ty), TypeNode::Struct { .. }) {
        return Err(Srf39IdlError::UnsupportedIdlNode {
            path: path.to_string(),
            kind: "structFieldDisplayNode(flatten on non-struct)".to_string(),
        });
    }
    Ok(())
}

/// The reference `resolveDisplayType` for the shapes this engine accepts:
/// size wrappers and option types unwrap to their inner type so display
/// metadata attaches to the value inside.
pub(crate) fn display_type(ty: &TypeNode) -> &TypeNode {
    let mut current = ty;
    loop {
        match current {
            TypeNode::Option { item, .. } | TypeNode::ZeroableOption { item } => current = item,
            TypeNode::FixedSize { ty, .. } | TypeNode::SizePrefix { ty, .. } => current = ty,
            _ => return current,
        }
    }
}

fn ensure_kind(actual: &str, expected: &str, path: &str) -> Result<(), Srf39IdlError> {
    if actual == expected {
        Ok(())
    } else {
        Err(Srf39IdlError::InvalidSchema {
            detail: format!("expected {expected} at {path}, got {actual}"),
        })
    }
}

fn number_default<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<ValueNode>, D::Error> {
    let value = Option::<Value>::deserialize(d)?;
    Ok(value
        .and_then(|v| {
            (v["kind"] == "numberValueNode")
                .then(|| v["number"].as_u64())
                .flatten()
        })
        .map(|number| ValueNode::Number { number }))
}
