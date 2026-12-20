use crate::CliError;
use crate::Result;
use crate::command::CommandSchema;
use crate::resolve::Stage;
use crate::schema::DuplicatePolicy;
use crate::schema::InputSchema;
use crate::schema::Kind;
use crate::schema::ValueArity;
use serde::Serialize;
use serde_json::Value;
use serde_json::json;
use std::collections::BTreeMap;

use std::ffi::{OsStr, OsString};

/// Remove a Unicode prefix without decoding the remaining OS string.
pub fn os_strip_prefix(raw: &OsStr, prefix: &str) -> Option<OsString> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::{OsStrExt, OsStringExt};
        raw.as_bytes()
            .strip_prefix(prefix.as_bytes())
            .map(|tail| OsString::from_vec(tail.to_vec()))
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::{OsStrExt, OsStringExt};
        let raw: Vec<_> = raw.encode_wide().collect();
        let prefix: Vec<_> = prefix.encode_utf16().collect();
        raw.strip_prefix(prefix.as_slice()).map(OsString::from_wide)
    }
    #[cfg(not(any(unix, windows)))]
    {
        raw.to_str()?.strip_prefix(prefix).map(OsString::from)
    }
}
fn text(raw: &OsStr) -> Result<&str> {
    raw.to_str()
        .ok_or_else(|| CliError::parse("INVALID_UTF8", "Text arguments must be valid UTF-8"))
}
#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    LongFlag {
        name: String,
        value: Option<OsString>,
    },
    ShortFlags(OsString),
    Positional(OsString),
    Separator,
}
/// `owned` marks the flag-shaped words that a hyphen-value flag takes as its
/// value. They are never read as flags, so they need not spell one.
fn tokenize(argv: &[OsString], owned: &[bool]) -> Result<Vec<Token>> {
    let mut past = false;
    argv.iter()
        .enumerate()
        .map(|(index, raw)| {
            Ok(if past || owned.get(index) == Some(&true) {
                Token::Positional(raw.clone())
            } else if raw == "--" {
                past = true;
                Token::Separator
            } else if raw.as_encoded_bytes().starts_with(b"--") {
                let raw = os_strip_prefix(raw, "--").expect("long flag");
                let (name, value) = if let Some(index) =
                    raw.as_encoded_bytes().iter().position(|&b| b == b'=')
                {
                    let name =
                        std::str::from_utf8(&raw.as_encoded_bytes()[..index]).map_err(|_| {
                            CliError::parse("INVALID_UTF8", "Flag names must be valid UTF-8")
                        })?;
                    (
                        OsStr::new(name),
                        Some(os_strip_prefix(&raw, &format!("{name}=")).expect("equals prefix")),
                    )
                } else {
                    (raw.as_os_str(), None)
                };
                Token::LongFlag {
                    name: text(name)?.into(),
                    value,
                }
            } else if raw.as_encoded_bytes().starts_with(b"-") && raw != "-" {
                Token::ShortFlags(os_strip_prefix(raw, "-").expect("short flag"))
            } else {
                Token::Positional(raw.clone())
            })
        })
        .collect()
}
pub fn includes_before_separator<T: AsRef<OsStr>>(argv: &[T], token: &str) -> bool {
    argv.iter()
        .take_while(|s| s.as_ref() != "--")
        .any(|s| s.as_ref() == token)
}
pub fn strip_before_separator<T: AsRef<OsStr> + Clone>(argv: &[T], token: &str) -> Vec<T> {
    let mut past = false;
    argv.iter()
        .filter_map(|s| {
            if s.as_ref() == "--" {
                past = true;
            }
            if !past && s.as_ref() == token {
                None
            } else {
                Some(s.clone())
            }
        })
        .collect()
}
#[derive(Debug, Clone, Copy)]
pub struct ParseOptions {
    pub case_parity: bool,
}
impl Default for ParseOptions {
    fn default() -> Self {
        Self { case_parity: true }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", content = "value", rename_all = "lowercase")]
pub enum Occurrence {
    Value(Value),
    Stdin,
    Increment,
    MissingValue,
    Path(std::path::PathBuf),
}
/// One spelling of a flag as it was typed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FlagUse {
    /// The spelling with its dashes, such as `--dry-run` or `-n`.
    pub spelling: String,
    /// Zero-based index in the matched command's arguments. Grouped short
    /// flags share an index.
    pub index: usize,
    /// Whether the spelling was the flag's negation.
    pub negated: bool,
}
/// How a flag appeared on the command line.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct FlagHistory {
    pub present: bool,
    pub count: usize,
    pub occurrences: Vec<FlagUse>,
}
/// What parsing recorded beside the values: flag spellings and plugin metadata.
///
/// Every occurrence is kept, including repeats a `First` duplicate policy
/// ignores. Values from the environment, config, or defaults leave no history.
#[derive(Debug, Clone, Default, Serialize)]
pub struct ParseContext {
    pub flags: BTreeMap<String, Vec<FlagUse>>,
    /// Entries returned by `Plugin::transform_argv`, keyed by plugin.
    pub metadata: serde_json::Map<String, Value>,
}
impl ParseContext {
    pub fn flag(&self, name: &str) -> FlagHistory {
        let occurrences = self.flags.get(name).cloned().unwrap_or_default();
        FlagHistory {
            present: !occurrences.is_empty(),
            count: occurrences.len(),
            occurrences,
        }
    }
}
#[derive(Debug, Clone, Default, Serialize)]
#[non_exhaustive]
pub struct Parsed {
    pub flag_occurrences: BTreeMap<String, Vec<Occurrence>>,
    pub arg_occurrences: BTreeMap<String, Vec<Occurrence>>,
    /// The spellings each flag was typed with, in order.
    pub flag_uses: BTreeMap<String, Vec<FlagUse>>,
}
impl Parsed {
    /// How the named flag appeared on the command line.
    ///
    /// ```
    /// use fujo_core::{command::CommandSchema, flag, parse};
    /// let command = CommandSchema::new("run")
    ///     .flag(flag::boolean("dryRun").alias("n").negatable().into_schema());
    /// let argv = ["-n", "--no-dry-run"].map(String::from);
    /// let history = parse::parse(&command, &argv, Default::default()).unwrap().flag("dryRun");
    /// assert_eq!(history.count, 2);
    /// assert_eq!(history.occurrences[1].spelling, "--no-dry-run");
    /// assert!(history.occurrences[1].negated);
    /// ```
    pub fn flag(&self, name: &str) -> FlagHistory {
        self.context().flag(name)
    }
    pub fn context(&self) -> ParseContext {
        ParseContext {
            flags: self.flag_uses.clone(),
            metadata: serde_json::Map::new(),
        }
    }
}
/// The kebab-case form of a camelCase name: `dryRun` becomes `dry-run`.
pub fn kebab_case(name: &str) -> String {
    kebab(name)
}
pub(crate) fn kebab(name: &str) -> String {
    let mut output = String::new();
    let mut prev = None;
    for c in name.chars() {
        if c.is_ascii_uppercase()
            && prev.is_some_and(|p: char| p.is_ascii_lowercase() || p.is_ascii_digit())
        {
            output.push('-');
        }
        output.extend(c.to_lowercase());
        prev = Some(c);
    }
    output
}
fn counterpart(name: &str) -> Option<String> {
    if name.chars().count() < 2 {
        return None;
    }
    let other = if name.contains('-') {
        let mut s = String::new();
        let mut upper = false;
        for c in name.chars() {
            if c == '-' {
                upper = true;
            } else {
                if upper {
                    s.extend(c.to_uppercase());
                } else {
                    s.push(c);
                }
                upper = false;
            }
        }
        s
    } else {
        kebab(name)
    };
    (other != name).then_some(other)
}
pub fn flag_lookup(
    flags: &[InputSchema],
    options: ParseOptions,
) -> BTreeMap<String, (&InputSchema, bool)> {
    let mut lookup = BTreeMap::new();
    for flag in flags.iter().filter(|flag| flag.accepts_argv()) {
        lookup.insert(flag.name.clone(), (flag, false));
        for alias in &flag.aliases {
            lookup.insert(alias.name.clone(), (flag, false));
        }
        if let Some(negated) = &flag.negated_name {
            lookup.insert(negated.clone(), (flag, true));
        }
    }
    if options.case_parity {
        let explicit = lookup.clone();
        for (name, entry) in &explicit {
            if let Some(other) = counterpart(name)
                && !explicit.contains_key(&other)
            {
                lookup.entry(other).or_insert(*entry);
            }
        }
        // A synthesized negation also accepts `no-` plus either spelling of the
        // flag name. These come last so they never take a declared spelling or
        // another flag's ordinary counterpart.
        for flag in flags.iter().filter(|flag| flag.accepts_argv()) {
            if flag.negated_name.is_none() || flag.negation_explicit {
                continue;
            }
            for name in std::iter::once(flag.name.clone()).chain(counterpart(&flag.name)) {
                lookup.entry(format!("no-{name}")).or_insert((flag, true));
            }
        }
    }
    lookup
}

