//! The `__complete` protocol: completion candidates computed at completion time.
//!
//! Generated shell scripts call `<program> __complete -- <words>` with the
//! words of the command line, the last one being the word at the cursor. The
//! reply is one candidate per line. Exit code 1 tells the script to fall back
//! to its static candidates. No action, stage, prompt, config discovery, or
//! stdin read runs.
use crate::Cli;
use crate::cli::Args;
use crate::command::CommandSchema;
use crate::parse::ParseOptions;
use crate::parse::{self};
use crate::schema::CompletionRequest;
use crate::schema::InputSchema;
use crate::schema::Surface;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::ffi::OsString;

/// The answer to a `__complete` request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    /// `0` when the candidates are final, `1` to fall back to static completion.
    pub exit_code: i32,
    pub candidates: Vec<String>,
}
impl Reply {
    fn fallback() -> Self {
        Self {
            exit_code: 1,
            candidates: vec![],
        }
    }
    fn of(candidates: Vec<String>) -> Self {
        Self {
            exit_code: 0,
            candidates,
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// Values, or the flags that remain allowed once a constraint rules some out.
    All,
    /// Values without the `--flag=` prefix of the word being completed.
    ValueOnly,
    /// Names of the flags a constraint rules out.
    BlockedFlags,
}
type Lookup<'a> = BTreeMap<String, (&'a InputSchema, bool)>;
struct Position<'a> {
    schema: &'a CommandSchema,
    lookup: Lookup<'a>,
    positionals: Vec<&'a InputSchema>,
    positional: usize,
    after_separator: bool,
    /// The flag whose value the cursor word would be.
    pending: Option<&'a InputSchema>,
    /// Whether the pending flag has taken no value yet.
    first: bool,
    /// Flags typed so far and whether they are switched on.
    active: BTreeMap<String, bool>,
}
fn shaped(token: &str) -> bool {
    token.starts_with('-') && token != "-"
}
/// The flag a token spells and the value written in the same token.
fn match_flag<'a, 't>(
    token: &'t str,
    lookup: &Lookup<'a>,
) -> Option<(&'a InputSchema, bool, Option<&'t str>)> {
    if let Some(long) = token.strip_prefix("--") {
        let (name, inline) = long
            .split_once('=')
            .map_or((long, None), |(name, value)| (name, Some(value)));
        let (flag, negated) = lookup.get(name).copied()?;
        return Some((flag, negated, inline));
    }
    let chars = &token[1..];
    for (offset, c) in chars.char_indices() {
        let (flag, negated) = lookup.get(&c.to_string()).copied()?;
        let end = offset + c.len_utf8();
        if flag.expects_value() || end == chars.len() {
            return Some((flag, negated, (end < chars.len()).then(|| &chars[end..])));
        }
    }
    None
}
impl Cli {
    /// Answer a `__complete` request. `request` holds the arguments after
    /// `__complete`: an optional mode, `--`, then the command-line words.
    ///
    /// ```
    /// use fujo::{Cli, Command, flag};
    /// let branch = flag::string("branch").complete(|request| {
    ///     Ok(["main", "maint", "next"].into_iter().map(String::from).collect())
    /// });
    /// let app = Cli::new("repo")
    ///     .completions()
    ///     .command(Command::new("switch").inputs(branch).action(|_, _, ()| Ok(())));
    /// let reply = app.complete(
    ///     &["--", "switch", "--branch", "ma"].map(Into::into),
    ///     Default::default(),
    ///     &Default::default(),
    /// );
    /// assert_eq!(reply.candidates, ["main", "maint"]);
    /// ```
    pub fn complete(
        &self,
        request: &[OsString],
        options: ParseOptions,
        env: &BTreeMap<String, String>,
    ) -> Reply {
        let words: Vec<String> = request
            .iter()
            .map(|word| word.to_string_lossy().into_owned())
            .collect();
        let mode = match (words.first().map(String::as_str), words.get(1)) {
            (Some("--value-only"), Some(separator)) if separator == "--" => Some(Mode::ValueOnly),
            (Some("--blocked-flags"), Some(separator)) if separator == "--" => {
                Some(Mode::BlockedFlags)
            }
            _ => None,
        };
        let skip = match mode {
            Some(_) => 2,
            None => usize::from(words.first().is_some_and(|word| word == "--")),
        };
        let words = &words[skip..];
        if mode == Some(Mode::BlockedFlags) {
            let blocked =
                self.invocation_for(words, options)
                    .ok()
                    .flatten()
                    .and_then(|(schema, tokens)| {
                        let position = position(&schema, &tokens, None, options)?;
                        Some(blocked(&position).into_iter().collect())
                    });
            return Reply::of(blocked.unwrap_or_default());
        }
        self.complete_values(words, options, env, mode.unwrap_or(Mode::All))
    }
    /// The matched command with inherited flags, and its remaining arguments.
    /// `Err` means the words must not be completed at all.
    fn invocation_for(
        &self,
        words: &[String],
        options: ParseOptions,
    ) -> Result<Option<(CommandSchema, Vec<String>)>, ()> {
        let tokens: Vec<OsString> = words.iter().map(OsString::from).collect();
        let owned = parse::hyphen_operands(&tokens, &self.all_flags(), options);
        let mut args = Args { tokens, owned };
        if self.schema().config
            && let Err(error) = crate::cli::extract_config(&mut args, self.schema().no_config_flag)
            && error.code == "INVALID_VALUE"
        {
            return Err(());
        }
        crate::cli::strip_modes(&mut args, &self.schema().builtins, &mut Default::default());
        Ok(self.invocation(&args, options).ok().flatten().map(|found| {
            (
                found.schema,
                found
                    .args
                    .tokens
                    .iter()
                    .map(|token| token.to_string_lossy().into_owned())
                    .collect(),
            )
        }))
    }
    fn complete_values(
        &self,
        words: &[String],
        options: ParseOptions,
        env: &BTreeMap<String, String>,
        mode: Mode,
    ) -> Reply {
        let Some((cursor, before)) = words.split_last() else {
            return Reply::fallback();
        };
        let (schema, tokens) = match self.invocation_for(before, options) {
            // `--config` with `--no-config` is an error, so nothing completes.
            Err(()) => return Reply::of(vec![]),
            Ok(None) => return Reply::fallback(),
            Ok(Some(found)) => found,
        };
        let Some(position) = position(&schema, &tokens, Some(cursor), options) else {
            return Reply::fallback();
        };
        // Which command's children are offered beside a first positional.
        let children = || -> Vec<String> {
            let route = self
                .invocation_for(before, options)
                .ok()
                .flatten()
                .map(|_| self.route_of(before, options))
                .unwrap_or_default();
            let mut commands = self.schema().commands.as_slice();
            for name in &route {
                match commands.iter().find(|command| &command.name == name) {
                    Some(command) => commands = &command.commands,
                    None => return vec![],
                }
            }
            commands
                .iter()
                .filter(|command| !command.hidden)
                .flat_map(|command| {
                    std::iter::once(command.name.clone()).chain(command.aliases.iter().cloned())
                })
                .collect()
        };
        let mut prefix = cursor.as_str();
        let mut token_prefix = "";
        let mut commands = vec![];
        let target = if let Some(flag) = position.pending {
            Some(flag)
        } else if !position.after_separator && cursor == "-" {
            // A lone dash is the start of a flag far more often than a value.
            None
        } else if !position.after_separator && shaped(cursor) {
            match match_flag(cursor, &position.lookup) {
                Some((flag, false, Some(inline))) => {
                    token_prefix = &cursor[..cursor.len() - inline.len()];
                    prefix = inline;
                    Some(flag)
                }
                _ => None,
            }
        } else {
            let entry = position.positionals.get(position.positional).or_else(|| {
                position
                    .positionals
                    .last()
                    .filter(|argument| argument.variadic)
            });
            if entry.is_some() && position.positional == 0 && !position.after_separator {
                commands = children();
            }
            entry.copied()
        };
        let accepts = |value: &str| {
            position.pending.is_none_or(|flag| {
                !shaped(value)
                    || flag.allow_hyphen_values
                    || (flag.variadic
                        && position.first
                        && match_flag(value, &position.lookup).is_none())
            })
        };
        let clean = |value: &str| !value.is_empty() && !value.chars().any(char::is_control);
        let Some((input, completer)) = target.and_then(|input| Some((input, input.completer()?)))
        else {
            let rules = blocked(&position);
            if mode != Mode::All
                || position.after_separator
                || rules.is_empty()
                || position.pending.is_some()
                || (!cursor.is_empty() && !cursor.starts_with('-'))
                || cursor.contains('=')
            {
                return Reply::fallback();
            }
            let mut candidates = if position.positional == 0 {
                children()
            } else {
                vec![]
            };
            candidates.extend(self.schema().global_flags().into_iter().flat_map(|flag| {
                std::iter::once(flag.long.to_owned()).chain(flag.short.map(str::to_owned))
            }));
            for flag in &schema.flags {
                if flag.hidden || !flag.accepts_argv() {
                    continue;
                }
                if !rules.contains(&flag.name) {
                    candidates.push(parse::spelling(&parse::canonical_flag_name_with(
                        &position.lookup,
                        flag,
                    )));
                    candidates.extend(
                        flag.aliases
                            .iter()
                            .filter(|alias| !alias.hidden)
                            .map(|alias| parse::spelling(&alias.name)),
                    );
                }
                candidates.extend(flag.negated_name.as_deref().map(parse::spelling));
            }
            let mut seen = BTreeSet::new();
            candidates.retain(|candidate| {
                clean(candidate) && candidate.starts_with(cursor) && seen.insert(candidate.clone())
            });
            return Reply::of(candidates);
        };
        let request = CompletionRequest {
            prefix,
            command_path: &self.route_of(before, options),
            input: &input.name,
            argv: before,
            env,
        };
        // A failing callback still leaves the command names.
        let values = completer(&request).unwrap_or_default();
        let mut seen = BTreeSet::new();
        Reply::of(
            commands
                .into_iter()
                .chain(values)
                .filter(|value| clean(value) && value.starts_with(prefix) && accepts(value))
                .filter(|value| seen.insert(value.clone()))
                .map(|value| match mode {
                    Mode::ValueOnly => value,
                    _ => format!("{token_prefix}{value}"),
                })
                .collect(),
        )
    }
    /// Canonical names of the matched commands.
    fn route_of(&self, words: &[String], options: ParseOptions) -> Vec<String> {
        let tokens: Vec<OsString> = words.iter().map(OsString::from).collect();
        let owned = parse::hyphen_operands(&tokens, &self.all_flags(), options);
        let mut args = Args { tokens, owned };
        if self.schema().config {
            let _ = crate::cli::extract_config(&mut args, self.schema().no_config_flag);
        }
        crate::cli::strip_modes(&mut args, &self.schema().builtins, &mut Default::default());
        self.invocation(&args, options)
            .ok()
            .flatten()
            .map(|found| found.route)
            .unwrap_or_default()
    }
}
/// Walk the words before the cursor. `None` means they do not parse, so the
/// static script should answer.
fn position<'a>(
    schema: &'a CommandSchema,
    tokens: &[String],
    cursor: Option<&str>,
    options: ParseOptions,
) -> Option<Position<'a>> {
    let lookup = parse::flag_lookup(&schema.flags, options);
    let raw: Vec<OsString> = tokens.iter().map(OsString::from).collect();
    let owned = parse::hyphen_operands(&raw, &schema.flags, options);
    let mut position = Position {
        schema,
        positionals: schema
            .args
            .iter()
            .filter(|argument| argument.accepts_argv())
            .collect(),
        positional: 0,
        after_separator: false,
        pending: None,
        first: false,
        active: BTreeMap::new(),
        lookup,
    };
    let mut index = 0;
    while let Some(token) = tokens.get(index) {
        if !position.after_separator && token == "--" {
            position.after_separator = true;
            index += 1;
            continue;
        }
        if position.after_separator || !shaped(token) || owned[index] {
            if position.positionals.get(position.positional).is_none()
                && !position
                    .positionals
                    .last()
                    .is_some_and(|argument| argument.variadic)
            {
                return None;
            }
            position.positional += 1;
            index += 1;
            continue;
        }
        let name = token
            .split_once('=')
            .map_or(token.as_str(), |(name, _)| name);
        if ["--help", "-h", "--version", "--explain", "--completions"].contains(&name) {
            index += 1;
            continue;
        }
        let (flag, negated, inline) = match_flag(token, &position.lookup)?;
        if negated && inline.is_some() {
            return None;
        }
        // A required flag counts its value even when the word is still missing.
        let taken =
            parse::following_values(&raw, index, &position.lookup).min(tokens.len() - index - 1);
        if !token.starts_with("--") {
            for c in token[1..].chars() {
                match position.lookup.get(&c.to_string()) {
                    Some((grouped, negated)) if !grouped.expects_value() => {
                        record(&mut position.active, grouped, *negated, None);
                    }
                    _ => break,
                }
            }
        }
        let separate = (!flag.expects_value() && taken == 1).then(|| tokens[index + 1].as_str());
        record(&mut position.active, flag, negated, inline.or(separate));
        let last = index + taken + 1 == tokens.len();
        let awaits_value = flag.value_arity == crate::schema::ValueArity::Required
            && (flag.variadic || (inline.is_none() && taken == 0));
        if !negated && last && awaits_value {
            position.pending = Some(flag);
            position.first = inline.is_none() && taken == 0;
        }
        index += 1 + taken;
    }
    // A pending flag only claims a cursor word it could take as a value.
    if let (Some(flag), Some(cursor)) = (position.pending, cursor)
        && shaped(cursor)
        && !flag.allow_hyphen_values
        && !(flag.variadic && position.first && match_flag(cursor, &position.lookup).is_none())
    {
        position.pending = None;
    }
    Some(position)
}
fn record(
    active: &mut BTreeMap<String, bool>,
    flag: &InputSchema,
    negated: bool,
    value: Option<&str>,
) {
    if flag.duplicate == crate::schema::DuplicatePolicy::First && active.contains_key(&flag.name) {
        return;
    }
    let on = match value {
        Some(value) if flag.kind == crate::schema::Kind::Boolean => match value {
            "true" | "1" => true,
            "false" | "0" => false,
            _ => return,
        },
        _ => !negated,
    };
    active.insert(flag.name.clone(), on);
}
/// Flags that a constraint rules out given the inputs typed so far.
fn blocked(position: &Position<'_>) -> BTreeSet<String> {
    let mut blocked = BTreeSet::new();
    if position.after_separator {
        return blocked;
    }
    let supplied = |input: &crate::schema::InputRef| match input.surface {
        Surface::Flag => position.active.get(&input.name) == Some(&true),
        Surface::Arg => position
            .positionals
            .iter()
            .take(position.positional)
            .any(|argument| argument.name == input.name),
    };
    for rule in &position.schema.constraints {
        if !rule.excludes_other_inputs() {
            continue;
        }
        let active: Vec<_> = rule.inputs.iter().filter(|input| supplied(input)).collect();
        for input in &rule.inputs {
            if input.surface == Surface::Flag && active.iter().any(|member| *member != input) {
                blocked.insert(input.name.clone());
            }
        }
    }
    blocked
}
