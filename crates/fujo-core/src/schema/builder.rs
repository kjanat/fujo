use super::codecs::collection_schema;
use super::codecs::typed_schema;
use super::*;
#[cfg(feature = "chrono")]
use chrono::DateTime;
#[cfg(feature = "chrono")]
use chrono::Utc;
use std::collections::BTreeMap;
use std::marker::PhantomData;

#[derive(Debug, Clone, Copy)]
pub struct FlagMarker;
#[derive(Debug, Clone, Copy)]
pub struct ArgMarker;
pub type Flag<T, P = Optional> = Input<T, P, FlagMarker>;
pub type Arg<T, P = Required> = Input<T, P, ArgMarker>;

#[derive(Debug, Clone, Copy)]
pub struct Optional;
#[derive(Debug, Clone, Copy)]
pub struct Required;
pub trait Presence<T> {
    type Output;
    type Ref<'a>
    where
        T: 'a;
    fn read(value: Option<T>, name: &str) -> Result<Self::Output>;
    fn read_ref<'a>(value: Option<&'a T>, name: &str) -> Result<Self::Ref<'a>>
    where
        T: 'a;
}
impl<T> Presence<T> for Optional {
    type Output = Option<T>;
    type Ref<'a>
        = Option<&'a T>
    where
        T: 'a;
    fn read(value: Option<T>, _: &str) -> Result<Self::Output> {
        Ok(value)
    }
    fn read_ref<'a>(value: Option<&'a T>, _: &str) -> Result<Self::Ref<'a>>
    where
        T: 'a,
    {
        Ok(value)
    }
}
impl<T> Presence<T> for Required {
    type Output = T;
    type Ref<'a>
        = &'a T
    where
        T: 'a;
    fn read(value: Option<T>, name: &str) -> Result<T> {
        value.ok_or_else(|| {
            CliError::new(
                "MISSING_RESOLVED_INPUT",
                format!("Input {name} has not been resolved"),
            )
        })
    }
    fn read_ref<'a>(value: Option<&'a T>, name: &str) -> Result<Self::Ref<'a>>
    where
        T: 'a,
    {
        value.ok_or_else(|| {
            CliError::new(
                "MISSING_RESOLVED_INPUT",
                format!("Input {name} has not been resolved"),
            )
        })
    }
}

/// An input declaration and its value type. Clone a completed handle to share it.
/// Builder methods create a new declaration with its own validation and decoding
/// rules. Registering it alongside the original can produce a name conflict.
#[derive(Debug)]
pub struct Input<T, P = Optional, S = FlagMarker> {
    pub(crate) schema: InputSchema,
    marker: PhantomData<InputType<T, P, S>>,
}
type InputType<T, P, S> = fn() -> (T, P, S);
pub(super) fn choice_list(choices: impl IntoIterator<Item = impl AsRef<str>>) -> Vec<String> {
    choices
        .into_iter()
        .map(|choice| choice.as_ref().to_owned())
        .collect()
}
impl<T, P, S> Clone for Input<T, P, S> {
    fn clone(&self) -> Self {
        Self {
            schema: self.schema.clone(),
            marker: PhantomData,
        }
    }
}
impl<T: 'static, P: 'static, S: 'static> Input<T, P, S> {
    pub fn typed_schema(&self) -> InputSchema {
        let mut schema = self.schema.clone();
        schema.native_type = Some(std::any::TypeId::of::<InputType<T, P, S>>());
        schema
    }
}
impl<T, P, S> Input<T, P, S> {
    // An edited clone gets a new declaration, including its validator and decoder.
    fn schema_mut(&mut self) -> &mut InputSchema {
        self.schema.identity = Arc::new(());
        &mut self.schema
    }
    pub(super) fn from_schema(schema: InputSchema) -> Self {
        Self {
            schema,
            marker: PhantomData,
        }
    }
    pub fn schema(&self) -> &InputSchema {
        &self.schema
    }
    pub fn into_schema(self) -> InputSchema {
        self.schema
    }
    /// Rejects explicit selection of both inputs, regardless of selection order.
    /// Defaults do not count as selections. Register both inputs in the
    /// applicable command scope.
    ///
    /// ```
    /// use fujo_core::{command::CommandSchema, schema::flag};
    /// let quiet = flag::boolean("quiet");
    /// let verbose = flag::boolean("verbose").conflicts_with(&quiet);
    /// let command = CommandSchema::new("run")
    ///     .flag(quiet.into_schema()).flag(verbose.into_schema());
    /// assert!(command.validate().is_ok());
    /// ```
    pub fn conflicts_with<U, Q, R>(mut self, other: &Input<U, Q, R>) -> Self {
        self.schema_mut().declaration.conflicts.push(InputRef {
            name: other.name().into(),
            surface: other.schema.surface,
        });
        self
    }
    /// Requires an explicit selection of `other` when this input is selected.
    /// Defaults do not satisfy the requirement. Register both inputs in the
    /// applicable command scope, as shown in [`Self::conflicts_with`].
    pub fn requires<U, Q, R>(mut self, other: &Input<U, Q, R>) -> Self {
        self.schema_mut().declaration.requires.push(InputRef {
            name: other.name().into(),
            surface: other.schema.surface,
        });
        self
    }
    pub fn name(&self) -> &str {
        &self.schema.name
    }
    pub fn describe(mut self, description: impl Into<String>) -> Self {
        self.schema_mut().declaration.description = description.into();
        self
    }

