use crate::CliError;
use crate::Result;
use crate::prompt::Prompt;
use crate::resolve::Stage;
use crate::value::NativeValue;
#[cfg(feature = "regex")]
use regex::Regex;
use serde::Serialize;
use serde_json::Value;
use serde_json::json;
use std::borrow::Cow;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    String,
    Number,
    Boolean,
    Enum,
    Array,
    Count,
    KeyValue,
    Custom,
    #[cfg(feature = "url")]
    Url,
    Path,
    #[cfg(feature = "chrono")]
    Date,
    Duration,
    Bytes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Surface {
    Flag,
    Arg,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum StdinWhen {
    Dash,
    Missing,
    DashOrMissing,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum StdinConsume {
    Exclusive,
    Broadcast,
}
#[derive(Debug, Clone, Copy, Serialize)]
#[non_exhaustive]
pub struct StdinBinding {
    pub when: StdinWhen,
    pub consume: StdinConsume,
    pub trim: bool,
    /// Whether the input also has a flag spelling or positional slot.
    /// With `false` the input is read from stdin and its other sources only.
    pub argv: bool,
}
impl Default for StdinBinding {
    fn default() -> Self {
        Self {
            when: StdinWhen::DashOrMissing,
            consume: StdinConsume::Exclusive,
            trim: false,
            argv: true,
        }
    }
}
impl StdinBinding {
    /// A binding without a flag spelling or positional slot.
    ///
    /// ```
    /// use fujo_core::{command::CommandSchema, flag, parse, schema::StdinBinding};
    /// let secret = flag::string("secret").stdin_with(StdinBinding::stdin_only());
    /// let command = CommandSchema::new("set").flag(secret.into_schema());
    /// let error = parse::parse(&command, &["--secret".into(), "x".into()], Default::default());
    /// assert_eq!(error.unwrap_err().code, "UNKNOWN_FLAG");
    /// ```
    pub fn stdin_only() -> Self {
        Self {
            when: StdinWhen::Missing,
            argv: false,
            ..Self::default()
        }
    }
    pub fn reads_dash(self) -> bool {
        self.when != StdinWhen::Missing
    }
    pub fn reads_missing(self) -> bool {
        self.when != StdinWhen::Dash
    }
}

/// A non-empty string used to split collection values.
///
/// Use [`crate::delimiter!`] to check literals at compile time, `char::into`
/// for a single character, or `TryFrom` for strings supplied at runtime.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct Delimiter(Cow<'static, str>);

impl Delimiter {
    /// Creates a delimiter from a static string.
    ///
    /// # Panics
    /// Panics if the string is empty. [`crate::delimiter!`] checks this in a
    /// const context, making an empty literal a compilation error.
    pub const fn from_static(value: &'static str) -> Self {
        assert!(!value.is_empty(), "A delimiter cannot be empty");
        Self(Cow::Borrowed(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<char> for Delimiter {
    fn from(value: char) -> Self {
        Self(Cow::Owned(value.to_string()))
    }
}

impl TryFrom<String> for Delimiter {
    type Error = CliError;

    fn try_from(value: String) -> Result<Self> {
        if value.is_empty() {
            return Err(CliError::new(
                "INVALID_SCHEMA",
                "Split delimiter cannot be empty",
            ));
        }
        Ok(Self(Cow::Owned(value)))
    }
}

impl TryFrom<&str> for Delimiter {
    type Error = CliError;

    fn try_from(value: &str) -> Result<Self> {
        Self::try_from(value.to_owned())
    }
}

/// Creates a non-empty delimiter, checked at compile time.
///
/// ```
/// use fujo_core::{delimiter, schema::Split};
/// let split = Split::Delimiter(delimiter!("::"));
/// assert_eq!(split.values("a::b").unwrap(), ["a", "b"]);
/// ```
///
/// ```compile_fail
/// let delimiter = fujo_core::delimiter!("");
/// ```
#[macro_export]
macro_rules! delimiter {
    ($value:expr) => {
        const { $crate::schema::Delimiter::from_static($value) }
    };
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "format", content = "delimiter", rename_all = "lowercase")]
pub enum Split {
    Whole,
    Delimiter(Delimiter),
    Lines,
    Whitespace,
    Json,
}
impl Split {
    pub fn values(&self, text: &str) -> Result<Vec<Value>> {
        Ok(match self {
            Self::Whole => vec![json!(text)],
            Self::Delimiter(separator) => text
                .split(separator.as_str())
                .filter(|s| !s.is_empty())
                .map(|s| json!(s))
                .collect(),
            Self::Lines => {
                if text.is_empty() {
                    return Ok(vec![]);
                }
                let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
                let mut parts: Vec<_> = normalized.split('\n').map(|s| json!(s)).collect();
                if normalized.ends_with('\n') {
                    parts.pop();
                }
                parts
            }
            Self::Whitespace => text.split_whitespace().map(|s| json!(s)).collect(),
            Self::Json => serde_json::from_str::<Value>(text)
                .map_err(|_| CliError::validation("TYPE_MISMATCH", "Expected valid JSON"))?
                .as_array()
                .cloned()
                .ok_or_else(|| CliError::validation("TYPE_MISMATCH", "Expected a JSON array"))?,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum DuplicatePolicy {
    Last,
    First,
    Error,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PathType {
    File,
    Directory,
}
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PathChecks {
    pub(crate) must_exist: bool,
    pub(crate) path_type: Option<PathType>,
    pub(crate) create: bool,
}
impl PathChecks {
    /// The required kind of an existing path, independent of whether it may be missing.
    pub fn path_type(&self) -> Option<PathType> {
        self.path_type
    }

    pub fn file() -> Self {
        Self {
            must_exist: true,
            path_type: Some(PathType::File),
            create: false,
        }
    }
    pub fn directory() -> DirectoryChecks {
        DirectoryChecks(Self {
            must_exist: true,
            path_type: Some(PathType::Directory),
            create: false,
        })
    }
    pub fn allow_missing(mut self) -> Self {
        self.must_exist = false;
        self
    }
}
#[derive(Debug, Clone)]
pub struct DirectoryChecks(PathChecks);
impl DirectoryChecks {
    pub fn allow_missing(self) -> Self {
        Self(self.0.allow_missing())
    }
    pub fn create(mut self) -> Self {
        self.0.create = true;
        self
    }
}
impl From<DirectoryChecks> for PathChecks {
    fn from(checks: DirectoryChecks) -> Self {
        checks.0
    }
}
/// How an empty environment value is treated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum EnvEmpty {
    /// A zero-length value lets resolution continue to the next source.
    Missing,
}

/// The largest count an indexed environment family may declare.
pub const MAX_INDEXED_ENV_COUNT: usize = 10_000;
const ENV_INDEX_PLACEHOLDER: &str = "{index}";

/// A numbered family of environment variables read as one input's env source.
///
/// The count variable decides whether the environment supplied a value and
/// how many entries it owns. `{index}` in a template stands for the zero-based
/// entry index. Validation rejects a family in which the count or two member
/// templates can name the same variable.
///
/// ```
/// use fujo_core::schema::IndexedEnv;
/// let servers = IndexedEnv::values("SERVER_COUNT", "SERVER_{index}");
/// assert_eq!(servers.member_names(1), ["SERVER_1"]);
/// let config = IndexedEnv::records("CFG_COUNT", [("key", "CFG_KEY_{index}"), ("value", "CFG_VALUE_{index}")]);
/// assert_eq!(config.member_names(0), ["CFG_KEY_0", "CFG_VALUE_0"]);
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct IndexedEnv {
    pub count: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<(String, String)>,
}
impl IndexedEnv {
    /// A family whose entries are single values.
    pub fn values(count: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            count: count.into(),
            value: Some(value.into()),
            fields: vec![],
        }
    }
    /// A family whose entries are records with one variable per field.
    pub fn records(
        count: impl Into<String>,
        fields: impl IntoIterator<Item = (impl Into<String>, impl Into<String>)>,
    ) -> Self {
        Self {
            count: count.into(),
            value: None,
            fields: fields
                .into_iter()
                .map(|(field, template)| (field.into(), template.into()))
                .collect(),
        }
    }
    /// Member templates in declaration order, with the record field they fill.
    pub fn members(&self) -> impl Iterator<Item = (Option<&str>, &str)> {
        self.value.iter().map(|value| (None, value.as_str())).chain(
            self.fields
                .iter()
                .map(|(field, template)| (Some(field.as_str()), template.as_str())),
        )
    }
    /// The logical variable names of one entry.
    pub fn member_names(&self, index: usize) -> Vec<String> {
        self.members()
            .map(|(_, template)| template.replace(ENV_INDEX_PLACEHOLDER, &index.to_string()))
            .collect()
    }
    fn validate(&self) -> Result<()> {
        let fault = |part: &str, fault: &str| {
            CliError::new(
                "INVALID_SCHEMA",
                format!("Indexed env binding '{part}' {fault}"),
            )
        };
        let name_fault = |name: &str, template: bool| -> Option<&'static str> {
            if name.is_empty() {
                return Some("must be a non-empty string");
            }
            if name.contains('=') || name.contains('\0') {
                return Some("must not contain '=' or NUL");
            }
            let parts: Vec<_> = name.split(ENV_INDEX_PLACEHOLDER).collect();
            if parts.iter().any(|part| part.contains(['{', '}'])) {
                return Some("must not contain braces other than the {index} placeholder");
            }
            match (template, parts.len() - 1) {
                (true, 0) => Some("must contain the {index} placeholder"),
                (false, n) if n > 0 => Some("must not contain the {index} placeholder"),
                _ => None,
            }
        };
        if let Some(reason) = name_fault(&self.count, false) {
            return Err(fault("count", reason));
        }
        if self.value.is_some() != self.fields.is_empty() {
            return Err(CliError::new(
                "INVALID_SCHEMA",
                "Indexed env binding needs exactly one of 'value' and 'fields'",
            ));
        }
        if let Some(value) = &self.value
            && let Some(reason) = name_fault(value, true)
        {
            return Err(fault("value", reason));
        }
        for (i, (field, template)) in self.fields.iter().enumerate() {
            if field.is_empty() {
                return Err(fault("fields", "must not use an empty field name"));
            }
            if let Some(reason) = name_fault(template, true) {
                return Err(fault(&format!("fields.{field}"), reason));
            }
            if self.fields[..i]
                .iter()
                .any(|(other, earlier)| other == field || earlier == template)
            {
                return Err(fault(
                    &format!("fields.{field}"),
                    "reuses a field name or template",
                ));
            }
        }
        // Distinct templates may still expand to one variable, such as
        // `M{index}1` and `M1{index}` at index 1, or the count variable.
        let parts: Vec<(String, &str)> = std::iter::once(("count".to_owned(), self.count.as_str()))
            .chain(self.members().map(|(field, template)| {
                let part = field.map_or("value".to_owned(), |field| format!("fields.{field}"));
                (part, template)
            }))
            .collect();
        for (i, (part, template)) in parts.iter().enumerate() {
            if let Some((other, _)) = parts[..i]
                .iter()
                .find(|(_, earlier)| templates_meet(earlier, template))
            {
                return Err(fault(
                    part,
                    &format!("can name the same variable as '{other}'"),
                ));
            }
        }
        Ok(())
    }
}

/// Whether two names, each with or without `{index}`, expand to one variable
/// for some indices below [`MAX_INDEXED_ENV_COUNT`].
///
/// For each pair of index lengths the two expansions line up character by
/// character, so a match is a set of equalities between index digits and
/// literal characters. Union-find decides whether digits satisfy them all.
fn templates_meet(left: &str, right: &str) -> bool {
    let digits = (MAX_INDEXED_ENV_COUNT - 1).to_string().len();
    // Each character is a literal, or digit `k` of the index (`base + k`).
    #[derive(Clone, Copy)]
    enum Slot {
        Literal(char),
        Digit(usize),
    }
    let expand = |template: &str, length: usize, base: usize| -> Vec<Slot> {
        let mut slots = vec![];
        for (n, piece) in template.split(ENV_INDEX_PLACEHOLDER).enumerate() {
            if n > 0 {
                slots.extend((0..length).map(|k| Slot::Digit(base + k)));
            }
            slots.extend(piece.chars().map(Slot::Literal));
        }
        slots
    };
    let lengths = |template: &str| {
        if template.contains(ENV_INDEX_PLACEHOLDER) {
            1..=digits
        } else {
            0..=0
        }
    };
    for a in lengths(left) {
        for b in lengths(right) {
            let (x, y) = (expand(left, a, 0), expand(right, b, a));
            if x.len() != y.len() {
                continue;
            }
            // Digit classes, each with the literal it must equal, if any.
            let mut parent: Vec<usize> = (0..a + b).collect();
            let mut fixed: Vec<Option<char>> = vec![None; a + b];
            fn root(parent: &mut [usize], mut n: usize) -> usize {
                while parent[n] != n {
                    parent[n] = parent[parent[n]];
                    n = parent[n];
                }
                n
            }
            fn fix(parent: &mut [usize], fixed: &mut [Option<char>], n: usize, c: char) -> bool {
                let r = root(parent, n);
                c.is_ascii_digit() && *fixed[r].get_or_insert(c) == c
            }
            let consistent = x.iter().zip(&y).all(|(&l, &r)| match (l, r) {
                (Slot::Literal(l), Slot::Literal(r)) => l == r,
                (Slot::Literal(c), Slot::Digit(n)) | (Slot::Digit(n), Slot::Literal(c)) => {
                    fix(&mut parent, &mut fixed, n, c)
                }
                (Slot::Digit(l), Slot::Digit(r)) => {
                    let (l, r) = (root(&mut parent, l), root(&mut parent, r));
                    if l != r {
                        parent[l] = r;
                        if let Some(c) = fixed[l] {
                            return fix(&mut parent, &mut fixed, r, c);
                        }
                    }
                    true
                }
            });
            // A longer index has no leading zero.
            let leading = [(a, 0), (b, a)];
            if consistent
                && leading.iter().all(|&(length, first)| {
                    length < 2 || fixed[root(&mut parent, first)] != Some('0')
                })
            {
                return true;
            }
        }
    }
    false
}

/// Turn a name into an environment-variable identifier.
///
/// CamelCase boundaries become `_`, the text is uppercased, each run of other
/// characters becomes one `_`, and leading and trailing separators are dropped.
///
/// ```
/// use fujo_core::schema::env_identifier;
/// assert_eq!(env_identifier("api-token"), "API_TOKEN");
/// assert_eq!(env_identifier("apiToken"), "API_TOKEN");
/// assert_eq!(env_identifier("HTTPServer"), "HTTP_SERVER");
/// assert_eq!(env_identifier("my cool.cli"), "MY_COOL_CLI");
/// ```
pub fn env_identifier(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    let mut spaced = String::new();
    for (i, &c) in chars.iter().enumerate() {
        if c.is_ascii_uppercase() && i > 0 {
            let previous = chars[i - 1];
            let next_lower = chars.get(i + 1).is_some_and(char::is_ascii_lowercase);
            if previous.is_ascii_lowercase()
                || previous.is_ascii_digit()
                || (previous.is_ascii_uppercase() && next_lower)
            {
                spaced.push('_');
            }
        }
        spaced.push(c);
    }
    let mut identifier = String::new();
    for c in spaced.to_uppercase().chars() {
        if c.is_ascii_uppercase() || c.is_ascii_digit() {
            identifier.push(c);
        } else if !identifier.is_empty() && !identifier.ends_with('_') {
            identifier.push('_');
        }
    }
    identifier.trim_end_matches('_').to_owned()
}

/// Derive a CLI environment namespace from a CLI name: `foo-bar` → `FOO_BAR_`.
pub fn derive_env_prefix(name: &str) -> Result<String> {
    let core = env_identifier(name);
    if core.is_empty() {
        return Err(CliError::new(
            "INVALID_SCHEMA",
            format!("Cannot derive an env prefix from the CLI name '{name}'"),
        )
        .suggest("Pass the prefix explicitly, such as .env_prefix(\"ACME_\")"));
    }
    Ok(format!("{core}_"))
}

/// Validate an explicit CLI environment namespace, which is used verbatim.
pub fn validate_env_prefix(prefix: &str) -> Result<()> {
    if prefix.is_empty() || prefix.contains(['=', '{', '}', '\0']) {
        return Err(CliError::new(
            "INVALID_SCHEMA",
            "Env prefix must be non-empty without '=', braces, or NUL",
        )
        .suggest("Use a prefix such as 'ACME_', or derive one from the CLI name"));
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
pub struct Alias {
    pub name: String,
    pub hidden: bool,
}

pub(crate) type NativeDecoder = Arc<dyn Fn(&Value) -> Result<NativeValue> + Send + Sync>;
pub(crate) type NativeValidator = Arc<dyn Fn(&NativeValue) -> Result<()> + Send + Sync>;
pub(crate) type Encoder = Arc<dyn Fn(&NativeValue) -> Option<Value> + Send + Sync>;
pub(crate) type Validator = Arc<dyn Fn(&Value) -> Result<()> + Send + Sync>;

/// What a dynamic completion callback receives.
#[derive(Debug, Clone)]
pub struct CompletionRequest<'a> {
    /// The text typed so far for the value being completed.
    pub prefix: &'a str,
    /// The matched command path, without the program name.
    pub command_path: &'a [String],
    /// Canonical name of the input being completed.
    pub input: &'a str,
    /// The words before the one being completed.
    pub argv: &'a [String],
    /// The environment of the completing shell.
    pub env: &'a std::collections::BTreeMap<String, String>,
}
/// Produces completion candidates when a shell asks for them.
pub type Completer = Arc<dyn Fn(&CompletionRequest<'_>) -> Result<Vec<String>> + Send + Sync>;

/// ```compile_fail
/// use fujo_core::schema::{flag, Kind};
/// let mut schema = flag::string("name").into_schema();
/// schema.kind = Kind::Number;
/// ```
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InputSchema {
    #[serde(skip)]
    identity: Arc<()>,
    #[serde(flatten)]
    pub(crate) declaration: InputDeclaration,
    #[serde(skip)]
    pub(crate) native_type: Option<std::any::TypeId>,
    #[serde(skip)]
    pub(crate) native_decoder: Option<NativeDecoder>,
    #[serde(skip)]
    pub(crate) native_default: Option<NativeValue>,
    #[serde(skip)]
    pub(crate) missing_value: Option<NativeValue>,
    #[serde(skip)]
    pub(crate) native_validators: Vec<NativeValidator>,
    #[serde(skip)]
    pub(crate) encoder: Option<Encoder>,
    #[serde(skip)]
    pub(crate) validation_encoder: Option<Encoder>,
    #[serde(skip)]
    pub(crate) validators: Vec<Validator>,
    #[serde(skip)]
    pub(crate) completer: Option<Completer>,
    #[cfg(feature = "regex")]
    #[serde(skip)]
    pub(crate) compiled_pattern: Option<Regex>,
}

/// A relationship target identifies a declaration by surface and canonical name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InputRef {
    pub name: String,
    pub surface: Surface,
}

impl InputRef {
    pub fn flag(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            surface: Surface::Flag,
        }
    }
    pub fn arg(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            surface: Surface::Arg,
        }
    }
    /// The input as diagnostics name it: `--name` or `<name>`.
    pub fn label(&self) -> String {
        match self.surface {
            Surface::Flag => format!("--{}", self.name),
            Surface::Arg => format!("<{}>", self.name),
        }
    }
}
impl<T, P, S> From<&Input<T, P, S>> for InputRef {
    fn from(input: &Input<T, P, S>) -> Self {
        Self {
            name: input.name().to_owned(),
            surface: input.schema().surface,
        }
    }
}
impl From<&InputSchema> for InputRef {
    fn from(input: &InputSchema) -> Self {
        Self {
            name: input.name.clone(),
            surface: input.surface,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ValueArity {
    None,
    Required,
    Optional,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InputDeclaration {
    pub name: String,
    pub surface: Surface,
    pub kind: Kind,
    pub value_arity: ValueArity,
    pub conflicts: Vec<InputRef>,
    pub requires: Vec<InputRef>,
    pub description: String,
    pub aliases: Vec<Alias>,
    pub required: bool,
    pub hidden: bool,
    pub sensitive: bool,
    pub deprecated: Option<String>,
    pub negated_name: Option<String>,
    /// Whether the negated spelling was written out rather than synthesized.
    #[serde(skip)]
    pub(crate) negation_explicit: bool,
    pub duplicate: DuplicatePolicy,
    pub duplicate_keys: DuplicatePolicy,
    pub env_vars: Vec<String>,
    /// Also read the variable derived from the input's own name.
    pub env_from_name: bool,
    /// Read variable names as written, ignoring the CLI environment namespace.
    pub env_absolute: bool,
    pub env_empty: Option<EnvEmpty>,
    pub env_indexed: Option<IndexedEnv>,
    pub config_path: Option<String>,
    pub stdin: Option<StdinBinding>,
    pub prompt: Option<Prompt>,
    pub enum_values: Vec<String>,
    #[serde(skip)]
    pub(crate) choices_declared: bool,
    pub cli_split: Split,
    pub env_split: Split,
    pub stdin_split: Split,
    pub unique: bool,
    pub variadic: bool,
    /// A boolean flag also accepts `--flag true` and `--flag false`.
    pub separate_value: bool,
    /// A value flag takes the next token even when it starts with a dash.
    pub allow_hyphen_values: bool,
    /// Help section this input is listed under.
    pub group: Option<String>,
    /// Hidden from default help and shown by `--help=all`.
    pub advanced: bool,
    /// Static completion suggestions, which do not restrict accepted values.
    pub suggestions: Vec<String>,
    /// Whether a callback supplies completion candidates at completion time.
    pub dynamic_completion: bool,
    pub propagate: bool,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub integer: bool,
    pub non_empty: bool,
    #[serde(skip)]
    pub(crate) strict_string: bool,
    pub min_length: Option<usize>,
    pub max_length: Option<usize>,
    pub pattern: Option<String>,
    pub protocols: Vec<String>,
    pub path_checks: Option<PathChecks>,
    pub value_hint: Option<String>,
    pub element: Option<Box<InputSchema>>,
    pub default_description: Option<DefaultDescription>,
    pub json_schema: Option<Value>,
}

#[derive(Debug, Clone)]
pub enum DefaultDescription {
    Text(String),
    Hidden,
}
impl From<&str> for DefaultDescription {
    fn from(value: &str) -> Self {
        Self::Text(value.into())
    }
}
impl From<String> for DefaultDescription {
    fn from(value: String) -> Self {
        Self::Text(value)
    }
}
impl Serialize for DefaultDescription {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        match self {
            Self::Text(text) => serializer.serialize_str(text),
            Self::Hidden => serializer.serialize_bool(false),
        }
    }
}
impl std::ops::Deref for InputSchema {
    type Target = InputDeclaration;
    fn deref(&self) -> &Self::Target {
        &self.declaration
    }
}

impl std::fmt::Debug for InputSchema {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InputSchema")
            .field("name", &self.name)
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

impl InputSchema {
    pub fn propagated(mut self) -> Self {
        // Registration scope changes do not create a new input declaration.
        self.declaration.propagate = true;
        self
    }
    /// Declarations with the same name must be unchanged clones.
    /// Matching types do not establish that validators or codecs are equivalent.
    pub fn conflicts_with(&self, other: &InputSchema) -> bool {
        self.name == other.name
            && (!Arc::ptr_eq(&self.identity, &other.identity)
                || self.surface != other.surface
                || matches!((self.native_type, other.native_type), (Some(a), Some(b)) if a != b))
    }
    pub fn has_default(&self) -> bool {
        self.native_default.is_some()
    }
    pub fn default_json(&self) -> Option<&Value> {
        self.native_default.as_ref().and_then(|d| d.json.as_ref())
    }
    fn new(name: &str, kind: Kind, surface: Surface) -> Self {
        Self {
            identity: Arc::new(()),
            declaration: InputDeclaration {
                name: name.into(),
                surface,
                kind,
                value_arity: if matches!(kind, Kind::Boolean | Kind::Count) {
                    ValueArity::None
                } else {
                    ValueArity::Required
                },
                conflicts: vec![],
                requires: vec![],
                description: String::new(),
                aliases: vec![],
                required: surface == Surface::Arg,
                hidden: false,
                sensitive: false,
                deprecated: None,
                negated_name: None,
                negation_explicit: false,
                duplicate: DuplicatePolicy::Last,
                duplicate_keys: DuplicatePolicy::Last,
                env_vars: vec![],
                env_from_name: false,
                env_absolute: false,
                env_empty: None,
                env_indexed: None,
                config_path: None,
                stdin: None,
                prompt: None,
                enum_values: vec![],
                choices_declared: false,
                cli_split: Split::Whole,
                env_split: Split::Delimiter(crate::delimiter!(",")),
                stdin_split: Split::Lines,
                unique: false,
                variadic: false,
                separate_value: false,
                allow_hyphen_values: false,
                group: None,
                advanced: false,
                suggestions: vec![],
                dynamic_completion: false,
                propagate: false,
                min: None,
                max: None,
                integer: false,
                non_empty: false,
                strict_string: false,
                min_length: None,
                max_length: None,
                pattern: None,
                protocols: vec![],
                path_checks: None,
                value_hint: None,
                element: None,
                default_description: None,
                json_schema: None,
            },
            native_type: None,
            native_decoder: None,
            native_default: None,
            missing_value: None,
            native_validators: vec![],
            encoder: None,
            validation_encoder: None,
            validators: vec![],
            completer: None,
            #[cfg(feature = "regex")]
            compiled_pattern: None,
        }
    }
    pub fn expects_value(&self) -> bool {
        self.value_arity != ValueArity::None
    }
    /// The value a flag written without one stands for, when it has an
    /// optional value that encodes to JSON.
    pub fn implicit_value(&self) -> Option<&Value> {
        self.missing_value.as_ref()?.json.as_ref()
    }
    /// Whether the input has a flag spelling or positional slot.
    pub fn accepts_argv(&self) -> bool {
        self.stdin.is_none_or(|stdin| stdin.argv)
    }
    /// Whether the input reads any environment variable.
    pub fn reads_env(&self) -> bool {
        !self.env_vars.is_empty() || self.env_from_name || self.env_indexed.is_some()
    }
    /// The concrete name a logical variable name is read under.
    pub fn env_name(&self, logical: &str, prefix: Option<&str>) -> String {
        match prefix {
            Some(prefix) if !self.env_absolute => format!("{prefix}{logical}"),
            _ => logical.to_owned(),
        }
    }
    /// The concrete scalar variables this input reads, in lookup order.
    pub fn env_names(&self, prefix: Option<&str>) -> Vec<String> {
        let derived = self.env_from_name.then(|| env_identifier(&self.name));
        self.env_vars
            .iter()
            .map(String::as_str)
            .chain(derived.as_deref())
            .map(|name| self.env_name(name, prefix))
            .collect()
    }
    /// How help and diagnostics name this input's environment source.
    pub fn env_label(&self, prefix: Option<&str>) -> Option<String> {
        let mut names = self.env_names(prefix);
        if let Some(indexed) = &self.env_indexed {
            names.push(format!(
                "{}, count: {}",
                indexed
                    .members()
                    .map(|(_, template)| self.env_name(template, prefix))
                    .collect::<Vec<_>>()
                    .join(" + "),
                self.env_name(&indexed.count, prefix)
            ));
        }
        (!names.is_empty()).then(|| names.join(", "))
    }
    /// The dynamic completion callback, when one is declared.
    pub fn completer(&self) -> Option<&Completer> {
        self.completer.as_ref()
    }
    pub fn collection(&self) -> bool {
        self.variadic || matches!(self.kind, Kind::Array | Kind::KeyValue)
    }
    pub fn display_name(&self) -> String {
        match self.surface {
            Surface::Flag => format!("--{}", self.name),
            Surface::Arg => format!("<{}>", self.name),
        }
    }
    pub(crate) fn failure(&self, code: &str, reason: &str, cli: bool) -> CliError {
        let message = format!(
            "Invalid value for {}: {}",
            self.display_name(),
            if self.sensitive { "[redacted]" } else { reason }
        );
        let mut error = if cli {
            CliError::parse("INVALID_VALUE", message)
        } else {
            CliError::validation(code, message)
        };
        error.details = Some(
            json!({match self.surface { Surface::Flag => "flag", Surface::Arg => "arg" }: self.name}),
        );
        error
    }
    /// Hide the reason in a [`failure`](Self::failure) that was built before
    /// the input was known to be sensitive.
    pub(crate) fn redact(&self, error: &mut CliError) {
        let prefix = format!("Invalid value for {}: ", self.display_name());
        if error.message.starts_with(&prefix) {
            error.message = prefix + "[redacted]";
        }
    }
    pub(crate) fn decode_scalar(&self, raw: Value, source: Stage) -> Result<Value> {
        self.decode_raw(raw, source)
            .map_err(|e| self.failure(&e.code, &e.message, source == Stage::Cli))
    }
    pub(crate) fn decode_raw(&self, raw: Value, source: Stage) -> Result<Value> {
        let cli = source == Stage::Cli;
        let value = match self.kind {
            Kind::String | Kind::Path => {
                if let Some(text) = raw.as_str() {
                    json!(text)
                } else if !self.strict_string
                    && ((source == Stage::Config && (raw.is_number() || raw.is_boolean()))
                        || source == Stage::Prompt)
                {
                    json!(raw.to_string())
                } else {
                    return Err(CliError::validation("TYPE_MISMATCH", "Expected a string"));
                }
            }
            Kind::Number | Kind::Count => {
                let n = if let Some(n) = raw.as_f64() {
                    n
                } else if let Some(s) = raw.as_str() {
                    if s.trim().is_empty() {
                        return Err(CliError::validation("TYPE_MISMATCH", "Expected a number"));
                    }
                    parse_number(s.trim()).map_err(|_| {
                        CliError::validation("TYPE_MISMATCH", "Expected a finite number")
                    })?
                } else {
                    return Err(CliError::validation("TYPE_MISMATCH", "Expected a number"));
                };
                if !n.is_finite() {
                    return Err(CliError::validation(
                        "TYPE_MISMATCH",
                        "Expected a finite number",
                    ));
                }
                if self.kind == Kind::Count {
                    if n < 0.0 || n.fract() != 0.0 || n >= u64::MAX as f64 {
                        return Err(CliError::validation(
                            "CONSTRAINT_VIOLATED",
                            "Count must be a non-negative integer",
                        ));
                    }
                    json!(n as u64)
                } else {
                    json!(n)
                }
            }
            Kind::Boolean => {
                if let Some(b) = raw.as_bool() {
                    json!(b)
                } else {
                    let s = raw.as_str().map(str::to_lowercase).unwrap_or_default();
                    match s.as_str() {
                        "true" | "1" => json!(true),
                        "false" | "0" => json!(false),
                        "yes" | "y" if !cli => json!(true),
                        "no" | "n" | "" if !cli && raw.is_string() => json!(false),
                        _ => {
                            return Err(CliError::validation(
                                "TYPE_MISMATCH",
                                "Expected a boolean",
                            ));
                        }
                    }
                }
            }
            Kind::Enum => {
                let s = raw.as_str().ok_or_else(|| {
                    CliError::validation("TYPE_MISMATCH", "Expected an enum string")
                })?;
                json!(s)
            }
            #[cfg(feature = "url")]
            Kind::Url => {
                let url = url::Url::parse(raw.as_str().ok_or_else(|| {
                    CliError::validation("TYPE_MISMATCH", "Expected a URL string")
                })?)
                .map_err(|_| CliError::validation("CONSTRAINT_VIOLATED", "Invalid URL"))?;
                if !self.protocols.is_empty() && !self.protocols.iter().any(|p| p == url.scheme()) {
                    return Err(CliError::validation(
                        "CONSTRAINT_VIOLATED",
                        "URL protocol is not allowed",
                    ));
                }
                json!(url.as_str())
            }
            #[cfg(feature = "chrono")]
            Kind::Date => json!(parse_date(raw.as_str().ok_or_else(|| {
                CliError::validation("TYPE_MISMATCH", "Expected an ISO date")
            })?)?),
            Kind::Duration => json!(parse_duration(&raw)?),
            Kind::Bytes => json!(parse_bytes(&raw)?),
            Kind::Custom => raw,
            Kind::Array | Kind::KeyValue => {
                return Err(CliError::new(
                    "INVALID_SCHEMA",
                    "Collection used as an element",
                ));
            }
        };
        self.validate_scalar(&value)?;
        Ok(value)
    }
    pub(crate) fn validate_scalar(&self, value: &Value) -> Result<()> {
        let fail = |reason| CliError::validation("CONSTRAINT_VIOLATED", reason);
        if !self.enum_values.is_empty() {
            let text = match value {
                Value::String(s) => Some(s.clone()),
                Value::Number(_) | Value::Bool(_) => Some(value.to_string()),
                _ => None,
            };
            if !text.is_some_and(|s| self.enum_values.contains(&s)) {
                return Err(CliError::validation(
                    "INVALID_ENUM",
                    format!("Expected one of {}", self.enum_values.join(", ")),
                ));
            }
        }
        if let Some(n) = value.as_f64() {
            if self.min.is_some_and(|min| n < min) {
                return Err(fail("Value is below the minimum"));
            }
            if self.max.is_some_and(|max| n > max) {
                return Err(fail("Value is above the maximum"));
            }
            if self.integer && n.fract() != 0.0 {
                return Err(fail("Value must be an integer"));
            }
        }
        if let Some(s) = value.as_str() {
            let len = s.encode_utf16().count();
            if self.non_empty && s.is_empty() {
                return Err(fail("Value must not be empty"));
            }
            if self.min_length.is_some_and(|min| len < min) {
                return Err(fail("Value is too short"));
            }
            if self.max_length.is_some_and(|max| len > max) {
                return Err(fail("Value is too long"));
            }
            #[cfg(feature = "regex")]
            if self
                .compiled_pattern
                .as_ref()
                .is_some_and(|r| !r.is_match(s))
            {
                return Err(fail("Value does not match the pattern"));
            }
        }
        for validator in &self.validators {
            validator(value)?;
        }
        Ok(())
    }
    pub(crate) fn validate_definition(&self) -> Result<()> {
        if self.value_arity == ValueArity::Optional
            && (self.surface != Surface::Flag || self.collection() || self.missing_value.is_none())
        {
            return Err(CliError::new(
                "INVALID_SCHEMA",
                "Optional values require a scalar flag and an implicit value",
            ));
        }
        if let Some(value) = &self.missing_value {
            if let Some(json) = self.default_validation_json(value) {
                crate::resolve::validate_default(self, &json)
                    .map_err(|e| self.failure("INVALID_SCHEMA", &e.message, false))?;
            }
            for validate in &self.native_validators {
                validate(value).map_err(|e| self.failure("INVALID_SCHEMA", &e.message, false))?;
            }
        }
        if let Some(prompt) = &self.prompt {
            prompt.validate_definition()?;
        }
        let invalid = |message: String| CliError::new("INVALID_SCHEMA", message);
        if self
            .stdin
            .is_some_and(|stdin| !stdin.argv && stdin.when == StdinWhen::Dash)
        {
            return Err(invalid(format!(
                "Stdin-only input '{}' cannot read on '-' alone",
                self.name
            )));
        }
        if self.separate_value && (self.kind != Kind::Boolean || self.surface != Surface::Flag) {
            return Err(invalid(format!(
                "Separate values require a boolean flag, received '{}'",
                self.name
            )));
        }
        if self.allow_hyphen_values
            && (self.surface != Surface::Flag || self.value_arity != ValueArity::Required)
        {
            return Err(invalid(format!(
                "Hyphen values require a flag that takes a value, received '{}'",
                self.name
            )));
        }
        if self.surface == Surface::Flag && self.variadic && self.kind != Kind::Array {
            return Err(invalid(format!(
                "A variadic flag must be an array, received '{}'",
                self.name
            )));
        }
        if self
            .group
            .as_ref()
            .is_some_and(|group| group.trim().is_empty())
        {
            return Err(invalid(format!(
                "Help group of '{}' must not be empty",
                self.name
            )));
        }
        if self.env_from_name && env_identifier(&self.name).is_empty() {
            return Err(invalid(format!(
                "Cannot derive an env variable name from the input name '{}'",
                self.name
            ))
            .suggest("Name the variable explicitly, such as .env(\"TOKEN\")"));
        }
        if let Some(indexed) = &self.env_indexed {
            indexed.validate()?;
            if !self.env_vars.is_empty() || self.env_from_name {
                return Err(invalid(format!(
                    "Input '{}' cannot combine a named env variable with an indexed env family",
                    self.name
                )));
            }
            let list = self.kind == Kind::Array || (self.variadic && self.kind != Kind::KeyValue);
            if !(self.kind == Kind::Custom || (list && indexed.value.is_some())) {
                return Err(invalid(format!(
                    "Indexed env family of '{}' requires an array, a variadic argument, or a custom input",
                    self.name
                ))
                .suggest("Use a value family for lists and a record family for custom inputs"));
            }
        }
        if (self.env_absolute || self.env_empty.is_some()) && !self.reads_env() {
            return Err(invalid(format!(
                "Env options of '{}' require an env source",
                self.name
            )));
        }
        if self
            .json_schema
            .as_ref()
            .is_some_and(|schema| !schema.is_object() && !schema.is_boolean())
        {
            return Err(CliError::new(
                "INVALID_SCHEMA",
                "JSON Schema must be an object or boolean",
            ));
        }
        if (self.kind == Kind::Enum || self.choices_declared) && self.enum_values.is_empty() {
            return Err(CliError::new(
                "INVALID_SCHEMA",
                "A choice list needs at least one choice",
            ));
        }
        if !self.enum_values.is_empty()
            && !matches!(self.kind, Kind::String | Kind::Enum | Kind::Custom)
        {
            return Err(CliError::new(
                "INVALID_SCHEMA",
                "Text choices require a string, enum, or custom parser",
            ));
        }
        for spelling in self.spellings() {
            if spelling.is_empty()
                || spelling.starts_with('-')
                || spelling.chars().any(|c| c.is_whitespace() || c == '=')
            {
                return Err(CliError::new(
                    "INVALID_SCHEMA",
                    format!(
                        "Input spelling '{spelling}' must be non-empty without whitespace, leading dashes, or '='"
                    ),
                ));
            }
        }
        if self.min.zip(self.max).is_some_and(|(min, max)| min > max)
            || self
                .min_length
                .zip(self.max_length)
                .is_some_and(|(min, max)| min > max)
        {
            return Err(CliError::new("INVALID_SCHEMA", "Minimum exceeds maximum"));
        }
        #[cfg(feature = "regex")]
        if self.pattern.is_some() && self.compiled_pattern.is_none() {
            return Err(CliError::new(
                "INVALID_SCHEMA",
                "Invalid regular expression",
            ));
        }
        if let Some(element) = &self.element {
            element.validate_definition()?;
        }
        if let Some(default) = &self.native_default {
            if let Some(json) = self.default_validation_json(default) {
                crate::resolve::validate_default(self, &json)
                    .map_err(|e| CliError::new("INVALID_SCHEMA", e.message))?;
            }
            for validate in &self.native_validators {
                validate(default).map_err(|e| self.failure("INVALID_SCHEMA", &e.message, false))?;
            }
        }
        Ok(())
    }
    pub(crate) fn spellings(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.name.as_str())
            .chain(self.aliases.iter().map(|a| a.name.as_str()))
            .chain(self.negated_name.as_deref())
    }
    pub(crate) fn default_validation_json(&self, default: &NativeValue) -> Option<Value> {
        match &self.validation_encoder {
            Some(encode) => encode(default),
            None => default.json.clone(),
        }
    }
}

mod builder;
mod codecs;
pub mod value;
pub use builder::Arg;
pub use builder::ArgMarker;
pub use builder::Flag;
pub use builder::FlagMarker;
pub use builder::Input;
pub use builder::Optional;
pub use builder::Presence;
pub use builder::Required;
pub use builder::arg;
pub use builder::flag;
use codecs::parse_bytes;
#[cfg(feature = "chrono")]
use codecs::parse_date;
use codecs::parse_duration;
use codecs::parse_number;
