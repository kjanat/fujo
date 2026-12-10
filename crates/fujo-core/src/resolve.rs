use crate::CliError;
use crate::Result;
use crate::command::CommandSchema;
use crate::parse::Occurrence;
use crate::parse::Parsed;
use crate::parse::decode_element;
use crate::parse::project;
use crate::prompt::Prepared;
use crate::prompt::Prompt;
use crate::prompt::PromptEngine;
use crate::prompt::PromptKind;
use crate::schema::Input;
use crate::schema::InputSchema;
use crate::schema::Kind;
use crate::schema::PathType;
use crate::schema::Presence;
use crate::schema::Split;
use crate::schema::StdinWhen;
use crate::schema::Surface;
use crate::schema::ValueArity;
use crate::value::NativeValue;
use serde::Serialize;
use serde_json::Value;
use serde_json::json;
use std::collections::BTreeMap;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Stage {
    Cli,
    Stdin,
    Env,
    Config,
    Prompt,
    Default,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct Provenance {
    pub stage: Stage,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trigger: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub env_var: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub config_path: Option<String>,
    /// The count variable of an indexed environment family.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub count: Option<String>,
    /// The member variables an indexed environment family was read from.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub env_vars: Option<Vec<String>>,
}
impl Provenance {
    fn at(stage: Stage) -> Self {
        Self {
            stage,
            via: None,
            trigger: None,
            env_var: None,
            config_path: None,
            count: None,
            env_vars: None,
        }
    }
}
pub fn was_explicit(source: Option<&Provenance>) -> bool {
    source.is_some_and(|s| s.stage != Stage::Default)
}
#[derive(Debug, Clone, Default, Serialize)]
pub struct InputSources {
    pub flags: BTreeMap<String, Provenance>,
    pub args: BTreeMap<String, Provenance>,
}

pub trait FileSystem: Send + Sync {
    fn stat(&self, path: &Path) -> Result<Option<PathType>>;
    fn mkdir(&self, path: &Path) -> Result<()>;
}
pub type Interactive =
    Arc<dyn Fn(&Resolved) -> Result<BTreeMap<String, Option<crate::prompt::Prompt>>> + Send + Sync>;
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CheckPolicy {
    #[default]
    Available,
    Required,
    Disabled,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum SkipReason {
    MissingFilesystem,
    Disabled,
}
#[derive(Debug, Clone, Serialize)]
pub struct SkippedCheck {
    pub name: String,
    pub surface: Surface,
    pub checks: crate::schema::PathChecks,
    pub reason: SkipReason,
}
#[derive(Clone, Default)]
#[non_exhaustive]
pub struct ResolveOptions {
    pub env: BTreeMap<String, String>,
    /// Namespace prepended to relative environment variable names.
    pub env_prefix: Option<String>,
    pub config: Value,
    pub stdin: Option<String>,
    pub prompter: Option<Arc<dyn PromptEngine>>,
    pub filesystem: Option<Arc<dyn FileSystem>>,
    pub filesystem_policy: CheckPolicy,
    pub interactive: Option<Interactive>,
}
#[derive(Debug, Clone, Default)]
pub struct Resolved {
    pub flags: BTreeMap<String, NativeValue>,
    pub args: BTreeMap<String, NativeValue>,
    pub sources: InputSources,
    pub deprecations: Vec<String>,
    pub skipped_checks: Vec<SkippedCheck>,
}
impl Resolved {
    pub fn get<T: Clone + Send + Sync + 'static, P: Presence<T>, S>(
        &self,
        input: &Input<T, P, S>,
    ) -> Result<P::Output> {
        let value = match input.schema().surface {
            Surface::Flag => &self.flags,
            Surface::Arg => &self.args,
        }
        .get(input.name());
        P::read(
            value.map(|v| v.downcast_ref::<T>().cloned()).transpose()?,
            input.name(),
        )
    }
    pub fn get_ref<T: 'static, P: Presence<T>, S>(
        &self,
        input: &Input<T, P, S>,
    ) -> Result<P::Ref<'_>> {
        P::read_ref(self.peek(input)?, input.name())
    }
    pub fn peek<T: 'static, P, S>(&self, input: &Input<T, P, S>) -> Result<Option<&T>> {
        match input.schema().surface {
            Surface::Flag => &self.flags,
            Surface::Arg => &self.args,
        }
        .get(input.name())
        .map(|v| v.downcast_ref())
        .transpose()
    }
    pub fn json(&self) -> Value {
        let surface = |values: &BTreeMap<String, NativeValue>| {
            Value::Object(
                values
                    .iter()
                    .filter_map(|(k, v)| {
                        if v.sensitive {
                            Some((k.clone(), json!("[redacted]")))
                        } else {
                            v.json.clone().map(|v| (k.clone(), v))
                        }
                    })
                    .collect(),
            )
        };
        json!({ "flags": surface(&self.flags), "args": surface(&self.args) })
    }
}

