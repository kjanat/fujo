use fujo_core::CliError;
use fujo_core::Result;
use fujo_core::command::CommandSchema;
use fujo_core::command::GlobalFlag;
use fujo_core::command::GlobalValue;
use fujo_core::command::ProgramSchema;
use fujo_core::command::SHELLS;
use fujo_core::parse::ParseOptions;
use fujo_core::schema::InputSchema;
use fujo_core::schema::Kind;
use fujo_core::schema::PathChecks;
use fujo_core::schema::PathType;
use fujo_core::schema::Split;
use fujo_core::schema::ValueArity;
use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::Path;
use std::str::FromStr;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shell {
    Bash,
    Zsh,
    Fish,
    PowerShell,
}
impl FromStr for Shell {
    type Err = CliError;
    fn from_str(value: &str) -> Result<Self> {
        match value.to_lowercase().as_str() {
            "bash" => Ok(Self::Bash),
            "zsh" => Ok(Self::Zsh),
            "fish" => Ok(Self::Fish),
            "powershell" | "pwsh" => Ok(Self::PowerShell),
            _ => Err(CliError::new(
                "INVALID_SHELL",
                "Use bash, zsh, fish, or powershell",
            )),
        }
    }
}
impl Shell {
    pub fn from_path(path: &str) -> Option<Self> {
        Path::new(path).file_stem()?.to_str()?.parse().ok()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Values {
    Text,
    Files,
    Directories,
    Choices(Vec<String>),
    /// Candidates the program computes when asked, and the values a script
    /// offers when the program is missing or declines to answer.
    Dynamic(Box<Values>),
    Collection {
        element: Box<Values>,
        delimiter: Option<String>,
        keyed: bool,
    },
}
impl Values {
    fn of(input: &InputSchema) -> Self {
        if input.hidden {
            return Self::Text;
        }
        if input.dynamic_completion {
            return Self::Dynamic(Box::new(Self::fixed(input)));
        }
        Self::fixed(input)
    }
    /// The values a script can hold itself.
    fn fixed(input: &InputSchema) -> Self {
        if let Some(element) = &input.element {
            let element = match Self::of(element) {
                // Suggestions are declared on the collection and name its
                // elements. The value of a key/value entry has none.
                Self::Text | Self::Files | Self::Directories
                    if !input.suggestions.is_empty() && input.kind != Kind::KeyValue =>
                {
                    Self::Choices(input.suggestions.clone())
                }
                element => element,
            };
            return Self::Collection {
                element: Box::new(element),
                delimiter: match &input.cli_split {
                    Split::Delimiter(value) => Some(value.as_str().to_owned()),
                    _ => None,
                },
                keyed: input.kind == Kind::KeyValue,
            };
        }
        let target = input;
        if !target.enum_values.is_empty() {
            Self::Choices(target.enum_values.clone())
        } else if !target.suggestions.is_empty() {
            Self::Choices(target.suggestions.clone())
        } else if target.kind == Kind::Path {
            match target.path_checks.as_ref().and_then(PathChecks::path_type) {
                Some(PathType::Directory) => Self::Directories,
                // File completion includes directories so users can descend into them.
                Some(PathType::File) | None => Self::Files,
            }
        } else {
            Self::Text
        }
    }
    /// What the static rules of a script complete.
    fn fallback(&self) -> &Self {
        match self {
            Self::Dynamic(fixed) => fixed,
            values => values,
        }
    }
    fn global(value: GlobalValue) -> Self {
        match value {
            GlobalValue::Shell => Self::Choices(SHELLS.map(str::to_owned).to_vec()),
            GlobalValue::Path => Self::Files,
        }
    }
}

struct Positional {
    index: usize,
    rest: bool,
    values: Values,
}

struct Node {
    /// Whether a constraint can rule out some of the flags.
    guarded: bool,
    path: String,
    flags: Vec<InputSchema>,
    args: Vec<InputSchema>,
    children: Vec<(String, String, String)>,
}
impl Node {
    fn visible_flags(&self) -> impl Iterator<Item = &InputSchema> {
        self.flags.iter().filter(|f| !f.hidden)
    }
    fn lookup(&self, options: ParseOptions, globals: &[GlobalFlag]) -> Lookup<'_> {
        fujo_core::parse::effective_flag_lookup(&self.flags, options, globals)
    }
    fn forms(&self, lookup: &Lookup<'_>, flag: &InputSchema) -> Vec<String> {
        std::iter::once(fujo_core::parse::canonical_flag_name_with(lookup, flag))
            .chain(
                flag.aliases
                    .iter()
                    .filter(|a| !a.hidden)
                    .map(|a| a.name.clone()),
            )
            .chain(flag.negated_name.iter().cloned())
            .filter(|name| {
                lookup
                    .get(name)
                    .is_some_and(|(target, _)| target.name == flag.name)
            })
            .map(|name| fujo_core::parse::spelling(&name))
            .collect()
    }
    fn prepare(&self, globals: &[GlobalFlag], config: CompletionOptions) -> CompletionNode {
        let lookup = self.lookup(config.parse, globals);
        let mut forms = Vec::new();
        for (name, (flag, negated)) in &lookup {
            let arity = if *negated {
                ValueArity::None
            } else {
                flag.value_arity
            };
            let spelling = fujo_core::parse::spelling(name);
            // The parser looks up --v by the same key as -v. Register
            // both before resolving abbreviations, but advertise only -v.
            let alternate = (!spelling.starts_with("--")).then(|| format!("--{name}"));
            for spelling in std::iter::once(spelling).chain(alternate) {
                let long = spelling.starts_with("--");
                forms.push(FlagForm {
                    spelling,
                    canonical: flag.name.clone(),
                    description: plain(&flag.description),
                    arity,
                    values: (arity != ValueArity::None).then(|| Values::of(flag)),
                    allow_hyphen: flag.allow_hyphen_values,
                    bare_only: false,
                    variadic: long && !negated && flag.variadic && flag.expects_value(),
                    separate_boolean: long && !negated && flag.separate_value,
                    negated: *negated,
                    global: false,
                });
            }
        }
        for global in globals {
            for spelling in std::iter::once(global.long).chain(global.short) {
                forms.push(FlagForm {
                    spelling: spelling.into(),
                    canonical: global.long.trim_start_matches('-').into(),
                    description: global.description.into(),
                    arity: if global.value.is_some() {
                        ValueArity::Required
                    } else {
                        ValueArity::None
                    },
                    values: global.value.map(Values::global),
                    allow_hyphen: false,
                    bare_only: !global.accepts_inline_value(),
                    variadic: false,
                    separate_boolean: false,
                    negated: false,
                    global: true,
                });
            }
        }
        // Discovery order is declaration order; synthesized spellings and
        // abbreviations still parse but are not independently suggested.
        let index: BTreeMap<_, _> = forms
            .iter()
            .enumerate()
            .map(|(i, form)| (form.spelling.as_str(), i))
            .collect();
        let visible = self
            .visible_flags()
            .flat_map(|flag| self.forms(&lookup, flag))
            .map(|name| index[name.as_str()])
            .chain(
                forms
                    .iter()
                    .enumerate()
                    .filter_map(|(i, form)| form.global.then_some(i)),
            )
            .collect();
        if config.abbreviate_long_options {
            // Resolve ambiguity by owner, but copy the long spelling's operand
            // rules even when the canonical name is a single letter.
            let mut prefixes = BTreeMap::<&str, Option<usize>>::new();
            for (&name, &i) in &index {
                if !name.starts_with("--") {
                    continue;
                }
                for (end, _) in name.char_indices().skip(3) {
                    let prefix = &name[..end];
                    if index.contains_key(prefix) {
                        continue;
                    }
                    prefixes
                        .entry(prefix)
                        .and_modify(|previous| {
                            if previous.is_some_and(|j| !forms[i].same_owner(&forms[j])) {
                                *previous = None;
                            }
                        })
                        .or_insert(Some(i));
                }
            }
            let extra: Vec<_> = prefixes
                .into_iter()
                .filter_map(|(prefix, i)| {
                    Some(FlagForm {
                        spelling: prefix.to_owned(),
                        ..forms[i?].clone()
                    })
                })
                .collect();
            forms.extend(extra);
        }
        CompletionNode {
            path: self.path.clone(),
            guarded: self.guarded,
            children: self.children.clone(),
            positionals: self.positionals(),
            forms,
            visible,
        }
    }
    fn positionals(&self) -> Vec<Positional> {
        self.args
            .iter()
            .enumerate()
            .filter(|(_, arg)| !arg.hidden)
            .map(|(index, arg)| Positional {
                index,
                rest: arg.variadic,
                values: Values::of(arg),
            })
            .collect()
    }
}
/// A resolved spelling as understood by every shell backend. Hidden spellings
/// and unique prefixes participate in scanning without becoming suggestions.
#[derive(Clone)]
struct FlagForm {
    spelling: String,
    canonical: String,
    description: String,
    arity: ValueArity,
    values: Option<Values>,
    allow_hyphen: bool,
    bare_only: bool,
    variadic: bool,
    separate_boolean: bool,
    negated: bool,
    global: bool,
}
impl FlagForm {
    fn same_owner(&self, other: &Self) -> bool {
        self.global == other.global
            && self.canonical == other.canonical
            && self.negated == other.negated
    }
}
struct CompletionNode {
    path: String,
    guarded: bool,
    children: Vec<(String, String, String)>,
    positionals: Vec<Positional>,
    forms: Vec<FlagForm>,
    visible: Vec<usize>,
}
impl CompletionNode {
    fn visible_forms(&self) -> impl Iterator<Item = &FlagForm> {
        self.visible.iter().map(|&i| &self.forms[i])
    }
    fn value_forms(&self) -> Vec<(Values, String)> {
        self.forms
            .iter()
            .filter_map(|form| Some((form.values.clone()?, form.spelling.clone())))
            .collect()
    }
    fn required_forms(&self) -> impl Iterator<Item = &str> {
        self.forms
            .iter()
            .filter(|form| form.arity == ValueArity::Required)
            .map(|form| form.spelling.as_str())
    }
    fn short_forms(&self) -> impl Iterator<Item = (&str, ValueArity)> {
        self.forms
            .iter()
            .filter(|form| !form.spelling.starts_with("--"))
            .map(|form| (form.spelling.trim_start_matches('-'), form.arity))
    }
    fn variadic_forms(&self) -> impl Iterator<Item = &str> {
        self.forms
            .iter()
            .filter(|form| form.variadic)
            .map(|form| form.spelling.as_str())
    }
    fn boolean_forms(&self) -> impl Iterator<Item = &str> {
        self.forms
            .iter()
            .filter(|form| form.separate_boolean)
            .map(|form| form.spelling.as_str())
    }
    fn keyed(&self, form: &str) -> String {
        format!("{}:{form}", self.path)
    }
    fn child_paths(&self) -> impl Iterator<Item = (&str, String)> {
        self.children.iter().map(|(name, canonical, _)| {
            let path = if self.path.is_empty() {
                canonical.clone()
            } else {
                format!("{} {canonical}", self.path)
            };
            (name.as_str(), path)
        })
    }
    fn descriptions(&self) -> Vec<(String, String, bool)> {
        self.children
            .iter()
            .map(|(name, _, description)| (name.clone(), description.clone(), true))
            .chain(
                self.visible_forms()
                    .map(|form| (form.spelling.clone(), form.description.clone(), false)),
            )
            .collect()
    }
    fn candidates(&self) -> Vec<String> {
        self.children
            .iter()
            .map(|(name, _, _)| name.clone())
            .chain(self.visible_forms().map(|form| form.spelling.clone()))
            .collect()
    }
}
// The first variadic operand may start with a dash if it is not a known
// option. Later operands stop at any flag. A built-in such as --version
// is known on its own, but --version=1 can be the first operand.
#[derive(Default)]
struct OperandSets {
    known: Vec<String>,
    hyphen: Vec<String>,
    bare: Vec<String>,
}
fn operand_sets(nodes: &[CompletionNode]) -> OperandSets {
    let mut sets = OperandSets::default();
    for node in nodes {
        for form in &node.forms {
            let key = node.keyed(&form.spelling);
            if form.allow_hyphen {
                sets.hyphen.push(key.clone());
            }
            if form.bare_only && form.spelling.starts_with("--") {
                sets.bare.push(key.clone());
            }
            sets.known.push(key);
        }
    }
    sets
}
type Lookup<'a> = std::collections::BTreeMap<String, (&'a InputSchema, bool)>;

