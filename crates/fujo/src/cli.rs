use crate::CliError;
use crate::Command;
use crate::Context;
use crate::Output;
use crate::Result;
use crate::command::Check;
use crate::command::CommandSchema;
use crate::command::Meta;
use crate::command::Next;
#[cfg(feature = "completion")]
use crate::completion::Shell;
#[cfg(feature = "completion")]
use crate::completion::{self};
use crate::config::ConfigSettings;
use crate::config::Manifest;
use crate::config::{self};
use crate::execution::Action;
use crate::execution::AsyncNext;
use crate::execution::Step;
use crate::help;
use crate::output::Verbosity;
use crate::parse::Occurrence;
use crate::parse::ParseContext;
use crate::parse::ParseOptions;
use crate::parse::{self};
use crate::prompt::PromptSession;
use crate::resolve::{self};
use crate::runtime::NativeRuntime;
use crate::runtime::RunOptions;
use crate::runtime::RunResult;
use crate::runtime::Runtime;
use crate::schema::Input;
use crate::schema::InputSchema;
use crate::typed::ActionInfo;
use crate::typed::FlagSet;
use crate::typed::Pipeline;
use crate::typed::StageInfo;
pub use fujo_core::command::Builtins;
pub use fujo_core::command::ProgramSchema;
use fujo_core::command::with_flags;
use fujo_core::parse::os_strip_prefix;
use serde::Serialize;
use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;