pub fn resolve(
    schema: &CommandSchema,
    parsed: &Parsed,
    options: &ResolveOptions,
) -> Result<Resolved> {
    let mut resolved = Resolved::default();
    let mut errors = vec![];
    // Where each input's first-pass failure sits in `errors`.
    let mut hard_errors = BTreeMap::new();
    for input in schema.flags.iter().chain(&schema.args) {
        let occurrences = match input.surface {
            Surface::Flag => &parsed.flag_occurrences,
            Surface::Arg => &parsed.arg_occurrences,
        }
        .get(&input.name);
        match resolve_input(input, occurrences.map(Vec::as_slice), options, false) {
            Ok(Some((value, source))) => {
                record(&mut resolved, input, value, source);
            }
            Ok(None) => {}
            Err(error) => {
                if error.name == crate::error::ErrorKind::Cli {
                    return Err(error);
                }
                hard_errors.insert((input.surface as u8, input.name.clone()), errors.len());
                errors.push(error);
            }
        }
    }
    let interactive = options
        .interactive
        .as_ref()
        .map(|interactive| interactive(&resolved))
        .transpose()?
        .unwrap_or_default();
    for input in schema.flags.iter().chain(&schema.args) {
        let chosen = interactive
            .get(&input.name)
            .filter(|_| input.surface == Surface::Flag);
        // A hidden or secret prompt chosen for this run makes the input
        // sensitive, as `Input::prompt` does for one attached to the declaration.
        let hidden = matches!(chosen, Some(Some(prompt)) if prompt.kind == PromptKind::Hidden || prompt.secret);
        let values = if input.surface == Surface::Flag {
            &mut resolved.flags
        } else {
            &mut resolved.args
        };
        if let Some(value) = values.get_mut(&input.name) {
            value.sensitive |= hidden;
            continue;
        }
        if let Some(&index) = hard_errors.get(&(input.surface as u8, input.name.clone())) {
            // The failure was worded before the prompt was chosen. It stands,
            // and the rejected value is neither read again nor asked for.
            if hidden {
                redact(input, &mut errors[index], options);
            }
            continue;
        }
        let mut input = input.clone();
        if let Some(prompt) = chosen {
            input.declaration.prompt = prompt.clone();
            input.declaration.sensitive |= hidden;
        }
        match resolve_input(&input, None, options, true) {
            Ok(Some((value, source))) => record(&mut resolved, &input, value, source),
            Ok(None) => {}
            Err(error) => {
                if error.name == crate::error::ErrorKind::Cli {
                    return Err(error);
                }
                errors.push(error);
            }
        }
    }
    if errors.is_empty() {
        let explicit = |name: &str, surface: Surface| {
            was_explicit(match surface {
                Surface::Flag => resolved.sources.flags.get(name),
                Surface::Arg => resolved.sources.args.get(name),
            })
        };
        for input in schema.flags.iter().chain(&schema.args) {
            if !explicit(&input.name, input.surface) {
                continue;
            }
            for target in &input.conflicts {
                if explicit(&target.name, target.surface) {
                    return Err(CliError::parse(
                        "CONFLICTING_INPUTS",
                        format!("{} conflicts with {}", input.display_name(), target.name),
                    ));
                }
            }
            for target in &input.requires {
                if !explicit(&target.name, target.surface) {
                    return Err(CliError::parse(
                        "REQUIRED_INPUT",
                        format!("{} requires {}", input.display_name(), target.name),
                    ));
                }
            }
        }
        for input in schema.flags.iter().chain(&schema.args) {
            let value = match input.surface {
                Surface::Flag => resolved.flags.get(&input.name),
                Surface::Arg => resolved.args.get(&input.name),
            };
            if let Some(value) = value
                && let Err(mut error) =
                    validate_native_paths(input, value, options, &mut resolved.skipped_checks)
            {
                // A prompt chosen for this run may have made the value a secret.
                if value.sensitive {
                    input.redact(&mut error);
                }
                errors.push(error);
            }
        }
    }
    if errors.is_empty() {
        Ok(resolved)
    } else {
        let mut errors = errors.into_iter();
        Err(CliError::aggregate(
            errors.next().expect("non-empty error list"),
            errors,
        ))
    }
}
/// Reword a failure that was built before a prompt chosen for this run made
/// its input sensitive, to what a sensitive declaration would have reported.
fn redact(input: &InputSchema, error: &mut CliError, options: &ResolveOptions) {
    input.redact(error);
    if let Some(family) = &input.env_indexed {
        let count_var = input.env_name(&family.count, options.env_prefix.as_deref());
        if let Some(raw) = options.env.get(&count_var) {
            error.message = error.message.replace(
                &format!("count '{raw}' from env {count_var}"),
                &format!("count '[redacted]' from env {count_var}"),
            );
        }
    }
}
fn record(
    resolved: &mut Resolved,
    input: &InputSchema,
    mut value: NativeValue,
    source: Provenance,
) {
    value.sensitive = input.sensitive;
    if source.stage != Stage::Default
        && let Some(message) = &input.deprecated
    {
        resolved
            .deprecations
            .push(format!("{} is deprecated: {message}", input.display_name()));
    }
    match input.surface {
        Surface::Flag => {
            resolved.flags.insert(input.name.clone(), value);
            resolved.sources.flags.insert(input.name.clone(), source);
        }
        Surface::Arg => {
            resolved.args.insert(input.name.clone(), value);
            resolved.sources.args.insert(input.name.clone(), source);
        }
    }
}
enum SelectedValue {
    Json(Value),
    Native(NativeValue),
}

