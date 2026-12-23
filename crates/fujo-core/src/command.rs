use crate::CliError;
use crate::Result;
use crate::schema::InputRef;
use crate::schema::InputSchema;
use crate::schema::StdinConsume;
use crate::schema::Surface;
use serde::Serialize;
use std::collections::HashSet;

#[derive(Debug, Clone, Copy, Serialize)]
pub struct Builtins {
    pub help: bool,
    pub json: bool,
    pub quiet: bool,
    pub explain: bool,
}
impl Default for Builtins {
    fn default() -> Self {
        Self {
            help: true,
            json: true,
            quiet: true,
            explain: false,
        }
    }
}
impl Builtins {
    pub const fn none() -> Self {
        Self {
            help: false,
            json: false,
            quiet: false,
            explain: false,
        }
    }

    pub fn global_flags(
        &self,
        version: bool,
        completions: bool,
        config: bool,
    ) -> Vec<GlobalFlag<'static>> {
        self.globals(version.then_some("-V"), completions, config, false)
    }
    fn globals<'a>(
        &self,
        version: Option<&'a str>,
        completions: bool,
        config: bool,
        no_config: bool,
    ) -> Vec<GlobalFlag<'a>> {
        [
            self.help.then_some(GlobalFlag {
                long: "--help",
                short: Some("-h"),
                value: None,
                description: "Show help",
            }),
            version.map(|short| GlobalFlag {
                long: "--version",
                short: Some(short),
                value: None,
                description: "Show version",
            }),
            self.json.then_some(GlobalFlag {
                long: "--json",
                short: None,
                value: None,
                description: "Write structured JSON",
            }),
            self.quiet.then_some(GlobalFlag {
                long: "--quiet",
                short: Some("-q"),
                value: None,
                description: "Suppress status and informational output",
            }),
            self.explain.then_some(GlobalFlag {
                long: "--explain",
                short: None,
                value: None,
                description: "List the stages of a command without running it",
            }),
            completions.then_some(GlobalFlag {
                long: "--completions",
                short: None,
                value: Some(GlobalValue::Shell),
                description: "Generate shell completions",
            }),
            config.then_some(GlobalFlag {
                long: "--config",
                short: None,
                value: Some(GlobalValue::Path),
                description: "Read configuration from this file",
            }),
            (config && no_config).then_some(GlobalFlag {
                long: "--no-config",
                short: None,
                value: None,
                description: "Skip configuration file discovery",
            }),
        ]
        .into_iter()
        .flatten()
        .collect()
    }
}
pub const SHELLS: [&str; 4] = ["bash", "zsh", "fish", "powershell"];
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlobalValue {
    Shell,
    Path,
}
impl GlobalValue {
    pub fn hint(self) -> &'static str {
        match self {
            Self::Shell => "shell",
            Self::Path => "path",
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GlobalFlag<'a> {
    pub long: &'static str,
    pub short: Option<&'a str>,
    pub value: Option<GlobalValue>,
    pub description: &'static str,
}
impl GlobalFlag<'_> {
    /// Whether a token like `--name=value` is intercepted by the host.
    pub fn accepts_inline_value(&self) -> bool {
        matches!(
            self.long,
            "--help" | "--json" | "--quiet" | "--config" | "--completions"
        )
    }
}
#[derive(Debug, Clone, Serialize)]
#[non_exhaustive]
pub struct ProgramSchema {
    pub name: String,
    pub version: Option<String>,
    /// Version printed in completion headers, independent of the version flag.
    pub completion_version: Option<String>,
    pub description: String,
    pub commands: Vec<CommandSchema>,
    pub default: Option<CommandSchema>,
    pub builtins: Builtins,
    pub completions: bool,
    pub config: bool,
    pub flags: Vec<InputSchema>,
    /// Short version flag with its dash. `-V` when unset.
    pub version_alias: Option<String>,
    /// Whether `--no-config` skips configuration file discovery.
    pub no_config_flag: bool,
    /// Namespace prepended to relative environment variable names.
    pub env_prefix: Option<String>,
    /// Help groups listed first, in this order.
    pub group_order: Vec<String>,
}