/// Application spellings after flags intercepted by the host CLI are removed.
/// Built-ins are not application inputs: the host handles them separately.
pub fn effective_flag_lookup<'a>(
    flags: &'a [InputSchema],
    options: ParseOptions,
    globals: &[crate::command::GlobalFlag<'_>],
) -> BTreeMap<String, (&'a InputSchema, bool)> {
    let mut lookup = flag_lookup(flags, options);
    for global in globals {
        for spelling in std::iter::once(global.long).chain(global.short) {
            lookup.remove(spelling.trim_start_matches('-'));
        }
    }
    lookup
}

fn flag_shaped(token: &OsStr) -> bool {
    token.as_encoded_bytes().starts_with(b"-") && token != "-"
}
/// Whether a flag-shaped token spells a flag of this command or the help flag.
fn known_spelling(token: &OsStr, lookup: &BTreeMap<String, (&InputSchema, bool)>) -> bool {
    let Some(token) = token.to_str() else {
        return false;
    };
    if let Some(long) = token.strip_prefix("--") {
        let name = long.split_once('=').map_or(long, |(name, _)| name);
        name == "help" || lookup.contains_key(name)
    } else {
        token[1..]
            .chars()
            .next()
            .is_some_and(|c| c == 'h' || lookup.contains_key(&c.to_string()))
    }
}
/// How many tokens after `argv[index]` the flag written there takes as its
/// values. Routing uses this to tell a flag's value from a command name.
///
/// ```
/// use fujo_core::schema::value;
/// use fujo_core::{flag, parse};
/// use std::ffi::OsString;
/// let flags = [
///     flag::array("include", value::string()).variadic().into_schema(),
///     flag::boolean("enabled").separate_value().into_schema(),
/// ];
/// let lookup = parse::flag_lookup(&flags, Default::default());
/// let argv: Vec<OsString> = ["--include", "src", "tests", "--enabled", "false", "run"]
///     .map(Into::into)
///     .into();
/// assert_eq!(parse::following_values(&argv, 0, &lookup), 2);
/// assert_eq!(parse::following_values(&argv, 3, &lookup), 1);
/// ```
pub fn following_values(
    argv: &[OsString],
    index: usize,
    lookup: &BTreeMap<String, (&InputSchema, bool)>,
) -> usize {
    let Some(raw) = argv.get(index) else {
        return 0;
    };
    let next = argv.get(index + 1);
    if let Some(long) = os_strip_prefix(raw, "--") {
        let long = long.to_str().unwrap_or("");
        let (name, inline) = long
            .split_once('=')
            .map_or((long, false), |(name, _)| (name, true));
        let Some((flag, false)) = lookup.get(name).copied() else {
            return 0;
        };
        if flag.variadic && flag.value_arity == ValueArity::Required {
            let mut taken = 0;
            while let Some(next) = argv.get(index + 1 + taken) {
                let first = !inline && taken == 0;
                let accepted = next != "--"
                    && (!flag_shaped(next)
                        || (first && (flag.allow_hyphen_values || !known_spelling(next, lookup))));
                if !accepted {
                    break;
                }
                taken += 1;
            }
            taken
        } else if inline {
            0
        } else if flag.value_arity == ValueArity::Required {
            1
        } else {
            usize::from(
                !flag.expects_value()
                    && flag.separate_value
                    && next.is_some_and(|next| {
                        ["true", "false", "1", "0"]
                            .iter()
                            .any(|literal| next == literal)
                    }),
            )
        }
    } else if flag_shaped(raw) {
        let chars = raw.to_str().unwrap_or("-");
        for (offset, c) in chars[1..].char_indices() {
            // A negated spelling sets `false` and takes nothing.
            if let Some((flag, false)) = lookup.get(&c.to_string()).copied()
                && flag.expects_value()
            {
                return usize::from(
                    offset + c.len_utf8() == chars.len() - 1
                        && flag.value_arity == ValueArity::Required,
                );
            }
        }
        0
    } else {
        0
    }
}
/// Mark the dash-prefixed tokens that a preceding hyphen-value flag owns.
///
/// An owned token is a value, so it is never read as a built-in flag such as
/// `--help` or `--json`.
///
/// ```
/// use fujo_core::{flag, parse};
/// use std::ffi::OsString;
/// let flags = [flag::string("token").allow_hyphen_values().into_schema()];
/// let argv: Vec<OsString> = ["--token", "--help", "--help"].map(Into::into).into();
/// assert_eq!(parse::hyphen_operands(&argv, &flags, Default::default()), [false, true, false]);
/// ```
pub fn hyphen_operands(
    argv: &[OsString],
    flags: &[InputSchema],
    options: ParseOptions,
) -> Vec<bool> {
    hyphen_operands_with_lookup(argv, &flag_lookup(flags, options))
}