    pub fn env(mut self, name: impl Into<String>) -> Self {
        self.schema_mut().declaration.env_vars.push(name.into());
        self
    }
    /// Read the variable derived from the input's own name: `api-token` and
    /// `apiToken` both read `API_TOKEN`. A CLI env prefix still applies.
    ///
    /// ```
    /// use fujo_core::flag;
    /// let token = flag::string("apiToken").env_derived();
    /// assert_eq!(token.schema().env_names(Some("ACME_")), ["ACME_API_TOKEN"]);
    /// ```
    pub fn env_derived(mut self) -> Self {
        self.schema_mut().declaration.env_from_name = true;
        self
    }
    /// Read this input's variables exactly as written, ignoring the CLI env
    /// prefix. Use it for variables the CLI does not own, such as `HOME` or `CI`.
    pub fn env_absolute(mut self) -> Self {
        self.schema_mut().declaration.env_absolute = true;
        self
    }
    /// Treat an empty environment value as unset, so later sources apply.
    /// For an indexed family this covers the count variable only.
    pub fn env_empty_as_missing(mut self) -> Self {
        self.schema_mut().declaration.env_empty = Some(EnvEmpty::Missing);
        self
    }
    /// Read a numbered family of variables as this input's env source.
    ///
    /// Lists take a value family. Custom inputs receive the whole list, of
    /// strings for a value family or of objects for a record family.
    pub fn env_indexed(mut self, family: IndexedEnv) -> Self {
        self.schema_mut().declaration.env_indexed = Some(family);
        self
    }
    /// List this input under a named help section.
    pub fn group(mut self, name: impl Into<String>) -> Self {
        self.schema_mut().declaration.group = Some(name.into());
        self
    }
    /// Offer fixed completion suggestions. Other values remain accepted.
    pub fn suggestions(mut self, values: impl IntoIterator<Item = impl AsRef<str>>) -> Self {
        self.schema_mut().declaration.suggestions = choice_list(values);
        self
    }
    /// Compute completion candidates when a shell asks for them.
    ///
    /// The callback runs through the reserved `__complete` command. No action,
    /// middleware, prompt, stdin read, or config discovery takes place.
    /// Scripts offer the input's choices, suggestions, or paths instead when
    /// the program is missing or does not answer.
    pub fn complete(
        mut self,
        complete: impl Fn(&CompletionRequest<'_>) -> Result<Vec<String>> + Send + Sync + 'static,
    ) -> Self {
        let schema = self.schema_mut();
        schema.completer = Some(Arc::new(complete));
        schema.declaration.dynamic_completion = true;
        self
    }
    pub fn config(mut self, path: impl Into<String>) -> Self {
        self.schema_mut().declaration.config_path = Some(path.into());
        self
    }
    pub fn stdin(self) -> Self {
        self.stdin_with(StdinBinding::default())
    }
    pub fn stdin_with(mut self, binding: StdinBinding) -> Self {
        self.schema_mut().declaration.stdin = Some(binding);
        self
    }
    pub fn prompt(mut self, prompt: Prompt) -> Self {
        let schema = self.schema_mut();
        // A hidden answer must not be echoed back through diagnostics either.
        schema.declaration.sensitive |=
            prompt.kind == crate::prompt::PromptKind::Password || prompt.secret;
        schema.declaration.prompt = Some(prompt);
        self
    }
    pub fn hidden(mut self) -> Self {
        self.schema_mut().declaration.hidden = true;
        self
    }
    pub fn sensitive(mut self) -> Self {
        self.schema_mut().declaration.sensitive = true;
        self
    }
    pub fn deprecated(mut self, message: impl Into<String>) -> Self {
        self.schema_mut().declaration.deprecated = Some(message.into());
        self
    }
    pub fn value_hint(mut self, hint: impl Into<String>) -> Self {
        self.schema_mut().declaration.value_hint = Some(hint.into());
        self
    }
    pub fn encode_json(mut self, encode: impl Fn(&T) -> Value + Send + Sync + 'static) -> Self
    where
        T: Send + Sync + 'static,
    {
        let schema = self.schema_mut();
        if schema.validation_encoder.is_none() {
            schema.validation_encoder = schema.encoder.clone();
        }
        schema.encoder = Some(Arc::new(move |native| {
            native.inner.downcast_ref::<T>().map(&encode)
        }));
        if let Some(default) = &mut schema.native_default {
            default.json = schema.encoder.as_ref().and_then(|encode| encode(default));
        }
        if let Some(value) = &mut schema.missing_value {
            value.json = schema.encoder.as_ref().and_then(|encode| encode(value));
        }
        self
    }
    pub fn json_schema(mut self, schema: Value) -> Self {
        self.schema_mut().declaration.json_schema = Some(schema);
        self
    }
    pub fn default_description(mut self, description: impl Into<DefaultDescription>) -> Self {
        self.schema_mut().declaration.default_description = Some(description.into());
        self
    }
    pub fn hide_default(self) -> Self {
        self.default_description(DefaultDescription::Hidden)
    }
    pub fn choices(mut self, choices: impl IntoIterator<Item = impl AsRef<str>>) -> Self {
        let schema = self.schema_mut();
        if schema.kind == Kind::String {
            schema.declaration.kind = Kind::Enum;
        }
        schema.declaration.enum_values = choice_list(choices);
        schema.declaration.choices_declared = true;
        self
    }

    pub fn required(mut self) -> Input<T, Required, S> {
        self.schema_mut().declaration.default_description = None;
        self.schema.declaration.required = true;
        self.schema.native_default = None;
        Input::from_schema(self.schema)
    }
    pub fn optional(mut self) -> Input<T, Optional, S> {
        self.schema_mut().declaration.default_description = None;
        self.schema.declaration.required = false;
        self.schema.native_default = None;
        Input::from_schema(self.schema)
    }
    pub fn default(mut self, value: T) -> Input<T, Required, S>
    where
        T: Send + Sync + 'static,
    {
        self.schema_mut().declaration.required = false;
        self.schema.declaration.default_description = None;
        let mut native = NativeValue::new(value);
        native.json = self
            .schema
            .encoder
            .as_ref()
            .and_then(|encode| encode(&native));
        self.schema.native_default = Some(native);
        Input::from_schema(self.schema)
    }
    pub fn validate(mut self, validator: impl Fn(&T) -> Result<()> + Send + Sync + 'static) -> Self
    where
        T: Send + Sync + 'static,
    {
        self.schema_mut()
            .native_validators
            .push(Arc::new(move |v| validator(v.downcast_ref::<T>()?)));
        self
    }
}

impl<T, P> Input<T, P, FlagMarker> {
    pub fn alias(mut self, alias: impl Into<String>) -> Self {
        self.schema_mut().declaration.aliases.push(Alias {
            name: alias.into(),
            hidden: false,
        });
        self
    }
    pub fn hidden_alias(mut self, alias: impl Into<String>) -> Self {
        self.schema_mut().declaration.aliases.push(Alias {
            name: alias.into(),
            hidden: true,
        });
        self
    }
    pub fn duplicate(mut self, policy: DuplicatePolicy) -> Self {
        self.schema_mut().declaration.duplicate = policy;
        self
    }
    pub fn propagate(mut self) -> Self {
        self.schema_mut().declaration.propagate = true;
        self
    }
    /// Hide the flag from default help. `--help=all` and help topics show it,
    /// and it is still parsed and completed.
    pub fn advanced(mut self) -> Self {
        self.schema_mut().declaration.advanced = true;
        self
    }
    /// Take the next token as the value even when it starts with a dash, so
    /// `--token -v` and `--token --help` pass their literal text. A standalone
    /// `--` still ends options; write `--token=--` for that value.
    pub fn allow_hyphen_values(mut self) -> Self {
        self.schema_mut().declaration.allow_hyphen_values = true;
        self
    }
}
impl<T, P> Input<Vec<T>, P, FlagMarker> {
    /// Let one occurrence take several following values: `--include src tests`.
    /// Values stop at `--` or the next option.
    ///
    /// ```
    /// use fujo_core::schema::value;
    /// use fujo_core::{command::CommandSchema, flag, parse, resolve};
    /// let include = flag::array("include", value::string()).variadic();
    /// let command = CommandSchema::new("build").flag(include.clone().into_schema());
    /// let argv = ["--include", "src", "tests"].map(String::from);
    /// let parsed = parse::parse(&command, &argv, Default::default()).unwrap();
    /// let inputs = resolve::resolve(&command, &parsed, &Default::default()).unwrap();
    /// assert_eq!(inputs.get(&include).unwrap(), ["src", "tests"]);
    /// ```
    pub fn variadic(mut self) -> Self {
        self.schema_mut().declaration.variadic = true;
        self
    }
}

impl<T: Send + Sync + 'static, P> Input<T, P, FlagMarker> {
    /// Accept an attached value; use `implicit` when the flag appears alone.
    pub fn optional_value(mut self, implicit: T) -> Self {
        let schema = self.schema_mut();
        schema.declaration.value_arity = ValueArity::Optional;
        let mut value = NativeValue::new(implicit);
        value.json = schema.encoder.as_ref().and_then(|encode| encode(&value));
        schema.missing_value = Some(value);
        self
    }
}

mod sealed {
    pub trait Collection {}
    impl<T> Collection for Vec<T> {}
    impl<T> Collection for std::collections::BTreeMap<String, T> {}
}
pub trait Collection: sealed::Collection {}
impl<T: sealed::Collection> Collection for T {}
impl<T: Collection, P, S> Input<T, P, S> {
    pub fn separator(mut self, separator: impl Into<Delimiter>) -> Self {
        self.schema_mut().declaration.cli_split = Split::Delimiter(separator.into());
        self
    }
    pub fn split_cli(mut self, split: Split) -> Self {
        self.schema_mut().declaration.cli_split = split;
        self
    }
    pub fn split_env(mut self, split: Split) -> Self {
        self.schema_mut().declaration.env_split = split;
        self
    }
    pub fn split_stdin(mut self, split: Split) -> Self {
        self.schema_mut().declaration.stdin_split = split;
        self
    }
}
impl<T, P, S> Input<Vec<T>, P, S> {
    pub fn unique(mut self) -> Self {
        self.schema_mut().declaration.unique = true;
        self
    }
}
impl<T, P, S> Input<BTreeMap<String, T>, P, S> {
    pub fn duplicate_keys(mut self, policy: DuplicatePolicy) -> Self {
        self.schema_mut().declaration.duplicate_keys = policy;
        self
    }
}
impl<T, P> Input<T, P, ArgMarker> {
    pub fn variadic(self) -> Input<Vec<T>, P, ArgMarker>
    where
        T: Clone + Send + Sync + 'static,
    {
        let original = self.schema;
        let default = original.native_default.as_ref().map(|value| {
            vec![
                value
                    .downcast_ref::<T>()
                    .expect("typed positional default")
                    .clone(),
            ]
        });
        let completer = original.completer.clone();
        let mut element = original.clone();
        element.native_default = None;
        element.completer = None;
        element.declaration.default_description = None;
        element.declaration.required = false;
        element.declaration.env_from_name = false;
        element.declaration.env_absolute = false;
        element.declaration.env_empty = None;
        element.declaration.env_indexed = None;
        element.declaration.group = None;
        element.declaration.suggestions.clear();
        element.declaration.dynamic_completion = false;
        element.declaration.env_vars.clear();
        element.declaration.config_path = None;
        element.declaration.stdin = None;
        element.declaration.prompt = None;
        let mut schema = collection_schema::<T>(&original.name, Kind::Array, element);
        if let Some(default) = default {
            let mut native = NativeValue::new(default);
            native.json = schema.encoder.as_ref().and_then(|encode| encode(&native));
            schema.native_default = Some(native);
        }
        schema.declaration.surface = Surface::Arg;
        let original = original.declaration;
        schema.declaration.required = original.required;
        schema.declaration.conflicts = original.conflicts;
        schema.declaration.requires = original.requires;
        schema.declaration.description = original.description;
        schema.declaration.env_vars = original.env_vars;
        schema.declaration.env_from_name = original.env_from_name;
        schema.declaration.env_absolute = original.env_absolute;
        schema.declaration.env_empty = original.env_empty;
        schema.declaration.env_indexed = original.env_indexed;
        schema.declaration.group = original.group;
        schema.declaration.suggestions = original.suggestions;
        schema.declaration.dynamic_completion = original.dynamic_completion;
        schema.completer = completer;
        schema.declaration.config_path = original.config_path;
        schema.declaration.stdin = original.stdin;
        schema.declaration.prompt = original.prompt;
        schema.declaration.cli_split = original.cli_split;
        schema.declaration.env_split = original.env_split;
        schema.declaration.stdin_split = original.stdin_split;
        schema.declaration.variadic = true;
        schema.declaration.sensitive = original.sensitive;
        schema.declaration.hidden = original.hidden;
        schema.declaration.deprecated = original.deprecated;
        schema.declaration.value_hint = original.value_hint;
        schema.declaration.default_description = original.default_description;
        Input::from_schema(schema)
    }
}

impl<P, S> Input<String, P, S> {
    pub fn non_empty(mut self) -> Self {
        self.schema_mut().declaration.non_empty = true;
        self
    }
    pub fn min_length(mut self, min: usize) -> Self {
        self.schema_mut().declaration.min_length = Some(min);
        self
    }
    pub fn max_length(mut self, max: usize) -> Self {
        self.schema_mut().declaration.max_length = Some(max);
        self
    }
    #[cfg(feature = "regex")]
    pub fn pattern(mut self, pattern: impl Into<String>) -> Self {
        let pattern = pattern.into();
        self.schema_mut().compiled_pattern = Regex::new(&pattern).ok();
        self.schema.declaration.pattern = Some(pattern);
        self
    }
}
impl<P, S> Input<std::path::PathBuf, P, S> {
    pub fn path_checks(mut self, checks: impl Into<PathChecks>) -> Self {
        self.schema_mut().declaration.path_checks = Some(checks.into());
        self
    }
}
impl<P, S> Input<f64, P, S> {
    pub fn min(mut self, min: f64) -> Self {
        self.schema_mut().declaration.min = Some(min);
        self
    }
    pub fn max(mut self, max: f64) -> Self {
        self.schema_mut().declaration.max = Some(max);
        self
    }
    pub fn integer(mut self) -> Self {
        self.schema_mut().declaration.integer = true;
        self
    }
}
impl<P> Input<bool, P, FlagMarker> {
    pub fn negatable(mut self) -> Self {
        self.schema_mut().declaration.negated_name =
            Some(format!("no-{}", crate::parse::kebab(&self.schema.name)));
        self.schema.declaration.negation_explicit = false;
        self
    }
    pub fn negated_name(mut self, name: impl Into<String>) -> Self {
        self.schema_mut().declaration.negated_name = Some(name.into());
        self.schema.declaration.negation_explicit = true;
        self
    }
    /// Also accept a separate boolean value: `--enabled false`, `--enabled 1`.
    /// The bare flag still means `true`.
    pub fn separate_value(mut self) -> Self {
        self.schema_mut().declaration.separate_value = true;
        self
    }
}
#[cfg(feature = "url")]
impl<P, S> Input<url::Url, P, S> {
    pub fn protocols(mut self, protocols: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.schema_mut().declaration.protocols = protocols.into_iter().map(Into::into).collect();
        self
    }
}

pub mod flag {
    use super::*;
    pub fn string(name: &str) -> Input<String> {
        Input::from_schema(typed_schema::<String>(InputSchema::new(
            name,
            Kind::String,
            Surface::Flag,
        )))
    }
    pub fn number(name: &str) -> Input<f64> {
        Input::from_schema(typed_schema::<f64>(InputSchema::new(
            name,
            Kind::Number,
            Surface::Flag,
        )))
    }
    pub fn boolean(name: &str) -> Input<bool, Required> {
        Input::<bool>::from_schema(typed_schema::<bool>(InputSchema::new(
            name,
            Kind::Boolean,
            Surface::Flag,
        )))
        .default(false)
    }
    pub fn count(name: &str) -> Input<u64, Required> {
        Input::<u64>::from_schema(typed_schema::<u64>(InputSchema::new(
            name,
            Kind::Count,
            Surface::Flag,
        )))
        .default(0)
    }
    pub fn enumeration(
        name: &str,
        choices: impl IntoIterator<Item = impl AsRef<str>>,
    ) -> Input<String> {
        let mut schema = InputSchema::new(name, Kind::Enum, Surface::Flag);
        schema.declaration.enum_values = choice_list(choices);
        schema.declaration.choices_declared = true;
        Input::from_schema(typed_schema::<String>(schema))
    }
    pub fn array<T: Clone + Send + Sync + 'static>(
        name: &str,
        element: super::value::ValueParser<T>,
    ) -> Input<Vec<T>, Required> {
        Input::<Vec<T>>::from_schema(collection_schema::<T>(name, Kind::Array, element.schema))
            .default(vec![])
    }
    pub fn key_value(name: &str) -> Input<BTreeMap<String, String>, Required> {
        let mut element = super::value::string();
        element.schema.declaration.strict_string = true;
        key_value_of(name, element).default(BTreeMap::new())
    }
    pub fn key_value_of<T: Clone + Send + Sync + 'static>(
        name: &str,
        element: super::value::ValueParser<T>,
    ) -> Input<BTreeMap<String, T>> {
        Input::from_schema(collection_schema::<T>(name, Kind::KeyValue, element.schema))
    }
    pub fn custom<T: Send + Sync + 'static>(
        name: &str,
        decode: impl Fn(Value) -> Result<T> + Send + Sync + 'static,
    ) -> Input<T> {
        let mut schema = InputSchema::new(name, Kind::Custom, Surface::Flag);
        schema.native_decoder = Some(Arc::new(move |raw| {
            Ok(NativeValue::new(decode(raw.clone())?))
        }));
        Input::from_schema(schema)
    }
    pub fn parse<T>(name: &str) -> Input<T>
    where
        T: std::str::FromStr + Send + Sync + 'static,
        T::Err: std::fmt::Display,
    {
        let mut input = custom(name, |raw| {
            let text = if let Some(text) = raw.as_str() {
                text.to_owned()
            } else if raw.is_number() || raw.is_boolean() {
                raw.to_string()
            } else {
                return Err(CliError::validation(
                    "TYPE_MISMATCH",
                    "Expected a scalar value",
                ));
            };
            text.parse::<T>()
                .map_err(|e| CliError::validation("CONSTRAINT_VIOLATED", e.to_string()))
        });
        input.schema.encoder = Some(Arc::new(|native| {
            crate::value::primitive_json(native.inner.as_ref())
        }));
        input.schema.declaration.json_schema = crate::value::primitive_schema::<T>();
        input
    }
    #[cfg(feature = "url")]
    pub fn url(name: &str) -> Input<url::Url> {
        Input::from_schema(typed_schema::<url::Url>(InputSchema::new(
            name,
            Kind::Url,
            Surface::Flag,
        )))
    }
    pub fn path(name: &str) -> Input<std::path::PathBuf> {
        Input::from_schema(typed_schema::<std::path::PathBuf>(InputSchema::new(
            name,
            Kind::Path,
            Surface::Flag,
        )))
    }
    #[cfg(feature = "chrono")]
    pub fn date(name: &str) -> Input<DateTime<Utc>> {
        Input::from_schema(typed_schema::<DateTime<Utc>>(InputSchema::new(
            name,
            Kind::Date,
            Surface::Flag,
        )))
    }
    pub fn duration(name: &str) -> Input<std::time::Duration> {
        let mut schema = InputSchema::new(name, Kind::Duration, Surface::Flag);
        schema.native_decoder = Some(Arc::new(|json| {
            let millis = json
                .as_f64()
                .ok_or_else(|| CliError::validation("TYPE_MISMATCH", "Expected milliseconds"))?;
            let value = std::time::Duration::try_from_secs_f64(millis / 1000.0).map_err(|_| {
                CliError::validation("CONSTRAINT_VIOLATED", "Duration out of range")
            })?;
            Ok(NativeValue {
                inner: Arc::new(value),
                json: Some(json.clone()),
                sensitive: false,
            })
        }));
        schema.encoder = Some(Arc::new(|native| {
            Some(json!(
                native
                    .inner
                    .downcast_ref::<std::time::Duration>()?
                    .as_secs_f64()
                    * 1000.0
            ))
        }));
        Input::from_schema(schema)
    }
    pub fn bytes(name: &str) -> Input<u64> {
        let mut schema = InputSchema::new(name, Kind::Bytes, Surface::Flag);
        schema.native_decoder = Some(Arc::new(|json| {
            let bytes = json
                .as_f64()
                .ok_or_else(|| CliError::validation("TYPE_MISMATCH", "Expected bytes"))?;
            if bytes < 0.0 || bytes >= u64::MAX as f64 {
                return Err(CliError::validation(
                    "CONSTRAINT_VIOLATED",
                    "Byte size out of range",
                ));
            }
            Ok(NativeValue {
                inner: Arc::new(bytes.round() as u64),
                json: Some(json.clone()),
                sensitive: false,
            })
        }));
        schema.encoder = Some(Arc::new(|native| {
            Some(json!(native.inner.downcast_ref::<u64>()?))
        }));
        Input::from_schema(schema)
    }
}