fn nodes(program: &ProgramSchema) -> Vec<Node> {
    fn walk(
        commands: &[CommandSchema],
        parent: &str,
        inherited: &[InputSchema],
        nodes: &mut Vec<Node>,
    ) {
        for command in commands.iter().filter(|c| !c.hidden) {
            let path = if parent.is_empty() {
                command.name.clone()
            } else {
                format!("{parent} {}", command.name)
            };
            let flags = command.effective_flags(inherited);
            let propagated = fujo_core::command::propagated_flags(&flags);
            nodes.push(Node {
                guarded: command.has_exclusions(),
                path: path.clone(),
                flags: typed(flags),
                args: typed(command.args.clone()),
                children: children(&command.commands),
            });
            walk(&command.commands, &path, &propagated, nodes);
        }
    }
    let root = program.root_command();
    let mut nodes = vec![Node {
        guarded: root.has_exclusions(),
        path: String::new(),
        flags: typed(root.flags),
        args: typed(root.args),
        children: children(&program.commands),
    }];
    if program.completions {
        nodes[0].children.push((
            "completions".into(),
            "completions".into(),
            "Generate shell completions".into(),
        ));
    }
    walk(
        &program.commands,
        "",
        &program.inherited_flags(),
        &mut nodes,
    );
    if program.completions {
        nodes.push(Node {
            guarded: false,
            path: "completions".into(),
            flags: vec![],
            args: vec![],
            children: SHELLS.map(|s| (s.into(), s.into(), String::new())).to_vec(),
        });
    }
    nodes
}
fn children(commands: &[CommandSchema]) -> Vec<(String, String, String)> {
    commands
        .iter()
        .filter(|c| !c.hidden)
        .flat_map(|c| {
            std::iter::once(&c.name)
                .chain(&c.aliases)
                .map(move |name| (name.clone(), c.name.clone(), plain(&c.description)))
        })
        .collect()
}
/// The inputs a user can type. An input read from stdin alone has no
/// spelling and takes no position.
fn typed(inputs: Vec<InputSchema>) -> Vec<InputSchema> {
    inputs
        .into_iter()
        .filter(InputSchema::accepts_argv)
        .collect()
}
/// Text without terminal styling, hyperlinks, or line breaks.
fn plain(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => match chars.next() {
                // CSI: parameters, then one final byte.
                Some('[') => {
                    for c in chars.by_ref() {
                        if ('\x40'..='\x7e').contains(&c) {
                            break;
                        }
                    }
                }
                // OSC: text up to BEL or the string terminator.
                Some(']') => {
                    while let Some(c) = chars.next() {
                        if c == '\x07' || (c == '\x1b' && chars.next_if_eq(&'\\').is_some()) {
                            break;
                        }
                    }
                }
                _ => {}
            },
            '\r' | '\n' | '\t' => {
                if !plain.ends_with(' ') {
                    plain.push(' ');
                }
            }
            c if c.is_control() => {}
            c => plain.push(c),
        }
    }
    plain.trim().to_owned()
}
fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}
fn words(values: &[String]) -> String {
    values
        .iter()
        .map(|s| quote(s))
        .collect::<Vec<_>>()
        .join(" ")
}
fn fish_quote(s: &str) -> String {
    format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'"))
}
fn fish_words(values: &[String]) -> String {
    fish_quote(
        &values
            .iter()
            .map(|v| fish_quote(v))
            .collect::<Vec<_>>()
            .join(" "),
    )
}
fn ps_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}
fn ps_words(values: &[String]) -> String {
    values
        .iter()
        .map(|s| ps_quote(s))
        .collect::<Vec<_>>()
        .join(", ")
}
fn identifier(s: &str) -> String {
    format!(
        "_{}_complete",
        s.chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect::<String>()
    )
}

pub fn generate(program: &ProgramSchema, shell: Shell) -> String {
    generate_with_options(program, shell, Default::default())
}
pub fn generate_with_options(
    program: &ProgramSchema,
    shell: Shell,
    options: ParseOptions,
) -> String {
    generate_with_config(
        program,
        shell,
        CompletionOptions {
            parse: options,
            ..Default::default()
        },
    )
}

/// Settings for adapting generated completions to an external parser.
#[derive(Debug, Clone, Copy, Default)]
pub struct CompletionOptions {
    /// Spelling rules shared with Fujo's parser.
    pub parse: ParseOptions,
    /// Accept unique prefixes of long option names, including one-letter prefixes.
    /// Exact names take precedence; ambiguous prefixes do not select an option.
    /// Only full visible names are suggested. Fujo's parser remains unchanged.
    pub abbreviate_long_options: bool,
}

/// Generates completions with explicit external-parser behavior.
pub fn generate_with_config(
    program: &ProgramSchema,
    shell: Shell,
    config: CompletionOptions,
) -> String {
    let function = identifier(&program.name);
    let globals = program.global_flags();
    let nodes: Vec<_> = nodes(program)
        .iter()
        .map(|node| node.prepare(&globals, config))
        .collect();
    let script = match shell {
        Shell::Bash | Shell::Zsh => posix(program, &nodes, &function, shell),
        Shell::Fish => fish(program, &nodes, &function),
        Shell::PowerShell => powershell(program, &nodes),
    };
    let tag = program
        .completion_version
        .as_ref()
        .or(program.version.as_ref())
        .map(|v| format!("{} v{v}", program.name))
        .unwrap_or_else(|| program.name.clone())
        .replace(['\n', '\r'], " ");
    let header = format!("# Completion for {tag}\n");
    if shell == Shell::Zsh {
        let (first, rest) = script.split_once('\n').unwrap_or((&script, ""));
        format!("{first}\n{header}{rest}")
    } else {
        format!("{header}{script}")
    }
}

