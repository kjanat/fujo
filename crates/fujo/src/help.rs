use crate::command::CommandSchema;
#[cfg(feature = "completion")]
use crate::completion::Shell;
use crate::schema::InputSchema;
use crate::typed::ActionInfo;
use crate::typed::StageInfo;
use fujo_core::command::ProgramSchema;
use fujo_output::visible_width;
use std::collections::BTreeMap;
use std::fmt::Write;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, Default)]
pub enum FlagOrder {
    #[default]
    Alphabetical,
    Declaration,
}
type FlagComparator = Arc<dyn Fn(&str, &str) -> std::cmp::Ordering + Send + Sync>;

/// How help spells camelCase flag names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlagSpelling {
    /// Names, long aliases, and negations exactly as declared.
    Declared,
    /// Names, long aliases, and negations in kebab-case wherever the parser
    /// reads that spelling for the same flag.
    Kebab,
}

#[derive(Clone)]
#[non_exhaustive]
pub struct HelpOptions {
    pub width: usize,
    pub case_parity: bool,
    pub flag_order: FlagOrder,
    pub sort_flags: Option<FlagComparator>,
    /// Help groups listed first, in this order. Other groups follow in
    /// declaration order, and ungrouped inputs come last.
    pub group_order: Vec<String>,
    /// List advanced flags, as `--help=all` does.
    pub show_advanced: bool,
    /// When unset, the flag name is shown in kebab-case and aliases and
    /// negations as declared.
    pub flag_spelling: Option<FlagSpelling>,
    /// Start command and topic help with the program name and version.
    pub command_header: Option<bool>,
    /// The namespace shown on relative environment variable names.
    pub env_prefix: Option<String>,
    /// The settings a method of this type fixed. They hold over a CLI's
    /// defaults even at their default value.
    pub pinned: Pinned,
}
/// Which help settings were fixed by a [`HelpOptions`] method rather than
/// left as they were.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Pinned {
    width: bool,
    flag_order: bool,
    show_advanced: bool,
}
impl std::fmt::Debug for HelpOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HelpOptions")
            .field("width", &self.width)
            .field("case_parity", &self.case_parity)
            .field("flag_order", &self.flag_order)
            .field("group_order", &self.group_order)
            .field("show_advanced", &self.show_advanced)
            .field("flag_spelling", &self.flag_spelling)
            .field("command_header", &self.command_header)
            .finish_non_exhaustive()
    }
}
impl HelpOptions {
    /// Order flags by comparing their names. A comparator set here decides
    /// the order whatever [`flag_order`](Self::flag_order) says. One from
    /// the CLI's defaults applies unless the run sets `flag_order`.
    pub fn sort_flags(
        mut self,
        compare: impl Fn(&str, &str) -> std::cmp::Ordering + Send + Sync + 'static,
    ) -> Self {
        self.sort_flags = Some(Arc::new(compare));
        self
    }
    /// List these help groups first, in this order.
    pub fn group_order(mut self, order: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.group_order = order.into_iter().map(Into::into).collect();
        self
    }
    pub fn flag_spelling(mut self, spelling: FlagSpelling) -> Self {
        self.flag_spelling = Some(spelling);
        self
    }
    /// Start command and topic help with the program name and version.
    pub fn command_header(mut self, enabled: bool) -> Self {
        self.command_header = Some(enabled);
        self
    }
    /// Wrap at this many columns. The width then holds over a CLI's default
    /// even when it is the built-in 80, which a plain field cannot express.
    ///
    /// ```
    /// use fujo::help::HelpOptions;
    /// use fujo::{Cli, Command, RunOptions};
    /// let narrow = { let mut v = HelpOptions::default(); v.width = 20; v };
    /// let app = Cli::new("app")
    ///     .help(narrow)
    ///     .default(Command::new("app").describe("Print one line of text").action(|_| Ok(())));
    /// let help = |help| {
    ///     let mut options = RunOptions::default();
    ///     options.help = help;
    ///     app.execute(["--help"], options).stdout
    /// };
    /// assert!(help(HelpOptions::default()).contains("Print one line of\ntext"));
    /// assert!(help(HelpOptions::default().width(80)).contains("Print one line of text"));
    /// ```
    pub fn width(mut self, width: usize) -> Self {
        self.width = width;
        self.pinned.width = true;
        self
    }
    /// List flags in this order, even over a CLI's default order or
    /// comparator. A [`sort_flags`](Self::sort_flags) comparator set on
    /// these options still wins.
    pub fn flag_order(mut self, order: FlagOrder) -> Self {
        self.flag_order = order;
        self.pinned.flag_order = true;
        self
    }
    /// List advanced flags or hide them, even over a CLI's default.
    /// `--help=all` always lists them.
    pub fn show_advanced(mut self, enabled: bool) -> Self {
        self.show_advanced = enabled;
        self.pinned.show_advanced = true;
        self
    }
    /// Take from `defaults` every setting that is at its default and that no
    /// method fixed.
    pub(crate) fn inherit(&mut self, defaults: &HelpOptions) {
        if !self.pinned.width && self.width == DEFAULT_WIDTH {
            self.width = defaults.width;
        }
        if !self.pinned.flag_order && matches!(self.flag_order, FlagOrder::Alphabetical) {
            self.flag_order = defaults.flag_order;
        }
        if !self.pinned.show_advanced && !self.show_advanced {
            self.show_advanced = defaults.show_advanced;
        }
        if self.sort_flags.is_none() && !self.pinned.flag_order {
            self.sort_flags = defaults.sort_flags.clone();
        }
        if self.group_order.is_empty() {
            self.group_order = defaults.group_order.clone();
        }
        self.flag_spelling = self.flag_spelling.or(defaults.flag_spelling);
        self.command_header = self.command_header.or(defaults.command_header);
    }
}
const DEFAULT_WIDTH: usize = 80;
impl Default for HelpOptions {
    fn default() -> Self {
        Self {
            width: DEFAULT_WIDTH,
            case_parity: true,
            flag_order: FlagOrder::default(),
            sort_flags: None,
            group_order: vec![],
            show_advanced: false,
            flag_spelling: None,
            command_header: None,
            env_prefix: None,
            pinned: Pinned::default(),
        }
    }
}
struct Row {
    label: String,
    description: String,
    /// A line below the entry, such as a long list of choices.
    below: Option<String>,
}
impl Row {
    fn new(label: impl Into<String>, description: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            description: description.into(),
            below: None,
        }
    }
}

