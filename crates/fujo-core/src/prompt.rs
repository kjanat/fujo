use crate::CliError;
use crate::Result;
use serde::Serialize;
use serde_json::Value;
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::Mutex;

#[derive(Debug, Clone, Serialize)]
pub struct Choice {
    pub value: Value,
    pub label: String,
}
impl Choice {
    pub fn new(value: impl Into<Value>, label: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum PromptKind {
    Input,
    /// Hidden text. Whitespace is preserved and no default applies.
    Hidden,
    Confirm,
    Select,
    Multiselect,
}
/// What an empty text answer means.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum EmptyAnswer {
    /// No answer, so the prompt's validator does not run. An input falls
    /// through to its default. A question asked through a [`PromptSession`]
    /// yields `""`.
    Skip,
    /// The empty string is the answer.
    Accept,
    /// Ask again.
    Retry,
}
/// The number of submitted answers a prompt accepts before giving up.
pub const MAX_PROMPT_ATTEMPTS: usize = 10;
#[derive(Clone, Serialize)]
pub struct Prompt {
    pub kind: PromptKind,
    pub message: String,
    pub choices: Vec<Choice>,
    pub secret: bool,
    pub default: Option<Value>,
    /// Whether surrounding whitespace is removed from a text answer.
    pub trim: bool,
    /// Policy for an empty text answer. `Skip` for inputs and `Retry` for
    /// hidden prompts when unset. A [`PromptSession`] reads an unset policy on an
    /// input prompt as `Accept`.
    pub empty: Option<EmptyAnswer>,
    /// Fewest choices a multiselect accepts.
    pub min: Option<usize>,
    /// Most choices a multiselect accepts.
    pub max: Option<usize>,
    #[serde(skip)]
    validator: Option<PromptValidator>,
}
type PromptValidator = Arc<dyn Fn(&str) -> Result<()> + Send + Sync>;
impl std::fmt::Debug for Prompt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Prompt")
            .field("kind", &self.kind)
            .field("message", &self.message)
            .field("secret", &self.secret)
            .finish_non_exhaustive()
    }
}
/// How a submitted answer was read.
#[derive(Debug, Clone, PartialEq)]
pub enum Prepared {
    Value(Value),
    /// The answer counts as no answer.
    Skip,
    /// The answer was rejected with this message.
    Retry(String),
}
impl Prompt {
    pub fn input(message: impl Into<String>) -> Self {
        Self {
            kind: PromptKind::Input,
            message: message.into(),
            choices: vec![],
            secret: false,
            default: None,
            trim: true,
            empty: None,
            min: None,
            max: None,
            validator: None,
        }
    }
    /// A hidden text prompt. The answer keeps its whitespace, has no default,
    /// and marks the input it is attached to as sensitive. An empty answer
    /// asks again unless [`Prompt::empty`] says otherwise. Only an engine
    /// whose [`PromptEngine::supports_hidden`] is `true` is asked.
    ///
    /// ```
    /// use fujo_core::prompt::{Answer, Prompt, PromptSession, TestPrompter};
    /// use std::sync::Arc;
    /// let session = PromptSession::new(Some(Arc::new(TestPrompter::new([" s3cret ".into()]))));
    /// let token: String = session.ask(&Prompt::hidden("Token")).unwrap();
    /// assert_eq!(token, " s3cret ");
    /// ```
    pub fn hidden(message: impl Into<String>) -> Self {
        Self {
            kind: PromptKind::Hidden,
            secret: true,
            trim: false,
            ..Self::input(message)
        }
    }
    pub fn confirm(message: impl Into<String>) -> Self {
        Self {
            kind: PromptKind::Confirm,
            ..Self::input(message)
        }
    }
    pub fn select(message: impl Into<String>, choices: impl IntoIterator<Item = Choice>) -> Self {
        Self {
            kind: PromptKind::Select,
            choices: choices.into_iter().collect(),
            ..Self::input(message)
        }
    }
    pub fn multiselect(
        message: impl Into<String>,
        choices: impl IntoIterator<Item = Choice>,
    ) -> Self {
        Self {
            kind: PromptKind::Multiselect,
            choices: choices.into_iter().collect(),
            ..Self::input(message)
        }
    }
    /// Mark the answer as a secret. The input the prompt is attached to
    /// becomes sensitive, so its value is redacted in framework output.
    pub fn secret(mut self) -> Self {
        self.secret = true;
        self
    }
    pub fn default(mut self, value: impl Into<Value>) -> Self {
        self.default = Some(value.into());
        self
    }
    /// Keep or remove surrounding whitespace of a text answer.
    pub fn trim(mut self, trim: bool) -> Self {
        self.trim = trim;
        self
    }
    /// Choose what an empty text answer means.
    pub fn empty(mut self, policy: EmptyAnswer) -> Self {
        self.empty = Some(policy);
        self
    }
    /// Require at least this many choices from a multiselect.
    pub fn min(mut self, min: usize) -> Self {
        self.min = Some(min);
        self
    }
    /// Accept at most this many choices from a multiselect.
    pub fn max(mut self, max: usize) -> Self {
        self.max = Some(max);
        self
    }
    /// Check each text answer. A rejection's message is shown before the
    /// prompt asks again, except on a hidden or secret prompt, which shows
    /// a generic message so the answer is never repeated.
    pub fn validate(
        mut self,
        validate: impl Fn(&str) -> Result<()> + Send + Sync + 'static,
    ) -> Self {
        self.validator = Some(Arc::new(validate));
        self
    }
    fn text(&self) -> bool {
        matches!(self.kind, PromptKind::Input | PromptKind::Hidden)
    }
    /// Whether the answer is a secret.
    fn is_hidden(&self) -> bool {
        self.secret || self.kind == PromptKind::Hidden
    }
    /// Whether an input prompt's answer is one of its choices. An input prompt
    /// without choices takes any answer, and other kinds check their own.
    pub(crate) fn offers(&self, answer: &Value) -> bool {
        self.kind != PromptKind::Input
            || self.choices.is_empty()
            || self.choices.iter().any(|choice| {
                choice.value == *answer
                    || (!answer.is_string() && choice.value.as_str() == Some(&answer.to_string()))
            })
    }
    /// The message for an answer that is not one of the choices.
    pub(crate) fn off_list(&self) -> String {
        let values: Vec<String> = self
            .choices
            .iter()
            .map(|choice| match &choice.value {
                Value::String(value) => value.clone(),
                other => other.to_string(),
            })
            .collect();
        format!("Please enter one of: {}.", values.join(", "))
    }
    pub(crate) fn has_validator(&self) -> bool {
        self.validator.is_some()
    }
    pub fn validate_definition(&self) -> Result<()> {
        let valid = self.default.as_ref().is_none_or(|value| match self.kind {
            PromptKind::Input => value.is_string(),
            PromptKind::Confirm => value.is_boolean(),
            _ => false,
        });
        if !valid
            || (self.validator.is_some() && !self.text())
            || (self.empty.is_some() && !self.text())
            || ((self.min.is_some() || self.max.is_some()) && self.kind != PromptKind::Multiselect)
            || self.min.zip(self.max).is_some_and(|(min, max)| min > max)
            || (self.kind == PromptKind::Hidden && self.empty == Some(EmptyAnswer::Skip))
        {
            return Err(CliError::new(
                "INVALID_SCHEMA",
                "Prompt default, validator, or policy is incompatible with its kind",
            ));
        }
        Ok(())
    }
    /// Read one submitted answer under the prompt's trimming, empty-answer,
    /// validation, and choice rules.
    pub fn prepare(&self, answer: Value) -> Prepared {
        match self.kind {
            PromptKind::Input | PromptKind::Hidden => {
                let Some(text) = answer.as_str() else {
                    return Prepared::Retry("Please enter text.".into());
                };
                let text = if self.kind == PromptKind::Input && self.trim {
                    text.trim()
                } else {
                    text
                };
                if text.is_empty() {
                    if self.kind == PromptKind::Input
                        && let Some(default) = &self.default
                    {
                        return Prepared::Value(default.clone());
                    }
                    let fallback = if self.kind == PromptKind::Hidden {
                        EmptyAnswer::Retry
                    } else {
                        EmptyAnswer::Skip
                    };
                    match self.empty.unwrap_or(fallback) {
                        EmptyAnswer::Retry => {
                            return Prepared::Retry("Please enter a value.".into());
                        }
                        EmptyAnswer::Skip => return Prepared::Skip,
                        EmptyAnswer::Accept => {}
                    }
                }
                let typed = Value::String(text.to_owned());
                if !self.offers(&typed) {
                    return Prepared::Retry(self.off_list());
                }
                if let Some(validate) = &self.validator
                    && let Err(error) = validate(text)
                {
                    // The validator's words may quote the answer, and a
                    // rejection is shown to whoever is at the terminal.
                    return Prepared::Retry(if self.is_hidden() {
                        "Please enter a valid value.".into()
                    } else {
                        error.message
                    });
                }
                Prepared::Value(typed)
            }
            PromptKind::Confirm => match &answer {
                Value::Bool(_) => Prepared::Value(answer),
                Value::String(text) if text.trim().is_empty() => {
                    Prepared::Value(self.default.clone().unwrap_or(Value::Bool(true)))
                }
                _ => Prepared::Retry("Please answer yes or no.".into()),
            },
            PromptKind::Select => {
                if self.choices.is_empty() || self.choices.iter().any(|c| c.value == answer) {
                    Prepared::Value(answer)
                } else {
                    Prepared::Retry("Please select an available choice.".into())
                }
            }
            PromptKind::Multiselect => {
                let values = match answer {
                    Value::Array(values) => values,
                    Value::String(text) if text.trim().is_empty() => vec![],
                    other => vec![other],
                };
                if !self.choices.is_empty()
                    && values
                        .iter()
                        .any(|v| !self.choices.iter().any(|choice| choice.value == *v))
                {
                    return Prepared::Retry("Please select available choices.".into());
                }
                let mut selected: Vec<Value> = vec![];
                for value in values {
                    if !selected.contains(&value) {
                        selected.push(value);
                    }
                }
                if let Some(min) = self.min.filter(|min| selected.len() < *min) {
                    return Prepared::Retry(format!("Please select at least {min}."));
                }
                if let Some(max) = self.max.filter(|max| selected.len() > *max) {
                    return Prepared::Retry(format!("Please select at most {max}."));
                }
                Prepared::Value(Value::Array(selected))
            }
        }
    }
    /// Read an answer, reporting a rejected one as a validation error.
    pub fn normalize_answer(&self, answer: Option<Value>) -> Result<Option<Value>> {
        self.validate_definition()?;
        let Some(answer) = answer else {
            return Ok(None);
        };
        match self.prepare(answer) {
            Prepared::Value(value) => Ok(Some(value)),
            Prepared::Skip => Ok(None),
            Prepared::Retry(message) => Err(CliError::validation("CONSTRAINT_VIOLATED", message)),
        }
    }
}
pub trait PromptEngine: Send + Sync {
    fn prompt(&self, prompt: &Prompt) -> Result<Option<Value>>;
    fn retry(&self, _error: &CliError) -> bool {
        false
    }
    /// Whether the engine can read an answer without echoing it.
    ///
    /// `false` unless the engine says otherwise, so an engine written for
    /// visible text is never handed a [`Prompt::hidden`]. That prompt fails
    /// with `PROMPT_UNSUPPORTED` instead.
    fn supports_hidden(&self) -> bool {
        false
    }
}
/// The outcome of presenting one prompt until it is answered or given up.
#[derive(Debug, Clone, PartialEq)]
pub enum Asked {
    Value(Value),
    /// The user gave no answer.
    Unanswered,
    /// An answer was rejected and the engine would not ask again.
    Invalid,
    /// [`MAX_PROMPT_ATTEMPTS`] answers were rejected.
    Exhausted,
}
pub fn cancelled() -> CliError {
    CliError::new("PROMPT_CANCELLED", "Prompt cancelled").exit_code(130)
}
pub fn invalid() -> CliError {
    CliError::new("PROMPT_INVALID", "Too many invalid prompt answers").exit_code(2)
}
/// Present a prompt, asking again after a rejected answer for as long as the
/// engine agrees, up to [`MAX_PROMPT_ATTEMPTS`] submitted answers.
pub fn present(engine: &dyn PromptEngine, prompt: &Prompt) -> Result<Asked> {
    present_with(engine, prompt, |answer| prompt.prepare(answer))
}
/// [`present`] with the caller's own reading of each submitted answer.
pub(crate) fn present_with(
    engine: &dyn PromptEngine,
    prompt: &Prompt,
    prepare: impl Fn(Value) -> Prepared,
) -> Result<Asked> {
    prompt.validate_definition()?;
    if prompt.kind == PromptKind::Hidden && !engine.supports_hidden() {
        return Err(
            CliError::new("PROMPT_UNSUPPORTED", "Hidden input is unavailable")
                .suggest("Use a prompt engine with hidden-input support"),
        );
    }
    for _ in 0..MAX_PROMPT_ATTEMPTS {
        let rejected = match engine.prompt(prompt) {
            Ok(None) => return Ok(Asked::Unanswered),
            Ok(Some(answer)) => match prepare(answer) {
                Prepared::Value(value) => return Ok(Asked::Value(value)),
                Prepared::Skip => return Ok(Asked::Unanswered),
                Prepared::Retry(message) => CliError::validation("CONSTRAINT_VIOLATED", message),
            },
            Err(error)
                if error.name == crate::error::ErrorKind::Validation && engine.retry(&error) =>
            {
                continue;
            }
            Err(error) => return Err(error),
        };
        if !engine.retry(&rejected) {
            return Ok(Asked::Invalid);
        }
    }
    Ok(Asked::Exhausted)
}
/// Questions asked outside input resolution, one at a time.
///
/// Actions, derives, and middleware reach a session through their context.
/// Answers do not change resolved inputs or their sources. A session shares
/// its engine, and so its scripted answers, with schema prompts.
///
/// ```
/// use fujo_core::prompt::{Choice, Prompt, PromptSession, TestPrompter};
/// use std::sync::Arc;
/// let engine = Arc::new(TestPrompter::new(["eu".into(), true.into()]));
/// let session = PromptSession::new(Some(engine));
/// let region: String = session
///     .ask(&Prompt::select("Region", [Choice::new("eu", "Europe"), Choice::new("us", "US")]))
///     .unwrap();
/// let proceed: bool = session.ask(&Prompt::confirm("Deploy?")).unwrap();
/// assert_eq!((region.as_str(), proceed), ("eu", true));
/// assert_eq!(PromptSession::new(None).ask::<String>(&Prompt::input("Name")).unwrap_err().code,
///     "PROMPT_UNAVAILABLE");
/// ```
#[derive(Clone, Default)]
pub struct PromptSession {
    engine: Option<Arc<dyn PromptEngine>>,
    active: Arc<std::sync::atomic::AtomicBool>,
}
impl std::fmt::Debug for PromptSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PromptSession")
            .field("available", &self.engine.is_some())
            .finish()
    }
}
impl PromptSession {
    pub fn new(engine: Option<Arc<dyn PromptEngine>>) -> Self {
        Self {
            engine,
            active: Default::default(),
        }
    }
    /// Whether a prompt engine is attached.
    pub fn available(&self) -> bool {
        self.engine.is_some()
    }
    /// Ask one question and return its answer as JSON.
    ///
    /// An empty answer to an input prompt without a default is the empty
    /// string. The prompt's validator checks it unless the policy is
    /// [`EmptyAnswer::Skip`], and [`EmptyAnswer::Retry`] asks again.
    ///
    /// Fails with `PROMPT_UNAVAILABLE` without an engine, `PROMPT_BUSY` while
    /// another question is active, `PROMPT_CANCELLED` (exit code 130) when the
    /// engine returns no answer, and `PROMPT_INVALID` (exit code 2) when an answer
    /// is rejected and the engine stops asking, at the latest after
    /// [`MAX_PROMPT_ATTEMPTS`] rejected answers. The error is the same whether
    /// the engine or the prompt rejected the answer.
    pub fn ask_value(&self, prompt: &Prompt) -> Result<Value> {
        use std::sync::atomic::Ordering;
        let Some(engine) = &self.engine else {
            return Err(
                CliError::new("PROMPT_UNAVAILABLE", "Interactive input is unavailable").suggest(
                    "Supply input through command arguments, environment, or config, or run in an interactive terminal",
                ),
            );
        };
        if self.active.swap(true, Ordering::SeqCst) {
            return Err(CliError::new(
                "PROMPT_BUSY",
                "A prompt is already active in this session",
            ));
        }
        struct Release<'a>(&'a std::sync::atomic::AtomicBool);
        impl Drop for Release<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::SeqCst);
            }
        }
        let _release = Release(&self.active);
        // A question has no input default to fall through to, so an empty
        // answer that would be skipped is the empty string itself.
        let mut question = prompt.clone();
        if question.kind == PromptKind::Input && question.empty.is_none() {
            question.empty = Some(EmptyAnswer::Accept);
        }
        // An explicit skip yields it too. Only the engine can give no answer.
        let prepare = |answer| match question.prepare(answer) {
            Prepared::Skip => Prepared::Value(Value::String(String::new())),
            prepared => prepared,
        };
        match present_with(engine.as_ref(), &question, prepare) {
            Ok(Asked::Value(value)) => Ok(value),
            Ok(Asked::Unanswered) => Err(cancelled()),
            Ok(Asked::Invalid | Asked::Exhausted) => Err(invalid()),
            // An engine that checks answers itself reports a rejected one as a
            // validation error, which is the outcome above by another route.
            Err(error) if error.name == crate::error::ErrorKind::Validation => Err(invalid()),
            Err(error) => Err(error),
        }
    }
    /// Ask one question and decode its answer: `String` for text, `bool` for
    /// a confirmation, the choice value for a select, and a `Vec` for a
    /// multiselect.
    ///
    /// An answer of another type fails with `PROMPT_TYPE_MISMATCH`. The
    /// message never quotes the answer to a secret or hidden prompt.
    pub fn ask<T: serde::de::DeserializeOwned>(&self, prompt: &Prompt) -> Result<T> {
        serde_json::from_value(self.ask_value(prompt)?).map_err(|error| {
            // Serde's message quotes the value it rejected.
            let detail = if prompt.secret || prompt.kind == PromptKind::Hidden {
                String::new()
            } else {
                format!(": {error}")
            };
            CliError::new(
                "PROMPT_TYPE_MISMATCH",
                format!(
                    "The answer to '{}' has an unexpected type{detail}",
                    prompt.message
                ),
            )
        })
    }
}
#[derive(Debug, Clone)]
pub enum Answer {
    Value(Value),
    Skip,
    Cancel,
}
impl<T: Into<Value>> From<T> for Answer {
    fn from(value: T) -> Self {
        Self::Value(value.into())
    }
}
#[derive(Debug, Default)]
pub struct TestPrompter {
    answers: Mutex<VecDeque<Answer>>,
    prompts: Mutex<Vec<Prompt>>,
}
impl TestPrompter {
    pub fn new(answers: impl IntoIterator<Item = Answer>) -> Self {
        Self {
            answers: Mutex::new(answers.into_iter().collect()),
            prompts: Mutex::new(vec![]),
        }
    }
    pub fn prompts(&self) -> Vec<Prompt> {
        self.prompts.lock().expect("prompt lock").clone()
    }
}
impl PromptEngine for TestPrompter {
    fn prompt(&self, prompt: &Prompt) -> Result<Option<Value>> {
        self.prompts
            .lock()
            .expect("prompt lock")
            .push(prompt.clone());
        match self.answers.lock().expect("answer lock").pop_front() {
            Some(Answer::Value(value)) => Ok(Some(value)),
            Some(Answer::Skip) => Ok(None),
            Some(Answer::Cancel) => Err(cancelled()),
            None => Err(CliError::new(
                "MISSING_PROMPT_ANSWER",
                "No prompt answer supplied",
            )),
        }
    }
    fn retry(&self, _error: &CliError) -> bool {
        !self.answers.lock().expect("answer lock").is_empty()
    }
    /// Scripted answers are never displayed.
    fn supports_hidden(&self) -> bool {
        true
    }
}