fn resolve_input(
    input: &InputSchema,
    occurrences: Option<&[Occurrence]>,
    options: &ResolveOptions,
    later: bool,
) -> Result<Option<(NativeValue, Provenance)>> {
    let mut selected = None;
    if let Some(occurrences) = occurrences {
        let mut expanded = vec![];
        let mut stdin = false;
        for occurrence in occurrences {
            if matches!(occurrence, Occurrence::Stdin) {
                stdin = true;
                if let Some(buffer) = options.stdin.as_ref() {
                    expanded.extend(stdin_occurrences(input, buffer)?);
                } else if input.collection() {
                    return Err(CliError::validation(
                        "MISSING_STDIN",
                        format!("{} requires stdin", input.display_name()),
                    ));
                }
            } else {
                expanded.push(occurrence.clone());
            }
        }
        let mut source = Provenance::at(Stage::Cli);
        if stdin {
            source.via = Some("stdin".into());
            source.trigger = Some("dash".into());
        }
        if !expanded.is_empty() || input.collection() {
            if expanded.iter().any(|o| matches!(o, Occurrence::Path(_))) {
                let mut paths = vec![];
                for value in &expanded {
                    let path = match value {
                        Occurrence::Path(path) => path.clone(),
                        Occurrence::Value(value) => {
                            PathBuf::from(value.as_str().ok_or_else(|| {
                                CliError::parse("INVALID_VALUE", "Expected a path")
                            })?)
                        }
                        _ => return Err(CliError::parse("INVALID_VALUE", "Expected a path")),
                    };
                    if !input.unique || !paths.contains(&path) {
                        paths.push(path);
                    }
                }
                let native = if input.collection() {
                    NativeValue::new(paths)
                } else {
                    NativeValue::new(paths.pop().expect("path occurrence"))
                };
                selected = Some((SelectedValue::Native(native), source));
            } else if expanded.last() == Some(&Occurrence::MissingValue) {
                let value = input
                    .missing_value
                    .clone()
                    .ok_or_else(|| CliError::new("INVALID_SCHEMA", "Missing implicit value"))?;
                selected = Some((SelectedValue::Native(value), source));
            } else {
                selected = Some((
                    SelectedValue::Json(project(input, &expanded, Stage::Cli)?),
                    source,
                ));
            }
        }
    }
    if selected.is_none()
        && input.stdin.is_some_and(|s| s.reads_missing())
        && let Some(buffer) = &options.stdin
    {
        let source = Provenance {
            via: Some("stdin".into()),
            trigger: Some("fallback".into()),
            ..Provenance::at(Stage::Stdin)
        };
        selected = Some((
            SelectedValue::Json(project(
                input,
                &stdin_occurrences(input, buffer)?,
                Stage::Stdin,
            )?),
            source,
        ));
    }
    if selected.is_none() {
        let prefix = options.env_prefix.as_deref();
        let skip_empty = input.env_empty.is_some();
        for env in input.env_names(prefix) {
            if let Some(value) = options
                .env
                .get(&env)
                .filter(|value| !(skip_empty && value.is_empty()))
            {
                selected = Some((
                    SelectedValue::Json(coerce(input, json!(value), &input.env_split, Stage::Env)?),
                    Provenance {
                        env_var: Some(env),
                        ..Provenance::at(Stage::Env)
                    },
                ));
                break;
            }
        }
        if selected.is_none()
            && let Some(family) = &input.env_indexed
        {
            selected = indexed_env(input, family, options)?;
        }
    }
    if selected.is_none()
        && let Some(path) = &input.config_path
        && let Some(value) = config_value(&options.config, path).filter(|v| !v.is_null())
    {
        selected = Some((
            SelectedValue::Json(coerce(
                input,
                value.clone(),
                &input.env_split,
                Stage::Config,
            )?),
            Provenance {
                config_path: Some(path.clone()),
                ..Provenance::at(Stage::Config)
            },
        ));
    }
    if selected.is_none() && !later {
        return Ok(None);
    }
    if selected.is_none()
        && let (Some(prompt), Some(engine)) = (&input.prompt, &options.prompter)
    {
        let mut prompt = prompt.clone();
        let compatible = match input.kind {
            Kind::Count | Kind::KeyValue => false,
            Kind::Boolean => prompt.kind == PromptKind::Confirm,
            Kind::Array => prompt.kind == PromptKind::Multiselect,
            Kind::Custom => true,
            Kind::Enum => matches!(prompt.kind, PromptKind::Input | PromptKind::Select),
            Kind::String | Kind::Path => matches!(
                prompt.kind,
                PromptKind::Input | PromptKind::Select | PromptKind::Hidden
            ),
            _ => prompt.kind == PromptKind::Input,
        };
        if !compatible {
            return Err(input.failure(
                "CONSTRAINT_VIOLATED",
                "Prompt kind is incompatible with the input",
                false,
            ));
        }
        if prompt.choices.is_empty() && input.kind == Kind::Enum {
            prompt.choices = input
                .enum_values
                .iter()
                .map(|v| crate::prompt::Choice::new(v.as_str(), v))
                .collect();
        }
        // An unanswered or declined prompt falls through to the default, except a
        // hidden one, which has no default worth guessing. Answers rejected until
        // the retries run out end the run for every prompt.
        let hidden = prompt.kind == PromptKind::Hidden;
        let prepare = |answer| prepare_answer(input, &prompt, answer);
        let answer = match crate::prompt::present_with(engine.as_ref(), &prompt, prepare)? {
            crate::prompt::Asked::Value(value) => Some(value),
            crate::prompt::Asked::Unanswered if hidden => {
                return Err(crate::prompt::cancelled());
            }
            crate::prompt::Asked::Invalid if hidden => return Err(crate::prompt::invalid()),
            crate::prompt::Asked::Exhausted => return Err(crate::prompt::invalid()),
            crate::prompt::Asked::Unanswered | crate::prompt::Asked::Invalid => None,
        };
        if let Some(value) = answer {
            selected = Some((
                SelectedValue::Json(coerce(input, value, &input.env_split, Stage::Prompt)?),
                Provenance::at(Stage::Prompt),
            ));
        }
    }
    let (native, source) = if let Some((value, source)) = selected {
        let mut native = match value {
            SelectedValue::Native(native) => native,
            SelectedValue::Json(value) => input
                .native_decoder
                .as_ref()
                .ok_or_else(|| CliError::new("INVALID_SCHEMA", "Missing native codec"))?(
                &value
            )
            .map_err(|e| input.failure(&e.code, &e.message, source.stage == Stage::Cli))?,
        };
        if let Some(encode) = &input.encoder {
            native.json = encode(&native);
        }
        (native, source)
    } else if let Some(default) = &input.native_default {
        (default.clone(), Provenance::at(Stage::Default))
    } else if input.required {
        return Err(CliError::validation(
            if input.surface == Surface::Flag {
                "REQUIRED_FLAG"
            } else {
                "REQUIRED_ARG"
            },
            format!("Required {} is missing", input.display_name()),
        )
        .suggest(required_hint(input, options.env_prefix.as_deref())));
    } else {
        return Ok(None);
    };
    for validate in &input.native_validators {
        validate(&native).map_err(|e| input.failure(&e.code, &e.message, false))?;
    }
    Ok(Some((native, source)))
}
/// Read a prompt answer for an input.
///
/// A person types text, but a scripted or custom engine may answer in the
/// input's own shape, and a collection's text splits like its env value.
fn prepare_answer(input: &InputSchema, prompt: &Prompt, answer: Value) -> Prepared {
    match &answer {
        // The decoder reads a native answer. A validator only reads text.
        other
            if prompt.kind == PromptKind::Input
                && !other.is_string()
                && !prompt.has_validator() =>
        {
            // An enum's decoder reads text only.
            if prompt.offers(&answer) && input.kind != crate::schema::Kind::Enum {
                Prepared::Value(answer)
            } else {
                Prepared::Retry(prompt.off_list())
            }
        }
        Value::String(text)
            if prompt.kind == PromptKind::Multiselect
                && input.collection()
                && !text.trim().is_empty() =>
        {
            match input.env_split.values(text) {
                Ok(parts) => prompt.prepare(Value::Array(
                    parts
                        .into_iter()
                        .map(|part| match part {
                            Value::String(part) => Value::String(part.trim().to_owned()),
                            other => other,
                        })
                        .collect(),
                )),
                // Text that does not split is the decoder's error to word.
                Err(_) => Prepared::Value(answer),
            }
        }
        _ => prompt.prepare(answer),
    }
}
/// Name the sources a missing required input could have come from.
///
/// Only the first of several environment variables is named.
fn required_hint(input: &InputSchema, prefix: Option<&str>) -> String {
    let name = input.display_name();
    let flag = input.surface == Surface::Flag;
    let mut sources = vec![];
    if input.accepts_argv() {
        sources.push(match (flag, input.kind) {
            (true, Kind::Boolean | Kind::Count) => format!("Provide {name}"),
            // A separate word after an optional-value flag is a positional.
            (true, _) if input.value_arity == ValueArity::Optional => {
                format!("Provide {name}=<value>")
            }
            (true, _) => format!("Provide {name} <value>"),
            (false, _) if input.variadic => format!("Provide at least one value for {name}"),
            (false, _) => format!("Provide a value for {name}"),
        });
    }
    if let Some(stdin) = input.stdin {
        let dash = if flag {
            format!("pass {name} -")
        } else {
            "pass '-'".to_owned()
        };
        sources.push(match (stdin.argv, stdin.when) {
            (false, _) => "pipe a value to stdin".to_owned(),
            (true, StdinWhen::Dash) => format!("{dash} to read stdin"),
            (true, StdinWhen::Missing) => "pipe a value to stdin".to_owned(),
            (true, StdinWhen::DashOrMissing) => format!("pipe a value to stdin or {dash}"),
        });
    }
    if let Some(env) = input.env_names(prefix).into_iter().next() {
        sources.push(format!("set {env}"));
    } else if let Some(family) = &input.env_indexed {
        let count = input.env_name(&family.count, prefix);
        sources.push(format!("set {count} and its entries"));
    }
    if let Some(path) = &input.config_path {
        sources.push(format!("add {path} to config"));
    }
    let mut text = match sources.as_slice() {
        [] => String::new(),
        [only] => only.clone(),
        [first, second] => format!("{first} or {second}"),
        [rest @ .., last] => format!("{}, or {last}", rest.join(", ")),
    };
    if let Some(first) = text.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    text
}
/// Read an indexed environment family that claimed the input.
///
/// An unset count supplies nothing. Once the count is set, a malformed count
/// or a missing member is an error, never a fall-through to a later source.
fn indexed_env(
    input: &InputSchema,
    family: &crate::schema::IndexedEnv,
    options: &ResolveOptions,
) -> Result<Option<(SelectedValue, Provenance)>> {
    let prefix = options.env_prefix.as_deref();
    let count_var = input.env_name(&family.count, prefix);
    let Some(raw) = options
        .env
        .get(&count_var)
        .filter(|raw| !(input.env_empty.is_some() && raw.is_empty()))
    else {
        return Ok(None);
    };
    let label = match input.surface {
        Surface::Flag => format!("flag --{}", input.name),
        Surface::Arg => format!("argument <{}>", input.name),
    };
    let shown = if input.sensitive { "[redacted]" } else { raw };
    let canonical = raw == "0"
        || (raw.bytes().all(|b| b.is_ascii_digit()) && !raw.starts_with('0') && !raw.is_empty());
    if !canonical {
        return Err(CliError::validation(
            "TYPE_MISMATCH",
            format!("Invalid indexed env count '{shown}' from env {count_var} for {label}"),
        )
        .suggest(format!(
            "Set {count_var} to a non-negative integer without a sign or leading zeros"
        )));
    }
    let limit = crate::schema::MAX_INDEXED_ENV_COUNT;
    let count = raw.parse::<usize>().ok().filter(|count| *count <= limit);
    let Some(count) = count else {
        return Err(CliError::validation(
            "CONSTRAINT_VIOLATED",
            format!(
                "Indexed env count '{shown}' from env {count_var} for {label} exceeds the limit of {limit}"
            ),
        )
        .suggest(format!("Set {count_var} to at most {limit}")));
    };
    let mut entries = vec![];
    let mut env_vars = vec![];
    for index in 0..count {
        let mut record = serde_json::Map::new();
        let mut single = None;
        for ((field, _), logical) in family.members().zip(family.member_names(index)) {
            let name = input.env_name(&logical, prefix);
            let Some(value) = options.env.get(&name) else {
                let noun = if count == 1 { "entry" } else { "entries" };
                return Err(CliError::validation(
                    "CONSTRAINT_VIOLATED",
                    format!(
                        "Env {count_var} declares {count} {noun} for {label}, but {name} is not set"
                    ),
                )
                .suggest(format!("Set {name}, or set {count_var} to {index}")));
            };
            match field {
                Some(field) => {
                    record.insert(field.to_owned(), json!(value));
                }
                None => single = Some(json!(value)),
            }
            env_vars.push(name);
        }
        entries.push(single.unwrap_or(Value::Object(record)));
    }
    let value = if input.collection() {
        project(
            input,
            &entries
                .into_iter()
                .map(|entry| decode_element(input, entry, Stage::Env).map(Occurrence::Value))
                .collect::<Result<Vec<_>>>()?,
            Stage::Env,
        )?
    } else {
        input.decode_scalar(Value::Array(entries), Stage::Env)?
    };
    Ok(Some((
        SelectedValue::Json(value),
        Provenance {
            via: Some("indexed".into()),
            count: Some(count_var),
            env_vars: Some(env_vars),
            ..Provenance::at(Stage::Env)
        },
    )))
}
/// Copy the environment variables a command's inputs read into `env`.
///
/// Variables already present are kept, so injected values win over the
/// process environment.
pub fn collect_env(
    schema: &CommandSchema,
    prefix: Option<&str>,
    read: impl Fn(&str) -> Option<String>,
    env: &mut BTreeMap<String, String>,
) {
    let fetch = |name: String, env: &mut BTreeMap<String, String>| {
        if !env.contains_key(&name)
            && let Some(value) = read(&name)
        {
            env.insert(name, value);
        }
    };
    for input in schema.flags.iter().chain(&schema.args) {
        for name in input.env_names(prefix) {
            fetch(name, env);
        }
        let Some(family) = &input.env_indexed else {
            continue;
        };
        let count_var = input.env_name(&family.count, prefix);
        fetch(count_var.clone(), env);
        let count = env
            .get(&count_var)
            .and_then(|raw| raw.parse::<usize>().ok())
            .filter(|count| *count <= crate::schema::MAX_INDEXED_ENV_COUNT)
            .unwrap_or(0);
        for index in 0..count {
            for logical in family.member_names(index) {
                fetch(input.env_name(&logical, prefix), env);
            }
        }
    }
}
/// Check a command's constraints against the inputs that were supplied.
///
/// Defaults do not count, and a boolean flag counts only when it is `true`.
pub fn check_constraints(schema: &CommandSchema, resolved: &Resolved) -> Result<()> {
    let supplied = |target: &crate::schema::InputRef| {
        let (sources, values) = match target.surface {
            Surface::Flag => (&resolved.sources.flags, &resolved.flags),
            Surface::Arg => (&resolved.sources.args, &resolved.args),
        };
        if !was_explicit(sources.get(&target.name)) {
            return false;
        }
        let boolean = schema.flags.iter().chain(&schema.args).any(|input| {
            input.name == target.name
                && input.surface == target.surface
                && input.kind == Kind::Boolean
                && input.surface == Surface::Flag
        });
        !boolean
            || values
                .get(&target.name)
                .and_then(|value| value.downcast_ref::<bool>().ok())
                .copied()
                == Some(true)
    };
    schema
        .constraints
        .iter()
        .try_for_each(|constraint| constraint.check(supplied))
}
pub(crate) fn validate_default(input: &InputSchema, value: &Value) -> Result<()> {
    if input.kind == Kind::Array {
        let array = value
            .as_array()
            .ok_or_else(|| input.failure("TYPE_MISMATCH", "Expected an array default", false))?;
        for value in array {
            validate_default(input.element.as_deref().expect("array element"), value)?;
        }
        input.validate_scalar(value)
    } else if input.kind == Kind::KeyValue {
        let values = value
            .as_object()
            .ok_or_else(|| input.failure("TYPE_MISMATCH", "Expected an entry default", false))?;
        for value in values.values() {
            validate_default(input.element.as_deref().expect("entry element"), value)?;
        }
        input.validate_scalar(value)
    } else {
        input
            .decode_scalar(value.clone(), Stage::Default)
            .map(|_| ())
    }
}
fn stdin_occurrences(input: &InputSchema, buffer: &str) -> Result<Vec<Occurrence>> {
    if input.collection() {
        collection_text(input, buffer, &input.stdin_split, Stage::Stdin)
    } else {
        let raw = if input.stdin.is_some_and(|s| s.trim)
            || !matches!(input.kind, Kind::String | Kind::Path | Kind::Custom)
        {
            strip_terminator(buffer)
        } else {
            buffer
        };
        Ok(vec![Occurrence::Value(
            input.decode_scalar(json!(raw), Stage::Stdin)?,
        )])
    }
}
pub fn strip_terminator(text: &str) -> &str {
    text.strip_suffix("\r\n")
        .or_else(|| text.strip_suffix('\n'))
        .or_else(|| text.strip_suffix('\r'))
        .unwrap_or(text)
}
pub(crate) fn config_value<'a>(config: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.')
        .try_fold(config, |value, key| value.as_object()?.get(key))
}
fn coerce(input: &InputSchema, value: Value, split: &Split, source: Stage) -> Result<Value> {
    if !input.collection() {
        return input.decode_scalar(value, source);
    }
    let values = match &value {
        Value::Array(values) if input.kind != Kind::KeyValue => values.clone(),
        Value::Array(values) => {
            return project(
                input,
                &values
                    .iter()
                    .enumerate()
                    .map(|(index, value)| {
                        decode_entry_value(input, value, source)
                            .map(|value| Occurrence::Value(json!([index.to_string(), value])))
                    })
                    .collect::<Result<Vec<_>>>()?,
                source,
            );
        }
        Value::Object(entries) if input.kind == Kind::KeyValue => {
            return project(
                input,
                &entries
                    .iter()
                    .map(|(k, v)| {
                        decode_entry_value(input, v, source)
                            .map(|v| Occurrence::Value(json!([k, v])))
                    })
                    .collect::<Result<Vec<_>>>()?,
                source,
            );
        }
        Value::String(text) => {
            return project(input, &collection_text(input, text, split, source)?, source);
        }
        _ => {
            return Err(input.failure(
                "TYPE_MISMATCH",
                "Expected an array or collection text",
                false,
            ));
        }
    };
    project(
        input,
        &values
            .into_iter()
            .map(|v| decode_element(input, v, source).map(Occurrence::Value))
            .collect::<Result<Vec<_>>>()?,
        source,
    )
}
fn decode_entry_value(input: &InputSchema, value: &Value, source: Stage) -> Result<Value> {
    input
        .element
        .as_deref()
        .expect("entry element")
        .decode_raw(value.clone(), source)
        .map_err(|e| input.failure(&e.code, &e.message, source == Stage::Cli))
}
fn collection_text(
    input: &InputSchema,
    text: &str,
    split: &Split,
    source: Stage,
) -> Result<Vec<Occurrence>> {
    if input.kind == Kind::KeyValue && *split == Split::Json {
        let value: Value = serde_json::from_str(text)
            .map_err(|_| input.failure("TYPE_MISMATCH", "Expected valid JSON", false))?;
        let entries = value
            .as_object()
            .ok_or_else(|| input.failure("TYPE_MISMATCH", "Expected a JSON object", false))?;
        return entries
            .iter()
            .map(|(key, value)| {
                decode_entry_value(input, value, source)
                    .map(|value| Occurrence::Value(json!([key, value])))
            })
            .collect();
    }
    if text.is_empty() && *split == Split::Whole {
        return Ok(vec![]);
    }
    split
        .values(text)
        .map_err(|e| input.failure(&e.code, &e.message, false))?
        .into_iter()
        .map(|v| decode_element(input, v, source).map(Occurrence::Value))
        .collect()
}