fn grouped_forms(forms: Vec<(Values, String)>) -> Vec<(Values, Vec<String>)> {
    let mut groups: Vec<(Values, Vec<String>)> = Vec::new();
    for (values, form) in forms {
        if let Some((_, names)) = groups.iter_mut().find(|(existing, _)| *existing == values) {
            names.push(form);
        } else {
            groups.push((values, vec![form]));
        }
    }
    groups
}

fn posix_short(nodes: &[CompletionNode]) -> String {
    let mut script = String::from(
        "    short_flag=''; short_tail=''; short_prefix=''; short_required=0\n    if [[ $token == -?* && $token != --* ]]; then\n      short_tail=\"${token#-}\"; short_prefix='-'\n      while [[ -n $short_tail ]]; do\n        short_char=\"${short_tail%\"${short_tail#?}\"}\"; short_tail=\"${short_tail#?}\"; short_prefix+=\"$short_char\"\n        case \"$path:$short_char\" in\n",
    );
    for node in nodes {
        for (name, value) in node.short_forms() {
            let action = match value {
                ValueArity::Required => "short_flag=\"-$short_char\"; short_required=1; break",
                ValueArity::Optional => "short_flag=\"-$short_char\"; break",
                ValueArity::None => ":",
            };
            let _ = writeln!(
                script,
                "          {}) {action} ;;",
                quote(&node.keyed(name))
            );
        }
    }
    script.push_str("          *) break ;;\n        esac\n      done\n    fi\n");
    script
}

fn posix_values(values: &Values, bash: bool, function: &str) -> String {
    // The static rules run only after the program declined to answer.
    let values = values.fallback();
    if let Values::Collection {
        element,
        delimiter,
        keyed,
    } = values
    {
        let mut script = String::new();
        if let Some(delimiter) = delimiter {
            let _ = writeln!(script, "      delimiter={}", quote(delimiter));
            script.push_str("      while [[ $value_cur == *\"$delimiter\"* ]]; do prefix+=\"${value_cur%%\"$delimiter\"*}$delimiter\"; value_cur=\"${value_cur#*\"$delimiter\"}\"; done\n");
        }
        if *keyed {
            script.push_str(if bash {
                "      [[ $value_cur == ?*=* ]] || { COMPREPLY=(); return; }\n"
            } else {
                "      [[ $value_cur == ?*=* ]] || return 1\n"
            });
            script.push_str("      prefix+=\"${value_cur%%=*}=\"; value_cur=\"${value_cur#*=}\"\n");
        }
        script.push_str(&posix_values(element, bash, function));
        return script;
    }
    let mut script = String::new();
    if !bash && !matches!(values, Values::Text) {
        script.push_str("      [[ -n $prefix ]] && compset -P \"${(b)prefix}\"\n");
    }
    match values {
        Values::Choices(choices) => {
            let _ = writeln!(script, "      candidates=({})", words(choices));
            script.push_str(if bash {
                "      COMPREPLY=(); for token in \"${candidates[@]}\"; do [[ $token == \"$value_cur\"* ]] && COMPREPLY+=(\"$prefix$token\"); done\n"
            } else { "      compadd -- \"${candidates[@]}\"; return\n" });
        }
        Values::Files | Values::Directories => {
            let directories = matches!(values, Values::Directories);
            if bash {
                let mode = if directories { "-d" } else { "-f" };
                let _ = writeln!(script, "      COMPREPLY=(); files={mode}");
            } else if directories {
                // _files -/ retries with all files when no directory matches.
                script.push_str("      _path_files -/; return\n");
            } else {
                script.push_str("      _files; return\n");
            }
        }
        Values::Text => {
            return if bash {
                "      COMPREPLY=(); return\n"
            } else {
                "      return 1\n"
            }
            .into();
        }
        Values::Collection { .. } | Values::Dynamic(_) => unreachable!(),
    }
    if bash {
        let _ = writeln!(script, "      {function}_finish; return");
    }
    script
}