pub trait Plugin: Send + Sync {
    fn before_parse(&self, _argv: &mut Vec<String>) -> Result<()> {
        Ok(())
    }
    /// Override to transform native arguments, including non-Unicode paths.
    /// The default adapter preserves the existing UTF-8 hook contract.
    fn before_parse_os(&self, argv: &mut Vec<OsString>) -> Result<()> {
        let mut text = argv
            .iter()
            .map(|s| os_text(s).map(str::to_owned))
            .collect::<Result<Vec<_>>>()?;
        self.before_parse(&mut text)?;
        *argv = text.into_iter().map(OsString::from).collect();
        Ok(())
    }
    /// Rewrite the matched command's arguments before they are parsed.
    ///
    /// `command` is the canonical route, empty for the default command. The
    /// hook runs after command selection and built-in help, so a migration
    /// can expand an old spelling into the tokens the parser already knows.
    /// Entries written to `metadata` reach command callbacks through
    /// `Context::parse` and `Scope::parse`. Give each plugin its own key.
    ///
    /// ```
    /// use fujo::{Cli, Command, Plugin, Result, flag};
    /// use std::ffi::OsString;
    /// struct FromStdin;
    /// impl Plugin for FromStdin {
    ///     fn transform_argv(
    ///         &self,
    ///         _command: &[String],
    ///         argv: &mut Vec<OsString>,
    ///         metadata: &mut serde_json::Map<String, serde_json::Value>,
    ///     ) -> Result<()> {
    ///         let end = argv.iter().position(|arg| arg == "--").unwrap_or(argv.len());
    ///         if let Some(index) = argv[..end].iter().position(|arg| arg == "--legacy") {
    ///             argv.splice(index..=index, ["--mode".into(), "old".into()]);
    ///             metadata.insert("usedLegacy".into(), true.into());
    ///         }
    ///         Ok(())
    ///     }
    /// }
    /// let run = Command::new("run")
    ///     .inputs(flag::string("mode").default("new".into()))
    ///     .action(|ctx, mode, ()| {
    ///         let legacy = ctx.parse.metadata.contains_key("usedLegacy");
    ///         ctx.out.log(format!("{mode} {legacy} {}", ctx.parse.flag("mode").count));
    ///         Ok(())
    ///     });
    /// let app = Cli::new("demo").default(run).plugin(FromStdin);
    /// assert_eq!(app.execute(["--legacy"], Default::default()).stdout, "old true 1\n");
    /// assert_eq!(app.execute(["--", "--legacy"], Default::default()).error.unwrap().code,
    ///     "UNEXPECTED_POSITIONAL");
    /// ```
    fn transform_argv(
        &self,
        _command: &[String],
        _argv: &mut Vec<OsString>,
        _metadata: &mut serde_json::Map<String, serde_json::Value>,
    ) -> Result<()> {
        Ok(())
    }
    fn before_execute(&self, _context: &mut Context) -> Result<()> {
        Ok(())
    }
    fn after_execute(&self, _context: &Context) -> Result<()> {
        Ok(())
    }
    fn on_error(&self, _error: &CliError) {}
}
#[derive(Clone)]
pub struct Cli {
    schema: ProgramSchema,
    commands: Vec<Command>,
    default: Option<Command>,
    plugins: Vec<Arc<dyn Plugin>>,
    config: Option<ConfigSettings>,
    steps: Vec<Step>,
    stages: Vec<StageInfo>,
    help: Option<help::HelpOptions>,
}
impl std::fmt::Debug for Cli {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Cli")
            .field("schema", &self.schema)
            .finish_non_exhaustive()
    }
}
pub fn cli(name: &str) -> Cli {
    Cli {
        schema: {
            let mut schema = ProgramSchema::new(name);
            schema.builtins = Builtins::default();
            schema
        },
        commands: vec![],
        default: None,
        plugins: vec![],
        config: None,
        steps: vec![],
        stages: vec![],
        help: None,
    }
}
impl Cli {
    pub fn new(name: impl AsRef<str>) -> Self {
        cli(name.as_ref())
    }
    pub fn schema(&self) -> &ProgramSchema {
        &self.schema
    }
    pub fn definition(&self) -> serde_json::Value {
        crate::json_schema::definition(&self.schema)
    }
    pub fn describe(mut self, description: impl Into<String>) -> Self {
        self.schema.description = description.into();
        self
    }
    pub fn description(self, description: impl Into<String>) -> Self {
        self.describe(description)
    }
    pub fn version(mut self, version: impl Into<String>) -> Self {
        self.schema.version = Some(version.into());
        self
    }
    /// Use a different short version flag, such as `v` for `-v`. `--version`
    /// keeps working and `-V` is no longer reserved. A letter that an enabled
    /// built-in uses, such as `h` or `q`, fails validation with
    /// `RESERVED_FLAG`.
    ///
    /// ```
    /// use fujo::Cli;
    /// let app = Cli::new("demo").version("1.2.3").version_alias('v');
    /// assert_eq!(app.execute(["-v"], Default::default()).stdout, "1.2.3\n");
    /// ```
    pub fn version_alias(mut self, alias: char) -> Self {
        self.schema.version_alias = Some(format!("-{alias}"));
        self
    }
    /// Read every relative environment binding under a namespace derived from
    /// the CLI's current name: `foo-bar` and `fooBar` both give `FOO_BAR_`.
    /// The prefix is fixed here, so a later rename does not change it.
    ///
    /// ```
    /// use fujo::{Cli, Command, RunOptions, flag};
    /// let token = flag::string("apiToken").env_derived().required();
    /// let home = flag::string("home").env("HOME").env_absolute();
    /// let show = Command::new("show").inputs((token, home)).action(|ctx, (token, home), ()| {
    ///     ctx.out.log(format!("{token} {}", home.map_or("-", String::as_str)));
    ///     Ok(())
    /// });
    /// let app = Cli::new("acme-cloud").env_prefix().default(show);
    /// let mut options = RunOptions::default();
    /// options.resolve.env.insert("ACME_CLOUD_API_TOKEN".into(), "s3cret".into());
    /// options.resolve.env.insert("HOME".into(), "/home/ada".into());
    /// assert_eq!(app.execute([] as [&str; 0], options).stdout, "s3cret /home/ada\n");
    /// ```
    pub fn env_prefix(mut self) -> Self {
        self.schema.env_prefix =
            Some(crate::schema::derive_env_prefix(&self.schema.name).unwrap_or_default());
        self
    }
    /// Read every relative environment binding under this prefix, verbatim.
    pub fn env_prefix_as(mut self, prefix: impl Into<String>) -> Self {
        self.schema.env_prefix = Some(prefix.into());
        self
    }
    /// Help defaults for this CLI. A setting on `RunOptions::help` wins when it
    /// differs from its default or was set with a `HelpOptions` method.
    /// The group order also appears in definition documents.
    pub fn help(mut self, options: help::HelpOptions) -> Self {
        self.schema.group_order = options.group_order.clone();
        self.help = Some(options);
        self
    }
    pub fn manifest(mut self, manifest: Manifest) -> Self {
        if let Some(name) = manifest.name {
            self.schema.name = name;
        }
        if let Some(version) = manifest.version {
            self.schema.version = Some(version);
        }
        if let Some(description) = manifest.description {
            self.schema.description = description;
        }
        self
    }
    pub fn command(mut self, command: Command) -> Self {
        self.schema.commands.push(command.schema.clone());
        self.commands.push(command);
        self
    }
    pub fn default(mut self, command: Command) -> Self {
        self.schema.default = Some(command.schema.clone());
        self.default = Some(command);
        self
    }
    pub fn flag<T: 'static, P: 'static>(mut self, flag: Input<T, P>) -> Self {
        self.schema.flags.push(flag.typed_schema());
        self
    }
    /// Register flags for all commands. Include the same bundle in a command's
    /// `.inputs((globals, locals))` to pass their values to its handler.
    pub fn inputs<I: crate::typed::FlagSet>(mut self, inputs: I) -> Self {
        inputs.visit(&mut |input| self.schema.flags.push(input));
        self
    }
    /// Run a pipeline once before dispatch. Stages can read its state with
    /// `shared`. All commands inherit the pipeline's flags.
    pub fn share<G: FlagSet, S: Send + 'static, M>(mut self, pipeline: &Pipeline<G, S, M>) -> Self {
        crate::typed::declare(&mut self.schema.flags, pipeline.declared());
        self.stages.extend(pipeline.stages());
        self.steps.push(pipeline.step());
        self
    }
    /// Stages shared through `share`, in execution order.
    pub fn stages(&self) -> &[StageInfo] {
        &self.stages
    }
    pub fn builtins(mut self, builtins: Builtins) -> Self {
        self.schema.builtins = builtins;
        self
    }
    #[cfg(feature = "completion")]
    pub fn completions(mut self) -> Self {
        self.schema.completions = true;
        self
    }
    pub fn config(mut self, settings: ConfigSettings) -> Self {
        self.schema.config = true;
        self.schema.no_config_flag = settings.no_config_flag;
        self.config = Some(settings);
        self
    }
    pub fn plugin(mut self, plugin: impl Plugin + 'static) -> Self {
        self.plugins.push(Arc::new(plugin));
        self
    }
    pub fn validate(&self) -> Result<()> {
        let mut names = BTreeSet::new();
        let globals = self.schema.global_flags();
        let reserved: Vec<_> = globals
            .iter()
            .flat_map(|flag| std::iter::once(flag.long).chain(flag.short))
            .map(|name| name.trim_start_matches('-'))
            .collect();
        if let Some(prefix) = &self.schema.env_prefix {
            crate::schema::validate_env_prefix(prefix)?;
        }
        let version_short = self
            .schema
            .version_short()
            .trim_start_matches('-')
            .to_owned();
        if self.schema.version.is_some() {
            if version_short.chars().count() != 1 || version_short == "-" {
                return Err(CliError::new(
                    "INVALID_SCHEMA",
                    "A version alias must be a single character",
                ));
            }
            // The built-ins read their short flags first, or lose them to the alias.
            if globals.iter().any(|flag| {
                flag.long != "--version" && flag.short == Some(self.schema.version_short())
            }) {
                return Err(CliError::new(
                    "RESERVED_FLAG",
                    format!("Version alias -{version_short} conflicts with a built-in flag"),
                ));
            }
        }
        fn check(command: &CommandSchema, reserved: &[&str]) -> Result<()> {
            command.validate()?;
            // An input the command line cannot spell collides with nothing.
            for flag in command.flags.iter().filter(|flag| flag.accepts_argv()) {
                for name in std::iter::once(&flag.name)
                    .chain(flag.aliases.iter().map(|a| &a.name))
                    .chain(flag.negated_name.iter())
                {
                    if reserved.contains(&name.as_str()) {
                        return Err(CliError::new(
                            "RESERVED_FLAG",
                            format!("Flag '{name}' is owned by the CLI"),
                        ));
                    }
                }
            }
            let propagated = command.inherited_flags();
            for child in &command.commands {
                check(&with_flags(child.clone(), &propagated), reserved)?;
            }
            Ok(())
        }
        let mut root = CommandSchema::new(self.schema.name.clone());
        root.description = self.schema.description.clone();
        root.flags = self.schema.inherited_flags();
        check(&root, &reserved)?;
        // CLI-wide flags are inherited at every depth, including during validation.
        let globals = self.schema.inherited_flags();
        for command in &self.schema.commands {
            for name in std::iter::once(&command.name).chain(&command.aliases) {
                if !names.insert(name)
                    || (self.schema.completions && (name == "completions" || name == "__complete"))
                {
                    return Err(CliError::new(
                        "INVALID_SCHEMA",
                        format!("Duplicate or reserved command '{name}'"),
                    ));
                }
            }
            check(&with_flags(command.clone(), &globals), &reserved)?;
        }
        if self.schema.default.is_some() {
            check(&self.schema.root_command(), &reserved)?;
        }
        Ok(())
    }
    /// Execute with injected environment, stdin, prompts, and filesystem data.
    pub fn execute(
        &self,
        argv: impl IntoIterator<Item = impl Into<String>>,
        options: RunOptions,
    ) -> RunResult {
        self.execute_inner(
            argv.into_iter().map(|s| OsString::from(s.into())).collect(),
            options,
            None,
            None,
        )
    }
    /// Execute asynchronous commands on the caller's executor using the supplied options.
    pub async fn execute_async(
        &self,
        argv: impl IntoIterator<Item = impl Into<String>>,
        options: RunOptions,
    ) -> RunResult {
        self.execute_inner_async(
            argv.into_iter().map(|s| OsString::from(s.into())).collect(),
            options,
            None,
            None,
        )
        .await
    }
    pub async fn run_async(&self) -> ExitCode {
        self.run_os_with_async(
            std::env::args_os().skip(1),
            RunOptions::default(),
            &NativeRuntime,
        )
        .await
        .exit_code()
    }
    pub async fn run_with_async(
        &self,
        argv: impl IntoIterator<Item = impl Into<String>>,
        options: RunOptions,
        runtime: &dyn Runtime,
    ) -> RunResult {
        self.execute_inner_async(
            argv.into_iter().map(|s| OsString::from(s.into())).collect(),
            options,
            Some(runtime),
            None,
        )
        .await
    }
    pub async fn run_os_with_async(
        &self,
        argv: impl IntoIterator<Item = impl Into<std::ffi::OsString>>,
        options: RunOptions,
        runtime: &dyn Runtime,
    ) -> RunResult {
        let argv = argv.into_iter().map(Into::into).collect();
        self.execute_inner_async(argv, options, Some(runtime), None)
            .await
    }
    /// Run with native stdio, environment, and filesystem.
    pub fn run(&self) -> ExitCode {
        self.run_os_with(
            std::env::args_os().skip(1),
            RunOptions::default(),
            &NativeRuntime,
        )
        .exit_code()
    }
    pub fn run_with(
        &self,
        argv: impl IntoIterator<Item = impl Into<String>>,
        options: RunOptions,
        runtime: &dyn Runtime,
    ) -> RunResult {
        self.execute_inner(
            argv.into_iter().map(|s| OsString::from(s.into())).collect(),
            options,
            Some(runtime),
            None,
        )
    }
    pub fn run_os_with(
        &self,
        argv: impl IntoIterator<Item = impl Into<std::ffi::OsString>>,
        options: RunOptions,
        runtime: &dyn Runtime,
    ) -> RunResult {
        let argv = argv.into_iter().map(Into::into).collect();
        self.execute_inner(argv, options, Some(runtime), None)
    }
    fn execute_inner(
        &self,
        argv: Vec<OsString>,
        options: RunOptions,
        runtime: Option<&dyn Runtime>,
        initial_error: Option<CliError>,
    ) -> RunResult {
        let Prepared {
            output,
            resolved,
            pending,
            status,
        } = self.prepare(argv, options, runtime, initial_error);
        let run = pending.and_then(|pending| match pending {
            Some(pending) => self.run_pending(pending),
            None => Ok(()),
        });
        self.finish_run(output, resolved, run, status)
    }
    async fn execute_inner_async(
        &self,
        argv: Vec<OsString>,
        options: RunOptions,
        runtime: Option<&dyn Runtime>,
        initial_error: Option<CliError>,
    ) -> RunResult {
        let Prepared {
            output,
            resolved,
            pending,
            status,
        } = self.prepare(argv, options, runtime, initial_error);
        let run = async {
            match pending? {
                Some(pending) => self.run_pending_async(pending).await,
                None => Ok(()),
            }
        }
        .await;
        self.finish_run(output, resolved, run, status)
    }
    /// Constraints, checks, and deprecation warnings, in that order, before
    /// any plugin hook, stage, or action.
    fn guard(pending: &Pending<'_>) -> Result<()> {
        crate::command::enforce(&pending.schema, pending.checks, &pending.context.inputs)?;
        for warning in &pending.context.inputs.deprecations {
            pending.context.out.warn(warning);
        }
        Ok(())
    }
    fn run_pending(&self, mut pending: Pending<'_>) -> Result<()> {
        Self::guard(&pending)?;
        if crate::execution::requires_async(&pending.steps, pending.action) {
            return Err(crate::execution::async_required());
        }
        for plugin in &self.plugins {
            plugin.before_execute(&mut pending.context)?;
        }
        Next {
            steps: &pending.steps,
            action: pending.action,
        }
        .run(&mut pending.context)?;
        for plugin in &self.plugins {
            plugin.after_execute(&pending.context)?;
        }
        Ok(())
    }
    async fn run_pending_async(&self, mut pending: Pending<'_>) -> Result<()> {
        Self::guard(&pending)?;
        crate::execution::validate_async(&pending.steps, pending.action)?;
        for plugin in &self.plugins {
            plugin.before_execute(&mut pending.context)?;
        }
        AsyncNext {
            steps: &pending.steps,
            action: pending.action,
        }
        .run(&mut pending.context)
        .await?;
        for plugin in &self.plugins {
            plugin.after_execute(&pending.context)?;
        }
        Ok(())
    }
    /// Every flag reachable from the root, for scans that run before routing.
    pub(crate) fn all_flags(&self) -> Vec<InputSchema> {
        fn visit(command: &CommandSchema, flags: &mut Vec<InputSchema>) {
            flags.extend(command.flags.iter().cloned());
            for child in &command.commands {
                visit(child, flags);
            }
        }
        let mut flags = self.schema.flags.clone();
        for command in self.schema.commands.iter().chain(&self.schema.default) {
            visit(command, &mut flags);
        }
        flags
    }
    /// Mark the dash-prefixed tokens that are values of a hyphen-value flag.
    ///
    /// Commands may declare one flag name differently, so each flag is read
    /// as the command the invocation routes to declares it. Where routing
    /// fails, only the CLI-wide flags apply.
    pub(crate) fn owned_operands(&self, argv: &[OsString], options: ParseOptions) -> Vec<bool> {
        let all = self.all_flags();
        if !all.iter().any(|flag| flag.allow_hyphen_values) {
            return vec![false; argv.len()];
        }
        let globals = self.schema.global_flags();
        let owned = |flags: &[InputSchema]| {
            let lookup = parse::effective_flag_lookup(flags, options, &globals);
            parse::hyphen_operands_with_globals(argv, &lookup, &globals)
        };
        // Config extraction also depends on operand ownership. Probe each
        // effective scope independently, and accept only a self-consistent route.
        let mut scopes = vec![(vec![], self.schema.root_command())];
        fn visit(
            children: &[CommandSchema],
            inherited: &[InputSchema],
            path: &[String],
            scopes: &mut Vec<(Vec<String>, CommandSchema)>,
        ) {
            for child in children {
                let schema = with_flags(child.clone(), inherited);
                let mut path = path.to_vec();
                path.push(child.name.clone());
                visit(&schema.commands, &schema.inherited_flags(), &path, scopes);
                scopes.push((path, schema));
            }
        }
        visit(
            &self.schema.commands,
            &self.schema.inherited_flags(),
            &[],
            &mut scopes,
        );
        let mut result = None;
        for (route, schema) in scopes {
            let mask = owned(&schema.flags);
            let mut probe = Args {
                tokens: argv.to_vec(),
                owned: mask.clone(),
            };
            if self.schema.builtins.help && probe.tokens.first().is_some_and(|s| s == "help") {
                probe.remove(0);
            }
            if self.config.is_some() {
                // The run takes some built-ins out before it reads `--config`.
                // One between the flag and its path would otherwise leave the
                // path looking like a command. Elsewhere they stay, because a
                // flag of the routed command may yet own them.
                let mut removed = vec![];
                let mut path_at = None;
                for index in probe.positions() {
                    let token = &probe.tokens[index];
                    if path_at == Some(index) && self.precedes_config(token) {
                        removed.push(index);
                        path_at = Some(index + 1);
                    } else {
                        path_at = (token == "--config").then_some(index + 1);
                    }
                }
                for index in removed.into_iter().rev() {
                    probe.remove(index);
                }
                let _ = extract_config(&mut probe, self.schema.no_config_flag);
            }
            if self
                .invocation(&probe, options)
                .ok()
                .flatten()
                .is_some_and(|found| found.route == route)
            {
                if result.is_some() {
                    // There is no unique route: do not claim a sibling's operands.
                    return owned(&self.schema.flags);
                }
                result = Some(mask);
            }
        }
        result.unwrap_or_else(|| owned(&self.schema.flags))
    }
    /// Whether the run removes this word before it reads `--config`: an output
    /// mode, a help flag, or `--explain`.
    pub(crate) fn precedes_config(&self, token: &OsStr) -> bool {
        let builtins = &self.schema.builtins;
        token.to_str().is_some_and(|arg| {
            output_mode(arg, builtins).is_some()
                || (builtins.help && matches!(arg, "--help" | "--help=all" | "-h"))
                || (builtins.explain && arg == "--explain")
        })
    }
    /// Apply the CLI's defaults and the plugins, strip the output modes, and
    /// open the output channel.
    fn open(
        &self,
        mut argv: Vec<OsString>,
        options: &mut RunOptions,
        runtime: Option<&dyn Runtime>,
        failure: &mut Option<CliError>,
    ) -> (Args, Option<CliError>, Output) {
        if let Some(defaults) = &self.help {
            options.help.inherit(defaults);
        }
        options.help.case_parity = options.parse.case_parity;
        if options.resolve.env_prefix.is_none() {
            options.resolve.env_prefix = self.schema.env_prefix.clone();
        }
        options.help.env_prefix = options.resolve.env_prefix.clone();
        for plugin in &self.plugins {
            if failure.is_some() {
                break;
            }
            if let Err(error) = plugin.before_parse_os(&mut argv) {
                *failure = Some(error);
                break;
            }
        }
        let owned = self.owned_operands(&argv, options.parse);
        let mut args = Args {
            tokens: argv,
            owned,
        };
        let mode_error = strip_modes(&mut args, &self.schema.builtins, options);
        let env = |name: &str| {
            options
                .resolve
                .env
                .get(name)
                .cloned()
                .or_else(|| runtime.and_then(|runtime| runtime.env(name)))
        };
        let automatic = if env("NO_COLOR").is_some_and(|value| !value.is_empty()) {
            Some(false)
        } else if let Some(force) = env("FORCE_COLOR") {
            Some(force != "0")
        } else {
            runtime.map(|runtime| runtime.stdout_is_tty())
        };
        if let Some(runtime) = runtime {
            options.output.tty = runtime.stderr_is_tty();
            options.output.stdout_tty = Some(runtime.stdout_is_tty());
            if options.output.terminal_size.is_none() {
                options.output.terminal_size = runtime.terminal_size();
            }
        }
        if let Some(color) = options.color {
            options.output.color = color;
        } else if let Some(color) = automatic {
            options.output.color = color && !options.output.json;
        }
        let output = options
            .channel
            .as_ref()
            .map(|channel| channel.with_options(options.output.clone()))
            .unwrap_or_else(|| {
                runtime
                    .map(|r| r.output(options.output.clone()))
                    .unwrap_or_else(|| Output::capture(options.output.clone()))
            });
        (args, mode_error, output)
    }
    fn prepare(
        &self,
        argv: Vec<OsString>,
        mut options: RunOptions,
        runtime: Option<&dyn Runtime>,
        initial_error: Option<CliError>,
    ) -> Prepared<'_> {
        let mut failure = initial_error;
        let (args, mode_error, output) = self.open(argv, &mut options, runtime, &mut failure);
        let mut trace = Trace::default();
        let status = std::cell::Cell::new(None);
        let run = (|| -> Result<Option<Pending<'_>>> {
            if let Some(error) = failure {
                return Err(error);
            }
            let outcome =
                self.plan(args, mode_error, &mut options, runtime, &output, &mut trace)?;
            let bin = |invocation: &Invocation<'_>| {
                if invocation.path.is_empty() {
                    self.schema.name.clone()
                } else {
                    format!("{} {}", self.schema.name, invocation.path)
                }
            };
            match outcome {
                Outcome::Version(version) => output.raw_stdout(&format!("{version}\n")),
                Outcome::RootHelp(scope) => {
                    if options.output.json {
                        output.json(&self.definition())?;
                    } else {
                        options.help.show_advanced |= scope == HelpScope::All;
                        output.raw_stdout(&help::root_help(&self.schema, &options.help));
                    }
                }
                Outcome::CommandHelp { invocation, scope } => {
                    if options.output.json {
                        if invocation.path.is_empty() {
                            output.json(&self.definition())?;
                        } else {
                            output.json(&crate::json_schema::command_definition(
                                &invocation.schema,
                            ))?;
                        }
                    } else if let HelpScope::Topic { group, .. } = &scope {
                        output.raw_stdout(&help::topic_help(
                            &invocation.schema,
                            group,
                            &options.help,
                            Some(&self.schema),
                        ));
                    } else {
                        options.help.show_advanced |= scope == HelpScope::All;
                        output.raw_stdout(&help::command_help(
                            &invocation.schema,
                            &bin(&invocation),
                            &options.help,
                            Some(&self.schema),
                        ));
                    }
                }
                #[cfg(feature = "completion")]
                Outcome::Completions(shell) => {
                    output.raw_stdout(&completion::generate_with_options(
                        &self.schema,
                        shell,
                        options.parse,
                    ));
                }
                #[cfg(feature = "completion")]
                Outcome::CompletionsUsage => {
                    output.raw_stdout("Usage: completions <bash|zsh|fish|powershell>\n");
                }
                #[cfg(feature = "completion")]
                Outcome::DynamicCompletion(request) => {
                    let mut env = runtime
                        .map(|runtime| runtime.env_vars())
                        .unwrap_or_default();
                    env.extend(options.resolve.env.clone());
                    let reply = self.complete(&request, options.parse, &env);
                    for candidate in &reply.candidates {
                        output.raw_stdout(&format!("{candidate}\n"));
                    }
                    status.set(Some(reply.exit_code));
                }
                Outcome::Explain(invocation) => {
                    let path = if invocation.path.is_empty() {
                        invocation.command.schema.name.clone()
                    } else {
                        invocation.path.clone()
                    };
                    let action = invocation.command.action_info;
                    if options.output.json {
                        output.json(&serde_json::json!({
                            "command": path,
                            "stages": invocation.stages,
                            "action": action,
                        }))?;
                    } else {
                        output.raw_stdout(&help::explain(
                            &path,
                            &invocation.stages,
                            action.as_ref(),
                        ));
                    }
                }
                Outcome::Run(pending) => return Ok(Some(*pending)),
            }
            Ok(None)
        })();
        Prepared {
            output,
            resolved: trace.resolved,
            pending: run,
            status: status.into_inner(),
        }
    }
    /// Decide what an invocation asks for without writing any output.
    fn plan<'a>(
        &'a self,
        mut args: Args,
        mode_error: Option<CliError>,
        options: &mut RunOptions,
        runtime: Option<&dyn Runtime>,
        output: &Output,
        trace: &mut Trace,
    ) -> Result<Outcome<'a>> {
        self.validate()?;
        #[cfg(feature = "completion")]
        if self.schema.completions && args.tokens.first().is_some_and(|s| s == "__complete") {
            return Ok(Outcome::DynamicCompletion(args.tokens[1..].to_vec()));
        }
        if let Some(version) = &self.schema.version
            && (args.has("--version") || args.has(self.schema.version_short()))
        {
            return Ok(Outcome::Version(version.clone()));
        }
        let builtin_help = self.schema.builtins.help;
        if builtin_help && args.tokens.first().is_some_and(|s| s == "help") {
            args.remove(0);
            args.tokens.push("--help".into());
            args.owned.push(false);
        }
        let mut scope = None;
        if builtin_help {
            if args.strip("--help=all") {
                scope = Some(HelpScope::All);
            }
            if (args.strip("--help") | args.strip("-h")) && scope.is_none() {
                scope = Some(HelpScope::Short);
            }
        }
        #[cfg(feature = "completion")]
        if self.schema.completions {
            if let Some(index) = args
                .find(|s| s == "--completions" || os_strip_prefix(s, "--completions=").is_some())
            {
                let shell = os_strip_prefix(&args.tokens[index], "--completions=").or_else(|| {
                    args.tokens
                        .get(index + 1)
                        .filter(|s| !s.as_encoded_bytes().starts_with(b"-"))
                        .cloned()
                });
                let shell = shell
                    .as_deref()
                    .map(|s| os_text(s)?.parse())
                    .unwrap_or_else(|| {
                        Ok(runtime
                            .and_then(|r| r.env("SHELL"))
                            .as_deref()
                            .and_then(help::shell_from_path)
                            .unwrap_or(Shell::Bash))
                    })?;
                return Ok(Outcome::Completions(shell));
            }
            if args.tokens.first().is_some_and(|s| s == "completions") {
                if scope.is_some() {
                    return Ok(Outcome::CompletionsUsage);
                }
                let shell = os_text(args.tokens.get(1).ok_or_else(|| {
                    CliError::parse("MISSING_VALUE", "Specify a completion shell")
                })?)?
                .parse()?;
                if args.tokens.len() != 2 {
                    return Err(CliError::parse(
                        "UNEXPECTED_POSITIONAL",
                        "Unexpected completion argument",
                    ));
                }
                return Ok(Outcome::Completions(shell));
            }
        }
        let explain = self.schema.builtins.explain && args.strip("--explain");
        // Help ignores a malformed `--config`. A topic is only known after
        // routing, so the error waits until then.
        let mut config_error = None;
        let config = if self.config.is_some() {
            extract_config(&mut args, self.schema.no_config_flag).unwrap_or_else(|error| {
                config_error = Some(error);
                ConfigArgs::default()
            })
        } else {
            ConfigArgs::default()
        };
        let routed = self.invocation(&args, options.parse);
        // A topic exists only on the matched command, so it is read after routing.
        if builtin_help
            && scope.is_none()
            && let Ok(Some(invocation)) = &routed
        {
            scope = invocation.schema.help_topics.iter().find_map(|topic| {
                invocation
                    .args
                    .has(&format!("--help={}", topic.name))
                    .then(|| HelpScope::Topic {
                        name: topic.name.clone(),
                        group: topic.group.clone(),
                    })
            });
        }
        if scope.is_none()
            && let Some(error) = config_error.or(mode_error)
        {
            return Err(error);
        }
        let invocation = match routed {
            Err(error) if scope.is_some() && error.code == "UNKNOWN_FLAG" => None,
            result => result?,
        };
        let Some(mut invocation) = invocation else {
            return Ok(Outcome::RootHelp(scope.unwrap_or(HelpScope::Short)));
        };
        if scope.is_none()
            && !explain
            && invocation.command.action.is_none()
            && !invocation.command.children.is_empty()
            && invocation.args.tokens.is_empty()
        {
            scope = Some(HelpScope::Short);
        }
        if let Some(scope) = scope {
            return Ok(Outcome::CommandHelp {
                invocation: Box::new(invocation),
                scope,
            });
        }
        if explain {
            return Ok(Outcome::Explain(Box::new(invocation)));
        }
        trace.command = true;
        let mut argv = std::mem::take(&mut invocation.args.tokens);
        let mut metadata = serde_json::Map::new();
        for plugin in &self.plugins {
            plugin.transform_argv(&invocation.route, &mut argv, &mut metadata)?;
        }
        let parsed = parse::parse_os(&invocation.schema, &argv, options.parse)?;
        let mut context = parsed.context();
        context.metadata = metadata;
        trace.parse = Some(context.clone());
        if let Some(runtime) = runtime {
            resolve::collect_env(
                &invocation.schema,
                options.resolve.env_prefix.clone().as_deref(),
                |name| runtime.env(name),
                &mut options.resolve.env,
            );
            if options.resolve.filesystem.is_none() {
                options.resolve.filesystem = Some(runtime.filesystem());
            }
            #[cfg(feature = "terminal-prompts")]
            if options.resolve.prompter.is_none() && runtime.stdin_is_tty() {
                options.resolve.prompter = Some(Arc::new(crate::prompt::TerminalPrompter::new(
                    output.clone(),
                )));
            }
            if options.resolve.stdin.is_none()
                && !runtime.stdin_is_tty()
                && needs_stdin(&invocation.schema, &parsed)
            {
                options.resolve.stdin = Some(runtime.read_stdin()?);
            }
            if let Some(settings) = &self.config
                && !config.skip
                && (options.resolve.config.is_null() || config.path.is_some())
            {
                let dirs = runtime.config_directories();
                let paths = settings.candidates_in(&runtime.cwd()?, &dirs.user, &dirs.system);
                if let Some(found) = config::discover(
                    settings,
                    runtime.reader(),
                    &paths,
                    config.path.as_deref().map(Path::new),
                )? {
                    options.resolve.config = found.value;
                }
            }
        } else if config.path.is_some() {
            return Err(CliError::new(
                "NO_CONFIG_READER",
                "Use run_with to load a config file, or inject parsed config into execute",
            ));
        }
        if options.resolve.interactive.is_none() {
            options.resolve.interactive = invocation.command.interactive.clone();
        }
        let inputs = resolve::resolve(&invocation.schema, &parsed, &options.resolve)?;
        trace.resolved = Some(inputs.clone());
        let mut context_value = Context::new(
            inputs,
            output.clone(),
            Meta {
                name: self.schema.name.clone(),
                version: self.schema.version.clone(),
                command: if invocation.path.is_empty() {
                    invocation.command.schema.name.clone()
                } else {
                    invocation.path.clone()
                },
            },
        );
        context_value.parse = context;
        context_value.prompts = PromptSession::new(options.resolve.prompter.clone());
        Ok(Outcome::Run(Box::new(Pending {
            context: context_value,
            steps: invocation.steps,
            action: invocation.command.action.as_ref(),
            schema: invocation.schema,
            checks: &invocation.command.checks,
            route: invocation.route,
        })))
    }
    /// Resolve an invocation without running it.
    ///
    /// Inspection uses the same routing, argv transforms, parsers, and input
    /// resolution as [`Cli::execute`], with the sources in `options`. It does
    /// not discover config files, read the terminal, or write help and error
    /// text. A [`Match`] carries the resolved inputs and runs the command
    /// once with [`Match::execute`]. Dropping it leaves the action unexecuted.
    ///
    /// ```
    /// use fujo::cli::Inspection;
    /// use fujo::{Cli, Command, flag};
    /// let limit = flag::parse::<u32>("limit").default(20);
    /// let app = Cli::new("reports").command(
    ///     Command::new("export").inputs(limit.clone()).action(|ctx, limit, ()| {
    ///         ctx.out.log(format!("Exporting {limit} rows"));
    ///         Ok(())
    ///     }),
    /// );
    /// let Inspection::Match(found) = app.inspect(["export", "--limit", "5"], Default::default())
    /// else {
    ///     panic!("expected a match");
    /// };
    /// assert_eq!(found.path, ["export"]);
    /// assert_eq!(found.resolved.get(&limit).unwrap(), 5);
    /// assert_eq!(found.parse.flag("limit").occurrences[0].index, 0);
    /// assert_eq!(found.execute().stdout, "Exporting 5 rows\n");
    /// ```
    pub fn inspect(
        &self,
        argv: impl IntoIterator<Item = impl Into<String>>,
        options: RunOptions,
    ) -> Inspection<'_> {
        self.inspect_os(argv.into_iter().map(|s| OsString::from(s.into())), options)
    }
    /// [`Cli::inspect`] for native arguments, including non-Unicode paths.
    pub fn inspect_os(
        &self,
        argv: impl IntoIterator<Item = impl Into<OsString>>,
        mut options: RunOptions,
    ) -> Inspection<'_> {
        let mut failure = None;
        let argv = argv.into_iter().map(Into::into).collect();
        let (args, mode_error, output) = self.open(argv, &mut options, None, &mut failure);
        if let Some(error) = failure {
            return Inspection::DispatchError { error };
        }
        let mut trace = Trace::default();
        let outcome = self.plan(args, mode_error, &mut options, None, &output, &mut trace);
        let route = |invocation: &Invocation<'_>| invocation.route.clone();
        match outcome {
            Err(error) if trace.command => Inspection::CommandError {
                error,
                parse: trace.parse,
            },
            Err(error) => Inspection::DispatchError { error },
            Ok(Outcome::Version(version)) => Inspection::RootVersion { version },
            Ok(Outcome::RootHelp(scope)) => Inspection::RootHelp { scope },
            Ok(Outcome::CommandHelp { invocation, scope }) => Inspection::CommandHelp {
                path: route(&invocation),
                schema: invocation.schema,
                scope,
            },
            #[cfg(feature = "completion")]
            Ok(Outcome::Completions(shell)) => Inspection::RootCompletions { shell },
            #[cfg(feature = "completion")]
            Ok(Outcome::CompletionsUsage) => Inspection::RootHelp {
                scope: HelpScope::Short,
            },
            #[cfg(feature = "completion")]
            Ok(Outcome::DynamicCompletion(argv)) => Inspection::DynamicCompletion { argv },
            Ok(Outcome::Explain(invocation)) => Inspection::Explain {
                path: route(&invocation),
                stages: invocation.stages,
                action: invocation.command.action_info,
            },
            Ok(Outcome::Run(pending)) => Inspection::Match(Match {
                path: pending.route.clone(),
                resolved: pending.context.inputs.clone(),
                parse: pending.context.parse.clone(),
                cli: self,
                output,
                pending,
            }),
        }
    }
    /// `status` is an exit code the run itself reports without an error. It
    /// is not kept in the output, which a caller may share between runs.
    fn finish_run(
        &self,
        output: Output,
        resolved: Option<crate::Resolved>,
        run: Result<()>,
        status: Option<i32>,
    ) -> RunResult {
        let error = run.err().or_else(|| output.finish().err());
        if let Some(error) = &error {
            for plugin in &self.plugins {
                plugin.on_error(error);
            }
            output.render_error(error);
        }
        let (capture, activities) = output.report();
        RunResult {
            exit_code: error.as_ref().map_or_else(
                || status.unwrap_or_else(|| output.exit_code()),
                |e| e.exit_code,
            ),
            stdout: capture.stdout,
            stderr: capture.stderr,
            error,
            activities,
            skipped_checks: resolved
                .as_ref()
                .map(|r| r.skipped_checks.clone())
                .unwrap_or_default(),
            resolved,
        }
    }
    pub(crate) fn invocation<'a>(
        &'a self,
        args: &Args,
        options: ParseOptions,
    ) -> Result<Option<Invocation<'a>>> {
        let mut rest = args.clone();
        let mut children = self.commands.as_slice();
        let mut selected = self.default.as_ref();
        let mut inherited = self.schema.inherited_flags();
        let mut steps = self.steps.clone();
        let mut stages = self.stages.clone();
        let mut route: Vec<String> = vec![];
        let mut matched = false;
        loop {
            // A child is a route only if its own effective flags leave its
            // name as the first positional word. Sibling declarations must
            // never determine each other's operand arity.
            let child_inherited = selected.filter(|_| matched).map_or_else(
                || inherited.clone(),
                |parent| with_flags(parent.schema.clone(), &inherited).inherited_flags(),
            );
            let globals = self.schema.global_flags();
            let matches: Vec<_> = children
                .iter()
                .filter_map(|child| {
                    let effective = with_flags(child.schema.clone(), &child_inherited);
                    let index = command_index(&rest, &effective.flags, options, &globals)?;
                    let name = &rest.tokens[index];
                    (name == child.schema.name.as_str()
                        || child
                            .schema
                            .aliases
                            .iter()
                            .any(|alias| name == alias.as_str()))
                    .then_some((child, index))
                })
                .collect();
            if matches.len() > 1 {
                let mut names: Vec<_> = matches
                    .iter()
                    .map(|(c, _)| c.schema.name.as_str())
                    .collect();
                names.sort_unstable();
                return Err(CliError::parse(
                    "AMBIGUOUS_COMMAND",
                    format!("Ambiguous command: {}", names.join(", ")),
                )
                .suggest("Write the command name before its flags"));
            }
            if let Some((command, index)) = matches.first().copied() {
                let parent = selected.filter(|_| matched);
                rest.remove(index);
                matched = true;
                route.push(command.schema.name.clone());
                if let Some(parent) = parent {
                    inherited = with_flags(parent.schema.clone(), &inherited).inherited_flags();
                    steps.extend(parent.steps.clone());
                    stages.extend(parent.stages.clone());
                }
                selected = Some(command);
                children = &command.children;
                if children.is_empty() {
                    break;
                }
            } else {
                let flags = selected.map_or_else(
                    || inherited.clone(),
                    |c| with_flags(c.schema.clone(), &inherited).flags,
                );
                let Some(index) = command_index(&rest, &flags, options, &globals) else {
                    break;
                };
                if selected.is_some_and(|c| {
                    c.schema.args.iter().any(InputSchema::accepts_argv)
                        || (matched && c.action.is_some())
                }) {
                    break;
                }
                let name = &rest.tokens[index];
                let suggestion = parse::suggest_command(
                    os_text(name)?,
                    children
                        .iter()
                        .filter(|c| !c.schema.hidden)
                        .map(|c| c.schema.name.as_str()),
                );
                let mut error = CliError::parse(
                    "UNKNOWN_COMMAND",
                    format!("Unknown command '{}'", name.to_string_lossy()),
                );
                if let Some(suggestion) = suggestion {
                    error = error.suggest(suggestion);
                }
                return Err(error);
            }
        }
        let Some(command) = selected else {
            if rest
                .positions()
                .into_iter()
                .any(|index| rest.tokens[index].as_encoded_bytes().starts_with(b"-"))
            {
                return Err(CliError::parse("UNKNOWN_FLAG", "Unknown root flag"));
            }
            return Ok(None);
        };
        steps.extend(command.steps.clone());
        stages.extend(command.stages());
        Ok(Some(Invocation {
            command,
            schema: if route.is_empty() {
                self.schema.root_command()
            } else {
                with_flags(command.schema.clone(), &inherited)
            },
            args: rest,
            path: route.join(" "),
            route,
            steps,
            stages,
        }))
    }
}
/// Which help a request asks for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum HelpScope {
    /// `--help` or `-h`.
    Short,
    /// `--help=all`, which also lists advanced flags.
    All,
    /// `--help=<name>` for a topic the command declares.
    Topic { name: String, group: String },
}
/// What an invocation asks for, as [`Cli::inspect`] reports it.
#[derive(Debug)]
pub enum Inspection<'a> {
    /// A command with resolved inputs, ready to run once.
    Match(Match<'a>),
    RootHelp {
        scope: HelpScope,
    },
    /// Help for a command. A group awaiting a subcommand also lands here.
    CommandHelp {
        path: Vec<String>,
        schema: CommandSchema,
        scope: HelpScope,
    },
    RootVersion {
        version: String,
    },
    /// The shell selected by `--completions` or the `completions` command.
    #[cfg(feature = "completion")]
    RootCompletions {
        shell: Shell,
    },
    /// The arguments of a `__complete` request. The host decides whether to
    /// run completion callbacks.
    #[cfg(feature = "completion")]
    DynamicCompletion {
        argv: Vec<OsString>,
    },
    /// The stages `--explain` would list.
    Explain {
        path: Vec<String>,
        stages: Vec<StageInfo>,
        action: Option<ActionInfo>,
    },
    /// Routing failed before a command's arguments were parsed.
    DispatchError {
        error: CliError,
    },
    /// Parsing or resolution failed. `parse` is set once parsing succeeded.
    CommandError {
        error: CliError,
        parse: Option<ParseContext>,
    },
}
/// A matched command and its resolved inputs.
pub struct Match<'a> {
    /// The canonical route, such as `["repo", "list"]`. Empty for the default command.
    pub path: Vec<String>,
    /// A copy of the resolved inputs to read. The command runs with, and the
    /// result reports, the inputs as they were resolved, whatever is written here.
    pub resolved: crate::Resolved,
    /// A copy of the parse record, read-only in the same way.
    pub parse: ParseContext,
    cli: &'a Cli,
    output: Output,
    pending: Box<Pending<'a>>,
}
impl std::fmt::Debug for Match<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Match")
            .field("path", &self.path)
            .field("resolved", &self.resolved)
            .finish_non_exhaustive()
    }
}
impl Match<'_> {
    /// Run the inspected command with the values that were inspected:
    /// constraints and checks, deprecation warnings, plugin hooks, stages,
    /// and the action. Failures appear in the returned result.
    pub fn execute(self) -> RunResult {
        let resolved = self.pending.context.inputs.clone();
        let run = self.cli.run_pending(*self.pending);
        self.cli.finish_run(self.output, Some(resolved), run, None)
    }
    /// [`Match::execute`] for commands with asynchronous stages or actions.
    pub async fn execute_async(self) -> RunResult {
        let resolved = self.pending.context.inputs.clone();
        let run = self.cli.run_pending_async(*self.pending).await;
        self.cli.finish_run(self.output, Some(resolved), run, None)
    }
}
/// Arguments and the dash-prefixed tokens among them that are flag values.
#[derive(Debug, Clone, Default)]
pub(crate) struct Args {
    pub(crate) tokens: Vec<OsString>,
    pub(crate) owned: Vec<bool>,
}
impl Args {
    /// Indices before `--` that are not the value of a hyphen-value flag.
    fn positions(&self) -> Vec<usize> {
        let mut positions = vec![];
        for (index, token) in self.tokens.iter().enumerate() {
            if self.owned.get(index).copied().unwrap_or(false) {
                continue;
            }
            if token == "--" {
                break;
            }
            positions.push(index);
        }
        positions
    }
    fn find(&self, matches: impl Fn(&OsStr) -> bool) -> Option<usize> {
        self.positions()
            .into_iter()
            .find(|index| matches(&self.tokens[*index]))
    }
    fn has(&self, token: &str) -> bool {
        self.find(|candidate| candidate == token).is_some()
    }
    fn remove(&mut self, index: usize) -> OsString {
        if index < self.owned.len() {
            self.owned.remove(index);
        }
        self.tokens.remove(index)
    }
    /// Remove every occurrence and report whether there was one. Like
    /// `positions`, this leaves owned tokens and everything from `--` on.
    fn strip(&mut self, token: &str) -> bool {
        let before = self.tokens.len();
        let owned = std::mem::take(&mut self.owned);
        let mut flags = owned.iter().copied();
        let mut past_separator = false;
        self.tokens.retain(|candidate| {
            let flag = flags.next();
            if !past_separator && flag != Some(true) {
                if candidate == "--" {
                    past_separator = true;
                } else if candidate == token {
                    return false;
                }
            }
            self.owned.extend(flag);
            true
        });
        self.tokens.len() != before
    }
}
#[derive(Default)]
struct Trace {
    /// Whether a command was selected and its arguments reached the parser.
    command: bool,
    parse: Option<ParseContext>,
    resolved: Option<crate::Resolved>,
}
enum Outcome<'a> {
    Version(String),
    RootHelp(HelpScope),
    CommandHelp {
        invocation: Box<Invocation<'a>>,
        scope: HelpScope,
    },
    #[cfg(feature = "completion")]
    Completions(Shell),
    #[cfg(feature = "completion")]
    CompletionsUsage,
    #[cfg(feature = "completion")]
    DynamicCompletion(Vec<OsString>),
    Explain(Box<Invocation<'a>>),
    Run(Box<Pending<'a>>),
}
pub(crate) struct Invocation<'a> {
    pub(crate) command: &'a Command,
    pub(crate) schema: CommandSchema,
    pub(crate) args: Args,
    path: String,
    pub(crate) route: Vec<String>,
    steps: Vec<Step>,
    stages: Vec<StageInfo>,
}
fn command_index(
    args: &Args,
    flags: &[InputSchema],
    options: ParseOptions,
    globals: &[fujo_core::command::GlobalFlag<'_>],
) -> Option<usize> {
    let lookup = parse::effective_flag_lookup(flags, options, globals);
    let owned = parse::hyphen_operands_with_globals(&args.tokens, &lookup, globals);
    let mut i = 0;
    while let Some(raw) = args.tokens.get(i) {
        if owned[i] {
            i += 1;
            continue;
        }
        if raw == "--" {
            return None;
        }
        if !raw.as_encoded_bytes().starts_with(b"-") || raw == "-" {
            return Some(i);
        }
        i += 1 + parse::following_values_with_globals(&args.tokens, i, &lookup, globals);
    }
    None
}
/// The output mode a word spells: `true` for JSON, `false` for quiet.
fn output_mode(arg: &str, builtins: &Builtins) -> Option<bool> {
    let name = arg.split_once('=').map_or(arg, |(name, _)| name);
    if builtins.json && name == "--json" {
        Some(true)
    } else if builtins.quiet && (name == "--quiet" || arg == "-q") {
        Some(false)
    } else {
        None
    }
}
pub(crate) fn strip_modes(
    args: &mut Args,
    builtins: &Builtins,
    options: &mut RunOptions,
) -> Option<CliError> {
    let mut error = None;
    let mut modes = vec![];
    for index in args.positions().into_iter().rev() {
        let Some(arg) = args.tokens[index].to_str() else {
            continue;
        };
        let Some(json) = output_mode(arg, builtins) else {
            continue;
        };
        let (name, value) = arg
            .split_once('=')
            .map(|(n, v)| (n, Some(v)))
            .unwrap_or((arg, None));
        let value = match value {
            None | Some("true" | "1") => Some(true),
            Some("false" | "0") => Some(false),
            _ => {
                error = Some(CliError::parse(
                    "INVALID_VALUE",
                    format!("Invalid boolean value for {name}"),
                ));
                None
            }
        };
        args.remove(index);
        modes.push((json, value));
    }
    // Tokens were removed back to front. Apply them in the order typed.
    for (json, value) in modes.into_iter().rev() {
        let value = value.unwrap_or(false);
        if json {
            options.output.json = value;
        } else {
            options.output.verbosity = if value {
                Verbosity::Quiet
            } else {
                Verbosity::Normal
            };
        }
    }
    error
}
#[derive(Default)]
pub(crate) struct ConfigArgs {
    path: Option<OsString>,
    /// `--no-config` was given: skip configuration file discovery.
    skip: bool,
}
pub(crate) fn extract_config(args: &mut Args, no_config: bool) -> Result<ConfigArgs> {
    let mut config = ConfigArgs::default();
    while let Some(index) = args.find(|token| {
        token == "--config"
            || os_strip_prefix(token, "--config=").is_some()
            || (no_config && token == "--no-config")
    }) {
        let token = args.remove(index);
        if token == "--no-config" {
            config.skip = true;
        } else if let Some(value) = os_strip_prefix(&token, "--config=") {
            config.path = Some(value);
        } else {
            if index >= args.tokens.len() || args.tokens[index].as_encoded_bytes().starts_with(b"-")
            {
                return Err(CliError::parse("MISSING_VALUE", "--config requires a path"));
            }
            config.path = Some(args.remove(index));
        }
    }
    if config.skip && config.path.is_some() {
        return Err(CliError::parse(
            "INVALID_VALUE",
            "Cannot use --config with --no-config",
        ));
    }
    Ok(config)
}
fn needs_stdin(schema: &CommandSchema, parsed: &parse::Parsed) -> bool {
    schema.flags.iter().chain(&schema.args).any(|input| {
        let Some(binding) = input.stdin else {
            return false;
        };
        let occurrences = match input.surface {
            crate::schema::Surface::Flag => &parsed.flag_occurrences,
            crate::schema::Surface::Arg => &parsed.arg_occurrences,
        }
        .get(&input.name);
        occurrences.is_some_and(|o| o.iter().any(|o| matches!(o, Occurrence::Stdin)))
            || (binding.reads_missing() && occurrences.is_none_or(Vec::is_empty))
    })
}

struct Pending<'a> {
    context: Context,
    steps: Vec<Step>,
    action: Option<&'a Action>,
    schema: CommandSchema,
    checks: &'a [Check],
    route: Vec<String>,
}
struct Prepared<'a> {
    output: Output,
    resolved: Option<crate::Resolved>,
    pending: Result<Option<Pending<'a>>>,
    /// The exit code of a run that reports one without an error.
    status: Option<i32>,
}
pub(crate) fn os_text(value: &OsStr) -> Result<&str> {
    value
        .to_str()
        .ok_or_else(|| CliError::parse("INVALID_UTF8", "Text arguments must be valid UTF-8"))
}

