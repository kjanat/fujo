use crate::CliError;
use crate::Output;
use crate::Result;
use crate::parse::ParseContext;
use crate::prompt::Prompt;
use crate::prompt::PromptSession;
use crate::resolve::InputSources;
use crate::resolve::Resolved;
use crate::schema::ArgMarker;
use crate::schema::FlagMarker;
use crate::schema::Input;
use crate::schema::InputRef;
use crate::schema::Presence;
use crate::typed::ActionInfo;
use crate::typed::FlagSet;
use crate::typed::Pipeline;
use crate::typed::StageInfo;
use crate::typed::StageKind;
pub use fujo_core::command::CommandSchema;
pub use fujo_core::command::Constraint;
pub use fujo_core::command::ConstraintKind;
pub use fujo_core::command::Example;
pub use fujo_core::command::HelpTopic;
use serde::Serialize;
use std::any::Any;
use std::any::TypeId;
use std::any::type_name_of_val;
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Debug, Clone, Default, Serialize)]
pub struct Meta {
    pub name: String,
    pub version: Option<String>,
    pub command: String,
}

/// A problem found by a command-level check, optionally tied to one input.
///
/// ```
/// use fujo::{command::Issue, flag};
/// let from = flag::parse::<u32>("from");
/// let issue = Issue::at(&from, "must not exceed --to");
/// assert_eq!(issue.to_string(), "--from: must not exceed --to");
/// assert_eq!(Issue::new("pick a range").to_string(), "pick a range");
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Issue {
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input: Option<InputRef>,
}
impl Issue {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            input: None,
        }
    }
    /// An issue about one input. Its label prefixes the message.
    pub fn at(input: impl Into<InputRef>, message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            input: Some(input.into()),
        }
    }
}
impl std::fmt::Display for Issue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.input {
            Some(input) => write!(f, "{}: {}", input.label(), self.message),
            None => f.write_str(&self.message),
        }
    }
}
pub(crate) type Check = Arc<dyn Fn(&Resolved) -> Result<Vec<Issue>> + Send + Sync>;
/// Run a command's constraints, then its checks, against resolved inputs.
pub(crate) fn enforce(schema: &CommandSchema, checks: &[Check], inputs: &Resolved) -> Result<()> {
    crate::resolve::check_constraints(schema, inputs)?;
    let mut issues = vec![];
    for check in checks {
        issues.extend(check(inputs)?);
    }
    if issues.is_empty() {
        return Ok(());
    }
    let message = issues
        .iter()
        .map(Issue::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    Err(CliError::new("COMMAND_VALIDATION_FAILED", message)
        .details(serde_json::json!({ "issues": issues })))
}

/// Resolved inputs, application state, output, and invocation metadata.
pub struct Context {
    pub inputs: Resolved,
    pub out: Output,
    pub meta: Meta,
    /// Flag spellings as typed and metadata from argv transforms.
    pub parse: ParseContext,
    /// Questions asked outside input resolution.
    pub prompts: PromptSession,
    state: HashMap<TypeId, Box<dyn Any + Send + Sync>>,
}
impl Context {
    pub(crate) fn new(inputs: Resolved, out: Output, meta: Meta) -> Self {
        Self {
            inputs,
            out,
            meta,
            parse: ParseContext::default(),
            prompts: PromptSession::default(),
            state: HashMap::new(),
        }
    }
    /// Ask a question now and decode its answer. The answer does not change
    /// resolved inputs or their sources.
    ///
    /// ```
    /// use fujo::prompt::{Prompt, TestPrompter};
    /// use fujo::{Cli, Command, RunOptions};
    /// use std::sync::Arc;
    /// let login = Command::new("login").action(|ctx| {
    ///     let code: String = ctx.ask(&Prompt::input("One-time code"))?;
    ///     ctx.out.log(format!("code {code}"));
    ///     Ok(())
    /// });
    /// let mut options = RunOptions::default();
    /// options.resolve.prompter = Some(Arc::new(TestPrompter::new(["123456".into()])));
    /// let result = Cli::new("auth").default(login).execute([] as [&str; 0], options);
    /// assert_eq!(result.stdout, "code 123456\n");
    /// ```
    pub fn ask<T: serde::de::DeserializeOwned>(&self, prompt: &Prompt) -> Result<T> {
        self.prompts.ask(prompt)
    }
    pub fn get<T: Clone + Send + Sync + 'static, P: Presence<T>, S>(
        &self,
        input: &Input<T, P, S>,
    ) -> Result<P::Output> {
        self.inputs.get(input)
    }
    pub fn get_ref<T: 'static, P: Presence<T>, S>(
        &self,
        input: &Input<T, P, S>,
    ) -> Result<P::Ref<'_>> {
        self.inputs.get_ref(input)
    }
    pub fn sources(&self) -> &InputSources {
        &self.inputs.sources
    }
    pub fn insert<T: Send + Sync + 'static>(&mut self, value: T) {
        self.state.insert(TypeId::of::<T>(), Box::new(value));
    }
    pub fn state<T: Send + Sync + 'static>(&self) -> Result<&T> {
        self.state
            .get(&TypeId::of::<T>())
            .and_then(|v| v.downcast_ref())
            .ok_or_else(|| {
                CliError::new(
                    "MISSING_CONTEXT",
                    format!("Context does not contain {}", std::any::type_name::<T>()),
                )
            })
    }
}
fn async_step(
    middleware: impl for<'a> AsyncFn(&'a mut Context, AsyncNext<'a>) -> Result<()>
    + Send
    + Sync
    + 'static,
) -> Step {
    Step::Async(Arc::new(middleware))
}
pub(crate) type SyncAction = Arc<dyn Fn(&mut Context) -> Result<()> + Send + Sync>;
pub(crate) type Middleware =
    Arc<dyn for<'a> Fn(&mut Context, Next<'a>) -> Result<()> + Send + Sync>;