pub fn root_help(program: &ProgramSchema, options: &HelpOptions) -> String {
    let mut defaults;
    let options = if options.env_prefix.is_none() && program.env_prefix.is_some() {
        defaults = options.clone();
        defaults.env_prefix.clone_from(&program.env_prefix);
        &defaults
    } else {
        options
    };
    if program.default.is_some() {
        let default = program.root_command();
        return command_help(&default, &program.name, options, Some(program));
    }
    let mut text = format!(
        "{}{}\n",
        program.name,
        program
            .version
            .as_ref()
            .map(|v| format!(" {v}"))
            .unwrap_or_default()
    );
    if !program.description.is_empty() {
        let _ = writeln!(text, "\n{}", wrap(&program.description, options.width, 0));
    }
    let _ = writeln!(text, "\nUsage: {} <command> [options]", program.name);
    entries(
        &mut text,
        "Commands",
        program
            .commands
            .iter()
            .filter(|c| !c.hidden)
            .map(|c| Row::new(&c.name, &c.description))
            .chain(
                program
                    .completions
                    .then(|| Row::new("completions <shell>", "Generate shell completions")),
            )
            .collect(),
        options.width,
    );
    let root = program.root_command();
    let mut global_rows = vec![];
    for (group, rows) in flag_sections(&root.flags, Some(program), options, true) {
        if let Some(group) = group {
            entries(&mut text, &format!("{group} options"), rows, options.width);
        } else {
            global_rows = rows;
        }
    }
    globals(&mut text, program, options.width, global_rows);
    if program.builtins.help {
        entries(
            &mut text,
            "Help topics",
            advanced_help_topic(&root.flags, options)
                .into_iter()
                .collect(),
            options.width,
        );
    }
    text
}
fn shows(flag: &InputSchema, options: &HelpOptions) -> bool {
    !flag.hidden && flag.accepts_argv() && (options.show_advanced || !flag.advanced)
}
fn advanced_help_topic(flags: &[InputSchema], options: &HelpOptions) -> Option<Row> {
    (!options.show_advanced
        && flags
            .iter()
            .any(|flag| flag.advanced && !flag.hidden && flag.accepts_argv()))
    .then(|| Row::new("--help=all", "Show every option, including advanced ones"))
}
/// Group names in display order: the configured order, then declaration
/// order, then the ungrouped inputs.
fn groups<'a>(
    inputs: &[&'a InputSchema],
    declared: &'a [InputSchema],
    program: Option<&ProgramSchema>,
    options: &HelpOptions,
) -> Vec<(Option<&'a str>, Vec<&'a InputSchema>)> {
    let order = if options.group_order.is_empty() {
        program.map_or(&[][..], |program| &program.group_order[..])
    } else {
        &options.group_order[..]
    };
    let mut names: Vec<&str> = vec![];
    for name in order
        .iter()
        .map(String::as_str)
        .chain(declared.iter().filter_map(|input| input.group.as_deref()))
    {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    let mut sections = vec![];
    for name in names {
        let members: Vec<_> = inputs
            .iter()
            .copied()
            .filter(|input| input.group.as_deref() == Some(name))
            .collect();
        if let Some(first) = members.first() {
            sections.push((first.group.as_deref(), members));
        }
    }
    let ungrouped: Vec<_> = inputs
        .iter()
        .copied()
        .filter(|input| input.group.is_none())
        .collect();
    if !ungrouped.is_empty() {
        sections.push((None, ungrouped));
    }
    sections
}
fn ordered_flags<'a>(flags: &'a [InputSchema], options: &HelpOptions) -> Vec<&'a InputSchema> {
    let mut flags: Vec<_> = flags.iter().filter(|f| shows(f, options)).collect();
    if let Some(compare) = &options.sort_flags {
        flags.sort_by(|a, b| compare(&a.name, &b.name));
    } else if matches!(options.flag_order, FlagOrder::Alphabetical) {
        flags.sort_by_key(|flag| {
            (
                !flag
                    .aliases
                    .iter()
                    .any(|a| !a.hidden && a.name.chars().count() == 1),
                flag.name.as_str(),
            )
        });
    }
    flags
}
/// The spellings that reach a command's flags: those its parser reads, less
/// the ones the CLI takes first.
struct Spellings<'a> {
    lookup: BTreeMap<String, (&'a InputSchema, bool)>,
}
impl<'a> Spellings<'a> {
    fn of(
        flags: &'a [InputSchema],
        program: Option<&ProgramSchema>,
        options: &HelpOptions,
    ) -> Self {
        Self {
            lookup: crate::parse::effective_flag_lookup(
                flags,
                crate::parse::ParseOptions {
                    case_parity: options.case_parity,
                },
                &program.map_or_else(Vec::new, ProgramSchema::global_flags),
            ),
        }
    }
    // A named command can own a spelling synthesized at the root. Only
    // advertise global spellings that still reach the same flag on every route.
    fn retain_global_spellings(
        &mut self,
        commands: &[CommandSchema],
        inherited: &[InputSchema],
        program: &ProgramSchema,
        options: &HelpOptions,
    ) {
        for command in commands {
            let flags = command.effective_flags(inherited);
            let scope = Spellings::of(&flags, Some(program), options);
            self.lookup.retain(|name, (flag, negated)| {
                !program.flags.iter().any(|global| global.name == flag.name)
                    || scope
                        .lookup
                        .get(name)
                        .is_some_and(|(target, n)| target.name == flag.name && n == negated)
            });
            if !command.commands.is_empty() {
                self.retain_global_spellings(
                    &command.commands,
                    &fujo_core::command::propagated_flags(&flags),
                    program,
                    options,
                );
            }
        }
    }