/// Readline replaces only the suffix after its last word-break character.
/// A glob preserves each file name as one word, including embedded newlines
/// on Bash 3.2, where compgen has no array output.
fn bash_finish(function: &str) -> String {
    let mut script = format!(
        r#"{function}_finish() {{
  local discard='' unquoted open_quote i token
  if [[ -z $files ]]; then
    {function}_unquote "$cur" ''
  else
    local prefix="$prefix"
    {function}_unquote "$prefix" ''
    prefix="$unquoted"
    {function}_unquote "$value_cur" "$prefix"
"#
    );
    script.push_str(
        r#"    compopt -o filenames 2>/dev/null || :
    local search="$unquoted" tilde='' home=''
    if [[ $value_cur == '~'* && $search == '~'*/* ]]; then
      tilde="${search%%/*}"
      # Only expand literal account names and directory references such as ~+.
      if [[ $tilde == '~' ]]; then
        home=$HOME
      elif [[ ${tilde#?} != *[!a-zA-Z0-9_.+-]* ]]; then
        home=$(compgen -W "$tilde")
      fi
      [[ -n $home ]] && search="$home/${search#*/}"
    fi
    local fixed='' typed
    if [[ $discard == "$prefix"?* ]]; then
      fixed="${discard#"$prefix"}"
      [[ -n $home ]] && fixed="$home/${fixed#*/}"
    fi
    while IFS= read -r -d '' token; do
      [[ -n $token ]] || continue
      [[ $files != -d || -d $token ]] || continue
      # Readline cannot replace the text before a word break. A case
      # difference there is safe only if the typed path names the same entry.
      if [ "${token:0:${#fixed}}" != "$fixed" ]; then
        typed="$fixed${token:${#fixed}}"
        [[ $typed -ef $token ]] || continue
        token=$typed
      fi
      # Readline cannot stat a partial path or a path with an attached
      # option or collection prefix. Supply the slash in those cases.
      if [[ -d $token && $discard != "$prefix" ]]; then
        if compopt -o nospace 2>/dev/null || [[ -n $fixed ]]; then token+='/'; fi
      fi
      # Preserve the match's actual case even when nocaseglob is enabled.
      [[ -n $home ]] && token="$tilde/${token#"$home/"}"
      COMPREPLY+=("$prefix$token")
    done < <(
      # Isolate glob options from the interactive shell.
      set +f
      unset GLOBIGNORE
      shopt -u failglob
      # Bash 5.2+ otherwise omits . and .. even for an explicit dot prefix.
      shopt -u globskipdots 2>/dev/null || :
      shopt -s dotglob nullglob
      # Readline's matching options are independent of Bash's nocaseglob.
      local settings leaf stem name
      settings=$(bind -v 2>/dev/null)
      if [[ $settings == *'set completion-ignore-case on'* ]]; then
        shopt -s nocaseglob
        leaf="${search##*/}"
        if [[ $settings == *'set completion-map-case on'* && $leaf == *[-_]* ]]; then
          # Glob the literal prefix, then compare the basename with - and _
          # folded together. The original spelling goes back to Readline.
          shopt -s nocasematch
          stem="${search%"$leaf"}${leaf%%[-_]*}"
          for token in "$stem"*; do
            name="${token##*/}"
            [[ ${name//-/_} == "${leaf//-/_}"* ]] && printf '%s\0' "$token"
          done
          exit 0
        fi
      fi
      printf '%s\0' "$search"*
    )
  fi
  if [[ -n $discard ]]; then
    for i in "${!COMPREPLY[@]}"; do COMPREPLY[i]="${COMPREPLY[i]#"$discard"}"; done
  fi
}
"#,
    );
    script
}

/// Ask the program for candidates before the static rules run. Exit status
/// 0 makes its answer final, even when it is empty.
fn posix_dynamic(program: &ProgramSchema, function: &str, bash: bool) -> String {
    let name = quote(&program.name);
    if bash {
        format!(
            r#"  local dynamic unquoted open_quote discard=''
  local -a argv=()
  for token in "${{words[@]:1:cword-1}}"; do
    {function}_unquote "$token"; argv+=("$unquoted")
  done
  {function}_unquote "$cur" ''
  argv+=("$unquoted")
  if dynamic=$(command {name} __complete -- "${{argv[@]}}" 2>/dev/null); then
    local escaped_apostrophe="'\\''"
    COMPREPLY=()
    while IFS= read -r token; do
      [[ -n $token ]] || continue
      # Both the provider reply and Readline's fixed prefix are unquoted.
      token="${{token#"$discard"}}"
      case $open_quote in
        "'") token="${{token//\'/$escaped_apostrophe}}" ;;
        '"')
          token="${{token//\\/\\\\}}"
          token="${{token//\"/\\\"}}"
          token="${{token//\$/\\\$}}"
          token="${{token//\`/\\\`}}"
          ;;
        *) [[ $token == *[!A-Za-z0-9_@%+=:,./-]* ]] && printf -v token %q "$token" ;;
      esac
      # Readline mistakes an escaped quote at the end for the closing quote.
      if [[ -n $open_quote && $token == *"$open_quote" ]]; then token+="$open_quote"; fi
      COMPREPLY+=("$token")
    done <<< "$dynamic"
    return
  fi
"#
        )
    } else {
        // Zsh ties a local `path` to `PATH`, so this runs before the scan
        // declares its variables.
        format!(
            "  local dynamic\n  local -a dynamic_words=(\"${{(@Q)words[2,CURRENT-1]}}\" \"${{(Q)words[CURRENT]}}\") dynamic_candidates\n  if dynamic=$(command {name} __complete -- \"${{dynamic_words[@]}}\" 2>/dev/null); then\n    if [[ -n $dynamic ]]; then\n      dynamic_candidates=(\"${{(@f)dynamic}}\")\n      compadd -- \"${{dynamic_candidates[@]}}\"\n    fi\n    return 0\n  fi\n"
        )
    }
}
/// Remove one level of shell quoting without evaluating anything. During
/// insertion, record the last unquoted word break relative to the given prefix.
fn bash_unquote(function: &str) -> String {
    format!(
        r#"{function}_unquote() {{
  local text="$1" out='' char quote=''
  while [[ -n $text ]]; do
    char="${{text:0:1}}"; text="${{text:1}}"
    if [[ $quote == "'" ]]; then
      if [[ $char == "'" ]]; then quote=''; else out+="$char"; fi
    elif [[ $quote == '"' ]]; then
      if [[ $char == '"' ]]; then quote=''
      elif [[ $char == '\' && ${{text:0:1}} == [\"\\\$\`] ]]; then out+="${{text:0:1}}"; text="${{text:1}}"
      else out+="$char"; fi
    elif [[ $char == "'" || $char == '"' ]]; then quote="$char"
    elif [[ $char == '\' && -n $text ]]; then out+="${{text:0:1}}"; text="${{text:1}}"
    else
      out+="$char"
      if (( $# == 2 )) && [[ $COMP_WORDBREAKS == *"$char"* ]]; then discard="$2$out"; fi
    fi
  done
  unquoted="$out"; open_quote="$quote"
}}
"#
    )
}

fn posix(
    program: &ProgramSchema,
    nodes: &[CompletionNode],
    function: &str,
    shell: Shell,
) -> String {
    let bash = shell == Shell::Bash;
    let mut script = if bash {
        format!(
            "{function}() {{\n  local cur prev path='' token i owner key skip=0 pos=0 literal=0 files='' cword\n  local pending='' many='' truth=0 short_flag short_tail short_prefix short_char short_required delimiter\n  local -a words candidates=() extra=()\n  if type _comp_get_words &>/dev/null; then\n    _comp_get_words -n =: cur prev words cword\n  elif type _get_comp_words_by_ref &>/dev/null; then\n    _get_comp_words_by_ref -n =: cur prev words cword\n  else\n    words=(); cword=0\n    for ((i=0; i<${{#COMP_WORDS[@]}}; i++)); do\n      if (( i > 0 )) && [[ ${{COMP_WORDS[i]}} == =* || ${{COMP_WORDS[i]}} == :* || ${{COMP_WORDS[i-1]}} == *= || ${{COMP_WORDS[i-1]}} == *: ]]; then\n        words[${{#words[@]}}-1]+=${{COMP_WORDS[i]}}\n      else\n        words+=(\"${{COMP_WORDS[i]}}\")\n      fi\n      (( i == COMP_CWORD )) && cword=$((${{#words[@]}}-1))\n    done\n    cur=${{words[cword]}} prev=${{words[cword-1]}}\n  fi\n  for ((i=1; i<cword; i++)); do\n"
        )
    } else {
        format!(
            "#compdef {}\n{function}() {{\n  local cur=\"$words[CURRENT]\" prev=\"$words[CURRENT-1]\" path='' token i owner key skip=0 pos=0 literal=0 files=''\n  local pending='' many='' truth=0 short_flag short_tail short_prefix short_char short_required delimiter\n  local -a candidates extra commands flags\n  for ((i=2; i<CURRENT; i++)); do\n",
            program.name
        )
    };
    if program.has_dynamic_completion() {
        let anchor = if bash { "  for ((i=" } else { "  local cur=" };
        let scan = script.rfind(anchor).unwrap_or(script.len());
        script.insert_str(scan, &posix_dynamic(program, function, bash));
    }
    if bash {
        script.insert_str(0, &bash_unquote(function));
    }
    let OperandSets {
        known,
        hyphen,
        bare,
    } = operand_sets(nodes);
    let patterns = |items: &[String]| {
        if items.is_empty() {
            "''".into()
        } else {
            items.iter().map(|s| quote(s)).collect::<Vec<_>>().join("|")
        }
    };
    let _ = writeln!(
        script,
        r#"    token="${{words[i]}}"
    if (( skip )); then
      skip=0
      owner="$path:$pending"
      pending=''
      if [[ $token != -- ]]; then
        [[ $token == -?* ]] || continue
        case "$owner" in {}) continue ;; esac
        if [[ -n $many ]]; then
          if [[ $token == --* ]]; then key="${{token%%=*}}"; else key="${{token:0:2}}"; fi
          if [[ $token == --*=* ]]; then case "$path:$key" in {}) continue ;; esac; fi
          case "$path:$key" in {}) ;; *) continue ;; esac
        fi
      fi
    fi"#,
        patterns(&hyphen),
        patterns(&bare),
        patterns(&known)
    );
    script.push_str("    (( literal )) && { pos=$((pos+1)); continue; }\n    [[ $token == -- ]] && { literal=1; many=''; continue; }\n    if (( truth )); then truth=0; case \"$token\" in true|false|1|0) continue ;; esac; fi\n    if [[ -n $many ]]; then [[ $token == -?* ]] || continue; many=''; fi\n" );
    script.push_str(&posix_short(nodes));
    script.push_str("    if [[ -n $short_flag ]]; then [[ -z $short_tail && $short_required == 1 ]] && { skip=1; pending=\"$short_flag\"; }; continue; fi\n    case \"$path:$token\" in\n");
    for node in nodes {
        // A variadic flag keeps taking words until the next flag.
        for form in node.variadic_forms() {
            let key = quote(&node.keyed(form));
            let inline = quote(&node.keyed(&format!("{form}=")));
            let _ = writeln!(
                script,
                "      {key}) skip=1; pending=\"$token\"; many=\"$token\"; continue ;;\n      {inline}*) many=\"${{token%%=*}}\"; continue ;;"
            );
        }
        let truthy = node
            .boolean_forms()
            .map(|form| quote(&node.keyed(form)))
            .collect::<Vec<_>>();
        if !truthy.is_empty() {
            let _ = writeln!(script, "      {}) truth=1; continue ;;", truthy.join("|"));
        }
        let required = node
            .required_forms()
            .map(|form| quote(&node.keyed(form)))
            .collect::<Vec<_>>();
        if !required.is_empty() {
            let _ = writeln!(
                script,
                "      {}) skip=1; pending=\"$token\"; continue ;;",
                required.join("|")
            );
        }
        for (name, path) in node.child_paths() {
            let _ = writeln!(
                script,
                "      {}) path={}; pos=0 ;;",
                quote(&node.keyed(name)),
                quote(&path)
            );
        }
    }
    script.push_str("      *) [[ $token == -?* ]] || pos=$((pos+1)) ;;\n    esac\n  done\n  local value_cur=\"$cur\" prefix='' value_flag=\"$pending\"\n  [[ -z $value_flag && -n $many && $cur != -?* ]] && value_flag=\"$many\"\n  if [[ $cur == --*=* ]]; then value_flag=\"${cur%%=*}\"; value_cur=\"${cur#*=}\"; prefix=\"${cur%%=*}=\"; fi\n");
    script.push_str("  token=\"$cur\"\n");
    script.push_str(&posix_short(nodes));
    script.push_str("  if [[ -n $short_flag && -n $short_tail ]]; then\n    value_flag=\"$short_flag\"; value_cur=\"$short_tail\"; prefix=\"$short_prefix\"\n    if [[ $value_cur == '='* ]]; then value_cur=\"${value_cur#=}\"; prefix+='='; fi\n  fi\n");
    script.push_str("  if (( ! literal )); then\n  case \"$path:$value_flag\" in\n");
    for node in nodes {
        for (values, forms) in grouped_forms(node.value_forms()) {
            let patterns = forms
                .iter()
                .map(|form| quote(&node.keyed(form)))
                .collect::<Vec<_>>()
                .join("|");
            let _ = writeln!(script, "    {patterns})");
            script.push_str(&posix_values(&values, bash, function));
            script.push_str("      ;;\n");
        }
    }
    script.push_str("  esac\n  fi\n  if (( literal )) || [[ $cur != -* ]]; then\n    :\n");
    for node in nodes {
        for positional in &node.positionals {
            let position = if positional.rest {
                format!("(( pos >= {} ))", positional.index)
            } else {
                format!("(( pos == {} ))", positional.index)
            };
            let action = match positional.values.fallback() {
                Values::Collection { .. } => {
                    let _ = writeln!(
                        script,
                        "    if [[ $path == {} ]] && {position}; then\n      value_cur=\"$cur\"; prefix=''",
                        quote(&node.path)
                    );
                    script.push_str(&posix_values(&positional.values, bash, function));
                    script.push_str("    fi\n");
                    continue;
                }
                Values::Text | Values::Dynamic(_) => continue,
                Values::Files => "files=-f".to_owned(),
                Values::Directories => "files=-d".to_owned(),
                Values::Choices(choices) => format!("extra+=({})", words(choices)),
            };
            let _ = writeln!(
                script,
                "    [[ $path == {} ]] && {position} && {action}",
                quote(&node.path)
            );
        }
    }
    script.push_str("  fi\n  if (( ! literal )); then\n  case \"$path\" in\n");
    for node in nodes {
        let matches = if bash {
            format!("candidates=({})", words(&node.candidates()))
        } else {
            // `_describe` takes `name:description` specs, reads `\` as an
            // escape in both parts, and lists the spellings of one flag on
            // one line.
            let (commands, flags): (Vec<_>, Vec<_>) = node
                .descriptions()
                .into_iter()
                .partition(|(_, _, command)| *command);
            let specs = |entries: Vec<(String, String, bool)>| {
                let specs = entries
                    .into_iter()
                    .map(|(name, description, _)| {
                        let name = name.replace('\\', "\\\\").replace(':', "\\:");
                        if description.is_empty() {
                            name
                        } else {
                            format!("{name}:{}", description.replace('\\', "\\\\"))
                        }
                    })
                    .collect::<Vec<_>>();
                words(&specs)
            };
            format!("commands=({}); flags=({})", specs(commands), specs(flags))
        };
        let _ = writeln!(script, "    {}) {matches} ;;", quote(&node.path));
    }
    script.push_str("  esac\n  fi\n");
    if program.has_dynamic_completion() {
        // A declined request lists the spellings of flags a constraint rules out.
        script.push_str(if bash {
            "  local -a kept=()\n  for token in \"${candidates[@]}\"; do\n    [[ $'\\n'$dynamic$'\\n' == *$'\\n'\"$token\"$'\\n'* ]] || kept+=(\"$token\")\n  done\n  candidates=(\"${kept[@]}\")\n"
        } else {
            "  if [[ -n $dynamic ]]; then\n    local -a kept=()\n    local spec blocked\n    for spec in \"${flags[@]}\"; do\n      for blocked in \"${(@f)dynamic}\"; do\n        blocked=${${blocked//\\\\/\\\\\\\\}//:/\\\\:}\n        [[ $spec == \"$blocked\" || $spec == \"$blocked\":* ]] && continue 2\n      done\n      kept+=(\"$spec\")\n    done\n    flags=(\"${kept[@]}\")\n  fi\n"
        });
    }
    if bash {
        script.push_str("  candidates+=(\"${extra[@]}\")\n  COMPREPLY=(); for token in \"${candidates[@]}\"; do [[ $token == \"$cur\"* ]] && COMPREPLY+=(\"$token\"); done\n  if [[ -n $files ]]; then\n    value_cur=\"$cur\"; prefix=''\n");
        let _ = writeln!(script, "    {function}_finish\n  fi\n}}");
        script.push_str(&bash_finish(function));
        let _ = writeln!(script, "complete -F {function} -- {}", quote(&program.name));
    } else {
        script.push_str(
            "  extra=(\"${(@)${(@)extra//\\\\/\\\\\\\\}//:/\\\\:}\")\n  (( $#commands )) && _describe -t commands 'command' commands\n  (( $#flags )) && _describe -t options 'option' flags\n  (( $#extra )) && _describe -t values 'value' extra\n  case $files in\n    -d) _path_files -/ ;;\n    -f) _files ;;\n  esac\n  return 0\n}\n",
        );
        let _ = writeln!(
            script,
            "if [[ ${{zsh_eval_context[-1]}} == loadautofunc ]]; then\n  eval \"${{funcstack[1]}}() {{ {function} \\\"\\$@\\\"; }}\"\n  {function} \"$@\"\nelse\n  compdef {function} {}\nfi",
            quote(&program.name)
        );
    }
    script
}