pub(crate) use crate::execution::Action;
pub use crate::execution::AsyncNext;
pub(crate) use crate::execution::Step;

/// Call `run` to execute the remaining steps once. Drop it to skip the action.
pub struct Next<'a> {
    pub(crate) steps: &'a [Step],
    pub(crate) action: Option<&'a Action>,
}
impl Next<'_> {
    pub fn run(self, ctx: &mut Context) -> Result<()> {
        if let Some((first, rest)) = self.steps.split_first() {
            let next = Next {
                steps: rest,
                action: self.action,
            };
            match first {
                Step::Middleware(middleware) => middleware(ctx, next),
                Step::Derive(derive) => {
                    derive(ctx)?;
                    next.run(ctx)
                }
                Step::Async(_) => Err(crate::execution::async_required()),
            }
        } else if let Some(action) = self.action {
            match action {
                Action::Sync(action) => action(ctx),
                Action::Async(_) => Err(crate::execution::async_required()),
            }
        } else {
            Err(CliError::new("NO_ACTION", "Command has no action"))
        }
    }
}

#[derive(Clone)]
pub struct Command {
    pub(crate) schema: CommandSchema,
    pub(crate) children: Vec<Command>,
    pub(crate) steps: Vec<Step>,
    pub(crate) stages: Vec<StageInfo>,
    pub(crate) typed: Vec<StageInfo>,
    pub(crate) action_info: Option<ActionInfo>,
    pub(crate) action: Option<Action>,
    pub(crate) interactive: Option<crate::resolve::Interactive>,
    pub(crate) checks: Vec<Check>,
}
impl std::fmt::Debug for Command {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Command")
            .field("schema", &self.schema)
            .finish_non_exhaustive()
    }
}
pub fn command(name: &str) -> Command {
    Command {
        schema: CommandSchema {
            name: name.into(),
            description: String::new(),
            aliases: vec![],
            hidden: false,
            flags: vec![],
            args: vec![],
            commands: vec![],
            examples: vec![],
            details: None,
            constraints: vec![],
            help_topics: vec![],
        },
        children: vec![],
        steps: vec![],
        stages: vec![],
        typed: vec![],
        action_info: None,
        action: None,
        interactive: None,
        checks: vec![],
    }
}
pub fn group(name: &str) -> Command {
    command(name)
}
impl Command {
    pub fn new(name: impl AsRef<str>) -> Self {
        command(name.as_ref())
    }
    pub fn schema(&self) -> &CommandSchema {
        &self.schema
    }
    /// Dynamic steps, then typed stages, in execution order.
    pub fn stages(&self) -> Vec<StageInfo> {
        let mut stages = self.stages.clone();
        stages.extend(self.typed.iter().cloned());
        stages
    }
    pub fn action_info(&self) -> Option<ActionInfo> {
        self.action_info
    }
    pub fn describe(mut self, description: impl Into<String>) -> Self {
        self.schema.description = description.into();
        self
    }
    pub fn description(self, description: impl Into<String>) -> Self {
        self.describe(description)
    }
    /// A longer explanation shown in this command's own help, below the
    /// description. Parent command listings show only the description. Line
    /// breaks are kept and each line is wrapped.
    pub fn details(mut self, details: impl Into<String>) -> Self {
        self.schema.details = Some(details.into());
        self
    }
    /// Relate this command's inputs: `conflicts`, `requires`, `exactly_one`,
    /// `at_most_one`, or `all_or_none`. Values from the command line, stdin,
    /// environment, config, or prompts count as supplied. Defaults do not,
    /// and a boolean flag counts only when it resolves to `true`:
    /// `--plain=false` supplies nothing. The rule runs before any stage or
    /// action, appears in help and definition documents, and hides
    /// conflicting flags from completions.
    ///
    /// ```
    /// use fujo::command::Constraint;
    /// use fujo::{Cli, Command, flag};
    /// let file = flag::string("file");
    /// let url = flag::string("url");
    /// let fetch = Command::new("fetch")
    ///     .constrain(Constraint::exactly_one((&file, &url)))
    ///     .inputs((file, url))
    ///     .action(|_, _, ()| Ok(()));
    /// let app = Cli::new("fetch").default(fetch);
    /// let error = app.execute(["--file", "a", "--url", "b"], Default::default()).error.unwrap();
    /// assert_eq!(error.code, "EXACTLY_ONE_REQUIRED");
    /// assert_eq!(error.message, "Supply exactly one of --file, --url");
    /// ```
    pub fn constrain(mut self, constraint: Constraint) -> Self {
        self.schema.constraints.push(constraint);
        self
    }
    /// Check resolved inputs as a whole before any stage or action runs.
    /// Returned issues fail the command with `COMMAND_VALIDATION_FAILED`.
    pub fn check(
        mut self,
        check: impl Fn(&Resolved) -> Vec<Issue> + Send + Sync + 'static,
    ) -> Self {
        self.checks.push(Arc::new(move |inputs| Ok(check(inputs))));
        self
    }
    /// Show one flag group, including its advanced flags, with `--help=<name>`.
    pub fn help_topic(mut self, name: impl Into<String>, group: impl Into<String>) -> Self {
        self.schema.help_topics.push(HelpTopic {
            name: name.into(),
            group: group.into(),
        });
        self
    }
    pub fn alias(mut self, alias: impl Into<String>) -> Self {
        self.schema.aliases.push(alias.into());
        self
    }
    pub fn hidden(mut self) -> Self {
        self.schema.hidden = true;
        self
    }
    pub fn flag<T: 'static, P: 'static>(mut self, flag: Input<T, P, FlagMarker>) -> Self {
        self.schema.flags.push(flag.typed_schema());
        self
    }
    pub fn arg<T: 'static, P: 'static>(mut self, arg: Input<T, P, ArgMarker>) -> Self {
        self.schema.args.push(arg.typed_schema());
        self
    }
    pub fn command(mut self, command: Command) -> Self {
        self.schema.commands.push(command.schema.clone());
        self.children.push(command);
        self
    }
    pub fn example(mut self, command: impl Into<String>, description: impl Into<String>) -> Self {
        self.schema.examples.push(Example {
            command: command.into(),
            description: description.into(),
        });
        self
    }
    pub fn action(
        mut self,
        action: impl Fn(&mut Context) -> Result<()> + Send + Sync + 'static,
    ) -> Self {
        self.typed.clear();
        self.action_info = Some(ActionInfo {
            handler: type_name_of_val(&action),
            asynchronous: false,
        });
        self.action = Some(Action::Sync(Arc::new(action)));
        self
    }
    pub fn action_async(
        mut self,
        action: impl for<'a> AsyncFn(&'a mut Context) -> Result<()> + Send + Sync + 'static,
    ) -> Self {
        self.typed.clear();
        self.action_info = Some(ActionInfo {
            handler: type_name_of_val(&action),
            asynchronous: true,
        });
        self.action = Some(Action::Async(Arc::new(action)));
        self
    }
    /// Run a pipeline once before this command or any child. Stages can read its
    /// state with `shared`. Child commands inherit the pipeline's flags.
    pub fn share<G: FlagSet, S: Send + 'static, M>(mut self, pipeline: &Pipeline<G, S, M>) -> Self {
        self.declare(pipeline.declared());
        for flag in &mut self.schema.flags {
            if pipeline
                .declared()
                .iter()
                .any(|input| input.name == flag.name)
            {
                *flag = flag.clone().propagated();
            }
        }
        self.stages.extend(pipeline.stages());
        self.steps.push(pipeline.step());
        self
    }
    pub fn interactive(
        mut self,
        interactive: impl Fn(
            &Resolved,
        ) -> Result<
            std::collections::BTreeMap<String, Option<crate::prompt::Prompt>>,
        > + Send
        + Sync
        + 'static,
    ) -> Self {
        self.interactive = Some(Arc::new(interactive));
        self
    }
    pub fn middleware(
        mut self,
        middleware: impl for<'a> Fn(&mut Context, Next<'a>) -> Result<()> + Send + Sync + 'static,
    ) -> Self {
        self.stages.push(StageInfo::new(
            StageKind::Middleware,
            type_name_of_val(&middleware),
            false,
        ));
        self.steps.push(Step::Middleware(Arc::new(middleware)));
        self
    }
    pub fn middleware_async(
        mut self,
        middleware: impl for<'a> AsyncFn(&'a mut Context, AsyncNext<'a>) -> Result<()>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        self.stages.push(StageInfo::new(
            StageKind::Middleware,
            type_name_of_val(&middleware),
            true,
        ));
        self.steps.push(Step::Async(Arc::new(middleware)));
        self
    }
    pub fn derive<T: Send + Sync + 'static>(
        mut self,
        derive: impl Fn(&Context) -> Result<T> + Send + Sync + 'static,
    ) -> Self {
        self.stages.push(StageInfo::new(
            StageKind::Derive,
            type_name_of_val(&derive),
            false,
        ));
        self.steps.push(Step::Derive(Arc::new(move |ctx| {
            let value = derive(ctx)?;
            ctx.insert(value);
            Ok(())
        })));
        self
    }
    pub fn derive_async<T: Send + Sync + 'static>(
        mut self,
        derive: impl for<'a> AsyncFn(&'a Context) -> Result<T> + Send + Sync + 'static,
    ) -> Self {
        self.stages.push(StageInfo::new(
            StageKind::Derive,
            type_name_of_val(&derive),
            true,
        ));
        self.steps.push(async_step(async move |ctx, next| {
            let value = derive(&*ctx).await?;
            ctx.insert(value);
            next.run(ctx).await
        }));
        self
    }
    pub fn validate(&self) -> Result<()> {
        self.schema.validate()
    }
}
