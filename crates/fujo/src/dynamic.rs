//! The `__complete` protocol: completion candidates computed at completion time.
//!
//! Generated shell scripts call `<program> __complete -- <words>` with the
//! words of the command line, the last one being the word at the cursor. The
//! reply is one candidate per line. Exit code 1 tells the script to fall back
//! to its static candidates; its lines then name flag spellings a constraint
//! rules out, which the script leaves out. A `--blocked-flags` request holds only the words
//! before the cursor. No action, stage, prompt, config discovery, or stdin
//! read runs.
use crate::Cli;
use crate::cli::Args;
use crate::cli::ProgramSchema;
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
    /// With `1`, the candidates are flag spellings that the static completion
    /// leaves out because a constraint rules them out.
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
/// The command a line of words reaches.
struct Reached {
    /// The command with the flags it inherits.
    schema: CommandSchema,
    /// The words left once the command names are taken out.
    tokens: Vec<String>,
    /// Canonical names of the commands that lead to it.
    route: Vec<String>,
}
struct Position<'a> {
    schema: &'a CommandSchema,
    lookup: Lookup<'a>,
    globals: Vec<fujo_core::command::GlobalFlag<'a>>,
    positionals: Vec<&'a InputSchema>,
    positional: usize,
    after_separator: bool,
    /// The flag whose value the cursor word would be.
    pending: Option<&'a InputSchema>,
    /// The pending flag's word and the first value it has taken, when it was
    /// written in the long form of a variadic flag. Later values do not
    /// change what it takes next. Any other pending flag takes one value.
    run: Vec<OsString>,
    /// Flags typed so far and whether they are switched on.
    active: BTreeMap<String, Option<bool>>,
    active_args: BTreeSet<String>,
}
fn shaped(token: &str) -> bool {
    token.starts_with('-') && token != "-"
}
impl Position<'_> {
    /// Whether the parser would give `value` to the pending flag.
    fn takes(&self, value: &str) -> bool {
        let Some(flag) = self.pending else {
            return true;
        };
        if self.run.is_empty() {
            return parse::accepts_separate_value(flag, value.as_ref());
        }
        let mut argv = self.run.clone();
        argv.push(value.into());
        parse::following_values_with_globals(&argv, 0, &self.lookup, &self.globals)
            == self.run.len()
    }
}
/// The flag a token spells and the value written in the same token.
fn match_flag<'a, 't>(
    token: &'t str,
    lookup: &Lookup<'a>,
) -> Option<(&'a InputSchema, bool, Option<&'t str>)> {
    let (flag, negated, inline) = parse::match_flag(token.as_ref(), lookup)?;
    let value = inline
        .as_ref()
        .map(|value| &token[token.len() - value.as_encoded_bytes().len()..]);
    Some((flag, negated, value))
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
            let blocked = self
                .invocation_for(words, options)
                .ok()
                .flatten()
                .and_then(|found| {
                    let position =
                        position(self.schema(), &found.schema, &found.tokens, None, options)?;
                    Some(blocked(&position).into_iter().collect())
                });
            return Reply::of(blocked.unwrap_or_default());
        }
        self.complete_values(words, options, env, mode.unwrap_or(Mode::All))
    }
    /// Whether the run reads this word as one of its own flags, before a
    /// command flag that does not own it could take it as a value.
    fn reads_itself(&self, word: &str) -> bool {
        let schema = self.schema();
        self.precedes_config(word.as_ref())
            || (schema.version.is_some() && (word == "--version" || word == schema.version_short()))
            || (schema.completions
                && (word == "--completions" || word.starts_with("--completions=")))
            || (schema.config
                && (word == "--config"
                    || word.starts_with("--config=")
                    || (schema.no_config_flag && word == "--no-config")))
    }
    /// The command the words reach. `Err` means the words must not be
    /// completed at all.
    fn invocation_for(
        &self,
        words: &[String],
        options: ParseOptions,
    ) -> Result<Option<Reached>, ()> {
        let tokens: Vec<OsString> = words.iter().map(OsString::from).collect();
        let owned = self.owned_operands(&tokens, options);
        let mut args = Args { tokens, owned };
        // The run takes the output modes out before it reads `--config`.
        crate::cli::strip_modes(&mut args, &self.schema().builtins, &mut Default::default());
        if self.schema().config
            && let Err(error) = crate::cli::extract_config(&mut args, self.schema().no_config_flag)
            && error.code == "INVALID_VALUE"
        {
            return Err(());
        }
        let text = |tokens: &[OsString]| -> Vec<String> {
            tokens
                .iter()
                .map(|token| token.to_string_lossy().into_owned())
                .collect()
        };
        Ok(match self.invocation(&args, options).ok().flatten() {
            Some(found) => Some(Reached {
                schema: found.schema,
                tokens: text(&found.args.tokens),
                route: found.route,
            }),
            // Before a command is named, the words can hold only CLI-wide flags.
            None if self.schema().default.is_none() => Some(Reached {
                schema: self.schema().root_command(),
                tokens: text(&args.tokens),
                route: vec![],
            }),
            None => None,
        })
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
        let Reached {
            schema,
            tokens,
            route,
        } = match self.invocation_for(before, options) {
            // `--config` with `--no-config` is an error, so nothing completes.
            Err(()) => return Reply::of(vec![]),
            Ok(None) => return Reply::fallback(),
            Ok(Some(found)) => found,
        };
        let Some(position) = position(self.schema(), &schema, &tokens, Some(cursor), options)
        else {
            return Reply::fallback();
        };
        // Which command's children are offered beside a first positional.
        let children = || -> Vec<String> {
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
        let clean = |value: &str| !value.is_empty() && !value.chars().any(char::is_control);
        let values = target.and_then(|input| {
            let completer = input.completer()?;
            let request = CompletionRequest {
                prefix,
                command_path: &route,
                input: &input.name,
                argv: before,
                env,
            };
            // Empty answers are final. On failure, offer any command names
            // or follow the normal fallback path, including blocked flags.
            match completer(&request) {
                Ok(values) => Some(values),
                Err(_) if commands.is_empty() => None,
                Err(_) => Some(vec![]),
            }
        });
        let Some(values) = values else {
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
            // An empty word may be a value only the script knows, such as a
            // choice or a path. The script completes it and leaves out these
            // spellings of the ruled-out flags.
            if cursor.is_empty() {
                let mut seen = BTreeSet::new();
                return Reply {
                    exit_code: 1,
                    candidates: schema
                        .flags
                        .iter()
                        .filter(|flag| !flag.hidden && rules.contains(&flag.name))
                        .flat_map(|flag| {
                            std::iter::once(parse::spelling(&parse::canonical_flag_name_with(
                                &position.lookup,
                                flag,
                            )))
                            .chain(
                                flag.aliases
                                    .iter()
                                    .filter(|alias| !alias.hidden)
                                    .map(|alias| parse::spelling(&alias.name)),
                            )
                        })
                        .filter(|spelling| clean(spelling) && seen.insert(spelling.clone()))
                        .collect(),
                };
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
        // A flag that does not own dash-prefixed words never sees one the
        // run reads itself, so such a word is not a value to offer.
        let unowned = position
            .pending
            .is_some_and(|flag| !flag.allow_hyphen_values);
        // Before a command is named, routing reads the flags of every command,
        // so a word that spells one of them is not a value either.
        let every = if route.is_empty() && unowned {
            self.all_flags()
        } else {
            vec![]
        };
        let routed = parse::flag_lookup(&every, options);
        let foreign = |value: &str| shaped(value) && match_flag(value, &routed).is_some();
        let mut seen = BTreeSet::new();
        Reply::of(
            commands
                .into_iter()
                .chain(values)
                .filter(|value| clean(value) && value.starts_with(prefix) && position.takes(value))
                .filter(|value| !foreign(value))
                .filter(|value| !(unowned && self.reads_itself(value)))
                .filter(|value| seen.insert(value.clone()))
                .map(|value| match mode {
                    Mode::ValueOnly => value,
                    _ => format!("{token_prefix}{value}"),
                })
                .collect(),
        )
    }
}
/// Walk the words before the cursor. `None` means they do not parse, so the
/// static script should answer.
fn position<'a>(
    program: &'a ProgramSchema,
    schema: &'a CommandSchema,
    tokens: &[String],
    cursor: Option<&str>,
    options: ParseOptions,
) -> Option<Position<'a>> {
    let lookup = parse::effective_flag_lookup(&schema.flags, options, &program.global_flags());
    let raw: Vec<OsString> = tokens.iter().map(OsString::from).collect();
    let globals = program.global_flags();
    let owned = parse::hyphen_operands_with_globals(&raw, &lookup, &globals);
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
        run: vec![],
        active: BTreeMap::new(),
        active_args: BTreeSet::new(),
        lookup,
        globals: globals.clone(),
    };
    let builtins: Vec<&str> = program
        .global_flags()
        .into_iter()
        .flat_map(|flag| std::iter::once(flag.long).chain(flag.short))
        .collect();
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
            if let Some(argument) = position.positionals.get(position.positional).or_else(|| {
                position
                    .positionals
                    .last()
                    .filter(|argument| argument.variadic)
            }) && !(token == "-" && argument.stdin.is_some_and(|stdin| stdin.reads_dash()))
            {
                position.active_args.insert(argument.name.clone());
            }
            position.positional += 1;
            index += 1;
            continue;
        }
        let name = token
            .split_once('=')
            .map_or(token.as_str(), |(name, _)| name);
        // A built-in the program released is a flag the command may declare.
        if builtins.contains(&name) {
            index += 1;
            continue;
        }
        let (flag, negated, inline) = match_flag(token, &position.lookup)?;
        if negated && inline.is_some() {
            return None;
        }
        // A required flag counts its value even when the word is still missing.
        let taken = parse::following_values_with_globals(&raw, index, &position.lookup, &globals);
        if !token.starts_with("--") {
            let chars = &token[1..];
            for (offset, c) in chars.char_indices() {
                let (grouped, negated) = position.lookup.get(&c.to_string()).copied()?;
                if offset + c.len_utf8() == chars.len() || (!negated && grouped.expects_value()) {
                    break;
                }
                record(
                    &mut position.active,
                    grouped,
                    negated,
                    std::iter::empty(),
                    false,
                );
            }
        }
        let values = inline.into_iter().chain(
            tokens[index + 1..index + 1 + taken]
                .iter()
                .map(String::as_str),
        );
        let missing = flag.value_arity == crate::schema::ValueArity::Required
            && !negated
            && inline.is_none()
            && taken == 0;
        record(&mut position.active, flag, negated, values, missing);
        let last = index + taken + 1 == tokens.len();
        // Only the long form of a variadic flag takes more than one value.
        let run = flag.variadic && token.starts_with("--");
        let awaits_value = flag.value_arity == crate::schema::ValueArity::Required
            && (run || (inline.is_none() && taken == 0));
        if !negated && last && awaits_value {
            position.pending = Some(flag);
            if run {
                position.run = raw[index..].iter().take(2).cloned().collect();
            }
        }
        index += 1 + taken;
    }
    // A pending flag only claims a cursor word it could take as a value.
    if cursor.is_some_and(|cursor| !position.takes(cursor)) {
        position.pending = None;
    }
    Some(position)
}
fn record<'a>(
    active: &mut BTreeMap<String, Option<bool>>,
    flag: &InputSchema,
    negated: bool,
    mut values: impl Iterator<Item = &'a str>,
    missing: bool,
) {
    use crate::schema::{DuplicatePolicy, Kind};
    if active.contains_key(&flag.name) && !flag.collection() && flag.kind != Kind::Count {
        match flag.duplicate {
            DuplicatePolicy::First => return,
            DuplicatePolicy::Error => {
                active.insert(flag.name.clone(), None);
                return;
            }
            DuplicatePolicy::Last => {}
        }
    }
    let value = values.next();
    // A stdin marker leaves activity unknown only when it is the entire
    // occurrence. Any concrete operand already supplies the collection.
    let stdin_only = value == Some("-")
        && flag.stdin.is_some_and(|s| s.reads_dash())
        && (!flag.collection() || values.all(|value| value == "-"));
    let on = if missing || stdin_only {
        None
    } else if negated {
        Some(false)
    } else if flag.kind == Kind::Boolean {
        match value {
            Some("true" | "1") => Some(true),
            Some("false" | "0") => Some(false),
            Some(_) => None,
            None => flag
                .implicit_value()
                .map_or(Some(true), serde_json::Value::as_bool),
        }
    } else {
        Some(true)
    };
    // Collection occurrences accumulate. A later unknown value cannot undo
    // the presence established by an earlier concrete element.
    if flag.collection() && active.get(&flag.name) == Some(&Some(true)) {
        return;
    }
    active.insert(flag.name.clone(), on);
}
/// Flags that a constraint rules out given the inputs typed so far.
fn blocked(position: &Position<'_>) -> BTreeSet<String> {
    let mut blocked = BTreeSet::new();
    if position.after_separator {
        return blocked;
    }
    let supplied = |input: &crate::schema::InputRef| match input.surface {
        Surface::Flag => position.active.get(&input.name).copied().flatten(),
        Surface::Arg => position.active_args.contains(&input.name).then_some(true),
    };
    for rule in &position.schema.constraints {
        for input in &rule.inputs {
            // An untyped or currently off input could still be supplied later
            // by the user or another source. Only already active peers are
            // definite for the purpose of proposing an additional flag.
            if input.surface == Surface::Flag
                && rule.definitely_violated(|member| {
                    if member == input || supplied(member) == Some(true) {
                        Some(true)
                    } else {
                        None
                    }
                })
            {
                blocked.insert(input.name.clone());
            }
        }
    }
    blocked
}