    /// The kebab form of a spelling, when it reaches this flag.
    fn kebab(&self, flag: &InputSchema, name: &str, negated: bool) -> Option<String> {
        if name.contains('-') {
            return None;
        }
        let kebab = crate::parse::kebab_case(name);
        (kebab != name
            && self
                .lookup
                .get(&kebab)
                .is_some_and(|(target, n)| target.name == flag.name && *n == negated))
        .then_some(kebab)
    }
    /// The flag name in kebab-case, when that spelling reaches the flag.
    fn canonical(&self, flag: &InputSchema) -> String {
        crate::parse::canonical_flag_name_with(&self.lookup, flag)
    }
}
fn flag_sections<'a>(
    flags: &'a [InputSchema],
    program: Option<&ProgramSchema>,
    options: &HelpOptions,
    root: bool,
) -> Vec<(Option<&'a str>, Vec<Row>)> {
    let visible = ordered_flags(flags, options);
    let mut spellings = Spellings::of(flags, program, options);
    if root
        && options.case_parity
        && let Some(program) = program
        && !program.flags.is_empty()
    {
        spellings.retain_global_spellings(
            &program.commands,
            &program.inherited_flags(),
            program,
            options,
        );
    }
    groups(&visible, flags, program, options)
        .into_iter()
        .map(|(group, members)| (group, flag_rows(&spellings, &members, options)))
        .collect()
}
fn flag_rows(spellings: &Spellings, flags: &[&InputSchema], options: &HelpOptions) -> Vec<Row> {
    flags
        .iter()
        .map(|flag| {
            let spell = |name: &str, negated: bool| match options.flag_spelling {
                Some(FlagSpelling::Kebab) => spellings
                    .kebab(flag, name, negated)
                    .unwrap_or_else(|| name.to_owned()),
                _ => name.to_owned(),
            };
            let canonical = match options.flag_spelling {
                Some(FlagSpelling::Declared) => flag.name.clone(),
                _ => spellings.canonical(flag),
            };
            let names = flag
                .aliases
                .iter()
                .filter(|a| !a.hidden)
                .map(|a| (spell(&a.name, false), false))
                .chain(std::iter::once((canonical, false)))
                .chain(
                    flag.negated_name
                        .as_deref()
                        .map(|name| (spell(name, true), true)),
                )
                .map(|(name, negated)| {
                    let name = crate::parse::spelling(&name);
                    let long = name.starts_with("--");
                    if flag.value_arity == crate::schema::ValueArity::Optional {
                        let separator = if long { "=" } else { "" };
                        format!(
                            "{name}[{separator}<{}>]",
                            flag.value_hint.as_deref().unwrap_or("value")
                        )
                    } else if flag.separate_value && long && !negated {
                        // Only a positive long spelling takes the next word.
                        format!("{name} [true|false]")
                    } else {
                        name
                    }
                })
                .collect::<Vec<_>>()
                .join(", ");
            let hint = if flag.value_arity == crate::schema::ValueArity::Required {
                format!(
                    " <{}>{}",
                    flag.value_hint.as_deref().unwrap_or("value"),
                    if flag.variadic { "..." } else { "" }
                )
            } else {
                String::new()
            };
            input_row(format!("{names}{hint}"), flag, options)
        })
        .collect()
}
fn header(program: Option<&ProgramSchema>, options: &HelpOptions) -> String {
    match program {
        Some(program) if options.command_header == Some(true) => format!(
            "{}{}\n\n",
            program.name,
            program
                .version
                .as_ref()
                .map(|v| format!(" {v}"))
                .unwrap_or_default()
        ),
        _ => String::new(),
    }
}
pub fn command_help(
    command: &CommandSchema,
    bin: &str,
    options: &HelpOptions,
    program: Option<&ProgramSchema>,
) -> String {
    let mut text = header(program, options);
    if !text.is_empty() && program.is_some_and(|program| program.name == bin) {
        // The header already names the default command.
        text.pop();
    } else {
        let _ = writeln!(text, "{bin}");
    }
    if !command.description.is_empty() {
        let _ = writeln!(text, "\n{}", wrap(&command.description, options.width, 0));
    }
    if let Some(details) = &command.details {
        text.push('\n');
        for line in details.lines() {
            let _ = writeln!(text, "{}", wrap(line, options.width, 0));
        }
    }
    let positionals: Vec<_> = command
        .args
        .iter()
        .filter(|arg| arg.accepts_argv())
        .collect();
    let args = positionals
        .iter()
        .map(|a| {
            format!(
                " {}{}{}",
                if a.required { '<' } else { '[' },
                format_args!("{}{}", a.name, if a.variadic { "..." } else { "" }),
                if a.required { '>' } else { ']' }
            )
        })
        .collect::<String>();
    let _ = writeln!(
        text,
        "\nUsage: {bin}{args}{}{}",
        if command.commands.is_empty() {
            ""
        } else {
            " <command>"
        },
        if command.flags.iter().any(InputSchema::accepts_argv) {
            " [options]"
        } else {
            ""
        }
    );
    // The default command is the CLI's root surface, so root help lists the
    // named commands beside it.
    let siblings = program.filter(|program| program.name == bin);
    if let Some(program) = siblings
        && (program.commands.iter().any(|c| !c.hidden) || program.completions)
    {
        let _ = writeln!(text, "       {bin} <command> [options]");
        entries(
            &mut text,
            "Commands",
            program
                .commands
                .iter()
                .filter(|c| !c.hidden)
                .map(|c| Row::new(&c.name, &c.description))
                .chain(
                    program
                        .completions
                        .then(|| Row::new("completions <shell>", "Generate shell completions")),
                )
                .collect(),
            options.width,
        );
    }
    let visible: Vec<_> = positionals.into_iter().filter(|a| !a.hidden).collect();
    for (group, members) in groups(&visible, &command.args, program, options) {
        entries(
            &mut text,
            &group.map_or("Arguments".to_owned(), |group| format!("{group} arguments")),
            members
                .into_iter()
                .map(|a| input_row(a.name.clone(), a, options))
                .collect(),
            options.width,
        );
    }
    for (group, rows) in flag_sections(&command.flags, program, options, siblings.is_some()) {
        entries(
            &mut text,
            &group.map_or("Options".to_owned(), |group| format!("{group} options")),
            rows,
            options.width,
        );
    }
    // A rule is listed when each of its inputs can be given on the command
    // line and, for a flag, is not left to `--help=all`.
    let shown = |input: &crate::schema::InputRef| match input.surface {
        crate::schema::Surface::Arg => command
            .args
            .iter()
            .find(|arg| arg.name == input.name)
            .is_none_or(InputSchema::accepts_argv),
        crate::schema::Surface::Flag => command
            .flags
            .iter()
            .find(|flag| flag.name == input.name)
            .is_none_or(|flag| flag.accepts_argv() && (options.show_advanced || !flag.advanced)),
    };
    let constraints: Vec<_> = command
        .constraints
        .iter()
        .filter(|constraint| constraint.inputs.iter().all(shown))
        .collect();
    if !constraints.is_empty() {
        text.push_str("\nConstraints:\n");
        for constraint in constraints {
            let _ = writeln!(
                text,
                "  {}",
                wrap(&constraint.describe(), options.width.saturating_sub(2), 2)
            );
        }
    }
    entries(
        &mut text,
        "Commands",
        command
            .commands
            .iter()
            .filter(|c| !c.hidden)
            .map(|c| Row::new(&c.name, &c.description))
            .collect(),
        options.width,
    );
    if program.is_some_and(|program| program.builtins.help) {
        let mut topics: Vec<_> = command
            .help_topics
            .iter()
            .map(|topic| {
                let grouped = |input: &InputSchema| input.group.as_deref() == Some(&topic.group);
                Row::new(
                    format!("--help={}", topic.name),
                    format!(
                        "Show {} {}",
                        topic.group,
                        if command.flags.iter().any(grouped) {
                            "options"
                        } else {
                            "arguments"
                        }
                    ),
                )
            })
            .collect();
        topics.extend(advanced_help_topic(&command.flags, options));
        entries(&mut text, "Help topics", topics, options.width);
    }
    if let Some(program) = program {
        globals(&mut text, program, options.width, Vec::new());
    }
    if !command.examples.is_empty() {
        entries(
            &mut text,
            "Examples",
            command
                .examples
                .iter()
                .map(|e| Row::new(e.command.replace("{bin}", bin), &e.description))
                .collect(),
            options.width,
        );
    }
    text
}
/// Help for one input group of a command: its arguments, then its flags,
/// advanced ones included.
///
/// ```
/// use fujo::command::CommandSchema;
/// use fujo::{flag, help};
/// let check = CommandSchema::new("check")
///     .flag(flag::parse::<u16>("jobs").group("Runners").describe("Parallel jobs").into_schema())
///     .flag(flag::boolean("isolate").group("Runners").advanced().into_schema())
///     .flag(flag::boolean("verbose").into_schema())
///     .help_topic("runners", "Runners");
/// assert_eq!(
///     help::topic_help(&check, "Runners", &Default::default(), None),
///     "Runners options:\n  --isolate       [default: false]\n  --jobs <value>  Parallel jobs\n",
/// );
/// ```
pub fn topic_help(
    command: &CommandSchema,
    group: &str,
    options: &HelpOptions,
    program: Option<&ProgramSchema>,
) -> String {
    let options = HelpOptions {
        show_advanced: true,
        ..options.clone()
    };
    let grouped = |input: &&InputSchema| input.group.as_deref() == Some(group);
    let mut text = String::new();
    entries(
        &mut text,
        &format!("{group} arguments"),
        command
            .args
            .iter()
            .filter(|arg| arg.accepts_argv() && !arg.hidden)
            .filter(grouped)
            .map(|arg| input_row(arg.name.clone(), arg, &options))
            .collect(),
        options.width,
    );
    entries(
        &mut text,
        &format!("{group} options"),
        flag_sections(&command.flags, program, &options, false)
            .into_iter()
            .find_map(|(name, rows)| (name == Some(group)).then_some(rows))
            .unwrap_or_default(),
        options.width,
    );
    format!(
        "{}{}",
        header(program, &options),
        text.trim_start_matches('\n')
    )
}
fn globals(text: &mut String, program: &ProgramSchema, width: usize, mut rows: Vec<Row>) {
    rows.extend(program.global_flags().into_iter().map(|flag| {
        let mut label = String::new();
        if let Some(short) = flag.short {
            let _ = write!(label, "{short}, ");
        }
        label.push_str(flag.long);
        if let Some(value) = flag.value {
            let _ = write!(label, " <{}>", value.hint());
        }
        Row::new(label, flag.description)
    }));
    entries(text, "Global options", rows, width);
}
/// Choice lists longer than this move to their own line below the entry.
const INLINE_CHOICES: usize = 40;
fn input_row(label: String, input: &InputSchema, options: &HelpOptions) -> Row {
    let mut description = input.description.clone();
    let mut notes = vec![];
    let mut below = None;
    if input.required {
        notes.push("required".into());
    }
    let choices = input
        .element
        .as_deref()
        .filter(|_| input.enum_values.is_empty())
        .map_or(&input.enum_values, |element| &element.enum_values);
    if !choices.is_empty() {
        let list = choices.join(", ");
        if visible_width(&list) > INLINE_CHOICES {
            below = Some(format!("Choices: {list}"));
        } else {
            notes.push(format!("choices: {list}"));
        }
    }
    for (label, targets) in [
        ("conflicts with", &input.conflicts),
        ("requires", &input.requires),
    ] {
        if !targets.is_empty() {
            let names = targets
                .iter()
                .map(|target| match target.surface {
                    crate::schema::Surface::Flag => crate::parse::spelling(&target.name),
                    crate::schema::Surface::Arg => format!("<{}>", target.name),
                })
                .collect::<Vec<_>>()
                .join(", ");
            notes.push(format!("{label}: {names}"));
        }
    }
    if let Some(env) = input.env_label(options.env_prefix.as_deref()) {
        notes.push(format!("env: {env}"));
    }
    if input.has_default() {
        match &input.default_description {
            Some(crate::schema::DefaultDescription::Text(text)) => {
                notes.push(format!("default: {text}"))
            }
            Some(crate::schema::DefaultDescription::Hidden) => {}
            None => {
                if let Some(default) = input.default_json()
                    && !input.sensitive
                {
                    notes.push(format!("default: {default}"));
                }
            }
        }
    }
    if input.deprecated.is_some() {
        notes.push("deprecated".into());
    }
    if !notes.is_empty() {
        if !description.is_empty() {
            description.push(' ');
        }
        let _ = write!(description, "[{}]", notes.join("; "));
    }
    Row {
        label,
        description,
        below,
    }
}
fn entries(text: &mut String, title: &str, rows: Vec<Row>, width: usize) {
    if rows.is_empty() {
        return;
    }
    let _ = writeln!(text, "\n{title}:");
    let column = rows
        .iter()
        .map(|row| visible_width(&row.label))
        .max()
        .unwrap_or(0)
        .min(width / 2);
    let wide = width.saturating_sub(column + 4).max(10);
    for row in rows {
        let label = &row.label;
        if row.description.is_empty() {
            let _ = writeln!(text, "  {label}");
        } else {
            // A label that would crowd the table leaves the description to
            // the next line.
            let prefix = if visible_width(label) > column {
                format!("  {label}\n{}", " ".repeat(column + 4))
            } else {
                format!("  {label}{}", " ".repeat(column + 2 - visible_width(label)))
            };
            text.push_str(&prefix);
            text.push_str(&wrap(&row.description, wide, column + 4));
            text.push('\n');
        }
        if let Some(below) = &row.below {
            let _ = writeln!(
                text,
                "{}{}",
                " ".repeat(column + 4),
                wrap(below, wide, column + 4)
            );
        }
    }
}
/// Wrap to `width` columns. Line breaks and indentation in `text` reflow.
fn wrap(text: &str, width: usize, indent: usize) -> String {
    let mut result = String::new();
    let mut column = 0;
    for word in text.split_whitespace() {
        let len = visible_width(word);
        if column > 0 && column + 1 + len > width {
            result.push('\n');
            result.push_str(&" ".repeat(indent));
            column = 0;
        } else if column > 0 {
            result.push(' ');
            column += 1;
        }
        result.push_str(word);
        column += len;
    }
    result
}
#[cfg(feature = "completion")]
pub fn shell_from_path(path: &str) -> Option<Shell> {
    Shell::from_path(path)
}

pub(crate) fn explain(path: &str, stages: &[StageInfo], action: Option<&ActionInfo>) -> String {
    let mut text = format!("Stages of {path}:\n");
    for stage in stages {
        let _ = writeln!(
            text,
            "  {:<10} {:<5} {}",
            format!("{:?}", stage.kind).to_lowercase(),
            if stage.asynchronous { "async" } else { "sync" },
            stage.handler
        );
    }
    match action {
        Some(action) => {
            let _ = writeln!(
                text,
                "  {:<10} {:<5} {}",
                "action",
                if action.asynchronous { "async" } else { "sync" },
                action.handler
            );
        }
        None => text.push_str("  no action\n"),
    }
    text
}