fn validate_native_paths(
    input: &InputSchema,
    value: &NativeValue,
    options: &ResolveOptions,
    skipped: &mut Vec<SkippedCheck>,
) -> Result<()> {
    if let Some(path) = value.inner.downcast_ref::<PathBuf>() {
        validate_path_values(input, &[path.as_path()], options, skipped)
    } else if let Some(paths) = value.inner.downcast_ref::<Vec<PathBuf>>() {
        validate_path_values(
            input,
            &paths.iter().map(PathBuf::as_path).collect::<Vec<_>>(),
            options,
            skipped,
        )
    } else if let Some(paths) = value.inner.downcast_ref::<BTreeMap<String, PathBuf>>() {
        validate_path_values(
            input,
            &paths.values().map(PathBuf::as_path).collect::<Vec<_>>(),
            options,
            skipped,
        )
    } else if let Some(json) = input.default_validation_json(value) {
        validate_paths(input, &json, options, skipped)
    } else {
        Ok(())
    }
}

fn validate_paths(
    input: &InputSchema,
    value: &Value,
    options: &ResolveOptions,
    skipped: &mut Vec<SkippedCheck>,
) -> Result<()> {
    let values: Vec<_> = match value {
        Value::Array(values) => values.iter().collect(),
        Value::Object(values) => values.values().collect(),
        _ => vec![value],
    };
    let paths: Vec<_> = values
        .into_iter()
        .filter_map(Value::as_str)
        .map(Path::new)
        .collect();
    validate_path_values(input, &paths, options, skipped)
}
fn validate_path_values(
    input: &InputSchema,
    paths: &[&Path],
    options: &ResolveOptions,
    skipped: &mut Vec<SkippedCheck>,
) -> Result<()> {
    let element = input.element.as_deref().unwrap_or(input);
    let Some(checks) = &element.path_checks else {
        return Ok(());
    };
    if !checks.must_exist && checks.path_type.is_none() && !checks.create {
        return Ok(());
    }
    let fs = if options.filesystem_policy == CheckPolicy::Disabled {
        None
    } else {
        options.filesystem.as_ref()
    };
    let Some(fs) = fs else {
        if options.filesystem_policy == CheckPolicy::Required {
            return Err(CliError::new(
                "MISSING_CAPABILITY",
                format!(
                    "Filesystem validation for {} requires a filesystem",
                    input.display_name()
                ),
            ));
        }
        skipped.push(SkippedCheck {
            name: input.name.clone(),
            surface: input.surface,
            checks: checks.clone(),
            reason: if options.filesystem_policy == CheckPolicy::Disabled {
                SkipReason::Disabled
            } else {
                SkipReason::MissingFilesystem
            },
        });
        return Ok(());
    };
    for path in paths {
        let mut actual = fs
            .stat(path)
            .map_err(|e| input.failure("CONSTRAINT_VIOLATED", &e.message, false))?;
        if actual.is_none() && checks.create {
            fs.mkdir(path)
                .map_err(|e| input.failure("CONSTRAINT_VIOLATED", &e.message, false))?;
            actual = fs
                .stat(path)
                .map_err(|e| input.failure("CONSTRAINT_VIOLATED", &e.message, false))?;
        }
        if actual.is_none() && checks.must_exist {
            return Err(input.failure("CONSTRAINT_VIOLATED", "Path does not exist", false));
        }
        if actual.is_some() && checks.path_type.is_some() && actual != checks.path_type {
            return Err(input.failure("CONSTRAINT_VIOLATED", "Path has the wrong type", false));
        }
    }
    Ok(())
}