/// Scan operands using the same spelling ownership as the caller.
pub fn hyphen_operands_with_lookup(
    argv: &[OsString],
    lookup: &BTreeMap<String, (&InputSchema, bool)>,
) -> Vec<bool> {
    let mut owned = vec![false; argv.len()];
    if !lookup.values().any(|(flag, _)| flag.allow_hyphen_values) {
        return owned;
    }
    // The parser takes the next token for these flags only.
    let hyphen_value =
        |flag: &InputSchema| flag.allow_hyphen_values && flag.value_arity == ValueArity::Required;
    let mut index = 0;
    while let Some(raw) = argv.get(index) {
        if raw == "--" {
            break;
        }
        // The first value of a variadic flag may be shaped like a flag. It is
        // a value, so it takes nothing itself.
        let mut value_follows = false;
        let takes_next = if let Some(long) = os_strip_prefix(raw, "--") {
            let flag = long
                .to_str()
                .filter(|long| !long.contains('='))
                .and_then(|name| lookup.get(name))
                .and_then(|(flag, negated)| (!negated).then_some(*flag));
            value_follows =
                flag.is_some_and(|flag| flag.variadic) && following_values(argv, index, lookup) > 0;
            flag.is_some_and(hyphen_value)
        } else if flag_shaped(raw) {
            let chars = raw.to_str().unwrap_or("-");
            let mut takes = false;
            for (offset, c) in chars[1..].char_indices() {
                if let Some((flag, false)) = lookup.get(&c.to_string()).copied()
                    && flag.expects_value()
                {
                    takes = hyphen_value(flag) && offset + c.len_utf8() == chars.len() - 1;
                    break;
                }
            }
            takes
        } else {
            false
        };
        if takes_next
            && let Some(next) = argv.get(index + 1)
            && next != "--"
        {
            owned[index + 1] = flag_shaped(next);
            index += 1;
        } else if value_follows {
            index += 1;
        }
        index += 1;
    }
    owned
}
pub fn canonical_flag_name(
    input: &InputSchema,
    flags: &[InputSchema],
    options: ParseOptions,
) -> String {
    canonical_flag_name_with(&flag_lookup(flags, options), input)
}
pub fn canonical_flag_name_with(
    lookup: &BTreeMap<String, (&InputSchema, bool)>,
    input: &InputSchema,
) -> String {
    let canonical = kebab(&input.name);
    if lookup
        .get(&canonical)
        .is_some_and(|(target, negated)| !negated && target.name == input.name)
    {
        canonical
    } else {
        input.name.clone()
    }
}