#[cfg(test)]
mod tests {
    use super::Args;

    /// What `strip` must do: remove the first match until none is left.
    fn strip_one_at_a_time(args: &mut Args, token: &str) -> bool {
        let mut found = false;
        while let Some(index) = args.find(|candidate| candidate == token) {
            args.remove(index);
            found = true;
        }
        found
    }

    #[test]
    fn strip_leaves_owned_operands_and_tokens_after_the_separator() {
        let mut args = Args {
            tokens: ["--help", "--token", "--help", "x", "--help", "--", "--help"]
                .map(Into::into)
                .into(),
            owned: vec![false, false, true, false, false, false, false],
        };
        assert!(args.strip("--help"));
        assert_eq!(args.tokens, ["--token", "--help", "x", "--", "--help"]);
        assert_eq!(args.owned, [false, true, false, false, false]);
        assert!(!args.strip("--help"));
        assert_eq!(args.tokens.len(), 5);
        // Every short argument list agrees with removing one match at a time.
        let words = ["--help", "--", "x"];
        for length in 0..=5 {
            for mut code in 0..6_usize.pow(length) {
                let mut args = Args::default();
                for _ in 0..length {
                    args.tokens.push(words[code % 3].into());
                    args.owned.push(code / 3 % 2 == 1);
                    code /= 6;
                }
                let mut expected = args.clone();
                assert_eq!(
                    args.strip("--help"),
                    strip_one_at_a_time(&mut expected, "--help"),
                    "{expected:?}"
                );
                assert_eq!((args.tokens, args.owned), (expected.tokens, expected.owned));
            }
        }
    }
}