impl ProgramSchema {
    /// The short spelling of the version flag, with its dash.
    pub fn version_short(&self) -> &str {
        self.version_alias.as_deref().unwrap_or("-V")
    }
    /// Flags owned by the CLI itself, as help and completions list them.
    pub fn global_flags(&self) -> Vec<GlobalFlag<'_>> {
        self.builtins.globals(
            self.version.is_some().then(|| self.version_short()),
            self.completions,
            self.config,
            self.no_config_flag,
        )
    }
    /// Use a different short version flag, such as `v` for `-v`. With a
    /// version set, a letter that an enabled built-in uses fails validation.
    pub fn version_alias(mut self, alias: impl AsRef<str>) -> Self {
        self.version_alias = Some(format!("-{}", alias.as_ref().trim_start_matches('-')));
        self
    }
    /// Prefix relative environment variable names with a verbatim namespace.
    pub fn env_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.env_prefix = Some(prefix.into());
        self
    }
    /// List these help groups first, in this order.
    pub fn group_order(mut self, order: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.group_order = order.into_iter().map(Into::into).collect();
        self
    }
    /// Let `--no-config` skip configuration file discovery.
    pub fn no_config_flag(mut self, enabled: bool) -> Self {
        self.no_config_flag = enabled;
        self
    }
    /// Whether completions depend on the words typed so far: an input with a
    /// completion callback, or a constraint that rules out other inputs.
    pub fn has_dynamic_completion(&self) -> bool {
        fn any(command: &CommandSchema) -> bool {
            command
                .flags
                .iter()
                .chain(&command.args)
                .any(|input| input.dynamic_completion && input.accepts_argv())
                || command.has_exclusions()
                || command.commands.iter().any(any)
        }
        self.flags.iter().any(|flag| flag.dynamic_completion)
            || self.commands.iter().any(any)
            || self.default.as_ref().is_some_and(any)
    }
    /// Construct a schema without runtime-provided flags.
    ///
    /// ```
    /// use fujo_core::{arg, flag};
    /// use fujo_core::command::{CommandSchema, ProgramSchema};
    /// let program = ProgramSchema::new("formatter").completion_version("1.2.3")
    ///     .default(CommandSchema::new("format")
    ///         .flag(flag::boolean("help").alias("h").into_schema())
    ///         .arg(arg::path("files").variadic().optional().into_schema()));
    /// program.validate().unwrap();
    /// ```
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            version: None,
            completion_version: None,
            description: String::new(),
            commands: vec![],
            default: None,
            builtins: Builtins::none(),
            completions: false,
            config: false,
            flags: vec![],
            version_alias: None,
            no_config_flag: false,
            env_prefix: None,
            group_order: vec![],
        }
    }
    pub fn describe(mut self, description: impl Into<String>) -> Self {
        self.description = description.into();
        self
    }
    pub fn version(mut self, version: impl Into<String>) -> Self {
        self.version = Some(version.into());
        self
    }
    pub fn completion_version(mut self, version: impl Into<String>) -> Self {
        self.completion_version = Some(version.into());
        self
    }
    pub fn builtins(mut self, builtins: Builtins) -> Self {
        self.builtins = builtins;
        self
    }
    pub fn completions(mut self, enabled: bool) -> Self {
        self.completions = enabled;
        self
    }
    pub fn config(mut self, enabled: bool) -> Self {
        self.config = enabled;
        self
    }
    pub fn flag(mut self, flag: InputSchema) -> Self {
        self.flags.push(flag);
        self
    }
    pub fn command(mut self, command: CommandSchema) -> Self {
        self.commands.push(command);
        self
    }
    pub fn default(mut self, command: CommandSchema) -> Self {
        self.default = Some(command);
        self
    }
    /// Application inputs are inherited at every command depth.
    pub fn inherited_flags(&self) -> Vec<InputSchema> {
        self.flags
            .iter()
            .cloned()
            .map(InputSchema::propagated)
            .collect()
    }
    /// Effective command at the root, including the default command when declared.
    pub fn root_command(&self) -> CommandSchema {
        let root = self
            .default
            .clone()
            .unwrap_or_else(|| CommandSchema::new(&self.name).describe(&self.description));
        with_flags(root, &self.inherited_flags())
    }
    pub fn validate(&self) -> Result<()> {
        if let Some(prefix) = &self.env_prefix {
            crate::schema::validate_env_prefix(prefix)?;
        }
        if self.version.is_some()
            && let Some(alias) = &self.version_alias
            && (alias.chars().count() != 2 || !alias.starts_with('-') || alias == "--")
        {
            return Err(CliError::new(
                "INVALID_SCHEMA",
                "A version alias must be a single character",
            ));
        }
        let version_short = self.version_short();
        if self.version.is_some()
            && self
                .global_flags()
                .iter()
                .any(|flag| flag.long != "--version" && flag.short == Some(version_short))
        {
            return Err(CliError::new(
                "RESERVED_FLAG",
                format!("Version alias {version_short} conflicts with a built-in flag"),
            ));
        }
        let globals = self.global_flags();
        let reserved: Vec<_> = globals
            .iter()
            .flat_map(|flag| std::iter::once(flag.long).chain(flag.short))
            .map(|name| name.trim_start_matches('-'))
            .collect();
        let mut root = CommandSchema::new(&self.name);
        root.flags = self.inherited_flags();
        root.validate_with_reserved(&reserved, &root.flags)?;
        let mut names = HashSet::new();
        for command in &self.commands {
            for name in std::iter::once(&command.name).chain(&command.aliases) {
                if !names.insert(name)
                    || (self.completions && matches!(name.as_str(), "completions" | "__complete"))
                {
                    return Err(CliError::new(
                        "INVALID_SCHEMA",
                        format!("Duplicate or reserved command '{name}'"),
                    ));
                }
            }
            command.validate_with_reserved(&reserved, &command.effective_flags(&root.flags))?;
        }
        if let Some(default) = &self.default {
            if !default.commands.is_empty() {
                return Err(CliError::new(
                    "INVALID_SCHEMA",
                    "The default command cannot have subcommands",
                )
                .suggest("Register named commands on the program alongside the default command"));
            }
            default.validate_with_reserved(&reserved, &default.effective_flags(&root.flags))?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Example {
    pub command: String,
    pub description: String,
}
/// How the inputs of a [`Constraint`] relate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ConstraintKind {
    Conflicts,
    Requires,
    ExactlyOne,
    AtMostOne,
    AllOrNone,
}
/// A rule about which inputs of a command may be supplied together.
///
/// An input counts as supplied when a source other than its default provided
/// it. A boolean flag must also be `true`. Constraints are checked after
/// resolution and before any stage or action runs.
///
/// ```
/// use fujo_core::{command::{CommandSchema, Constraint}, flag};
/// let file = flag::string("file");
/// let url = flag::string("url");
/// let command = CommandSchema::new("fetch")
///     .flag(file.clone().into_schema())
///     .flag(url.clone().into_schema())
///     .constraint(Constraint::exactly_one((&file, &url)));
/// assert!(command.validate().is_ok());
/// assert_eq!(command.constraints[0].describe(), "Supply exactly one of --file, --url");
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Constraint {
    pub kind: ConstraintKind,
    pub inputs: Vec<InputRef>,
}
/// Inputs named by a constraint: a tuple of input handles or a list of references.
pub trait InputRefs {
    fn refs(self) -> Vec<InputRef>;
}
impl InputRefs for Vec<InputRef> {
    fn refs(self) -> Vec<InputRef> {
        self
    }
}
impl<const N: usize> InputRefs for [InputRef; N] {
    fn refs(self) -> Vec<InputRef> {
        self.into()
    }
}
macro_rules! input_refs {
    ($($name:ident),+) => {
        impl<$($name: Into<InputRef>),+> InputRefs for ($($name,)+) {
            #[allow(non_snake_case)]
            fn refs(self) -> Vec<InputRef> {
                let ($($name,)+) = self;
                vec![$($name.into()),+]
            }
        }
    };
}
input_refs!(A, B);
input_refs!(A, B, C);
input_refs!(A, B, C, D);
input_refs!(A, B, C, D, E);
input_refs!(A, B, C, D, E, F);
input_refs!(A, B, C, D, E, F, G);
input_refs!(A, B, C, D, E, F, G, H);
impl Constraint {
    /// Supplying both inputs is an error.
    pub fn conflicts(left: impl Into<InputRef>, right: impl Into<InputRef>) -> Self {
        Self {
            kind: ConstraintKind::Conflicts,
            inputs: vec![left.into(), right.into()],
        }
    }
    /// Supplying `input` without `dependency` is an error.
    pub fn requires(input: impl Into<InputRef>, dependency: impl Into<InputRef>) -> Self {
        Self {
            kind: ConstraintKind::Requires,
            inputs: vec![input.into(), dependency.into()],
        }
    }
    pub fn exactly_one(inputs: impl InputRefs) -> Self {
        Self {
            kind: ConstraintKind::ExactlyOne,
            inputs: inputs.refs(),
        }
    }
    pub fn at_most_one(inputs: impl InputRefs) -> Self {
        Self {
            kind: ConstraintKind::AtMostOne,
            inputs: inputs.refs(),
        }
    }
    pub fn all_or_none(inputs: impl InputRefs) -> Self {
        Self {
            kind: ConstraintKind::AllOrNone,
            inputs: inputs.refs(),
        }
    }
    /// Whether supplying one input rules out the others.
    pub fn excludes_other_inputs(&self) -> bool {
        matches!(
            self.kind,
            ConstraintKind::Conflicts | ConstraintKind::AtMostOne | ConstraintKind::ExactlyOne
        )
    }
    pub fn describe(&self) -> String {
        let labels: Vec<_> = self.inputs.iter().map(InputRef::label).collect();
        let pair = |verb: &str| {
            format!(
                "{} {verb} {}",
                labels.first().map_or("", String::as_str),
                labels.get(1).map_or("", String::as_str)
            )
        };
        match self.kind {
            ConstraintKind::Conflicts => pair("conflicts with"),
            ConstraintKind::Requires => pair("requires"),
            ConstraintKind::ExactlyOne => format!("Supply exactly one of {}", labels.join(", ")),
            ConstraintKind::AtMostOne => format!("Supply at most one of {}", labels.join(", ")),
            ConstraintKind::AllOrNone => format!("Supply all or none of {}", labels.join(", ")),
        }
    }
    /// Whether a rule is already violated, even if every unknown input could
    /// take either state. `None` means the input's presence is not yet known.
    pub fn definitely_violated(&self, supplied: impl Fn(&InputRef) -> Option<bool>) -> bool {
        self.violation_code(supplied).is_some()
    }

    fn violation_code(&self, supplied: impl Fn(&InputRef) -> Option<bool>) -> Option<&'static str> {
        let states: Vec<_> = self.inputs.iter().map(supplied).collect();
        let active = states.iter().filter(|state| **state == Some(true)).count();
        let unknown = states.iter().filter(|state| state.is_none()).count();
        match self.kind {
            ConstraintKind::Conflicts if active == 2 => Some("CONFLICTING_FLAGS"),
            ConstraintKind::Requires if states.as_slice() == [Some(true), Some(false)] => {
                Some("MISSING_DEPENDENT_FLAG")
            }
            ConstraintKind::ExactlyOne if active > 1 || (active == 0 && unknown == 0) => {
                Some("EXACTLY_ONE_REQUIRED")
            }
            ConstraintKind::AtMostOne if active > 1 => Some("CONFLICTING_FLAGS"),
            ConstraintKind::AllOrNone if active > 0 && states.contains(&Some(false)) => {
                Some("INCOMPLETE_INPUT_GROUP")
            }
            _ => None,
        }
    }

    /// The error for the inputs that were supplied, if they break the rule.
    pub fn check(&self, supplied: impl Fn(&InputRef) -> bool) -> Result<()> {
        let Some(code) = self.violation_code(|input| Some(supplied(input))) else {
            return Ok(());
        };
        let active: Vec<_> = self.inputs.iter().filter(|input| supplied(input)).collect();
        Err(CliError::new(code, self.describe())
            .details(serde_json::json!({ "constraint": self, "supplied": active })))
    }
}
/// A named help view: `--help=<name>` shows the inputs of one help group.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HelpTopic {
    pub name: String,
    pub group: String,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct CommandSchema {
    pub name: String,
    pub description: String,
    /// Long help shown on the command's own help page only.
    pub details: Option<String>,
    pub aliases: Vec<String>,
    pub hidden: bool,
    pub flags: Vec<InputSchema>,
    pub args: Vec<InputSchema>,
    pub commands: Vec<CommandSchema>,
    pub examples: Vec<Example>,
    pub constraints: Vec<Constraint>,
    pub help_topics: Vec<HelpTopic>,
}
impl CommandSchema {
    /// Whether a constraint rules out inputs once another is supplied.
    pub fn has_exclusions(&self) -> bool {
        self.constraints
            .iter()
            .any(Constraint::excludes_other_inputs)
    }
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            description: String::new(),
            details: None,
            aliases: vec![],
            hidden: false,
            flags: vec![],
            args: vec![],
            commands: vec![],
            examples: vec![],
            constraints: vec![],
            help_topics: vec![],
        }
    }
    pub fn describe(mut self, description: impl Into<String>) -> Self {
        self.description = description.into();
        self
    }
    /// Long help for the command's own help page. Paragraphs are separated by
    /// blank lines and wrapped to the help width.
    pub fn details(mut self, details: impl Into<String>) -> Self {
        self.details = Some(details.into());
        self
    }
    pub fn constraint(mut self, constraint: Constraint) -> Self {
        self.constraints.push(constraint);
        self
    }
    /// Show the inputs of `group` for `--help=<name>`, advanced flags included.
    pub fn help_topic(mut self, name: impl Into<String>, group: impl Into<String>) -> Self {
        self.help_topics.push(HelpTopic {
            name: name.into(),
            group: group.into(),
        });
        self
    }
    pub fn alias(mut self, alias: impl Into<String>) -> Self {
        self.aliases.push(alias.into());
        self
    }
    pub fn hidden(mut self) -> Self {
        self.hidden = true;
        self
    }
    pub fn flag(mut self, flag: InputSchema) -> Self {
        self.flags.push(flag);
        self
    }
    pub fn arg(mut self, arg: InputSchema) -> Self {
        self.args.push(arg);
        self
    }
    pub fn command(mut self, command: CommandSchema) -> Self {
        self.commands.push(command);
        self
    }
    pub fn example(mut self, command: impl Into<String>, description: impl Into<String>) -> Self {
        self.examples.push(Example {
            command: command.into(),
            description: description.into(),
        });
        self
    }

    /// Compose this scope without copying arguments, actions or descendant commands.
    pub fn effective_flags(&self, inherited: &[InputSchema]) -> Vec<InputSchema> {
        compose_flags(self.flags.clone(), inherited)
    }

    /// Inputs of this effective command inherited by its children.
    pub fn inherited_flags(&self) -> Vec<InputSchema> {
        propagated_flags(&self.flags)
    }
    pub fn validate(&self) -> Result<()> {
        self.validate_with_reserved(&[], &self.flags)
    }

    fn validate_with_reserved(&self, reserved: &[&str], flags: &[InputSchema]) -> Result<()> {
        if self.name.is_empty() || self.name.chars().any(char::is_whitespace) {
            return Err(CliError::new(
                "INVALID_SCHEMA",
                "Command names must be non-empty and contain no whitespace",
            ));
        }
        for (i, input) in flags.iter().chain(&self.args).enumerate() {
            if flags
                .iter()
                .chain(&self.args)
                .take(i)
                .any(|earlier| earlier.conflicts_with(input))
            {
                return Err(CliError::new(
                    "INVALID_SCHEMA",
                    format!("Input '{}' has conflicting declarations", input.name),
                )
                .suggest("Reuse clones of the same input handle when composing declarations"));
            }
        }
        for input in flags.iter().chain(&self.args) {
            for target in input.conflicts.iter().chain(&input.requires) {
                if (target.name == input.name && target.surface == input.surface)
                    || !flags
                        .iter()
                        .chain(&self.args)
                        .any(|other| other.name == target.name && other.surface == target.surface)
                {
                    return Err(CliError::new(
                        "INVALID_SCHEMA",
                        format!(
                            "Invalid relationship target '{}' for {}",
                            target.name,
                            input.display_name()
                        ),
                    ));
                }
            }
        }
        for constraint in &self.constraints {
            let pair = matches!(
                constraint.kind,
                ConstraintKind::Conflicts | ConstraintKind::Requires
            );
            let known = constraint.inputs.iter().all(|target| {
                flags
                    .iter()
                    .chain(&self.args)
                    .any(|input| input.name == target.name && input.surface == target.surface)
            });
            let distinct = constraint
                .inputs
                .iter()
                .enumerate()
                .all(|(i, input)| !constraint.inputs[..i].contains(input));
            if constraint.inputs.len() < 2
                || (pair && constraint.inputs.len() != 2)
                || !known
                || !distinct
            {
                return Err(CliError::new(
                    "INVALID_SCHEMA",
                    format!(
                        "Constraint '{}' of command '{}' must name distinct inputs of the command",
                        constraint.describe(),
                        self.name
                    ),
                ));
            }
        }
        let mut topics = HashSet::new();
        for topic in &self.help_topics {
            let name = &topic.name;
            let valid = name
                .chars()
                .next()
                .is_some_and(|first| first.is_ascii_lowercase())
                && name
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
            if !valid || name == "all" || !topics.insert(name) {
                return Err(CliError::new(
                    "INVALID_SCHEMA",
                    format!("Invalid or duplicate help topic '{name}'"),
                )
                .suggest("Use lowercase letters, digits, and hyphens, starting with a letter"));
            }
            if !flags
                .iter()
                .chain(&self.args)
                .any(|input| input.group.as_deref() == Some(topic.group.as_str()))
            {
                return Err(CliError::new(
                    "INVALID_SCHEMA",
                    format!(
                        "Help topic '{name}' names the unknown group '{}'",
                        topic.group
                    ),
                ));
            }
        }
        let mut names = HashSet::new();
        for flag in flags {
            flag.validate_definition()?;
            if flag.surface != Surface::Flag {
                return Err(CliError::new(
                    "INVALID_SCHEMA",
                    "A positional input was registered as a flag",
                ));
            }
            if !flag.accepts_argv() {
                continue;
            }
            for spelling in flag.spellings() {
                if !names.insert(spelling) {
                    return Err(CliError::new(
                        "INVALID_SCHEMA",
                        format!("Colliding flag spelling '{spelling}'"),
                    ));
                }
            }
        }
        let mut optional = false;
        let mut arg_names = HashSet::new();
        for (i, arg) in self.args.iter().enumerate() {
            arg.validate_definition()?;
            if arg.surface != Surface::Arg || !arg_names.insert(&arg.name) {
                return Err(CliError::new(
                    "INVALID_SCHEMA",
                    "Invalid or duplicated argument",
                ));
            }
            if !arg.accepts_argv() {
                // A stdin-only argument takes no positional slot.
                continue;
            }
            if arg.variadic && self.args[i + 1..].iter().any(InputSchema::accepts_argv) {
                return Err(CliError::new(
                    "INVALID_SCHEMA",
                    "A variadic argument must be last",
                ));
            }
            if optional && arg.required {
                return Err(CliError::new(
                    "INVALID_SCHEMA",
                    "Required arguments cannot follow optional arguments",
                ));
            }
            optional |= !arg.required;
        }
        let consumers: Vec<_> = flags
            .iter()
            .chain(&self.args)
            .filter_map(|s| s.stdin)
            .collect();
        if consumers.len() > 1
            && consumers
                .iter()
                .any(|s| s.consume == StdinConsume::Exclusive)
        {
            return Err(CliError::new(
                "DUPLICATE_STDIN_INPUT",
                "Multiple stdin inputs must all use broadcast consumption",
            ));
        }
        // A non-argv input cannot collide with an intercepted spelling.
        for flag in flags.iter().filter(|flag| flag.accepts_argv()) {
            for name in flag.spellings() {
                if reserved.contains(&name) {
                    return Err(CliError::new(
                        "RESERVED_FLAG",
                        format!("Flag '{name}' is owned by the CLI"),
                    ));
                }
            }
        }
        let inherited = propagated_flags(flags);
        let mut commands = HashSet::new();
        for command in &self.commands {
            for name in std::iter::once(&command.name).chain(&command.aliases) {
                if !commands.insert(name) {
                    return Err(CliError::new(
                        "INVALID_SCHEMA",
                        format!("Duplicate command '{name}'"),
                    ));
                }
            }
            command.validate_with_reserved(reserved, &command.effective_flags(&inherited))?;
        }
        Ok(())
    }
}

/// Select the flags passed from an effective scope to its children.
pub fn propagated_flags(flags: &[InputSchema]) -> Vec<InputSchema> {
    flags
        .iter()
        .filter(|flag| flag.propagate)
        .cloned()
        .collect()
}

fn compose_flags(mut local: Vec<InputSchema>, inherited: &[InputSchema]) -> Vec<InputSchema> {
    let mut flags: Vec<InputSchema> = Vec::with_capacity(inherited.len() + local.len());
    for input in inherited {
        let shared = |other: &InputSchema| other.name == input.name && !other.conflicts_with(input);
        if let Some(existing) = flags.iter_mut().find(|f| shared(f)) {
            existing.declaration.propagate |= input.propagate;
            continue;
        }
        if let Some(index) = local.iter().position(shared) {
            if !input.propagate {
                continue;
            }
            // A re-registered global keeps its original place ahead of flags
            // introduced by this command, even when its local clone comes last.
            local.remove(index);
        }
        flags.push(input.clone());
    }
    flags.extend(local);
    flags
}

pub fn with_flags(mut schema: CommandSchema, inherited: &[InputSchema]) -> CommandSchema {
    schema.flags = compose_flags(schema.flags, inherited);
    schema
}
