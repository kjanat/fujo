use fujo::Cli;
use fujo::Command;
use fujo::Result;
use fujo::arg;
use fujo::command::Constraint;
use fujo::command::Issue;
use fujo::flag;
use fujo::help::HelpOptions;
use fujo::prompt::Prompt;
use fujo::schema::CompletionRequest;
use fujo::schema::IndexedEnv;
use fujo::value;
use std::process::ExitCode;

/// Branch names for `repo switch <TAB>`.
///
/// A real tool would ask its repository. The example reads a variable so
/// that its completions are the same on every machine.
fn branches(request: &CompletionRequest<'_>) -> Result<Vec<String>> {
    Ok(request
        .env
        .get("REPO_BRANCHES")
        .map_or("main next release/1.0", String::as_str)
        .split_whitespace()
        .map(String::from)
        .collect())
}

fn switch() -> Command {
    let branch = arg::string("branch")
        .describe("Branch to switch to")
        .complete(branches);
    let create = flag::boolean("create")
        .alias("c")
        .describe("Create the branch first");
    let detach = flag::boolean("detach").describe("Check out the commit without a branch");
    let remote = flag::string("remote")
        .suggestions(["origin", "upstream"])
        .describe("Remote to track");
    Command::new("switch")
        .describe("Switch to a branch")
        .constrain(Constraint::conflicts(&create, &detach))
        .inputs((branch, create, detach, remote))
        .action(|ctx, (branch, create, detach, remote), ()| {
            let verb = match (*create, *detach) {
                (true, _) => "Created and switched to",
                (_, true) => "Detached at",
                _ => "Switched to",
            };
            ctx.out.log(format!("{verb} {branch}"));
            if let Some(remote) = remote {
                ctx.out.info(format!("Tracking {remote}/{branch}"));
            }
            Ok(())
        })
}

fn log() -> Command {
    let paths = flag::array("path", value::string())
        .variadic()
        .describe("Limit history to these paths");
    let since = flag::string("since")
        .group("Range")
        .describe("Oldest commit to show");
    let until = flag::string("until")
        .group("Range")
        .describe("Newest commit to show");
    let graph = flag::boolean("graph")
        .group("Format")
        .describe("Draw the commit graph");
    let decorate = flag::boolean("decorate")
        .separate_value()
        .default(true)
        .group("Format")
        .describe("Show branch and tag names");
    let raw = flag::boolean("raw")
        .group("Format")
        .advanced()
        .describe("Print the stored commit objects");
    let grep = flag::string("grep")
        .allow_hyphen_values()
        .describe("Show commits whose message matches");
    let limit = flag::parse::<u32>("limit")
        .alias("n")
        .default(10)
        .describe("Commits to show");
    Command::new("log")
        .describe("Show commit history")
        .details(
            "Commits are listed newest first. Give --since and --until to bound the range, \
             and --path to follow only some files.",
        )
        .help_topic("range", "Range")
        .help_topic("format", "Format")
        .constrain(Constraint::requires(&until, &since))
        .inputs((paths, since, until, graph, decorate, raw, grep, limit))
        .check(|(_, since, until, ..)| match (since, until) {
            (Some(since), Some(until)) if since == until => {
                vec![Issue::new("--since and --until name the same commit")]
            }
            _ => vec![],
        })
        .action(
            |ctx, (paths, since, until, graph, decorate, raw, grep, limit), ()| {
                ctx.out.json(&fujo::json!({
                    "paths": paths,
                    "range": [since, until],
                    "graph": graph,
                    "decorate": decorate,
                    "raw": raw,
                    "grep": grep,
                    "limit": limit,
                }))
            },
        )
}

fn login() -> Command {
    let host = flag::string("host")
        .env("HOST")
        .env_empty_as_missing()
        .default("example.com".into())
        .describe("Server to sign in to");
    let token = flag::string("token")
        .env_derived()
        .prompt(Prompt::password("Access token"))
        .required()
        .describe("Access token");
    let mirrors = flag::array("mirror", value::string())
        .env_indexed(IndexedEnv::values("MIRROR_COUNT", "MIRROR_{index}"))
        .describe("Mirrors to register");
    Command::new("login")
        .describe("Store credentials for a server")
        .inputs((host, token, mirrors))
        .action(|ctx, (host, token, mirrors), ()| {
            let remember =
                ctx.interactive() && ctx.ask(&Prompt::confirm("Remember this device?"))?;
            ctx.out.log(format!(
                "Signed in to {host} with a {}-character token",
                token.chars().count()
            ));
            for mirror in mirrors {
                ctx.out.log(format!("Registered mirror {mirror}"));
            }
            if remember {
                ctx.out.info("This device will stay signed in");
            }
            Ok(())
        })
}

pub fn app() -> Cli {
    Cli::new("repo")
        .version(env!("CARGO_PKG_VERSION"))
        .version_alias('v')
        .env_prefix()
        .help(HelpOptions::default().group_order(["Range", "Format"]))
        .command(switch())
        .command(log())
        .command(login())
        .completions()
}

pub fn main() -> ExitCode {
    app().run()
}