fn fish_short(nodes: &[CompletionNode], function: &str) -> String {
    let mut script = format!(
        "function {function}_short --argument-names path token\n  string match -qr -- '^-[^-]' $token; or return\n  set -l tail (string sub -s 2 -- $token)\n  set -l prefix '-'\n  while test -n \"$tail\"\n    set -l char (string sub -l 1 -- $tail)\n    set tail (string sub -s 2 -- $tail)\n    set prefix \"$prefix$char\"\n    switch \"$path:$char\"\n"
    );
    for node in nodes {
        for (name, value) in node.short_forms() {
            let _ = writeln!(script, "      case {}", fish_quote(&node.keyed(name)));
            if value != ValueArity::None {
                script.push_str("        printf '%s\\n' \"-$char\" \"$tail\" \"$prefix\"\n");
                let _ = writeln!(
                    script,
                    "        echo {}\n        return",
                    u8::from(value == ValueArity::Required)
                );
            }
        }
    }
    script.push_str("      case '*'\n        return\n    end\n  end\nend\n");
    script
}

fn fish_collection(function: &str) -> String {
    format!(
        r#"function {function}_collection --argument-names delimiter keyed kind
  set -l value_cur (commandline -ct)
  set -l state ({function}_state)
  set -l prefix ''
  if test "$state[2]" = 0
    if string match -qr -- '^--[^=]+=' "$value_cur"
      set value_cur (string replace -r '^--[^=]+=' '' -- "$value_cur")
    else
      set -l short ({function}_short "$state[3]" "$value_cur")
      if test (count $short) -ge 3
        set value_cur "$short[2]"
        if string match -q -- '=*' "$value_cur"
          set prefix '='
          set value_cur (string sub -s 2 -- "$value_cur")
        end
      end
    end
  end
  if test -n "$delimiter"
    set -l parts (string split -m 1 -- "$delimiter" "$value_cur")
    while test (count $parts) -eq 2
      set prefix "$prefix$parts[1]$delimiter"
      set value_cur "$parts[2]"
      set parts (string split -m 1 -- "$delimiter" "$value_cur")
    end
  end
  if test "$keyed" = 1
    set -l parts (string split -m 1 -- '=' "$value_cur")
    test (count $parts) -eq 2; and test -n "$parts[1]"; or return
    set prefix "$prefix$parts[1]="
    set value_cur "$parts[2]"
  end
  switch $kind
    case directories
      for candidate in (__fish_complete_directories "$value_cur")
        printf '%s%s\n' "$prefix" "$candidate"
      end
    case files
      for candidate in (__fish_complete_path "$value_cur")
        printf '%s%s\n' "$prefix" "$candidate"
      end
    case choices
      for candidate in $argv[4..]
        if test (string sub -l (string length -- "$value_cur") -- "$candidate") = "$value_cur"
          printf '%s%s\n' "$prefix" "$candidate"
        end
      end
  end
end
"#
    )
}
fn fish_collection_action(values: &Values, function: &str) -> String {
    fish_quote(&format!("({})", fish_collection_call(values, function)))
}
/// The helper call that completes one word of these values. A plain value is
/// a collection of one element.
fn fish_collection_call(values: &Values, function: &str) -> String {
    let (element, delimiter, keyed) = match values {
        Values::Collection {
            element,
            delimiter,
            keyed,
        } => (element.as_ref(), delimiter.as_deref(), *keyed),
        values => (values, None, false),
    };
    let (kind, choices) = match element.fallback() {
        Values::Directories => ("directories", String::new()),
        Values::Files => ("files", String::new()),
        Values::Choices(choices) => (
            "choices",
            choices
                .iter()
                .map(|v| format!(" {}", fish_quote(v)))
                .collect(),
        ),
        _ => ("text", String::new()),
    };
    format!(
        "{function}_collection {} {} {kind}{choices}",
        fish_quote(delimiter.unwrap_or("")),
        u8::from(keyed)
    )
}
/// Ask the program, and complete the static values when it does not answer.
fn fish_dynamic_action(fixed: &Values, function: &str) -> String {
    let fallback = match fixed {
        Values::Text | Values::Dynamic(_) => String::new(),
        Values::Collection { element, .. } if **element == Values::Text => String::new(),
        values => format!("; or {}", fish_collection_call(values, function)),
    };
    fish_quote(&format!("({function}_dynamic{fallback})"))
}

