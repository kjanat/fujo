use crate::CliError;
use crate::Output;
use crate::Result;
use crate::config::ConfigReader;
use crate::output::ActivityEvent;
use crate::output::OutputOptions;
use crate::parse::ParseOptions;
use crate::resolve::FileSystem;
use crate::resolve::ResolveOptions;
use crate::resolve::Resolved;
use crate::schema::PathType;
use std::io::IsTerminal;
use std::io::Read;
use std::io::{self};
use std::path::Path;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

#[derive(Clone, Default)]
#[non_exhaustive]
pub struct RunOptions {
    pub resolve: ResolveOptions,
    pub output: OutputOptions,
    pub parse: ParseOptions,
    pub help: crate::help::HelpOptions,
    pub channel: Option<Output>,
    /// Force color on or off. When unset, a non-empty `NO_COLOR` disables
    /// color, `FORCE_COLOR` enables it unless it is `0`, and otherwise color
    /// follows the terminal outside JSON mode. Both variables are read from
    /// the injected environment first.
    pub color: Option<bool>,
}
impl std::fmt::Debug for RunOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RunOptions")
            .field("output", &self.output)
            .field("parse", &self.parse)
            .field("help", &self.help)
            .field("channel", &self.channel)
            .finish_non_exhaustive()
    }
}
#[derive(Debug, Clone)]
pub struct RunResult {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
    pub error: Option<CliError>,
    pub resolved: Option<Resolved>,
    pub activities: Vec<ActivityEvent>,
    pub skipped_checks: Vec<crate::resolve::SkippedCheck>,
}
impl RunResult {
    pub fn success(&self) -> bool {
        self.exit_code == 0 && self.error.is_none()
    }
    pub fn exit_code(&self) -> ExitCode {
        ExitCode::from(u8::try_from(self.exit_code).unwrap_or(1))
    }
    pub fn into_result(self) -> Result<Self> {
        match self.error {
            Some(error) => Err(error),
            None => Ok(self),
        }
    }
}
pub trait Runtime: Send + Sync {
    fn env(&self, name: &str) -> Option<String>;
    fn stdin_is_tty(&self) -> bool;
    fn stdout_is_tty(&self) -> bool;
    fn stderr_is_tty(&self) -> bool {
        self.stdout_is_tty()
    }
    fn read_stdin(&self) -> Result<String>;
    fn cwd(&self) -> Result<PathBuf>;
    fn reader(&self) -> &dyn ConfigReader;
    fn filesystem(&self) -> Arc<dyn FileSystem>;
    fn output(&self, options: OutputOptions) -> Output;
    /// The terminal's dimensions, when they are known.
    fn terminal_size(&self) -> Option<crate::output::TerminalSize> {
        None
    }
    /// Every environment variable, for completion callbacks.
    fn env_vars(&self) -> std::collections::BTreeMap<String, String> {
        std::collections::BTreeMap::new()
    }
    fn config_directories(&self) -> crate::config::ConfigDirectories {
        let platform = if cfg!(target_os = "windows") {
            crate::config::Platform::Windows
        } else if cfg!(target_os = "macos") {
            crate::config::Platform::MacOs
        } else if cfg!(target_os = "linux") {
            crate::config::Platform::Linux
        } else {
            crate::config::Platform::Other
        };
        crate::config::config_directories(platform, |name| self.env(name))
    }
}
#[derive(Debug, Default)]
pub struct NativeRuntime;
impl FileSystem for NativeRuntime {
    fn stat(&self, path: &Path) -> Result<Option<PathType>> {
        match std::fs::metadata(path) {
            Ok(meta) if meta.is_file() => Ok(Some(PathType::File)),
            Ok(meta) if meta.is_dir() => Ok(Some(PathType::Directory)),
            Ok(_) => Err(CliError::new(
                "UNSUPPORTED_PATH_TYPE",
                "Path is neither a file nor a directory",
            )),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }
    fn mkdir(&self, path: &Path) -> Result<()> {
        std::fs::create_dir_all(path).map_err(Into::into)
    }
}
impl ConfigReader for NativeRuntime {
    fn read(&self, path: &Path) -> Result<Option<String>> {
        match std::fs::read_to_string(path) {
            Ok(text) => Ok(Some(text)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }
}
impl Runtime for NativeRuntime {
    fn env(&self, name: &str) -> Option<String> {
        std::env::var(name).ok()
    }
    fn stdin_is_tty(&self) -> bool {
        io::stdin().is_terminal()
    }
    fn stdout_is_tty(&self) -> bool {
        io::stdout().is_terminal()
    }
    fn stderr_is_tty(&self) -> bool {
        io::stderr().is_terminal()
    }
    fn read_stdin(&self) -> Result<String> {
        let mut input = String::new();
        io::stdin().read_to_string(&mut input)?;
        Ok(input)
    }
    fn cwd(&self) -> Result<PathBuf> {
        std::env::current_dir().map_err(Into::into)
    }
    fn reader(&self) -> &dyn ConfigReader {
        self
    }
    fn filesystem(&self) -> Arc<dyn FileSystem> {
        Arc::new(Self)
    }
    fn output(&self, options: OutputOptions) -> Output {
        Output::with_writers(io::stdout(), io::stderr(), options)
    }
    fn terminal_size(&self) -> Option<crate::output::TerminalSize> {
        native_terminal_size(|name| self.env(name))
    }
    fn env_vars(&self) -> std::collections::BTreeMap<String, String> {
        std::env::vars_os()
            .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
            .collect()
    }
}
/// The size the operating system reports for the terminal, falling back to
/// the `COLUMNS` and `LINES` variables.
fn native_terminal_size(
    env: impl Fn(&str) -> Option<String>,
) -> Option<crate::output::TerminalSize> {
    #[cfg(feature = "terminal-activity")]
    if let Some((terminal_size::Width(columns), terminal_size::Height(rows))) =
        terminal_size::terminal_size()
    {
        return Some(crate::output::TerminalSize { columns, rows });
    }
    let read = |name: &str| env(name)?.trim().parse::<u16>().ok().filter(|n| *n > 0);
    Some(crate::output::TerminalSize {
        columns: read("COLUMNS")?,
        rows: read("LINES")?,
    })
}