pub mod arg {
    use super::*;
    fn positional<T, P>(mut flag: Input<T, P>) -> Input<T, Required, ArgMarker> {
        flag.schema.declaration.surface = Surface::Arg;
        flag.schema.declaration.required = true;
        flag.schema.native_default = None;
        Input::from_schema(flag.schema)
    }
    pub fn string(name: &str) -> Input<String, Required, ArgMarker> {
        positional(flag::string(name))
    }
    pub fn number(name: &str) -> Input<f64, Required, ArgMarker> {
        positional(flag::number(name))
    }
    pub fn boolean(name: &str) -> Input<bool, Required, ArgMarker> {
        positional(flag::boolean(name))
    }
    pub fn enumeration(
        name: &str,
        choices: impl IntoIterator<Item = impl AsRef<str>>,
    ) -> Input<String, Required, ArgMarker> {
        positional(flag::enumeration(name, choices))
    }
    pub fn custom<T: Send + Sync + 'static>(
        name: &str,
        decode: impl Fn(Value) -> Result<T> + Send + Sync + 'static,
    ) -> Input<T, Required, ArgMarker> {
        positional(flag::custom(name, decode))
    }
    pub fn parse<T>(name: &str) -> Input<T, Required, ArgMarker>
    where
        T: std::str::FromStr + Send + Sync + 'static,
        T::Err: std::fmt::Display,
    {
        positional(flag::parse(name))
    }
    pub fn key_value(name: &str) -> Input<BTreeMap<String, String>, Required, ArgMarker> {
        positional(flag::key_value(name))
    }
    #[cfg(feature = "url")]
    pub fn url(name: &str) -> Input<url::Url, Required, ArgMarker> {
        positional(flag::url(name))
    }
    pub fn path(name: &str) -> Input<std::path::PathBuf, Required, ArgMarker> {
        positional(flag::path(name))
    }
    #[cfg(feature = "chrono")]
    pub fn date(name: &str) -> Input<DateTime<Utc>, Required, ArgMarker> {
        positional(flag::date(name))
    }
    pub fn duration(name: &str) -> Input<std::time::Duration, Required, ArgMarker> {
        positional(flag::duration(name))
    }
    pub fn bytes(name: &str) -> Input<u64, Required, ArgMarker> {
        positional(flag::bytes(name))
    }
}

impl<T, P> Input<BTreeMap<String, T>, P, ArgMarker> {
    pub fn variadic_entries(mut self) -> Self {
        self.schema_mut().declaration.variadic = true;
        self
    }
}