fn fish(program: &ProgramSchema, nodes: &[CompletionNode], function: &str) -> String {
    let OperandSets {
        known,
        hyphen,
        bare,
    } = operand_sets(nodes);
    let fish_keys = |keys: &[String]| {
        keys.iter()
            .map(|key| fish_quote(key))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let mut script = format!(
        "function {function}_state\n  set -l tokens (commandline -opc)\n  set -e tokens[1]\n  set -l path ''\n  set -l skip 0\n  set -l pending ''\n  set -l pos 0\n  set -l literal 0\n  set -l many ''\n  set -l truth 0\n  for token in $tokens\n    if test $skip -eq 1\n      set skip 0\n      set -l owner \"$path:$pending\"\n      set pending ''\n      if test \"$token\" != --\n        string match -qr -- '^-.+' \"$token\"; or continue\n        contains -- \"$owner\" {hyphen}; and continue\n        if test -n \"$many\"\n          set -l key (string sub -l 2 -- \"$token\")\n          if test \"$key\" = --\n            set key (string replace -r '=.*$' '' -- \"$token\")\n          end\n          if string match -q -- '--*=*' \"$token\"; and contains -- \"$path:$key\" {bare}\n            continue\n          end\n          contains -- \"$path:$key\" {known}; or continue\n        end\n      end\n    end\n    if test $literal -eq 1\n      set pos (math $pos + 1)\n      continue\n    end\n    if test \"$token\" = --\n      set literal 1\n      set many ''\n      continue\n    end\n    if test $truth -eq 1\n      set truth 0\n      if contains -- \"$token\" true false 1 0\n        continue\n      end\n    end\n    if test -n \"$many\"\n      if not string match -qr -- '^-.+' \"$token\"\n        continue\n      end\n      set many ''\n    end\n    set -l short ({function}_short \"$path\" \"$token\")\n    if test (count $short) -eq 4\n      if test -z \"$short[2]\"; and test \"$short[4]\" = 1\n        set skip 1\n        set pending \"$short[1]\"\n      end\n      continue\n    end\n    switch \"$path:$token\"\n",
        bare = fish_keys(&bare),
        known = fish_keys(&known),
        hyphen = fish_keys(&hyphen)
    );
    for node in nodes {
        for form in node.variadic_forms() {
            let _ = writeln!(
                script,
                "      case {}\n        set skip 1\n        set pending $token\n        set many $token\n        continue\n      case {}\n        set many (string replace -r '=.*$' '' -- $token)\n        continue",
                fish_quote(&node.keyed(form)),
                fish_quote(&node.keyed(&format!("{form}=*")))
            );
        }
        let truthy = node
            .boolean_forms()
            .map(|form| fish_quote(&node.keyed(form)))
            .collect::<Vec<_>>();
        if !truthy.is_empty() {
            let _ = writeln!(
                script,
                "      case {}\n        set truth 1\n        continue",
                truthy.join(" ")
            );
        }
        let required = node
            .required_forms()
            .map(|form| fish_quote(&node.keyed(form)))
            .collect::<Vec<_>>();
        if !required.is_empty() {
            let _ = writeln!(
                script,
                "      case {}\n        set skip 1\n        set pending $token\n        continue",
                required.join(" ")
            );
        }
        for (name, path) in node.child_paths() {
            let _ = writeln!(
                script,
                "      case {}\n        set path {}\n        set pos 0",
                quote(&node.keyed(name)),
                quote(&path)
            );
        }
    }
    let _ = write!(
        script,
        "      case '*'\n        if not string match -qr -- '^-.+' $token\n          set pos (math $pos + 1)\n        end\n    end\n  end\n  printf '%s\\n' $pos $literal $path \"$pending\" \"$many\"\nend\nfunction {function}_many --argument-names flag\n  set -l state ({function}_state)\n  test \"$state[2]\" = 0; and test -z \"$state[4]\"; and test \"$state[5]\" = \"$flag\"; or return 1\n  set -l expected (string join ' ' -- $argv[2..])\n  test \"$state[3]\" = \"$expected\"; or return 1\n  not string match -qr -- '^-.+' (commandline -ct)\nend\nfunction {function}_in\n  set -l state ({function}_state)\n  set -l expected (string join ' ' -- $argv)\n  test \"$state[3]\" = \"$expected\"\nend\nfunction {function}\n  set -l state ({function}_state)\n  set -l expected (string join ' ' -- $argv)\n  test \"$state[2]\" = 0; and test \"$state[3]\" = \"$expected\"\nend\nfunction {function}_arg --argument-names index rest\n  set -l state ({function}_state)\n  test -z \"$state[4]\"; and test -z \"$state[5]\"; or return 1\n  set -l path $argv\n  set -e path[1..2]\n  set -l expected (string join ' ' -- $path)\n  test \"$state[3]\" = \"$expected\"; or return 1\n  if test \"$rest\" = 1\n    test $state[1] -ge $index\n  else\n    test $state[1] -eq $index\n  end\nend\n"
    );
    let program_name = quote(&program.name);
    for node in nodes {
        let parts: Vec<String> = node
            .path
            .split(' ')
            .filter(|part| !part.is_empty())
            .map(quote)
            .collect();
        let suffix = parts.iter().map(|p| format!(" {p}")).collect::<String>();
        let condition = quote(&format!("{function}{suffix}"));
        let _ = writeln!(
            script,
            "complete -c {program_name} -n {} -f",
            quote(&format!("{function}_in{suffix}"))
        );
        for (name, _, description) in &node.children {
            let _ = writeln!(
                script,
                "complete -c {program_name} -f -n {condition} -a {} -d {}",
                quote(name),
                fish_quote(description)
            );
        }
        for form in node.visible_forms().filter(|form| !form.global) {
            let long = form.spelling.starts_with("--");
            // Fish memoizes each -n condition for just one completion pass.
            let allowed = format!(
                "{condition} -n {function}_refresh -n {}",
                quote(&format!(
                    "not contains -- {} ${}_blocked",
                    quote(&form.canonical),
                    function
                ))
            );
            let condition = if node.guarded && !form.negated {
                &allowed
            } else {
                &condition
            };
            let _ = write!(
                script,
                "complete -c {program_name} -n {condition} {} {} -d {}",
                if long { "-l" } else { "-s" },
                quote(form.spelling.trim_start_matches('-')),
                fish_quote(&form.description)
            );
            if let Some(values) = &form.values {
                script.push_str(&fish_values(values, function, form.arity, !long));
            }
            script.push('\n');
            if !long
                && form.arity == ValueArity::Optional
                && let Some(values) = &form.values
            {
                let attached = fish_quote(&format!(
                    "{function}_attached {}{suffix}",
                    fish_quote(&form.spelling)
                ));
                let _ = writeln!(
                    script,
                    "complete -c {program_name} -n {attached} -s {}{}",
                    fish_quote(form.spelling.trim_start_matches('-')),
                    fish_values(values, function, ValueArity::Required, true)
                );
            }
        }
        for (i, form) in node.forms.iter().enumerate() {
            if !form.spelling.starts_with("--") || node.visible.contains(&i) {
                continue;
            }
            let Some(values) = &form.values else { continue };
            let condition = fish_quote(&format!(
                "{function}_operand {}{suffix}",
                fish_quote(&form.spelling)
            ));
            let _ = writeln!(
                script,
                "complete -c {program_name} -n {condition} -l {}{}",
                fish_quote(form.spelling.trim_start_matches('-')),
                fish_values(values, function, form.arity, false)
            );
        }
        // A variadic spelling retains the same value metadata for later operands.
        for form in node.forms.iter().filter(|form| form.variadic) {
            let action = match form.values.as_ref() {
                Some(Values::Collection { element, .. }) if **element == Values::Text => continue,
                Some(values @ Values::Collection { .. }) => {
                    format!("-f -a {}", fish_collection_action(values, function))
                }
                Some(Values::Dynamic(fixed)) => {
                    format!("-f -a {}", fish_dynamic_action(fixed, function))
                }
                _ => continue,
            };
            let _ = writeln!(
                script,
                "complete -c {program_name} -n {} {action}",
                fish_quote(&format!(
                    "{function}_many {}{suffix}",
                    fish_quote(&form.spelling)
                ))
            );
        }
        for positional in &node.positionals {
            let action = match &positional.values {
                Values::Directories | Values::Collection { .. } => format!(
                    "-f -a {}",
                    fish_collection_action(&positional.values, function)
                ),
                Values::Text => continue,
                Values::Dynamic(fixed) => {
                    format!("-f -a {}", fish_dynamic_action(fixed, function))
                }
                Values::Files => "-F".to_owned(),
                Values::Choices(choices) => format!("-f -a {}", fish_words(choices)),
            };
            let _ = writeln!(
                script,
                "complete -c {program_name} -n {} {action}",
                quote(&format!(
                    "{function}_arg {} {}{suffix}",
                    positional.index,
                    u8::from(positional.rest)
                ))
            );
        }
    }
    // Fish registers a global once for the whole program and pairs its
    // adjacent long and short forms in a single native declaration.
    let mut globals = nodes[0].visible_forms().filter(|f| f.global).peekable();
    while let Some(long) = globals.next() {
        let _ = write!(
            script,
            "complete -c {program_name} -l {}",
            quote(&long.canonical)
        );
        let short = globals.next_if(|next| next.same_owner(long));
        if let Some(short) = short {
            let _ = write!(
                script,
                " -s {}",
                quote(short.spelling.trim_start_matches('-'))
            );
        }
        if let Some(value) = &long.values {
            script.push_str(&fish_values(value, function, long.arity, short.is_some()));
        }
        script.push('\n');
    }
    let _ = write!(
        script,
        "function {function}_attached --argument-names flag\n  set -l state ({function}_state)\n  test \"$state[2]\" = 0; or return 1\n  set -l expected (string join ' ' -- $argv[2..])\n  test \"$state[3]\" = \"$expected\"; or return 1\n  set -l short ({function}_short \"$state[3]\" (commandline -ct))\n  test (count $short) -eq 4; and test \"$short[1]\" = \"$flag\"; and test -n \"$short[2]\"\nend\n"
    );
    let _ = write!(
        script,
        "function {function}_operand --argument-names flag\n  set -l state ({function}_state)\n  test \"$state[2]\" = 0; or return 1\n  set -l expected (string join ' ' -- $argv[2..])\n  test \"$state[3]\" = \"$expected\"; or return 1\n  test \"$state[4]\" = \"$flag\"; and return 0\n  string match -q -- \"$flag=*\" (commandline -ct)\nend\n"
    );
    script.push_str(&fish_short(nodes, function));
    script.push_str(&fish_collection(function));
    if program.has_dynamic_completion() {
        let _ = write!(
            script,
            r#"function {function}_dynamic
  set -l words (commandline -opc)
  set -e words[1]
  set -l current (commandline -ct)
  set -l candidates (command {program_name} __complete --value-only -- $words "$current" 2>/dev/null)
  or return $status
  # Fish supplies the short flag letters but treats '=' as part of the operand.
  set -l prefix ''
  if string match -qr -- '^-[^-].*=' "$current"
    set -l state ({function}_state)
    set -l short ({function}_short "$state[3]" "$current")
    if test "$state[2]" = 0; and string match -q -- '=*' "$short[2]"
      set prefix '='
    end
  end
  for candidate in $candidates
    printf '%s%s\n' "$prefix" "$candidate"
  end
  return 0
end
"#
        );
        let _ = write!(
            script,
            r#"function {function}_refresh
  set -l words (commandline -opc)
  set -e words[1]
  set -l blocked (command {program_name} __complete --blocked-flags -- $words 2>/dev/null)
  or set blocked
  set -g {function}_blocked $blocked
  return 0
end
"#
        );
    }
    script
}
fn fish_values(values: &Values, function: &str, arity: ValueArity, short: bool) -> String {
    let exclusive = if arity == ValueArity::Optional {
        " -f"
    } else {
        " -x"
    };
    match values {
        // Fish includes the optional '=' in short operands when matching candidates.
        Values::Choices(choices) if !short => format!("{exclusive} -a {}", fish_words(choices)),
        Values::Directories | Values::Choices(_) | Values::Collection { .. } => format!(
            "{exclusive} -a {}",
            fish_collection_action(values, function)
        ),
        Values::Text => exclusive.into(),
        Values::Dynamic(fixed) => {
            format!("{exclusive} -a {}", fish_dynamic_action(fixed, function))
        }
        Values::Files => if arity == ValueArity::Optional {
            " -F"
        } else {
            " -r -F"
        }
        .into(),
    }
}

fn ps_short(nodes: &[CompletionNode]) -> String {
    let mut script = String::from(
        "  $short = { param($token, $path)\n    if ($token.StartsWith('--') -or -not $token.StartsWith('-')) { return }\n    for ($j = 1; $j -lt $token.Length; $j++) {\n      $char = $token.Substring($j, 1)\n      switch -CaseSensitive (\"${path}:$char\") {\n",
    );
    for node in nodes {
        for (name, value) in node.short_forms() {
            let action = if value != ValueArity::None {
                "return [pscustomobject]@{ Flag = '-' + $char; Tail = $token.Substring($j + 1); Prefix = $token.Substring(0, $j + 1); Required = REQUIRED }"
            } else {
                ""
            };
            let action = action.replace(
                "REQUIRED",
                if value == ValueArity::Required {
                    "$true"
                } else {
                    "$false"
                },
            );
            let _ = writeln!(
                script,
                "        {} {{ {action} }}",
                ps_quote(&node.keyed(name))
            );
        }
    }
    script.push_str("        default { return }\n      }\n    }\n  }\n");
    script
}

fn ps_values(values: &Values) -> String {
    match values.fallback() {
        Values::Collection {
            element,
            delimiter,
            keyed,
        } => {
            let mut script = String::new();
            if let Some(delimiter) = delimiter {
                let _ = write!(
                    script,
                    "$delimiter = {}; while (($index = $valueCur.IndexOf($delimiter, [StringComparison]::Ordinal)) -ge 0) {{ $index += $delimiter.Length; $prefix += $valueCur.Substring(0, $index); $valueCur = $valueCur.Substring($index) }}; ",
                    ps_quote(delimiter)
                );
            }
            if *keyed {
                script.push_str("$index = $valueCur.IndexOf('='); if ($index -lt 1) { & $noResults $wordToComplete; return }; $prefix += $valueCur.Substring(0, $index + 1); $valueCur = $valueCur.Substring($index + 1); ");
            }
            script.push_str(&ps_values(element));
            script
        }
        Values::Choices(choices) => format!(
            "$matches = @(@({}) | Where-Object {{ $_.StartsWith($valueCur, [StringComparison]::OrdinalIgnoreCase) }}); if ($matches.Count) {{ $matches | ForEach-Object {{ [System.Management.Automation.CompletionResult]::new($prefix + $_, $_, 'ParameterValue', $_) }} }} else {{ & $noResults $wordToComplete }}; return",
            ps_words(choices)
        ),
        Values::Directories => "& $completeFiles $valueCur $prefix -Directories; return".into(),
        Values::Files => "& $completeFiles $valueCur $prefix; return".into(),
        Values::Text | Values::Dynamic(_) => "& $noResults $wordToComplete; return".into(),
    }
}

fn powershell(program: &ProgramSchema, nodes: &[CompletionNode]) -> String {
    let OperandSets {
        known,
        hyphen,
        bare,
    } = operand_sets(nodes);
    // Probe empty-result support through options, without registering a command.
    let mut script = format!(
        r#"& {{
  $probe = 'fujo-empty-result-probe '
  $options = @{{ NativeArgumentCompleters = @{{ 'fujo-empty-result-probe' = {{ '' }} }} }}
  try {{
    $emptyResultsSupported = [System.Management.Automation.CommandCompletion]::CompleteInput($probe, $probe.Length, $options).CompletionMatches.Count -eq 0
  }} catch {{
    $emptyResultsSupported = $false
    $Error.RemoveAt(0)
  }}
  Register-ArgumentCompleter -Native -CommandName {} -ScriptBlock ({{
  param($wordToComplete, $commandAst, $cursorPosition)
  $noResults = {{
    param($text)
    if ($emptyResultsSupported) {{ '' }} elseif ($text) {{ [System.Management.Automation.CompletionResult]::new($text, $text, 'ParameterValue', $text) }}
  }}
  $completeFiles = {{
    param($text, $prefix = '', [switch]$Directories)
    $matches = @([System.Management.Automation.CompletionCompleters]::CompleteFilename($text))
    if ($Directories) {{
      # Registry keys are containers too. CompleteFilename supplies the full path in ToolTip.
      $matches = @($matches | Where-Object {{
        $_.ResultType -eq 'ProviderContainer' -and [System.IO.Directory]::Exists($_.ToolTip)
      }})
    }}
    if ($matches.Count) {{
      foreach ($match in $matches) {{ [System.Management.Automation.CompletionResult]::new($prefix + $match.CompletionText, $match.ListItemText, $match.ResultType, $match.ToolTip) }}
    }} else {{ & $noResults ($prefix + $text) }}
  }}
{short}
  $path = ''; $previous = ''; $pending = ''; $skip = $false; $pos = 0; $literal = $false; $many = ''; $truth = $false
  $tokens = [System.Collections.Generic.List[string]]::new()
  $end = -1
  foreach ($element in ($commandAst.CommandElements | Select-Object -Skip 1 | Where-Object {{ $_.Extent.EndOffset -lt $cursorPosition }})) {{
    if ($element.Extent.StartOffset -eq $end) {{ $tokens[$tokens.Count - 1] += $element.Extent.Text }}
    else {{ $tokens.Add($element.Extent.Text) }}
    $end = $element.Extent.EndOffset
  }}
  foreach ($token in $tokens) {{
    if ($skip) {{
      $skip = $false; $owner = "${{path}}:$pending"; $pending = ''; $previous = $token
      if ($token -ne '--') {{
        if ($token -notlike '-?*' -or $owner -cin @({hyphen})) {{ continue }}
        if ($many) {{
          $key = if ($token.StartsWith('--')) {{ $token.Split('=')[0] }} else {{ $token.Substring(0, 2) }}
          if ($token -like '--*=*' -and "${{path}}:$key" -cin @({bare})) {{ continue }}
          if ("${{path}}:$key" -cnotin @({known})) {{ continue }}
        }}
      }}
    }}
    if ($literal) {{ $pos++; $previous = $token; continue }}
    if ($token -eq '--') {{ $literal = $true; $many = ''; $previous = $token; continue }}
    if ($truth) {{ $truth = $false; if ($token -cin @('true', 'false', '1', '0')) {{ $previous = $token; continue }} }}
    if ($many) {{ if ($token -notlike '-?*') {{ $previous = $token; continue }}; $many = '' }}
    $parsedShort = & $short $token $path
    if ($parsedShort) {{
      if (-not $parsedShort.Tail -and $parsedShort.Required) {{ $skip = $true; $pending = $parsedShort.Flag }}
      continue
    }}
    switch -CaseSensitive ("${{path}}:$token") {{
"#,
        ps_quote(&program.name),
        bare = ps_words(&bare),
        known = ps_words(&known),
        hyphen = ps_words(&hyphen),
        short = ps_short(nodes)
    );
    for node in nodes {
        // Every matching clause of a PowerShell switch runs, so these add to
        // the clause that marks the first value as taken.
        for form in node.variadic_forms() {
            let _ = writeln!(
                script,
                "      {} {{ $many = $token }}\n      {{ $_ -clike {} }} {{ $many = $token.Substring(0, $token.IndexOf('=')) }}",
                ps_quote(&node.keyed(form)),
                ps_quote(&node.keyed(&format!("{form}=*")))
            );
        }
        let truthy = node
            .boolean_forms()
            .map(|form| node.keyed(form))
            .collect::<Vec<_>>();
        if !truthy.is_empty() {
            let _ = writeln!(
                script,
                "      {{ $_ -cin @({}) }} {{ $truth = $true }}",
                ps_words(&truthy)
            );
        }
        let required = node
            .required_forms()
            .map(|form| node.keyed(form))
            .collect::<Vec<_>>();
        if !required.is_empty() {
            let _ = writeln!(
                script,
                "      {{ $_ -cin @({}) }} {{ $skip = $true; $pending = $token }}",
                ps_words(&required)
            );
        }
        for (name, path) in node.child_paths() {
            let _ = writeln!(
                script,
                "      {} {{ $path = {}; $pos = 0 }}",
                ps_quote(&node.keyed(name)),
                ps_quote(&path)
            );
        }
    }
    script.push_str("      default { if ($token -notlike '-?*') { $pos++ } }\n    }\n    $previous = $token\n  }\n");
    if program.has_dynamic_completion() {
        // Exit code 0 makes the program's answer final, even when it is empty.
        // The closure holds its own `$Error`, so a failed call is taken off
        // the session's list.
        let _ = write!(
            script,
            "  $unquote = {{\n    param($text)\n    if ($text.Length -ge 2 -and $text[0] -eq \"'\" -and $text[-1] -eq \"'\") {{ return $text.Substring(1, $text.Length - 2).Replace(\"''\", \"'\") }}\n    if ($text.Length -ge 2 -and $text[0] -eq '\"' -and $text[-1] -eq '\"') {{ return $text.Substring(1, $text.Length - 2).Replace('`\"', '\"').Replace('\"\"', '\"') }}\n    $text\n  }}\n  $dynamicArgs = [System.Collections.Generic.List[string]]::new()\n  $dynamicArgs.Add('__complete'); $dynamicArgs.Add('--')\n  foreach ($token in $tokens) {{ $dynamicArgs.Add((& $unquote $token)) }}\n  $dynamicArgs.Add((& $unquote $wordToComplete))\n  $dynamic = @(); $answered = $false; $lastExit = $global:LASTEXITCODE\n  try {{ $dynamic = @(& {} @dynamicArgs 2>$null); $answered = $LASTEXITCODE -eq 0 }} catch {{ $global:Error.RemoveAt(0) }} finally {{ $global:LASTEXITCODE = $lastExit }}\n  if ($answered) {{\n    $dynamic = @($dynamic | Where-Object {{ $_ }})\n    if ($dynamic.Count) {{\n      foreach ($candidate in $dynamic) {{\n        $text = if ($candidate -match '[\\s''\"`$(){{}};&|<>@#]') {{ \"'\" + $candidate.Replace(\"'\", \"''\") + \"'\" }} else {{ $candidate }}\n        [System.Management.Automation.CompletionResult]::new($text, $candidate, 'ParameterValue', $candidate)\n      }}\n    }} else {{ & $noResults $wordToComplete }}\n    return\n  }}\n",
            ps_quote(&program.name)
        );
    }
    script.push_str("  $valueFlag = $pending; $valueCur = $wordToComplete; $prefix = ''\n  if (-not $valueFlag -and $many -and $wordToComplete -notlike '-?*') { $valueFlag = $many }\n  if ($wordToComplete.StartsWith('--') -and $wordToComplete.Contains('=')) { $index = $wordToComplete.IndexOf('='); $valueFlag = $wordToComplete.Substring(0, $index); $valueCur = $wordToComplete.Substring($index+1); $prefix = $valueFlag + '=' }\n  $parsedShort = & $short $wordToComplete $path\n  if ($parsedShort -and $parsedShort.Tail) {\n    $valueFlag = $parsedShort.Flag; $valueCur = $parsedShort.Tail; $prefix = $parsedShort.Prefix\n    if ($valueCur.StartsWith('=')) { $valueCur = $valueCur.Substring(1); $prefix += '=' }\n  }\n  if (-not $literal) {\n    switch -CaseSensitive (\"${path}:$valueFlag\") {\n");
    for node in nodes {
        for (values, forms) in grouped_forms(node.value_forms()) {
            let action = ps_values(&values);
            let names = forms
                .iter()
                .map(|form| node.keyed(form))
                .collect::<Vec<_>>();
            let _ = writeln!(
                script,
                "      {{ $_ -cin @({}) }} {{ {action} }}",
                ps_words(&names)
            );
        }
    }
    script.push_str("      default {}\n    }\n  }\n  $extra = @(); $files = $false\n  if ($literal -or -not $wordToComplete.StartsWith('-')) {\n");
    for node in nodes {
        for positional in &node.positionals {
            let action = match positional.values.fallback() {
                Values::Directories | Values::Collection { .. } => format!(
                    "$valueCur = $wordToComplete; $prefix = ''; {}",
                    ps_values(&positional.values)
                ),
                Values::Text | Values::Dynamic(_) => continue,
                Values::Files => "$files = $true".to_owned(),
                Values::Choices(choices) => format!("$extra += @({})", ps_words(choices)),
            };
            let _ = writeln!(
                script,
                "    if ($path -ceq {} -and $pos -{} {}) {{ {action} }}",
                ps_quote(&node.path),
                if positional.rest { "ge" } else { "eq" },
                positional.index
            );
        }
    }
    script.push_str("  }\n  if ($files) { & $completeFiles $wordToComplete; return }\n  $candidates = @(); $metadata = [System.Collections.Generic.Dictionary[string,object]]::new([StringComparer]::Ordinal)\n  if (-not $literal) {\n    switch -CaseSensitive ($path) {\n");
    for node in nodes {
        let metadata = node
            .descriptions()
            .into_iter()
            .map(|(name, description, command)| {
                let description = if description.is_empty() {
                    name.clone()
                } else {
                    description
                };
                format!(
                    "$metadata[{}] = @({}, {})",
                    ps_quote(&name),
                    ps_quote(&description),
                    ps_quote(if command { "Command" } else { "ParameterName" })
                )
            })
            .collect::<Vec<_>>()
            .join("; ");
        let _ = writeln!(
            script,
            "      {} {{ $candidates = @({}); {metadata} }}",
            ps_quote(&node.path),
            ps_words(&node.candidates())
        );
    }
    script.push_str("    }\n  }\n");
    if program.has_dynamic_completion() {
        // A declined request lists the spellings of flags a constraint rules out.
        script.push_str("  if (-not $answered -and $dynamic.Count) { $candidates = @($candidates | Where-Object { $dynamic -cnotcontains $_ }) }\n");
    }
    script.push_str("  $candidates += $extra\n  $matches = @($candidates | Where-Object { $_.StartsWith($wordToComplete, [StringComparison]::OrdinalIgnoreCase) })\n  if ($matches.Count) {\n    $matches | ForEach-Object { if ($metadata.ContainsKey($_)) { $info = $metadata[$_]; [System.Management.Automation.CompletionResult]::new($_, $_, $info[1], $info[0]) } else { [System.Management.Automation.CompletionResult]::new($_, $_, 'ParameterValue', $_) } }\n  } else { & $noResults $wordToComplete }\n  }.GetNewClosure())\n}\n");
    script
}

#[cfg(test)]
mod tests {
    use super::*;
    use fujo_core::flag;

    #[test]
    fn nodes_share_core_declaration_identity_and_propagation() {
        let global = flag::boolean("verbose").into_schema();
        let local = flag::boolean("local").into_schema();
        let program = ProgramSchema::new("demo")
            .flag(global.clone())
            .default(CommandSchema::new("default").flag(global.clone()))
            .command(
                CommandSchema::new("group")
                    .flag(global.clone())
                    .flag(local)
                    .command(CommandSchema::new("leaf")),
            );
        program.validate().unwrap();
        let nodes = nodes(&program);
        let names = |node: &Node| {
            node.flags
                .iter()
                .map(|f| f.name.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(&nodes[0]), ["verbose"]);
        assert_eq!(names(&nodes[1]), ["verbose", "local"]);
        assert_eq!(names(&nodes[2]), ["verbose"]);
    }
}