pub fn parse(schema: &CommandSchema, argv: &[String], options: ParseOptions) -> Result<Parsed> {
    parse_os(
        schema,
        &argv.iter().map(OsString::from).collect::<Vec<_>>(),
        options,
    )
}

pub fn parse_os(
    schema: &CommandSchema,
    argv: &[OsString],
    options: ParseOptions,
) -> Result<Parsed> {
    let tokens = tokenize(argv, &hyphen_operands(argv, &schema.flags, options))?;
    let lookup = flag_lookup(&schema.flags, options);
    let mut parsed = Parsed::default();
    let mut positionals = vec![];
    let mut i = 0;
    // The value a flag takes from the following token, if that token may be one.
    let separate = |index: usize, flag: &InputSchema| -> Option<&OsString> {
        match tokens.get(index)? {
            Token::Positional(value) => Some(value),
            Token::Separator => None,
            Token::LongFlag { .. } | Token::ShortFlags(_) => {
                flag.allow_hyphen_values.then(|| &argv[index])
            }
        }
    };
    while let Some(token) = tokens.get(i) {
        match token {
            Token::Positional(s) => {
                positionals.push(s.clone());
                i += 1;
            }
            Token::Separator => {
                i += 1;
            }
            Token::LongFlag { name, value } => {
                let (flag, negated) = lookup
                    .get(name)
                    .copied()
                    .ok_or_else(|| unknown_flag(name, &schema.flags, true))?;
                note(&mut parsed, flag, format!("--{name}"), i, negated);
                let occurrences = if negated {
                    if value.is_some() {
                        return Err(CliError::parse(
                            "INVALID_VALUE",
                            format!("Flag --{name} does not take a value"),
                        ));
                    }
                    vec![Occurrence::Value(json!(false))]
                } else if flag.value_arity == ValueArity::Optional && value.is_none() {
                    vec![Occurrence::MissingValue]
                } else if !flag.expects_value() {
                    let following = match tokens.get(i + 1) {
                        Some(Token::Positional(next))
                            if value.is_none()
                                && flag.separate_value
                                && ["true", "false", "1", "0"]
                                    .iter()
                                    .any(|literal| next == literal) =>
                        {
                            i += 1;
                            Some(next)
                        }
                        _ => None,
                    };
                    if let Some(value) = value.as_ref().or(following) {
                        decode_os_token(flag, value)?
                    } else if flag.kind == Kind::Count {
                        vec![Occurrence::Increment]
                    } else {
                        vec![Occurrence::Value(json!(true))]
                    }
                } else if flag.variadic {
                    let mut occurrences = vec![];
                    if let Some(value) = value {
                        occurrences.extend(decode_os_token(flag, value)?);
                    }
                    let mut taken = 0;
                    while let Some(next) = tokens.get(i + 1) {
                        let first = value.is_none() && taken == 0;
                        let accepted = match next {
                            Token::Separator => false,
                            Token::Positional(_) => true,
                            _ if !first => false,
                            _ if flag.allow_hyphen_values => true,
                            Token::LongFlag { name, .. } => {
                                name != "help" && !lookup.contains_key(name)
                            }
                            Token::ShortFlags(chars) => chars
                                .to_str()
                                .and_then(|chars| chars.chars().next())
                                .is_none_or(|c| c != 'h' && !lookup.contains_key(&c.to_string())),
                        };
                        if !accepted {
                            break;
                        }
                        i += 1;
                        taken += 1;
                        occurrences.extend(decode_os_token(flag, &argv[i])?);
                    }
                    if value.is_none() && taken == 0 {
                        return Err(missing(name));
                    }
                    occurrences
                } else {
                    let value = if let Some(value) = value {
                        value
                    } else {
                        i += 1;
                        separate(i, flag).ok_or_else(|| missing(name))?
                    };
                    decode_os_token(flag, value)?
                };
                record(&mut parsed.flag_occurrences, flag, occurrences)?;
                i += 1;
            }
            Token::ShortFlags(chars) => {
                let valid = chars.to_str().unwrap_or_else(|| {
                    let end = std::str::from_utf8(chars.as_encoded_bytes())
                        .unwrap_err()
                        .valid_up_to();
                    std::str::from_utf8(&chars.as_encoded_bytes()[..end]).expect("valid prefix")
                });
                if valid.is_empty() {
                    text(chars)?;
                }
                let index = i;
                for (offset, c) in valid.char_indices() {
                    let (flag, negated) = lookup
                        .get(&c.to_string())
                        .copied()
                        .ok_or_else(|| unknown_flag(&c.to_string(), &schema.flags, false))?;
                    note(&mut parsed, flag, format!("-{c}"), index, negated);
                    let occurrences = if negated {
                        vec![Occurrence::Value(json!(false))]
                    } else if !flag.expects_value() {
                        if flag.kind == Kind::Count {
                            vec![Occurrence::Increment]
                        } else {
                            vec![Occurrence::Value(json!(true))]
                        }
                    } else {
                        let tail = os_strip_prefix(chars, &valid[..offset + c.len_utf8()])
                            .expect("short prefix");
                        let value = if !tail.is_empty() {
                            &tail
                        } else if flag.value_arity == ValueArity::Optional {
                            record(
                                &mut parsed.flag_occurrences,
                                flag,
                                vec![Occurrence::MissingValue],
                            )?;
                            break;
                        } else {
                            i += 1;
                            separate(i, flag).ok_or_else(|| {
                                CliError::parse(
                                    "MISSING_VALUE",
                                    format!("Flag -{c} requires a value"),
                                )
                            })?
                        };
                        let values = decode_os_token(flag, value)?;
                        record(&mut parsed.flag_occurrences, flag, values)?;
                        break;
                    };
                    record(&mut parsed.flag_occurrences, flag, occurrences)?;
                    if offset + c.len_utf8() == valid.len() && chars.to_str().is_none() {
                        text(chars)?;
                    }
                }
                i += 1;
            }
        }
    }
    let mut cursor = 0;
    for arg in schema.args.iter().filter(|arg| arg.accepts_argv()) {
        let mut occurrences = vec![];
        if arg.variadic {
            for raw in &positionals[cursor..] {
                occurrences.extend(decode_os_token(arg, raw)?);
            }
            cursor = positionals.len();
        } else if let Some(raw) = positionals.get(cursor) {
            occurrences.extend(decode_os_token(arg, raw)?);
            cursor += 1;
        }
        if !occurrences.is_empty() {
            parsed.arg_occurrences.insert(arg.name.clone(), occurrences);
        }
    }
    if cursor < positionals.len() {
        return Err(CliError::parse(
            "UNEXPECTED_POSITIONAL",
            "Unexpected positional argument",
        ));
    }
    Ok(parsed)
}
fn note(parsed: &mut Parsed, flag: &InputSchema, spelling: String, index: usize, negated: bool) {
    parsed
        .flag_uses
        .entry(flag.name.clone())
        .or_default()
        .push(FlagUse {
            spelling,
            index,
            negated,
        });
}
fn missing(spelling: &str) -> CliError {
    CliError::parse(
        "MISSING_VALUE",
        format!("Flag --{spelling} requires a value"),
    )
}
fn record(
    target: &mut BTreeMap<String, Vec<Occurrence>>,
    schema: &InputSchema,
    occurrences: Vec<Occurrence>,
) -> Result<()> {
    let entry = target.entry(schema.name.clone()).or_default();
    if !entry.is_empty() && !schema.collection() && schema.kind != Kind::Count {
        match schema.duplicate {
            DuplicatePolicy::Error => {
                return Err(CliError::parse(
                    "DUPLICATE_FLAG",
                    format!("Flag {} was supplied more than once", schema.display_name()),
                ));
            }
            DuplicatePolicy::First => return Ok(()),
            DuplicatePolicy::Last => entry.clear(),
        }
    }
    entry.extend(occurrences);
    Ok(())
}
fn decode_os_token(schema: &InputSchema, raw: &OsStr) -> Result<Vec<Occurrence>> {
    if let Some(raw) = raw.to_str() {
        return decode_token(schema, raw);
    }
    let element = schema.element.as_deref().unwrap_or(schema);
    if element.kind == Kind::Path && schema.kind != Kind::KeyValue {
        if schema.collection() && schema.cli_split != crate::schema::Split::Whole {
            return Err(CliError::parse(
                "INVALID_UTF8",
                "Splitting a path value requires valid UTF-8",
            ));
        }
        Ok(vec![Occurrence::Path(raw.into())])
    } else {
        Err(CliError::parse(
            "INVALID_UTF8",
            format!("{} requires valid UTF-8", schema.display_name()),
        ))
    }
}
pub(crate) fn decode_token(schema: &InputSchema, raw: &str) -> Result<Vec<Occurrence>> {
    if raw == "-" && schema.stdin.is_some_and(|s| s.reads_dash()) {
        return Ok(vec![Occurrence::Stdin]);
    }
    if schema.collection() {
        schema
            .cli_split
            .values(raw)?
            .into_iter()
            .map(|v| decode_element(schema, v, Stage::Cli).map(Occurrence::Value))
            .collect()
    } else {
        Ok(vec![Occurrence::Value(
            schema.decode_scalar(json!(raw), Stage::Cli)?,
        )])
    }
}
pub(crate) fn decode_element(schema: &InputSchema, value: Value, source: Stage) -> Result<Value> {
    let element = schema.element.as_deref().unwrap_or(schema);
    let cli = source == Stage::Cli;
    if schema.kind == Kind::KeyValue {
        let (key, raw) = value
            .as_str()
            .and_then(|s| s.split_once('='))
            .filter(|(k, _)| !k.is_empty())
            .ok_or_else(|| {
                schema.failure(
                    "TYPE_MISMATCH",
                    "Expected KEY=VALUE with a non-empty key",
                    cli,
                )
            })?;
        let decoded = element
            .decode_raw(json!(raw), source)
            .map_err(|e| schema.failure(&e.code, &e.message, cli))?;
        Ok(json!([key, decoded]))
    } else {
        element
            .decode_raw(value, source)
            .map_err(|e| schema.failure(&e.code, &e.message, cli))
    }
}
pub(crate) fn project(
    schema: &InputSchema,
    occurrences: &[Occurrence],
    source: Stage,
) -> Result<Value> {
    let cli = source == Stage::Cli;
    let values: Vec<_> = occurrences
        .iter()
        .filter_map(|o| match o {
            Occurrence::Value(v) => Some(v.clone()),
            Occurrence::Stdin => Some(json!("-")),
            Occurrence::Increment | Occurrence::MissingValue | Occurrence::Path(_) => None,
        })
        .collect();
    if schema.kind == Kind::Count {
        let mut count = 0_u64;
        for o in occurrences {
            match o {
                Occurrence::Increment => {
                    count = count.checked_add(1).ok_or_else(|| {
                        schema.failure("CONSTRAINT_VIOLATED", "Count overflow", cli)
                    })?
                }
                Occurrence::Value(v) => {
                    count = v
                        .as_u64()
                        .ok_or_else(|| schema.failure("TYPE_MISMATCH", "Invalid count", cli))?
                }
                _ => {}
            }
        }
        Ok(json!(count))
    } else if schema.kind == Kind::KeyValue {
        let mut entries = serde_json::Map::new();
        for pair in values {
            if pair == json!("-") {
                continue;
            }
            let pair = pair
                .as_array()
                .ok_or_else(|| schema.failure("TYPE_MISMATCH", "Expected entry pair", cli))?;
            let key = pair
                .first()
                .and_then(Value::as_str)
                .ok_or_else(|| schema.failure("TYPE_MISMATCH", "Expected entry key", cli))?;
            let value = pair
                .get(1)
                .ok_or_else(|| schema.failure("TYPE_MISMATCH", "Expected entry value", cli))?;
            if entries.contains_key(key) {
                match schema.duplicate_keys {
                    DuplicatePolicy::Error => {
                        return Err(schema.failure(
                            "CONSTRAINT_VIOLATED",
                            "Duplicate entry key",
                            cli,
                        ));
                    }
                    DuplicatePolicy::First => continue,
                    DuplicatePolicy::Last => {}
                }
            }
            entries.insert(key.into(), value.clone());
        }
        Ok(Value::Object(entries))
    } else if schema.kind == Kind::Array || schema.variadic {
        let mut result = vec![];
        for value in values {
            if !schema.unique || !result.contains(&value) {
                result.push(value);
            }
        }
        Ok(Value::Array(result))
    } else {
        Ok(values.last().cloned().unwrap_or(Value::Null))
    }
}
pub fn spelling(name: &str) -> String {
    if name.chars().count() == 1 {
        format!("-{name}")
    } else {
        format!("--{name}")
    }
}
fn unknown_flag(name: &str, flags: &[InputSchema], long: bool) -> CliError {
    let display = if long {
        format!("--{name}")
    } else {
        format!("-{name}")
    };
    let mut error = CliError::parse("UNKNOWN_FLAG", format!("Unknown flag {display}"));
    if long {
        let candidates: Vec<_> = flags
            .iter()
            .filter(|f| !f.hidden && f.accepts_argv())
            .flat_map(|f| {
                std::iter::once(f.name.as_str())
                    .chain(
                        f.aliases
                            .iter()
                            .filter(|a| !a.hidden)
                            .map(|a| a.name.as_str()),
                    )
                    .chain(f.negated_name.as_deref())
                    .filter(|name| name.chars().count() > 1)
            })
            .collect();
        if let Some(suggest) = suggest_command(name, candidates.into_iter()) {
            error.suggest = Some(format!("--{suggest}"));
        }
    }
    error
}
pub fn suggest_command<'a>(
    name: &str,
    candidates: impl Iterator<Item = &'a str>,
) -> Option<String> {
    candidates
        .map(|candidate| (distance(name, candidate), candidate))
        .filter(|(d, _)| *d <= 3)
        .min_by_key(|(d, _)| *d)
        .map(|(_, s)| s.into())
}
fn distance(a: &str, b: &str) -> usize {
    let mut previous: Vec<_> = (0..=b.chars().count()).collect();
    for (i, ac) in a.chars().enumerate() {
        let mut current = vec![i + 1];
        for (j, bc) in b.chars().enumerate() {
            current.push(
                (previous[j] + usize::from(ac != bc))
                    .min(previous[j + 1] + 1)
                    .min(current[j] + 1),
            );
        }
        previous = current;
    }
    *previous.last().expect("distance buffer")
}
