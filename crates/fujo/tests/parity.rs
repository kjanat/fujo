//! Behavior ported from DreamCLI 4.2 through 5.7.
use fujo::Cli;
use fujo::Command;
use fujo::Plugin;
use fujo::Result;
use fujo::RunOptions;
use fujo::RunResult;
use fujo::Value;
use fujo::arg;
use fujo::cli::HelpScope;
use fujo::cli::Inspection;
use fujo::command::Constraint;
use fujo::command::Issue;
use fujo::config::ConfigReader;
use fujo::config::ConfigSettings;
use fujo::flag;
use fujo::help::FlagSpelling;
use fujo::help::HelpOptions;
use fujo::json;
use fujo::output::OutputOptions;
use fujo::output::TerminalSize;
use fujo::parse::ParseOptions;
use fujo::prompt::Answer;
use fujo::prompt::Choice;
use fujo::prompt::EmptyAnswer;
use fujo::prompt::Prompt;
use fujo::prompt::PromptSession;
use fujo::prompt::TestPrompter;
use fujo::resolve::FileSystem;
use fujo::resolve::Stage;
use fujo::runtime::NativeRuntime;
use fujo::runtime::Runtime;
use fujo::schema::IndexedEnv;
use fujo::schema::StdinBinding;
use fujo::value;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;

fn noop(command: Command) -> Cli {
    Cli::new("app").default(command.action(|_| Ok(())))
}
fn run(command: Command, argv: &[&str]) -> RunResult {
    noop(command).execute(argv.iter().copied(), RunOptions::default())
}
fn env(pairs: &[(&str, &str)]) -> RunOptions {
    let mut options = RunOptions::default();
    for (name, value) in pairs {
        options.resolve.env.insert((*name).into(), (*value).into());
    }
    options
}
fn prompted(answers: impl IntoIterator<Item = Answer>) -> RunOptions {
    let mut options = RunOptions::default();
    options.resolve.prompter = Some(Arc::new(TestPrompter::new(answers)));
    options
}
fn code(result: &RunResult) -> &str {
    result
        .error
        .as_ref()
        .map_or("", |error| error.code.as_str())
}

// --- Parser

#[test]
fn a_variadic_flag_collects_the_values_that_follow_it() {
    let include = flag::array("include", value::string())
        .variadic()
        .alias("i");
    let verbose = flag::boolean("verbose");
    let build = || {
        Command::new("build")
            .flag(include.clone())
            .flag(verbose.clone())
            .arg(arg::string("target").optional())
    };
    let values = |argv: &[&str]| {
        let resolved = run(build(), argv).resolved.unwrap();
        (
            resolved.get(&include).unwrap(),
            resolved.get(&verbose).unwrap(),
        )
    };
    assert_eq!(
        values(&["--include", "src", "tests", "--verbose"]),
        (vec!["src".to_owned(), "tests".to_owned()], true)
    );
    assert_eq!(
        values(&["--include=src", "tests"]).0,
        ["src", "tests"],
        "an inline value is the first of several"
    );
    // Occurrences accumulate, and `--` ends the values.
    assert_eq!(
        values(&["--include", "a", "--include", "b", "c", "--", "out"]).0,
        ["a", "b", "c"]
    );
    // A flag-shaped token may be the first value only when it spells no flag.
    assert_eq!(values(&["--include", "--odd", "x"]).0, ["--odd", "x"]);
    for argv in [
        &["--include"][..],
        &["--include", "--verbose"],
        &["--include", "--"],
    ] {
        let result = run(build(), argv);
        assert_eq!(code(&result), "MISSING_VALUE", "{argv:?}");
        assert_eq!(
            result.error.unwrap().message,
            "Flag --include requires a value"
        );
    }
    // The short alias takes exactly one value. The next word is positional.
    let resolved = run(build(), &["-i", "src", "out"]).resolved.unwrap();
    assert_eq!(resolved.get(&include).unwrap(), ["src"]);
    assert_eq!(resolved.args["target"].json(), Some(&json!("out")));
}

#[test]
fn a_variadic_flag_keeps_its_values_out_of_command_routing() {
    let include = flag::array("include", value::string()).variadic();
    let enabled = flag::boolean("enabled").separate_value();
    let key = include.clone();
    let app = Cli::new("app")
        .flag(include)
        .flag(enabled)
        .command(Command::new("run").action(move |ctx| {
            ctx.out.log(ctx.get(&key)?.join(","));
            Ok(())
        }));
    let result = app.execute(
        ["--include", "run", "tests", "--enabled", "false", "run"],
        RunOptions::default(),
    );
    assert_eq!(result.stdout, "run,tests\n", "{:?}", result.error);
}

#[test]
fn a_separate_boolean_value_follows_the_long_spelling_only() {
    let enabled = flag::boolean("enabled").alias("e").separate_value();
    let build = || {
        Command::new("set")
            .flag(enabled.clone())
            .arg(arg::string("rest").optional())
    };
    let read = |argv: &[&str]| {
        let resolved = run(build(), argv).resolved.unwrap();
        (
            resolved.get(&enabled).unwrap(),
            resolved
                .args
                .get("rest")
                .and_then(|rest| rest.json().cloned()),
        )
    };
    assert_eq!(read(&["--enabled"]), (true, None));
    assert_eq!(read(&["--enabled", "false"]), (false, None));
    assert_eq!(read(&["--enabled", "0"]), (false, None));
    assert_eq!(read(&["--enabled", "1"]), (true, None));
    assert_eq!(read(&["--enabled=false"]), (false, None));
    assert_eq!(read(&["--enabled", "maybe"]), (true, Some(json!("maybe"))));
    assert_eq!(read(&["-e", "false"]), (true, Some(json!("false"))));
    // Without the option a boolean never takes the next word.
    let plain = flag::boolean("enabled");
    let resolved = run(
        Command::new("set")
            .flag(plain.clone())
            .arg(arg::string("rest").optional()),
        &["--enabled", "false"],
    )
    .resolved
    .unwrap();
    assert!(resolved.get(&plain).unwrap());
}

#[test]
fn a_hyphen_value_flag_takes_a_dash_prefixed_value() {
    let token = flag::string("token").alias("t").allow_hyphen_values();
    let verbose = flag::boolean("verbose").alias("v");
    let key = token.clone();
    let app = Cli::new("app").version("1.0.0").default(
        Command::new("app")
            .flag(token.clone())
            .flag(verbose)
            .action(move |ctx| {
                ctx.out.log(ctx.get(&key)?.unwrap_or_default());
                Ok(())
            }),
    );
    for (argv, expected) in [
        (&["--token", "-v"][..], "-v\n"),
        (&["--token", "--help"], "--help\n"),
        (&["--token", "--version"], "--version\n"),
        (&["--token", "--json"], "--json\n"),
        (&["-t", "-x"], "-x\n"),
        (&["--token", "--verbose"], "--verbose\n"),
    ] {
        let result = app.execute(argv.iter().copied(), RunOptions::default());
        assert_eq!(result.stdout, expected, "{argv:?} {:?}", result.error);
    }
    // The separator is never a value, and built-in flags still work elsewhere.
    assert_eq!(
        code(&app.execute(["--token", "--"], RunOptions::default())),
        "MISSING_VALUE"
    );
    let help = app.execute(["--token", "x", "--help"], RunOptions::default());
    assert!(help.stdout.contains("Usage: app"), "{}", help.stdout);
    // Other value flags still reject a flag-shaped value.
    let plain = flag::string("token");
    let result = run(
        Command::new("app")
            .flag(plain)
            .flag(flag::boolean("verbose")),
        &["--token", "--verbose"],
    );
    assert_eq!(code(&result), "MISSING_VALUE");
}

#[test]
fn synthesized_negations_accept_either_spelling_of_the_name() {
    for name in ["dryRun", "dry-run"] {
        let dry_run = flag::boolean(name).negatable();
        for spelling in ["--no-dry-run", "--no-dryRun", "--noDryRun"] {
            let result = run(Command::new("app").flag(dry_run.clone()), &[spelling]);
            let resolved = result
                .resolved
                .unwrap_or_else(|| panic!("{name} {spelling}: {:?}", result.error));
            assert!(!resolved.get(&dry_run).unwrap(), "{name} {spelling}");
        }
    }
    // A declared flag keeps its spelling, and case parity can be switched off.
    let dry_run = flag::boolean("dryRun").negatable();
    let other = flag::boolean("no-dryRun");
    let resolved = run(
        Command::new("app")
            .flag(dry_run.clone())
            .flag(other.clone()),
        &["--no-dryRun"],
    )
    .resolved
    .unwrap();
    assert!(resolved.get(&other).unwrap());
    assert_eq!(resolved.sources.flags["dryRun"].stage, Stage::Default);
    let options = {
        let mut v = RunOptions::default();
        v.parse = ParseOptions { case_parity: false };
        v
    };
    let result = noop(Command::new("app").flag(flag::boolean("dryRun").negatable()))
        .execute(["--no-dryRun"], options);
    assert_eq!(code(&result), "UNKNOWN_FLAG");
}

#[test]
fn callbacks_read_flag_spellings_counts_and_negations() {
    let verbose = flag::count("verbose").alias("v");
    let color = flag::boolean("color").negatable();
    let seen = Arc::new(Mutex::new(Value::Null));
    let sink = seen.clone();
    let app = Cli::new("app").command(
        Command::new("run")
            .inputs((verbose, color, arg::string("target").optional()))
            .action(move |ctx, _, ()| {
                *sink.lock().unwrap() = json!({
                    "verbose": ctx.parse.flag("verbose"),
                    "color": ctx.parse.flag("color"),
                    "missing": ctx.parse.flag("quiet").present,
                });
                Ok(())
            }),
    );
    let result = app.execute(
        ["run", "-vv", "out", "--verbose", "--no-color"],
        RunOptions::default(),
    );
    assert!(result.success(), "{:?}", result.error);
    assert_eq!(
        *seen.lock().unwrap(),
        json!({
            "verbose": {"present": true, "count": 3, "occurrences": [
                {"spelling": "-v", "index": 0, "negated": false},
                {"spelling": "-v", "index": 0, "negated": false},
                {"spelling": "--verbose", "index": 2, "negated": false},
            ]},
            "color": {"present": true, "count": 1, "occurrences": [
                {"spelling": "--no-color", "index": 3, "negated": true},
            ]},
            "missing": false,
        })
    );
}

#[test]
fn a_stdin_only_input_has_no_spelling_slot_or_help_entry() {
    let body = flag::string("body").stdin_with(StdinBinding::stdin_only());
    let note = arg::string("note")
        .optional()
        .stdin_with(StdinBinding::stdin_only());
    let build = |action: bool| {
        let command = Command::new("add")
            .flag(body.clone())
            .arg(arg::string("title"))
            .describe("Add a note");
        if action {
            command.action(|_| Ok(()))
        } else {
            command
        }
    };
    let mut options = RunOptions::default();
    options.resolve.stdin = Some("piped text".into());
    let result = Cli::new("notes")
        .default(build(true))
        .execute(["Title"], options);
    let resolved = result.resolved.unwrap();
    assert_eq!(resolved.get(&body).unwrap().as_deref(), Some("piped text"));
    assert_eq!(resolved.sources.flags["body"].stage, Stage::Stdin);
    assert_eq!(
        code(&run(build(false), &["Title", "--body", "x"])),
        "UNKNOWN_FLAG"
    );
    let help = run(build(false), &["--help"]).stdout;
    assert!(!help.contains("body"), "{help}");
    // A stdin-only argument takes no positional slot.
    let mut options = RunOptions::default();
    options.resolve.stdin = Some("from pipe".into());
    let nested = Cli::new("app").command(Command::new("add").arg(note.clone()).action(|_| Ok(())));
    let result = nested.execute(["add", "extra"], options);
    assert_eq!(code(&result), "UNEXPECTED_POSITIONAL");
    let mut options = RunOptions::default();
    options.resolve.stdin = Some("from pipe".into());
    let resolved = noop(Command::new("add").arg(note.clone()))
        .execute([] as [&str; 0], options)
        .resolved
        .unwrap();
    assert_eq!(resolved.get(&note).unwrap().as_deref(), Some("from pipe"));
}

// --- Environment

#[test]
fn an_empty_environment_value_can_count_as_unset() {
    let strict = flag::string("region")
        .env("REGION")
        .env_empty_as_missing()
        .default("eu".into());
    let loose = flag::string("zone").env("ZONE").default("a".into());
    let resolved = noop(Command::new("app").flag(strict.clone()).flag(loose.clone()))
        .execute([] as [&str; 0], env(&[("REGION", ""), ("ZONE", "")]))
        .resolved
        .unwrap();
    assert_eq!(resolved.get(&strict).unwrap(), "eu");
    assert_eq!(resolved.sources.flags["region"].stage, Stage::Default);
    assert_eq!(resolved.get(&loose).unwrap(), "");
    assert_eq!(resolved.sources.flags["zone"].stage, Stage::Env);
}

#[test]
fn an_environment_namespace_prefixes_relative_names() {
    let token = flag::string("apiToken").env_derived();
    let region = flag::string("region").env("REGION");
    let home = arg::string("home").optional().env("HOME").env_absolute();
    let build = || {
        Command::new("show")
            .flag(token.clone())
            .flag(region.clone())
            .arg(home.clone())
    };
    let app = Cli::new("acmeCloud")
        .env_prefix()
        .default(build().action(|_| Ok(())));
    assert_eq!(app.schema().env_prefix.as_deref(), Some("ACME_CLOUD_"));
    let resolved = app
        .execute(
            [] as [&str; 0],
            env(&[
                ("ACME_CLOUD_API_TOKEN", "t"),
                ("ACME_CLOUD_REGION", "eu"),
                ("REGION", "ignored"),
                ("HOME", "/home/ada"),
                ("ACME_CLOUD_HOME", "ignored"),
            ]),
        )
        .resolved
        .unwrap();
    assert_eq!(resolved.get(&token).unwrap().as_deref(), Some("t"));
    assert_eq!(resolved.get(&region).unwrap().as_deref(), Some("eu"));
    assert_eq!(resolved.get(&home).unwrap().as_deref(), Some("/home/ada"));
    assert_eq!(
        resolved.sources.flags["apiToken"].env_var.as_deref(),
        Some("ACME_CLOUD_API_TOKEN")
    );
    let help = app.execute(["--help"], RunOptions::default()).stdout;
    assert!(help.contains("env: ACME_CLOUD_API_TOKEN"), "{help}");
    assert!(help.contains("env: ACME_CLOUD_REGION"), "{help}");
    assert!(help.contains("env: HOME"), "{help}");
    assert_eq!(app.definition()["envPrefix"], "ACME_CLOUD_");
    // An explicit prefix is used verbatim, and without one names are exact.
    let explicit = Cli::new("x")
        .env_prefix_as("ACME_")
        .default(build().action(|_| Ok(())));
    let resolved = explicit
        .execute([] as [&str; 0], env(&[("ACME_REGION", "us")]))
        .resolved
        .unwrap();
    assert_eq!(resolved.get(&region).unwrap().as_deref(), Some("us"));
    let resolved = noop(build())
        .execute(
            [] as [&str; 0],
            env(&[("REGION", "ap"), ("API_TOKEN", "k")]),
        )
        .resolved
        .unwrap();
    assert_eq!(resolved.get(&region).unwrap().as_deref(), Some("ap"));
    assert_eq!(resolved.get(&token).unwrap().as_deref(), Some("k"));
    assert_eq!(
        code(
            &Cli::new("x")
                .env_prefix_as("A=B")
                .execute(["x"], RunOptions::default())
        ),
        "INVALID_SCHEMA"
    );
}

#[test]
fn a_required_input_names_its_concrete_environment_variable() {
    let token = flag::string("token").env("TOKEN").required();
    let app = Cli::new("acme")
        .env_prefix()
        .default(Command::new("acme").flag(token).action(|_| Ok(())));
    let error = app
        .execute([] as [&str; 0], RunOptions::default())
        .error
        .unwrap();
    assert_eq!(error.code, "REQUIRED_FLAG");
    assert_eq!(
        error.suggest.as_deref(),
        Some("Provide --token <value> or set ACME_TOKEN")
    );
}

#[test]
fn an_indexed_environment_family_is_one_source() {
    let servers = flag::array("server", value::string())
        .env_indexed(IndexedEnv::values("SERVER_COUNT", "SERVER_{index}"))
        .default(vec!["fallback".into()]);
    let app = || noop(Command::new("app").flag(servers.clone()));
    let resolved = app()
        .execute(
            [] as [&str; 0],
            env(&[("SERVER_COUNT", "2"), ("SERVER_0", "a"), ("SERVER_1", "b")]),
        )
        .resolved
        .unwrap();
    assert_eq!(resolved.get(&servers).unwrap(), ["a", "b"]);
    let source = &resolved.sources.flags["server"];
    assert_eq!(source.stage, Stage::Env);
    assert_eq!(source.count.as_deref(), Some("SERVER_COUNT"));
    assert_eq!(
        source.env_vars.as_deref(),
        Some(&["SERVER_0".to_owned(), "SERVER_1".to_owned()][..])
    );
    // Zero is an explicit empty list. Unset falls through to the default.
    let resolved = app()
        .execute([] as [&str; 0], env(&[("SERVER_COUNT", "0")]))
        .resolved
        .unwrap();
    assert!(resolved.get(&servers).unwrap().is_empty());
    assert_eq!(resolved.sources.flags["server"].stage, Stage::Env);
    let resolved = app()
        .execute([] as [&str; 0], RunOptions::default())
        .resolved
        .unwrap();
    assert_eq!(resolved.get(&servers).unwrap(), ["fallback"]);
    for (count, expected) in [
        ("02", "TYPE_MISMATCH"),
        ("x", "TYPE_MISMATCH"),
        ("10001", "CONSTRAINT_VIOLATED"),
    ] {
        let result = app().execute([] as [&str; 0], env(&[("SERVER_COUNT", count)]));
        assert_eq!(code(&result), expected, "{count}");
    }
    let error = app()
        .execute(
            [] as [&str; 0],
            env(&[("SERVER_COUNT", "2"), ("SERVER_0", "a")]),
        )
        .error
        .unwrap();
    assert_eq!(error.code, "CONSTRAINT_VIOLATED");
    assert!(
        error.message.contains("SERVER_COUNT declares 2 entries")
            && error.message.contains("SERVER_1 is not set"),
        "{}",
        error.message
    );
    // The command line still wins over the family.
    let resolved = app()
        .execute(
            ["--server", "cli"],
            env(&[("SERVER_COUNT", "1"), ("SERVER_0", "a")]),
        )
        .resolved
        .unwrap();
    assert_eq!(resolved.get(&servers).unwrap(), ["cli"]);
    let help = app().execute(["--help"], RunOptions::default()).stdout;
    assert!(
        help.contains("env: SERVER_{index}, count: SERVER_COUNT"),
        "{help}"
    );
}

#[test]
fn an_indexed_family_correlates_record_fields_and_takes_the_namespace() {
    let pairs = flag::custom("config", |raw: Value| {
        raw.as_array()
            .ok_or_else(|| fujo::CliError::validation("TYPE_MISMATCH", "expected records"))?
            .iter()
            .map(|entry| {
                Ok(format!(
                    "{}={}",
                    entry["key"].as_str().unwrap_or("?"),
                    entry["value"].as_str().unwrap_or("?")
                ))
            })
            .collect::<Result<Vec<_>>>()
    })
    .env_indexed(IndexedEnv::records(
        "CONFIG_COUNT",
        [
            ("key", "CONFIG_KEY_{index}"),
            ("value", "CONFIG_VALUE_{index}"),
        ],
    ));
    let app = Cli::new("git")
        .env_prefix()
        .default(Command::new("git").flag(pairs.clone()).action(|_| Ok(())));
    let resolved = app
        .execute(
            [] as [&str; 0],
            env(&[
                ("GIT_CONFIG_COUNT", "2"),
                ("GIT_CONFIG_KEY_0", "user.name"),
                ("GIT_CONFIG_VALUE_0", "Ada"),
                ("GIT_CONFIG_KEY_1", "core.editor"),
                ("GIT_CONFIG_VALUE_1", "vi"),
            ]),
        )
        .resolved
        .unwrap();
    assert_eq!(
        resolved.get(&pairs).unwrap().unwrap(),
        ["user.name=Ada", "core.editor=vi"]
    );
    // Only array and custom inputs can read a family.
    let invalid = flag::string("name").env_indexed(IndexedEnv::values("N_COUNT", "N_{index}"));
    assert_eq!(
        code(&run(Command::new("app").flag(invalid), &[])),
        "INVALID_SCHEMA"
    );
    let malformed =
        flag::array("n", value::string()).env_indexed(IndexedEnv::values("N_COUNT", "N_VALUE"));
    assert_eq!(
        code(&run(Command::new("app").flag(malformed), &[])),
        "INVALID_SCHEMA"
    );
}

// --- Constraints and checks

#[test]
fn constraints_count_explicit_inputs_and_ignore_defaults() {
    let file = flag::string("file");
    let url = flag::string("url").env("URL");
    let force = flag::boolean("force");
    let user = flag::string("user");
    let password = flag::string("password");
    let depth = flag::parse::<u8>("depth").default(1);
    let build = |constraint: Constraint| {
        noop(
            Command::new("fetch")
                .flag(file.clone())
                .flag(url.clone())
                .flag(force.clone())
                .flag(user.clone())
                .flag(password.clone())
                .flag(depth.clone())
                .constrain(constraint),
        )
    };
    let check = |constraint: Constraint, argv: &[&str], options: RunOptions| {
        let result = build(constraint).execute(argv.iter().copied(), options);
        (
            result.exit_code,
            result.error.map(|error| (error.code, error.message)),
        )
    };
    let fail = |code: &str, message: &str| (1, Some((code.to_owned(), message.to_owned())));
    assert_eq!(
        check(
            Constraint::conflicts(&file, &url),
            &["--file", "a", "--url", "b"],
            RunOptions::default()
        ),
        fail("CONFLICTING_FLAGS", "--file conflicts with --url")
    );
    // Values from the environment count. Defaults do not.
    assert_eq!(
        check(
            Constraint::conflicts(&file, &url),
            &["--file", "a"],
            env(&[("URL", "b")])
        ),
        fail("CONFLICTING_FLAGS", "--file conflicts with --url")
    );
    assert_eq!(
        check(
            Constraint::conflicts(&file, &depth),
            &["--file", "a"],
            RunOptions::default()
        ),
        (0, None)
    );
    // A boolean flag counts only when it is true.
    assert_eq!(
        check(
            Constraint::conflicts(&file, &force),
            &["--file", "a", "--force=false"],
            RunOptions::default()
        ),
        (0, None)
    );
    assert_eq!(
        check(
            Constraint::requires(&password, &user),
            &["--password", "x"],
            RunOptions::default()
        ),
        fail("MISSING_DEPENDENT_FLAG", "--password requires --user")
    );
    assert_eq!(
        check(
            Constraint::requires(&password, &user),
            &["--user", "x"],
            RunOptions::default()
        ),
        (0, None)
    );
    assert_eq!(
        check(
            Constraint::exactly_one((&file, &url)),
            &[],
            RunOptions::default()
        ),
        fail(
            "EXACTLY_ONE_REQUIRED",
            "Supply exactly one of --file, --url"
        )
    );
    assert_eq!(
        check(
            Constraint::exactly_one((&file, &url)),
            &["--url", "u"],
            RunOptions::default()
        ),
        (0, None)
    );
    assert_eq!(
        check(
            Constraint::at_most_one((&file, &url, &force)),
            &["--file", "a", "--force"],
            RunOptions::default()
        ),
        fail(
            "CONFLICTING_FLAGS",
            "Supply at most one of --file, --url, --force"
        )
    );
    assert_eq!(
        check(
            Constraint::at_most_one((&file, &url)),
            &[],
            RunOptions::default()
        ),
        (0, None)
    );
    assert_eq!(
        check(
            Constraint::all_or_none((&user, &password)),
            &["--user", "x"],
            RunOptions::default()
        ),
        fail(
            "INCOMPLETE_INPUT_GROUP",
            "Supply all or none of --user, --password"
        )
    );
    assert_eq!(
        check(
            Constraint::all_or_none((&user, &password)),
            &["--user", "x", "--password", "y"],
            RunOptions::default()
        ),
        (0, None)
    );
}

#[test]
fn constraints_cover_arguments_and_appear_in_help_and_definitions() {
    let all = flag::boolean("all");
    let name = arg::string("name").optional();
    let build = || {
        Command::new("rm")
            .flag(all.clone())
            .arg(name.clone())
            .constrain(Constraint::exactly_one((&all, &name)))
    };
    assert!(run(build(), &["x"]).success());
    assert!(run(build(), &["--all"]).success());
    assert_eq!(code(&run(build(), &["--all", "x"])), "EXACTLY_ONE_REQUIRED");
    let help = run(build(), &["--help"]).stdout;
    assert!(
        help.contains("Constraints:\n  Supply exactly one of --all, <name>\n"),
        "{help}"
    );
    let app = Cli::new("app").command(build().action(|_| Ok(())));
    assert_eq!(
        app.definition()["commands"][0]["constraints"],
        json!([{"kind": "exactlyOne", "inputs": [
            {"surface": "flag", "name": "all"}, {"surface": "arg", "name": "name"}
        ]}])
    );
    // A rule must name declared, distinct inputs.
    let stray = flag::string("stray");
    assert_eq!(
        code(&run(
            build().constrain(Constraint::conflicts(&all, &stray)),
            &["x"]
        )),
        "INVALID_SCHEMA"
    );
    assert_eq!(
        code(&run(
            build().constrain(Constraint::conflicts(&all, &all)),
            &["x"]
        )),
        "INVALID_SCHEMA"
    );
}

#[test]
fn constraints_and_checks_run_before_stages_and_after_resolution() {
    let from = flag::parse::<u32>("from").default(1);
    let to = flag::parse::<u32>("to").default(10);
    let ran = Arc::new(Mutex::new(vec![]));
    let (derived, acted) = (ran.clone(), ran.clone());
    let handle = from.clone();
    let range = Command::new("range")
        .inputs((from, to))
        .check(move |(start, end)| {
            let mut issues = vec![];
            if start > end {
                issues.push(Issue::at(&handle, "must not exceed --to"));
                issues.push(Issue::new("the range is empty"));
            }
            issues
        })
        .derive(move |_, _, ()| {
            derived.lock().unwrap().push("derive");
            Ok(())
        })
        .action(move |_, _, ()| {
            acted.lock().unwrap().push("action");
            Ok(())
        });
    let app = Cli::new("range").default(range);
    let result = app.execute(["--from", "20"], RunOptions::default());
    let error = result.error.clone().unwrap();
    assert_eq!(
        (error.code.as_str(), result.exit_code),
        ("COMMAND_VALIDATION_FAILED", 1)
    );
    assert_eq!(
        error.message,
        "--from: must not exceed --to\nthe range is empty"
    );
    assert_eq!(
        error.details.unwrap()["issues"],
        json!([
            {"message": "must not exceed --to", "input": {"surface": "flag", "name": "from"}},
            {"message": "the range is empty"},
        ])
    );
    assert!(ran.lock().unwrap().is_empty());
    // The resolved values are still reported.
    assert!(result.resolved.is_some());
    assert!(
        app.execute(["--from", "2"], RunOptions::default())
            .success()
    );
    assert_eq!(*ran.lock().unwrap(), ["derive", "action"]);
    // Help and `--explain` need no valid inputs.
    assert!(
        app.execute(["--from", "20", "--help"], RunOptions::default())
            .success()
    );
}

// --- Help

fn grouped() -> Command {
    Command::new("check")
        .describe("Check the project")
        .details("Runs every configured checker.\nUse --jobs to bound parallelism.")
        .flag(
            flag::parse::<u16>("jobs")
                .group("Runners")
                .describe("Parallel jobs"),
        )
        .flag(
            flag::boolean("isolate")
                .group("Runners")
                .advanced()
                .describe("One process per checker"),
        )
        .flag(
            flag::string("format")
                .group("Output")
                .describe("Report format"),
        )
        .flag(
            flag::boolean("trace")
                .advanced()
                .describe("Trace the scheduler"),
        )
        .flag(flag::boolean("fix").describe("Apply fixes"))
        .arg(arg::path("root").group("Input").describe("Project root"))
        .arg(arg::string("filter").optional().describe("Checker filter"))
        .help_topic("runners", "Runners")
}

#[test]
fn help_groups_inputs_and_hides_advanced_flags() {
    let help = run(grouped(), &["--help"]).stdout;
    assert_eq!(
        help,
        "\
app

Check the project

Runs every configured checker.
Use --jobs to bound parallelism.

Usage: app <root> [filter] [options]

Input arguments:
  root  Project root [required]

Arguments:
  filter  Checker filter

Runners options:
  --jobs <value>  Parallel jobs

Output options:
  --format <value>  Report format

Options:
  --fix  Apply fixes [default: false]

Help topics:
  --help=runners  Show Runners options
  --help=all      Show every option, including advanced ones

Global options:
  -h, --help   Show help
  --json       Write structured JSON
  -q, --quiet  Suppress status and informational output
"
    );
    let all = run(grouped(), &["--help=all"]).stdout;
    assert!(
        all.contains("  --isolate       One process per checker [default: false]\n"),
        "{all}"
    );
    assert!(
        all.contains("  --trace  Trace the scheduler [default: false]\n"),
        "{all}"
    );
    assert!(!all.contains("--help=all"), "{all}");
    // Advanced flags still parse.
    assert!(run(grouped(), &[".", "--isolate", "--trace"]).success());
}

#[test]
fn help_orders_groups_and_shows_topics() {
    let options = {
        let mut v = RunOptions::default();
        v.help = HelpOptions::default().group_order(["Output", "Runners"]);
        v
    };
    let help = noop(grouped()).execute(["--help"], options).stdout;
    let (output, runners) = (
        help.find("Output options:").unwrap(),
        help.find("Runners options:").unwrap(),
    );
    assert!(output < runners, "{help}");
    // A CLI-wide order also appears in the definition document.
    let app = noop(grouped()).help(HelpOptions::default().group_order(["Output"]));
    let help = app.execute(["--help"], RunOptions::default()).stdout;
    assert!(help.find("Output options:").unwrap() < help.find("Runners options:").unwrap());
    assert_eq!(app.definition()["groupOrder"], json!(["Output"]));
    assert_eq!(app.definition()["default"]["flags"][0]["group"], "Runners");
    assert_eq!(app.definition()["default"]["flags"][1]["advanced"], true);
    assert_eq!(
        app.definition()["default"]["helpTopics"],
        json!([{"name": "runners", "group": "Runners"}])
    );
    let topic = run(grouped(), &["--help=runners"]);
    assert_eq!(
        topic.stdout,
        "\
Runners options:
  --isolate       One process per checker [default: false]
  --jobs <value>  Parallel jobs
"
    );
    // An undeclared topic is not a help request.
    assert_eq!(code(&run(grouped(), &[".", "--help=nope"])), "UNKNOWN_FLAG");
    for (name, group) in [
        ("all", "Runners"),
        ("Bad Name", "Runners"),
        ("ghost", "Ghosts"),
    ] {
        let invalid = grouped().help_topic(name, group);
        assert_eq!(code(&run(invalid, &["."])), "INVALID_SCHEMA", "{name}");
    }
}

#[test]
fn help_moves_long_choice_lists_below_the_entry() {
    let level = flag::enumeration("level", ["low", "high"]).describe("Effort");
    let region = flag::enumeration(
        "region",
        ["us-east-1", "us-west-2", "eu-central-1", "ap-southeast-2"],
    )
    .describe("Deployment\n    region, in the\n    provider's naming");
    let help = run(Command::new("app").flag(level).flag(region), &["--help"]).stdout;
    assert!(
        help.contains("  --level <value>   Effort [choices: low, high]\n"),
        "{help}"
    );
    assert!(
        help.contains(
            "  --region <value>  Deployment region, in the provider's naming\n                    Choices: us-east-1, us-west-2, eu-central-1, ap-southeast-2\n"
        ),
        "{help}"
    );
}

#[test]
fn help_spells_flags_and_shows_a_command_header() {
    let wasm = flag::path("wasmPath").alias("wasmFile");
    let dry = flag::boolean("dryRun").negatable();
    let app = Cli::new("tool").version("2.1.0").command(
        Command::new("build")
            .flag(wasm)
            .flag(dry)
            .flag(flag::boolean("enabled").separate_value())
            .flag(flag::array("include", value::string()).variadic())
            .action(|_| Ok(())),
    );
    let help = |options: HelpOptions| {
        let run = {
            let mut v = RunOptions::default();
            v.help = options;
            v
        };
        app.execute(["build", "--help"], run).stdout
    };
    let default = help(HelpOptions::default());
    assert!(default.starts_with("tool build\n"), "{default}");
    assert!(
        default.contains("--wasmFile, --wasm-path <value>"),
        "{default}"
    );
    assert!(default.contains("--enabled [true|false]"), "{default}");
    assert!(default.contains("--include <value>..."), "{default}");
    let kebab = help(HelpOptions::default().flag_spelling(FlagSpelling::Kebab));
    assert!(
        kebab.contains("--wasm-file, --wasm-path <value>"),
        "{kebab}"
    );
    assert!(kebab.contains("--dry-run, --no-dry-run"), "{kebab}");
    let declared = help(HelpOptions::default().flag_spelling(FlagSpelling::Declared));
    assert!(
        declared.contains("--wasmFile, --wasmPath <value>"),
        "{declared}"
    );
    assert!(declared.contains("--dryRun, --no-dry-run"), "{declared}");
    let headed = help(HelpOptions::default().command_header(true));
    assert!(headed.starts_with("tool 2.1.0\n\ntool build\n"), "{headed}");
}

// --- CLI

#[test]
fn the_short_version_flag_is_configurable() {
    let verbose = flag::boolean("verbose").alias("V");
    let app = Cli::new("app")
        .version("3.2.1")
        .version_alias('v')
        .default(Command::new("app").flag(verbose.clone()).action(|_| Ok(())));
    assert_eq!(app.execute(["-v"], RunOptions::default()).stdout, "3.2.1\n");
    assert_eq!(
        app.execute(["--version"], RunOptions::default()).stdout,
        "3.2.1\n"
    );
    let result = app.execute(["-V"], RunOptions::default());
    assert_eq!(result.stdout, "");
    assert!(result.resolved.unwrap().get(&verbose).unwrap());
    let help = app.execute(["--help"], RunOptions::default()).stdout;
    assert!(help.contains("  -v, --version  Show version"), "{help}");
    assert_eq!(app.definition()["versionAlias"], "v");
    // The alias is reserved in place of `-V`.
    let clash = Cli::new("app").version("1").version_alias('v').default(
        Command::new("app")
            .flag(flag::boolean("verbose").alias("v"))
            .action(|_| Ok(())),
    );
    assert_eq!(
        code(&clash.execute(["-v"], RunOptions::default())),
        "RESERVED_FLAG"
    );
}

#[derive(Default)]
struct Host {
    files: BTreeMap<PathBuf, String>,
    read: Mutex<Vec<PathBuf>>,
    env: BTreeMap<String, String>,
    tty: bool,
}
impl ConfigReader for Host {
    fn read(&self, path: &Path) -> Result<Option<String>> {
        self.read.lock().unwrap().push(path.into());
        Ok(self.files.get(path).cloned())
    }
}
impl Runtime for Host {
    fn env(&self, name: &str) -> Option<String> {
        self.env.get(name).cloned()
    }
    fn stdin_is_tty(&self) -> bool {
        false
    }
    fn stdout_is_tty(&self) -> bool {
        self.tty
    }
    fn read_stdin(&self) -> Result<String> {
        Ok(String::new())
    }
    fn cwd(&self) -> Result<PathBuf> {
        Ok("/project".into())
    }
    fn reader(&self) -> &dyn ConfigReader {
        self
    }
    fn filesystem(&self) -> Arc<dyn FileSystem> {
        Arc::new(NativeRuntime)
    }
    fn output(&self, options: OutputOptions) -> fujo::Output {
        fujo::Output::capture(options)
    }
    fn terminal_size(&self) -> Option<TerminalSize> {
        self.tty.then_some(TerminalSize {
            columns: 120,
            rows: 40,
        })
    }
}

fn configured(no_config: bool) -> Cli {
    let region = flag::string("region")
        .config("region")
        .default("default".into());
    let key = region.clone();
    let settings = ConfigSettings::new("app").paths([PathBuf::from("/project/app.json")]);
    Cli::new("app")
        .config(if no_config {
            settings.no_config_flag()
        } else {
            settings
        })
        .command(Command::new("show").flag(region).action(move |ctx| {
            ctx.out.log(ctx.get(&key)?);
            Ok(())
        }))
}

#[test]
fn no_config_skips_discovery_and_conflicts_with_an_explicit_path() {
    let host = || Host {
        files: BTreeMap::from([
            ("/project/app.json".into(), r#"{"region":"file"}"#.into()),
            ("/project/other.json".into(), r#"{"region":"other"}"#.into()),
        ]),
        ..Host::default()
    };
    let app = configured(true);
    let run = |argv: &[&str], host: &Host| {
        app.run_with(argv.iter().copied(), RunOptions::default(), host)
    };
    assert_eq!(run(&["show"], &host()).stdout, "file\n");
    for argv in [&["--no-config", "show"][..], &["show", "--no-config"]] {
        let host = host();
        assert_eq!(run(argv, &host).stdout, "default\n", "{argv:?}");
        assert!(host.read.lock().unwrap().is_empty());
    }
    for argv in [
        &["show", "--config", "other.json", "--no-config"][..],
        &["--no-config", "show", "--config=other.json"],
    ] {
        let host = host();
        let result = run(argv, &host);
        let error = result.error.unwrap();
        assert_eq!(
            (result.exit_code, error.code.as_str()),
            (2, "INVALID_VALUE")
        );
        assert_eq!(error.message, "Cannot use --config with --no-config");
        assert!(host.read.lock().unwrap().is_empty(), "no file is read");
    }
    // After `--` the token is an ordinary argument.
    assert_eq!(
        code(&run(&["show", "--", "--no-config"], &host())),
        "UNEXPECTED_POSITIONAL"
    );
    let help = run(&["show", "--help"], &host()).stdout;
    assert!(
        help.contains("  --no-config      Skip configuration file discovery"),
        "{help}"
    );
    assert_eq!(app.definition()["noConfigFlag"], true);
    // The flag exists only when enabled, and is then reserved.
    assert_eq!(
        code(&configured(false).run_with(["show", "--no-config"], RunOptions::default(), &host())),
        "UNKNOWN_FLAG"
    );
    let clash = Cli::new("app")
        .config(ConfigSettings::new("app").no_config_flag())
        .default(
            Command::new("app")
                .flag(flag::boolean("no-config"))
                .action(|_| Ok(())),
        );
    assert_eq!(
        code(&clash.execute([] as [&str; 0], RunOptions::default())),
        "RESERVED_FLAG"
    );
}

#[test]
fn help_is_shown_before_config_files_are_read() {
    let host = Host {
        files: BTreeMap::from([("/project/app.json".into(), "{ not json".into())]),
        ..Host::default()
    };
    let app = configured(true);
    for argv in [&["--help"][..], &["show", "--help"], &["help", "show"]] {
        let result = app.run_with(argv.iter().copied(), RunOptions::default(), &host);
        assert!(result.success(), "{argv:?} {:?}", result.error);
    }
    assert!(host.read.lock().unwrap().is_empty());
    assert!(
        !app.run_with(["show"], RunOptions::default(), &host)
            .success()
    );
}

#[test]
fn a_default_command_takes_directory_paths_as_arguments() {
    let root = arg::path("root");
    let key = root.clone();
    let app = Cli::new("lint")
        .command(Command::new("init").action(|_| Ok(())))
        .default(Command::new("lint").arg(root).action(move |ctx| {
            ctx.out.log(ctx.get(&key)?.display());
            Ok(())
        }));
    for path in [".", "..", "./", "./src", "src\\lib", "..\\up", "C:\\work"] {
        let result = app.execute([path], RunOptions::default());
        assert_eq!(result.stdout, format!("{path}\n"), "{:?}", result.error);
    }
}

#[test]
fn color_follows_the_option_then_the_environment_then_the_terminal() {
    let app = Cli::new("app").default(Command::new("app").action(|ctx| {
        ctx.out.log(ctx.out.options().color);
        Ok(())
    }));
    let colored = |options: RunOptions, host: Option<&Host>| {
        let argv = [] as [&str; 0];
        match host {
            Some(host) => app.run_with(argv, options, host).stdout,
            None => app.execute(argv, options).stdout,
        }
    };
    assert_eq!(colored(RunOptions::default(), None), "false\n");
    assert_eq!(colored(env(&[("FORCE_COLOR", "1")]), None), "true\n");
    assert_eq!(colored(env(&[("FORCE_COLOR", "0")]), None), "false\n");
    assert_eq!(
        colored(env(&[("FORCE_COLOR", "1"), ("NO_COLOR", "1")]), None),
        "false\n"
    );
    assert_eq!(
        colored(env(&[("FORCE_COLOR", "1"), ("NO_COLOR", "")]), None),
        "true\n"
    );
    let mut forced = env(&[("NO_COLOR", "1")]);
    forced.color = Some(true);
    assert_eq!(colored(forced, None), "true\n");
    let terminal = Host {
        tty: true,
        ..Host::default()
    };
    assert_eq!(colored(RunOptions::default(), Some(&terminal)), "true\n");
    let off = {
        let mut v = RunOptions::default();
        v.color = Some(false);
        v
    };
    assert_eq!(colored(off, Some(&terminal)), "false\n");
    // The injected environment wins over the runtime's.
    let quiet = Host {
        tty: true,
        env: BTreeMap::from([("NO_COLOR".into(), "1".into())]),
        ..Host::default()
    };
    assert_eq!(colored(RunOptions::default(), Some(&quiet)), "false\n");
    assert_eq!(
        colored(RunOptions::default(), Some(&Host::default())),
        "false\n"
    );
    let piped = Host {
        env: BTreeMap::from([("FORCE_COLOR".into(), "1".into())]),
        ..Host::default()
    };
    assert_eq!(colored(RunOptions::default(), Some(&piped)), "true\n");
}

#[test]
fn output_exposes_the_terminal_size() {
    let app = Cli::new("app").default(Command::new("app").action(|ctx| {
        ctx.out.log(match ctx.out.terminal_size() {
            Some(size) => format!("{}x{}", size.columns, size.rows),
            None => "unknown".into(),
        });
        Ok(())
    }));
    let argv = [] as [&str; 0];
    assert_eq!(app.execute(argv, RunOptions::default()).stdout, "unknown\n");
    let mut options = RunOptions::default();
    options.output.terminal_size = Some(TerminalSize {
        columns: 100,
        rows: 30,
    });
    assert_eq!(app.execute(argv, options.clone()).stdout, "100x30\n");
    let terminal = Host {
        tty: true,
        ..Host::default()
    };
    assert_eq!(
        app.run_with(argv, RunOptions::default(), &terminal).stdout,
        "120x40\n"
    );
    // Explicit dimensions win over the runtime's.
    assert_eq!(app.run_with(argv, options, &terminal).stdout, "100x30\n");
    assert_eq!(
        app.run_with(argv, RunOptions::default(), &Host::default())
            .stdout,
        "unknown\n"
    );
}

struct Legacy;
impl Plugin for Legacy {
    fn transform_argv(
        &self,
        command: &[String],
        argv: &mut Vec<OsString>,
        metadata: &mut serde_json::Map<String, Value>,
    ) -> Result<()> {
        if command != ["add"] {
            return Ok(());
        }
        let end = argv
            .iter()
            .position(|arg| arg == "--")
            .unwrap_or(argv.len());
        if let Some(index) = argv[..end].iter().position(|arg| arg == "--from-stdin") {
            argv.splice(index..=index, ["--body".into(), "-".into()]);
            metadata.insert("usedFromStdin".into(), true.into());
        }
        Ok(())
    }
}
struct Tag;
impl Plugin for Tag {
    fn transform_argv(
        &self,
        _command: &[String],
        _argv: &mut Vec<OsString>,
        metadata: &mut serde_json::Map<String, Value>,
    ) -> Result<()> {
        let earlier = metadata.contains_key("usedFromStdin");
        metadata.insert("tag".into(), json!({ "sawEarlier": earlier }));
        Ok(())
    }
}

#[test]
fn plugins_rewrite_leaf_arguments_and_pass_metadata() {
    let body = flag::string("body").stdin().required();
    let title = arg::string("title");
    let app = Cli::new("notes")
        .plugin(Legacy)
        .plugin(Tag)
        .command(
            Command::new("add")
                .inputs((title, body))
                .action(|ctx, (title, body), ()| {
                    if ctx.parse.metadata.contains_key("usedFromStdin") {
                        ctx.out.warn("Use --body - in place of --from-stdin.");
                    }
                    ctx.out.log(format!(
                        "{title}: {body} [{}] {}",
                        ctx.parse.flag("body").occurrences[0].spelling,
                        ctx.parse.metadata["tag"]["sawEarlier"]
                    ));
                    Ok(())
                }),
        )
        .command(
            Command::new("list")
                .arg(arg::string("filter").optional())
                .action(|ctx| {
                    ctx.out.log(ctx.parse.metadata.len());
                    Ok(())
                }),
        );
    let piped = || {
        let mut options = RunOptions::default();
        options.resolve.stdin = Some("Released".into());
        options
    };
    let legacy = app.execute(["add", "changelog", "--from-stdin"], piped());
    assert_eq!(
        legacy.stdout, "changelog: Released [--body] true\n",
        "{:?}",
        legacy.error
    );
    assert!(
        legacy
            .stderr
            .contains("Use --body - in place of --from-stdin.")
    );
    let current = app.execute(["add", "changelog", "--body", "-"], piped());
    assert_eq!(current.stdout, "changelog: Released [--body] false\n");
    assert_eq!(current.stderr, "");
    // A literal after `--` is user data.
    let literal = app.execute(["add", "--body", "Literal", "--", "--from-stdin"], piped());
    assert_eq!(literal.stdout, "--from-stdin: Literal [--body] false\n");
    // Other commands are left alone, and each run starts with empty metadata.
    assert_eq!(
        app.execute(["list", "--from-stdin"], piped())
            .error
            .unwrap()
            .code,
        "UNKNOWN_FLAG"
    );
    assert_eq!(app.execute(["list"], piped()).stdout, "1\n");
}

#[test]
fn inspect_reports_a_match_and_resumes_it_once() {
    let limit = flag::parse::<u32>("limit").env("LIMIT").default(20);
    let old = flag::boolean("legacy").deprecated("use --limit");
    let ran = Arc::new(Mutex::new(0));
    let counter = ran.clone();
    let app = Cli::new("reports").command(
        Command::new("repo").command(
            Command::new("export")
                .alias("x")
                .inputs((limit.clone(), old))
                .action(move |ctx, (limit, _), ()| {
                    *counter.lock().unwrap() += 1;
                    ctx.out.log(format!("Exporting {limit} rows"));
                    Ok(())
                }),
        ),
    );
    let Inspection::Match(found) = app.inspect(["repo", "x", "--legacy"], env(&[("LIMIT", "7")]))
    else {
        panic!("expected a match");
    };
    assert_eq!(found.path, ["repo", "export"]);
    assert_eq!(found.resolved.get(&limit).unwrap(), 7);
    assert_eq!(found.resolved.sources.flags["limit"].stage, Stage::Env);
    assert_eq!(found.resolved.deprecations.len(), 1);
    assert!(found.parse.flag("legacy").present);
    assert_eq!(*ran.lock().unwrap(), 0, "inspection runs nothing");
    let result = found.execute();
    assert_eq!(result.stdout, "Exporting 7 rows\n");
    assert!(result.stderr.contains("use --limit"), "{}", result.stderr);
    assert_eq!(*ran.lock().unwrap(), 1);
    // Dropping a match leaves the action unexecuted.
    drop(app.inspect(["repo", "export"], RunOptions::default()));
    assert_eq!(*ran.lock().unwrap(), 1);
}

#[test]
fn inspect_reports_every_other_outcome_without_output() {
    let name = flag::string("name").required();
    let first = flag::string("first");
    let app = Cli::new("app")
        .version("1.2.3")
        .command(
            Command::new("greet")
                .flag(name.clone())
                .flag(first.clone().group("Names"))
                .help_topic("names", "Names")
                .constrain(Constraint::conflicts(&name, &first))
                .action(|_| Ok(())),
        )
        .command(Command::new("group").command(Command::new("leaf").action(|_| Ok(()))));
    let inspect = |argv: &[&str]| app.inspect(argv.iter().copied(), RunOptions::default());
    assert!(matches!(
        inspect(&[]),
        Inspection::RootHelp {
            scope: HelpScope::Short
        }
    ));
    assert!(matches!(
        inspect(&["--help=all"]),
        Inspection::RootHelp {
            scope: HelpScope::All
        }
    ));
    assert!(
        matches!(inspect(&["--version"]), Inspection::RootVersion { version } if version == "1.2.3")
    );
    match inspect(&["greet", "--help"]) {
        Inspection::CommandHelp {
            path,
            schema,
            scope,
        } => {
            assert_eq!(
                (path, schema.name.as_str(), scope),
                (vec!["greet".to_owned()], "greet", HelpScope::Short)
            );
        }
        other => panic!("{other:?}"),
    }
    assert!(matches!(
        inspect(&["greet", "--help=names"]),
        Inspection::CommandHelp { scope: HelpScope::Topic { name, group }, .. } if name == "names" && group == "Names"
    ));
    // A group awaiting a subcommand asks for its help.
    assert!(
        matches!(inspect(&["group"]), Inspection::CommandHelp { path, .. } if path == ["group"])
    );
    match inspect(&["nope"]) {
        Inspection::DispatchError { error } => assert_eq!(
            (error.code.as_str(), error.exit_code),
            ("UNKNOWN_COMMAND", 2)
        ),
        other => panic!("{other:?}"),
    }
    match inspect(&["greet", "--bogus"]) {
        Inspection::CommandError { error, parse } => {
            assert_eq!(error.code, "UNKNOWN_FLAG");
            assert!(parse.is_none());
        }
        other => panic!("{other:?}"),
    }
    match inspect(&["greet", "--first", "x"]) {
        Inspection::CommandError { error, parse } => {
            assert_eq!(error.code, "REQUIRED_FLAG");
            assert!(parse.unwrap().flag("first").present);
        }
        other => panic!("{other:?}"),
    }
    // Constraints run when the match executes, not during inspection.
    let Inspection::Match(found) = inspect(&["greet", "--name", "a", "--first", "b"]) else {
        panic!("expected a match");
    };
    let result = found.execute();
    assert_eq!(code(&result), "CONFLICTING_FLAGS");
    assert!(result.stderr.contains("--name conflicts with --first"));
}

#[cfg(feature = "completion")]
#[test]
fn inspect_reports_completion_requests() {
    let app = Cli::new("app")
        .completions()
        .command(Command::new("run").action(|_| Ok(())));
    assert!(matches!(
        app.inspect(["--completions", "fish"], RunOptions::default()),
        Inspection::RootCompletions { shell } if shell == fujo::completion::Shell::Fish
    ));
    assert!(matches!(
        app.inspect(["__complete", "--", "ru"], RunOptions::default()),
        Inspection::DynamicCompletion { argv } if argv == ["--", "ru"]
    ));
    assert_eq!(
        code(
            &Cli::new("app")
                .completions()
                .command(Command::new("__complete"))
                .execute(["x"], RunOptions::default())
        ),
        "INVALID_SCHEMA"
    );
}

// --- Prompts

#[test]
fn a_password_prompt_is_hidden_exact_and_sensitive() {
    let token = flag::string("token")
        .prompt(Prompt::hidden("Token"))
        .required();
    assert!(token.schema().sensitive);
    let app = || noop(Command::new("login").flag(token.clone()));
    let resolved = app()
        .execute([] as [&str; 0], prompted([" s3cret ".into()]))
        .resolved
        .unwrap();
    assert_eq!(resolved.get(&token).unwrap(), " s3cret ");
    assert_eq!(resolved.sources.flags["token"].stage, Stage::Prompt);
    // An empty answer asks again. Skipping cancels instead of falling through.
    let resolved = app()
        .execute([] as [&str; 0], prompted(["".into(), "x".into()]))
        .resolved
        .unwrap();
    assert_eq!(resolved.get(&token).unwrap(), "x");
    let result = app().execute([] as [&str; 0], prompted([Answer::Skip]));
    assert_eq!((code(&result), result.exit_code), ("PROMPT_CANCELLED", 130));
    let result = app().execute([] as [&str; 0], prompted(["".into()]));
    assert_eq!((code(&result), result.exit_code), ("PROMPT_INVALID", 2));
    // The definition never carries a password default, and only text inputs take one.
    let definition = noop(Command::new("login").flag(token.clone())).definition();
    assert_eq!(
        definition["default"]["flags"][0]["prompt"]["kind"],
        "hidden"
    );
    assert_eq!(definition["default"]["flags"][0]["sensitive"], true);
    let mismatched = flag::boolean("yes").prompt(Prompt::hidden("Sure"));
    assert_eq!(
        code(
            &noop(Command::new("x").flag(mismatched))
                .execute([] as [&str; 0], prompted(["y".into()]))
        ),
        "CONSTRAINT_VIOLATED"
    );
}

#[test]
fn text_prompts_trim_and_apply_empty_answer_policies() {
    let ask = |prompt: Prompt, answers: Vec<Answer>| {
        let name = flag::string("name")
            .prompt(prompt)
            .default("fallback".into());
        let result =
            noop(Command::new("x").flag(name.clone())).execute([] as [&str; 0], prompted(answers));
        match result.resolved {
            Some(resolved) => Ok(resolved.get(&name).unwrap()),
            None => Err(result.error.unwrap().code),
        }
    };
    assert_eq!(
        ask(Prompt::input("Name"), vec!["  Ada  ".into()]),
        Ok("Ada".into())
    );
    assert_eq!(
        ask(Prompt::input("Name").trim(false), vec!["  Ada ".into()]),
        Ok("  Ada ".into())
    );
    // An empty answer skips by default, so resolution falls through.
    assert_eq!(
        ask(Prompt::input("Name"), vec!["   ".into()]),
        Ok("fallback".into())
    );
    assert_eq!(
        ask(Prompt::input("Name").default("Grace"), vec!["".into()]),
        Ok("Grace".into())
    );
    assert_eq!(
        ask(
            Prompt::input("Name").empty(EmptyAnswer::Accept),
            vec!["".into()]
        ),
        Ok("".into())
    );
    assert_eq!(
        ask(
            Prompt::input("Name").empty(EmptyAnswer::Retry),
            vec!["".into(), "Ada".into()]
        ),
        Ok("Ada".into())
    );
    // Validation sees the prepared text.
    let short = Prompt::input("Name").validate(|text| {
        if text.len() > 3 {
            Err(fujo::CliError::validation("TOO_LONG", "Too long"))
        } else {
            Ok(())
        }
    });
    assert_eq!(
        ask(short, vec![" Adaline ".into(), " Ada ".into()]),
        Ok("Ada".into())
    );
    // Policies belong to text prompts.
    let invalid = flag::boolean("yes").prompt(Prompt::confirm("Sure").empty(EmptyAnswer::Retry));
    assert_eq!(
        code(
            &noop(Command::new("x").flag(invalid))
                .execute([] as [&str; 0], prompted([true.into()]))
        ),
        "INVALID_SCHEMA"
    );
}

#[test]
fn a_prompt_gives_up_after_ten_rejected_answers() {
    let prompter = Arc::new(TestPrompter::new((0..20).map(|_| Answer::from("nope"))));
    let session = PromptSession::new(Some(prompter.clone()));
    let pick = Prompt::select("Pick", [Choice::new("a", "A"), Choice::new("b", "B")]);
    let error = session.ask::<String>(&pick).unwrap_err();
    assert_eq!(
        (error.code.as_str(), error.exit_code),
        ("PROMPT_INVALID", 2)
    );
    assert_eq!(error.message, "Too many invalid prompt answers");
    assert_eq!(prompter.prompts().len(), 10);
}

#[test]
fn multiselect_prompts_enforce_bounds() {
    let choices = || {
        [
            Choice::new("a", "A"),
            Choice::new("b", "B"),
            Choice::new("c", "C"),
        ]
    };
    let session =
        |answers: Vec<Answer>| PromptSession::new(Some(Arc::new(TestPrompter::new(answers))));
    let pick = Prompt::multiselect("Pick", choices()).min(1).max(2);
    let picked: Vec<String> = session(vec![
        json!([]).into(),
        json!(["a", "b", "c"]).into(),
        json!(["c", "a", "c"]).into(),
    ])
    .ask(&pick)
    .unwrap();
    assert_eq!(picked, ["c", "a"]);
    assert_eq!(
        format!("{:?}", pick.prepare(json!([]))),
        r#"Retry("Please select at least 1.")"#
    );
    assert_eq!(
        format!("{:?}", pick.prepare(json!(["a", "b", "c"]))),
        r#"Retry("Please select at most 2.")"#
    );
    assert_eq!(
        Prompt::input("x")
            .min(1)
            .validate_definition()
            .unwrap_err()
            .code,
        "INVALID_SCHEMA"
    );
}

#[test]
fn handlers_ask_questions_through_a_session() {
    let app = Cli::new("auth").default(Command::new("login").inputs(()).action(|ctx, (), ()| {
        let method: String = ctx.ask(&Prompt::select(
            "Method",
            [
                Choice::new("otp", "One-time code"),
                Choice::new("key", "Security key"),
            ],
        ))?;
        let code: String = ctx.ask(&Prompt::hidden("Code"))?;
        let remember: bool = ctx.ask(&Prompt::confirm("Remember this device?"))?;
        let note: String = ctx.ask(&Prompt::input("Note"))?;
        ctx.out.log(format!("{method} {code} {remember} [{note}]"));
        Ok(())
    }));
    let argv = [] as [&str; 0];
    let result = app.execute(
        argv,
        prompted(["otp".into(), " 12 ".into(), true.into(), "".into()]),
    );
    assert_eq!(result.stdout, "otp  12  true []\n", "{:?}", result.error);
    // Answers do not become inputs.
    assert!(result.resolved.unwrap().flags.is_empty());
    let result = app.execute(argv, RunOptions::default());
    let error = result.error.unwrap();
    assert_eq!(error.code, "PROMPT_UNAVAILABLE");
    assert_eq!(error.message, "Interactive input is unavailable");
    assert!(error.suggest.unwrap().contains("interactive terminal"));
    let result = app.execute(argv, prompted(["otp".into(), Answer::Cancel]));
    assert_eq!((code(&result), result.exit_code), ("PROMPT_CANCELLED", 130));
    let result = app.execute(argv, prompted(["otp".into(), "1".into(), Answer::Skip]));
    assert_eq!((code(&result), result.exit_code), ("PROMPT_CANCELLED", 130));
}

#[test]
fn schema_prompts_and_handler_questions_share_scripted_answers() {
    let name = flag::string("name")
        .prompt(Prompt::input("Name"))
        .required();
    let app = Cli::new("x").default(Command::new("x").inputs(name).action(|ctx, name, ()| {
        let sure: bool = ctx.ask(&Prompt::confirm("Sure?"))?;
        ctx.out.log(format!("{name} {sure}"));
        Ok(())
    }));
    let result = app.execute([] as [&str; 0], prompted(["Ada".into(), false.into()]));
    assert_eq!(result.stdout, "Ada false\n", "{:?}", result.error);
}

#[test]
fn a_session_answers_one_question_at_a_time() {
    struct Reentrant(Mutex<Option<PromptSession>>);
    impl fujo::prompt::PromptEngine for Reentrant {
        fn prompt(&self, _: &Prompt) -> Result<Option<Value>> {
            let session = self.0.lock().unwrap().clone().unwrap();
            let error = session.ask::<String>(&Prompt::input("Inner")).unwrap_err();
            Ok(Some(error.code.into()))
        }
    }
    let engine = Arc::new(Reentrant(Mutex::new(None)));
    let session = PromptSession::new(Some(engine.clone()));
    *engine.0.lock().unwrap() = Some(session.clone());
    assert_eq!(
        session.ask::<String>(&Prompt::input("Outer")).unwrap(),
        "PROMPT_BUSY"
    );
    // The session is free again afterwards.
    assert_eq!(
        session.ask::<String>(&Prompt::input("Again")).unwrap(),
        "PROMPT_BUSY"
    );
    struct Visible;
    impl fujo::prompt::PromptEngine for Visible {
        fn prompt(&self, _: &Prompt) -> Result<Option<Value>> {
            Ok(Some("typed".into()))
        }
        fn supports_hidden(&self) -> bool {
            false
        }
    }
    let session = PromptSession::new(Some(Arc::new(Visible)));
    assert_eq!(
        session.ask::<String>(&Prompt::input("Name")).unwrap(),
        "typed"
    );
    let error = session.ask::<String>(&Prompt::hidden("Token")).unwrap_err();
    assert_eq!(error.code, "PROMPT_UNSUPPORTED");
    assert_eq!(error.message, "Hidden input is unavailable");
}

// --- Help fixes

#[test]
fn a_help_topic_lists_the_arguments_of_its_group() {
    let topic = |command: Command, name: &str| run(command, &[&format!("--help={name}")]).stdout;
    // A group of arguments alone is a valid topic.
    assert_eq!(
        topic(grouped().help_topic("input", "Input"), "input"),
        "\
Input arguments:
  root  Project root [required]
"
    );
    // Arguments come before the flags of the same group, as on the full page.
    let mixed = grouped()
        .arg(
            arg::string("shard")
                .optional()
                .group("Runners")
                .describe("Shard to run"),
        )
        .arg(arg::string("seed").optional().group("Runners").hidden())
        .arg(
            arg::string("plan")
                .optional()
                .group("Runners")
                .stdin_with(StdinBinding::stdin_only()),
        );
    assert_eq!(
        topic(mixed, "runners"),
        "\
Runners arguments:
  shard  Shard to run

Runners options:
  --isolate       One process per checker [default: false]
  --jobs <value>  Parallel jobs
"
    );
}

#[test]
fn run_help_options_win_over_the_cli_defaults() {
    let text = "one two three four five six seven eight nine ten eleven twelve";
    let app = || {
        noop(
            Command::new("app")
                .describe(text)
                .flag(flag::boolean("zeta"))
                .flag(flag::boolean("alpha")),
        )
    };
    let help = |app: Cli, help: HelpOptions| {
        let options = {
            let mut v = RunOptions::default();
            v.help = help;
            v
        };
        app.execute(["--help"], options).stdout
    };
    let narrow = {
        let mut v = HelpOptions::default();
        v.width = 40;
        v
    };
    // An unset width inherits the CLI's. A width set by the run stays, even
    // when it equals the built-in default.
    let inherited = help(app().help(narrow.clone()), HelpOptions::default());
    assert!(inherited.contains("seven eight\nnine ten"), "{inherited}");
    let explicit = help(app().help(narrow), HelpOptions::default().width(80));
    assert!(explicit.contains(&format!("\n{text}\n")), "{explicit}");
    let declared = {
        let mut v = HelpOptions::default();
        v.flag_order = fujo::help::FlagOrder::Declaration;
        v
    };
    let inherited = help(app().help(declared.clone()), HelpOptions::default());
    assert!(
        inherited.find("--zeta").unwrap() < inherited.find("--alpha").unwrap(),
        "{inherited}"
    );
    let explicit = help(
        app().help(declared),
        HelpOptions::default().flag_order(fujo::help::FlagOrder::Alphabetical),
    );
    assert!(
        explicit.find("--alpha").unwrap() < explicit.find("--zeta").unwrap(),
        "{explicit}"
    );
}

#[test]
fn short_help_keeps_an_enabled_show_advanced_setting() {
    let shown = |help: &str| help.contains("--isolate") && help.contains("--trace");
    let advanced = || {
        let mut v = HelpOptions::default();
        v.show_advanced = true;
        v
    };
    let options = |help: HelpOptions| {
        let mut v = RunOptions::default();
        v.help = help;
        v
    };
    // Set for the run.
    let help = noop(grouped()).execute(["--help"], options(advanced()));
    assert!(shown(&help.stdout), "{}", help.stdout);
    assert!(!help.stdout.contains("--help=all"), "{}", help.stdout);
    // Set as the CLI's default.
    let app = || noop(grouped()).help(advanced());
    let help = app().execute(["--help"], RunOptions::default()).stdout;
    assert!(shown(&help), "{help}");
    // The run can turn the CLI's default off again, and `--help=all` still
    // lists everything.
    let off = || options(HelpOptions::default().show_advanced(false));
    let help = app().execute(["--help"], off()).stdout;
    assert!(!shown(&help), "{help}");
    assert!(shown(&app().execute(["--help=all"], off()).stdout));
    assert!(!shown(&run(grouped(), &["--help"]).stdout));
    assert!(shown(&run(grouped(), &["--help=all"]).stdout));
    // Help for a named command follows the same rule.
    let nested = Cli::new("app").command(grouped().action(|_| Ok(())));
    let help = nested.execute(["check", "--help"], options(advanced()));
    assert!(shown(&help.stdout), "{}", help.stdout);
}

#[test]
fn public_and_runtime_root_help_agree_in_every_program_shape() {
    for (default, named) in [(false, true), (true, false), (true, true)] {
        let global = flag::boolean("globalFlag");
        let mut app = Cli::new("tool")
            .flag(global.clone())
            .flag(flag::boolean("trace").advanced());
        if default {
            app = app.default(
                Command::new("tool")
                    .describe("Default description")
                    .flag(global)
                    .flag(flag::boolean("defaultOnly"))
                    .flag(flag::boolean("defaultTrace").advanced())
                    .action(|_| Ok(())),
            );
        }
        if named {
            app = app.command(
                Command::new("run")
                    .flag(flag::boolean("namedOnly"))
                    .action(|_| Ok(())),
            );
        }
        for (option, advanced) in [("-h", false), ("--help", false), ("--help=all", true)] {
            let direct = fujo::help::root_help(
                app.schema(),
                &HelpOptions::default().show_advanced(advanced),
            );
            let runtime = app.execute([option], RunOptions::default());
            assert!(runtime.success(), "{runtime:?}");
            assert_eq!(direct, runtime.stdout, "{default} {named} {option}");
            assert_eq!(direct.matches("--global-flag").count(), 1, "{direct}");
            assert_eq!(direct.contains("--trace"), advanced, "{direct}");
            assert_eq!(direct.contains("--default-only"), default, "{direct}");
            assert_eq!(
                direct.contains("--default-trace"),
                default && advanced,
                "{direct}"
            );
            assert_eq!(direct.contains("Default description"), default, "{direct}");
            assert_eq!(direct.contains("Commands:"), named, "{direct}");
            assert!(!direct.contains("--named-only"), "{direct}");
        }
    }
}

#[test]
fn root_help_lists_global_flags_without_a_default_command() {
    let app = Cli::new("tool")
        .flag(
            flag::string("colorMode")
                .alias("c")
                .describe("Select color mode"),
        )
        .flag(flag::boolean("trace").advanced())
        .flag(flag::boolean("internal").hidden())
        .command(Command::new("build").flag(flag::boolean("release")));
    let help = app.execute(["--help"], RunOptions::default()).stdout;
    assert!(help.contains("Global options:"), "{help}");
    assert!(help.contains("-c, --color-mode <value>"), "{help}");
    assert!(help.contains("Select color mode"), "{help}");
    assert!(help.contains("-h, --help"), "{help}");
    assert!(help.contains("--help=all"), "{help}");
    for flag in ["--trace", "--internal", "--release"] {
        assert!(!help.contains(flag), "{help}");
    }
    let advanced = app.execute(["--help=all"], RunOptions::default()).stdout;
    assert!(advanced.contains("--trace"), "{advanced}");
    assert!(!advanced.contains("--internal"), "{advanced}");
}

#[test]
fn root_help_renders_groups_and_keeps_ungrouped_flags_with_builtin_options() {
    let app = Cli::new("tool")
        .flag(flag::string("proxy").group("Network"))
        .flag(flag::string("color").group("Display"))
        .flag(flag::string("profile"))
        .command(Command::new("build"));
    let help = app.execute(["--help"], RunOptions::default()).stdout;
    let (grouped, global) = help.split_once("\nGlobal options:\n").unwrap();
    let (network, display) = grouped.split_once("\nDisplay options:\n").unwrap();
    assert!(network.contains("\nNetwork options:\n  --proxy"), "{help}");
    assert!(display.starts_with("  --color"), "{help}");
    assert!(
        global.contains("--profile") && global.contains("-h, --help"),
        "{help}"
    );
    assert!(
        !global.contains("--proxy") && !global.contains("--color"),
        "{help}"
    );

    let help = app
        .help(HelpOptions::default().group_order(["Display", "Network"]))
        .execute(["--help"], RunOptions::default())
        .stdout;
    assert!(
        help.find("\nDisplay options:\n").unwrap() < help.find("\nNetwork options:\n").unwrap(),
        "{help}"
    );
}

#[test]
fn root_help_for_a_default_schema_includes_global_flags_once() {
    let color = flag::string("color");
    let app = Cli::new("tool")
        .flag(color.clone())
        .flag(flag::boolean("diagnostics"))
        .default(Command::new("tool").flag(color));
    let help = fujo::help::root_help(app.schema(), &HelpOptions::default());
    assert!(help.contains("--diagnostics"), "{help}");
    assert_eq!(help.matches("--color <value>").count(), 1, "{help}");
}

#[test]
fn help_never_spells_a_flag_like_an_enabled_builtin() {
    let raw = flag::boolean("raw").alias("JSON").describe("Raw output");
    let build = || {
        Command::new("app")
            .flag(raw.clone())
            .flag(flag::boolean("Quiet").describe("Fewer lines"))
            .flag(flag::boolean("noConfig").describe("Ignore settings"))
            .flag(flag::boolean("dryRun").alias("skipWrites"))
    };
    let kebab = || HelpOptions::default().flag_spelling(FlagSpelling::Kebab);
    let app = noop(build()).config(ConfigSettings::new("app").no_config_flag());
    let options = {
        let mut v = RunOptions::default();
        v.help = kebab();
        v
    };
    // `--json`, `--quiet`, and `--no-config` belong to the CLI, so the flags
    // keep the spellings that reach them.
    for help in [
        app.execute(["--help"], options).stdout,
        app.execute(["--help"], RunOptions::default()).stdout,
    ] {
        assert!(help.contains("  --JSON, --raw  "), "{help}");
        assert!(help.contains("  --Quiet  "), "{help}");
        assert!(help.contains("  --noConfig  "), "{help}");
        assert!(!help.contains("  --json, "), "{help}");
    }
    let help = app.execute(["--help"], RunOptions::default()).stdout;
    assert!(help.contains("  --skipWrites, --dry-run  "), "{help}");
    let read = |argv: [&str; 1]| {
        let result = app.execute(argv, RunOptions::default());
        result.resolved.unwrap().get(&raw).unwrap()
    };
    assert!(read(["--JSON"]));
    assert!(!read(["--json"]));
    // A built-in that is off leaves the kebab spelling to the flag.
    let free = noop(build()).builtins(fujo::Builtins::none());
    let text = fujo::help::command_help(build().schema(), "app", &kebab(), Some(free.schema()));
    assert!(text.contains("  --json, --raw  "), "{text}");
    assert!(text.contains("  --quiet  "), "{text}");
    assert!(text.contains("  --no-config  "), "{text}");
    assert!(text.contains("  --skip-writes, --dry-run  "), "{text}");
}

#[test]
fn help_renders_constraints_at_any_width() {
    let all = flag::boolean("all");
    let name = arg::string("name").optional();
    let build = || {
        Command::new("rm")
            .flag(all.clone())
            .arg(name.clone())
            .constrain(Constraint::exactly_one((&all, &name)))
    };
    for width in [0, 1, 2, 3] {
        let options = {
            let mut v = RunOptions::default();
            v.help = {
                let mut v = HelpOptions::default();
                v.width = width;
                v
            };
            v
        };
        let help = noop(build()).execute(["--help"], options).stdout;
        assert!(
            help.contains("Constraints:\n  Supply\n  exactly\n  one\n  of\n  --all,\n  <name>\n"),
            "{width}: {help}"
        );
    }
    let help = run(build(), &["--help"]).stdout;
    assert!(
        help.contains("Constraints:\n  Supply exactly one of --all, <name>\n"),
        "{help}"
    );
}

#[test]
fn help_marks_the_spellings_that_take_a_separate_boolean_value() {
    let enabled = flag::boolean("enabled")
        .alias("e")
        .alias("on")
        .negatable()
        .separate_value();
    let build = || {
        Command::new("set")
            .flag(enabled.clone())
            .arg(arg::string("rest").optional())
    };
    let help = run(build(), &["--help"]).stdout;
    assert!(
        help.contains("  -e, --on [true|false], --enabled [true|false], --no-enabled\n"),
        "{help}"
    );
    // The hint follows what the parser takes: every positive long spelling.
    let read = |argv: &[&str]| {
        let resolved = run(build(), argv).resolved.unwrap();
        (
            resolved.get(&enabled).unwrap(),
            resolved.args.contains_key("rest"),
        )
    };
    assert_eq!(read(&["--on", "false"]), (false, false));
    assert_eq!(read(&["--enabled", "false"]), (false, false));
    assert_eq!(read(&["-e", "false"]), (true, true));
    assert_eq!(read(&["--no-enabled", "false"]), (false, true));
}

#[test]
fn the_command_header_shows_the_version_on_default_command_help() {
    let headed = || {
        let mut v = RunOptions::default();
        v.help = HelpOptions::default().command_header(true);
        v
    };
    let command = || {
        Command::new("tool")
            .describe("Build things")
            .action(|_| Ok(()))
    };
    // The default command is the program, so its name is not repeated.
    let alone = Cli::new("tool").version("2.1.0").default(command());
    let help = alone.execute(["--help"], headed()).stdout;
    assert!(
        help.starts_with("tool 2.1.0\n\nBuild things\n\nUsage: tool\n"),
        "{help}"
    );
    let help = alone.execute(["--help"], RunOptions::default()).stdout;
    assert!(help.starts_with("tool\n\nBuild things\n"), "{help}");
    // Beside named commands the default command's own page is headed too.
    let mixed = Cli::new("tool")
        .version("2.1.0")
        .default(command().arg(arg::string("target").optional()))
        .command(Command::new("build").action(|_| Ok(())));
    let help = mixed.execute(["x", "--help"], headed()).stdout;
    assert!(help.starts_with("tool 2.1.0\n\nBuild things\n"), "{help}");
    let help = mixed.execute(["build", "--help"], headed()).stdout;
    assert!(help.starts_with("tool 2.1.0\n\ntool build\n"), "{help}");
    // Without a version the header is the name alone.
    let plain = Cli::new("tool").default(command());
    let help = plain.execute(["--help"], headed()).stdout;
    assert!(help.starts_with("tool\n\nBuild things\n"), "{help}");
}

#[test]
fn help_omits_constraints_on_inputs_without_a_command_line_form() {
    let file = flag::path("file");
    let body = flag::string("body").stdin_with(StdinBinding::stdin_only());
    let note = arg::string("note")
        .optional()
        .stdin_with(StdinBinding::stdin_only());
    let title = arg::string("title").optional();
    let build = || {
        Command::new("add")
            .flag(file.clone())
            .flag(body.clone())
            .arg(title.clone())
            .constrain(Constraint::at_most_one((&file, &body)))
            .constrain(Constraint::conflicts(&file, &title))
    };
    let help = run(build(), &["--help"]).stdout;
    assert!(
        help.contains("Constraints:\n  --file conflicts with <title>\n\n"),
        "{help}"
    );
    assert!(!help.contains("body"), "{help}");
    // The parser has no such spelling, and the rule still holds.
    assert_eq!(code(&run(build(), &["--body", "x"])), "UNKNOWN_FLAG");
    let mut options = RunOptions::default();
    options.resolve.stdin = Some("piped".into());
    let result = noop(build()).execute(["--file", "a"], options);
    assert_eq!(code(&result), "CONFLICTING_FLAGS");
    // A stdin-only argument has no slot to name either.
    let positional = Command::new("add")
        .flag(file.clone())
        .arg(note.clone())
        .constrain(Constraint::conflicts(&file, &note));
    let help = run(positional, &["--help"]).stdout;
    assert!(help.contains("--file"), "{help}");
    assert!(!help.contains("note"), "{help}");
    assert!(!help.contains("Constraints:"), "{help}");
}

#[test]
fn an_interactive_password_override_marks_the_input_sensitive() {
    let token = flag::string("token").env("TOKEN");
    assert!(!token.schema().sensitive);
    let app = Cli::new("app").default(
        Command::new("login")
            .flag(token.clone())
            .interactive(|_| {
                Ok(BTreeMap::from([(
                    "token".into(),
                    Some(Prompt::hidden("Token")),
                )]))
            })
            .action(|_| Ok(())),
    );
    let argv = [] as [&str; 0];
    let resolved = app
        .execute(argv, prompted(["s3cret".into()]))
        .resolved
        .unwrap();
    // The handler reads the answer. Framework output does not.
    assert_eq!(resolved.get(&token).unwrap().as_deref(), Some("s3cret"));
    assert_eq!(resolved.json()["flags"]["token"], "[redacted]");
    assert!(!format!("{resolved:?}").contains("s3cret"));
    // The flag holds a secret for this run, whichever source supplied it.
    let mut options = prompted([]);
    options
        .resolve
        .env
        .insert("TOKEN".into(), "from-env".into());
    let resolved = app.execute(argv, options).resolved.unwrap();
    assert_eq!(resolved.get(&token).unwrap().as_deref(), Some("from-env"));
    assert_eq!(resolved.json()["flags"]["token"], "[redacted]");
    assert!(!format!("{resolved:?}").contains("from-env"));
}

#[test]
fn a_required_optional_value_flag_suggests_the_attached_form() {
    let mode = flag::string("mode")
        .optional_value("auto".into())
        .required();
    let app = noop(Command::new("x").flag(mode.clone()));
    let error = app
        .execute([] as [&str; 0], RunOptions::default())
        .error
        .unwrap();
    assert_eq!(error.code, "REQUIRED_FLAG");
    assert_eq!(error.suggest.as_deref(), Some("Provide --mode=<value>"));
    // The suggested spelling is the one the parser reads a value from.
    let resolved = app
        .execute(["--mode=fast"], RunOptions::default())
        .resolved
        .unwrap();
    assert_eq!(resolved.get(&mode).unwrap(), "fast");
    assert!(
        !app.execute(["--mode", "fast"], RunOptions::default())
            .success()
    );
}

#[test]
fn a_schema_input_prompt_hands_a_native_answer_to_the_decoder() {
    let argv = [] as [&str; 0];
    let port = flag::number("port")
        .prompt(Prompt::input("Port"))
        .required();
    let ask = |answer: Value| {
        noop(Command::new("x").flag(port.clone())).execute(argv, prompted([answer.into()]))
    };
    let resolved = ask(json!(42)).resolved.unwrap();
    assert_eq!(resolved.get(&port).unwrap(), 42.0);
    assert_eq!(resolved.sources.flags["port"].stage, Stage::Prompt);
    assert_eq!(
        ask(json!(" 8080 ")).resolved.unwrap().get(&port).unwrap(),
        8080.0
    );
    // An answer the decoder cannot read is an error, not a silent default.
    let defaulted = flag::number("port")
        .prompt(Prompt::input("Port"))
        .default(1.0);
    let result = noop(Command::new("x").flag(defaulted))
        .execute(argv, prompted([json!({"invalid": true}).into()]));
    assert_eq!(code(&result), "TYPE_MISMATCH");
    // A validator reads text, so a native answer cannot bypass it.
    let checked = flag::number("port")
        .prompt(Prompt::input("Port").validate(|_| Ok(())))
        .default(1.0);
    let resolved = noop(Command::new("x").flag(checked.clone()))
        .execute(argv, prompted([json!(42).into()]))
        .resolved
        .unwrap();
    assert_eq!(resolved.get(&checked).unwrap(), 1.0);
    // Passwords and handler questions stay text.
    let token = flag::string("token").prompt(Prompt::hidden("Token"));
    let result = noop(Command::new("x").flag(token)).execute(argv, prompted([json!(42).into()]));
    assert_eq!((code(&result), result.exit_code), ("PROMPT_INVALID", 2));
    let session = PromptSession::new(Some(Arc::new(TestPrompter::new([json!(42).into()]))));
    assert_eq!(
        session.ask::<f64>(&Prompt::input("Port")).unwrap_err().code,
        "PROMPT_INVALID"
    );
}

#[test]
fn a_collection_prompt_splits_a_text_answer_like_an_environment_value() {
    let argv = [] as [&str; 0];
    let regions = |prompt: Prompt| flag::array("region", value::string()).prompt(prompt);
    let open = regions(Prompt::multiselect("Regions", []));
    let custom = open
        .clone()
        .split_env(fujo::schema::Split::Delimiter(fujo::delimiter!(";")));
    // Each part is checked as a choice and counted against the bounds.
    let listed = regions(
        Prompt::multiselect(
            "Regions",
            [Choice::new("east", "East"), Choice::new("west", "West")],
        )
        .max(1),
    );
    for (input, answer, expected) in [
        (&open, json!("east, west"), vec!["east", "west"]),
        // An array answer is already split.
        (&open, json!(["east,west"]), vec!["east,west"]),
        (&open, json!(""), vec![]),
        (
            &custom,
            json!("east;west,north"),
            vec!["east", "west,north"],
        ),
        (&listed, json!("west"), vec!["west"]),
        (&listed, json!("east,west"), vec![]),
        (&listed, json!("north"), vec![]),
    ] {
        let result = noop(Command::new("x").flag(input.clone()))
            .execute(argv, prompted([answer.clone().into()]));
        let resolved = result.resolved.unwrap();
        assert_eq!(resolved.get(input).unwrap(), expected, "{answer}");
    }
}

#[test]
fn hidden_input_is_opt_in_for_prompt_engines() {
    use fujo::prompt::PromptEngine;
    // An engine written for visible text implements only `prompt`.
    struct Plain(Mutex<Vec<String>>);
    impl PromptEngine for Plain {
        fn prompt(&self, prompt: &Prompt) -> Result<Option<Value>> {
            self.0.lock().unwrap().push(prompt.message.clone());
            Ok(Some("typed in the clear".into()))
        }
    }
    let engine = Arc::new(Plain(Mutex::new(vec![])));
    let session = PromptSession::new(Some(engine.clone()));
    assert_eq!(
        session.ask::<String>(&Prompt::input("Name")).unwrap(),
        "typed in the clear"
    );
    let error = session.ask::<String>(&Prompt::hidden("Token")).unwrap_err();
    assert_eq!(error.code, "PROMPT_UNSUPPORTED");
    let token = flag::string("token")
        .prompt(Prompt::hidden("Secret"))
        .default("fallback".into());
    let mut options = RunOptions::default();
    options.resolve.prompter = Some(engine.clone());
    let result = noop(Command::new("login").flag(token)).execute([] as [&str; 0], options);
    assert_eq!(code(&result), "PROMPT_UNSUPPORTED");
    // The engine never saw a password prompt.
    assert_eq!(*engine.0.lock().unwrap(), ["Name"]);
    assert!(TestPrompter::new([]).supports_hidden());
}

#[test]
fn a_session_reports_one_outcome_for_a_rejected_answer() {
    // An engine that checks answers itself and does not ask again.
    struct Strict;
    impl fujo::prompt::PromptEngine for Strict {
        fn prompt(&self, _: &Prompt) -> Result<Option<Value>> {
            Err(fujo::CliError::validation(
                "CONSTRAINT_VIOLATED",
                "Answer yes or no",
            ))
        }
    }
    let sure = Prompt::confirm("Sure?");
    let by_engine = PromptSession::new(Some(Arc::new(Strict)))
        .ask::<bool>(&sure)
        .unwrap_err();
    let by_prompt = PromptSession::new(Some(Arc::new(TestPrompter::new(["maybe".into()]))))
        .ask::<bool>(&sure)
        .unwrap_err();
    for error in [by_engine, by_prompt] {
        assert_eq!(
            (error.code.as_str(), error.exit_code),
            ("PROMPT_INVALID", 2)
        );
        assert_eq!(error.message, "Too many invalid prompt answers");
    }
    // Other failures are not answers and pass through.
    struct Broken;
    impl fujo::prompt::PromptEngine for Broken {
        fn prompt(&self, _: &Prompt) -> Result<Option<Value>> {
            Err(fujo::CliError::new("IO_ERROR", "tty gone"))
        }
    }
    let error = PromptSession::new(Some(Arc::new(Broken)))
        .ask::<bool>(&sure)
        .unwrap_err();
    assert_eq!(error.code, "IO_ERROR");
    let error = PromptSession::new(Some(Arc::new(TestPrompter::new([Answer::Cancel]))))
        .ask::<bool>(&sure)
        .unwrap_err();
    assert_eq!(
        (error.code.as_str(), error.exit_code),
        ("PROMPT_CANCELLED", 130)
    );
    // Input resolution keeps reporting the engine's own error.
    let yes = flag::boolean("yes").prompt(sure);
    let mut options = RunOptions::default();
    options.resolve.prompter = Some(Arc::new(Strict));
    let result = noop(Command::new("x").flag(yes)).execute([] as [&str; 0], options);
    assert_eq!(code(&result), "CONSTRAINT_VIOLATED");
    assert_eq!(result.error.unwrap().message, "Answer yes or no");
}

#[test]
fn a_type_mismatch_never_quotes_a_secret_answer() {
    let session =
        |answer: &str| PromptSession::new(Some(Arc::new(TestPrompter::new([answer.into()]))));
    for prompt in [Prompt::hidden("Token"), Prompt::input("Token").secret()] {
        let error = session("hunter2").ask::<bool>(&prompt).unwrap_err();
        assert_eq!(error.code, "PROMPT_TYPE_MISMATCH");
        assert_eq!(
            error.message,
            "The answer to 'Token' has an unexpected type"
        );
        assert!(!format!("{error:?}").contains("hunter2"));
    }
    // A visible answer keeps the detail that explains the mismatch.
    let error = session("soon")
        .ask::<bool>(&Prompt::input("When"))
        .unwrap_err();
    assert!(
        error
            .message
            .starts_with("The answer to 'When' has an unexpected type: "),
        "{}",
        error.message
    );
    // Nothing a handler's failed question prints carries the secret.
    let app = Cli::new("auth").default(Command::new("login").inputs(()).action(|ctx, (), ()| {
        let _: bool = ctx.ask(&Prompt::hidden("Token"))?;
        Ok(())
    }));
    let result = app.execute([] as [&str; 0], prompted(["hunter2".into()]));
    assert_eq!(code(&result), "PROMPT_TYPE_MISMATCH");
    assert!(!result.stderr.contains("hunter2"), "{}", result.stderr);
    assert!(!format!("{:?}", result.error).contains("hunter2"));
}

#[test]
fn a_required_input_suggestion_names_its_first_environment_variable() {
    let token = flag::string("token").env("A").env("B").required();
    let app = noop(Command::new("x").flag(token.clone()));
    let error = app
        .execute([] as [&str; 0], RunOptions::default())
        .error
        .unwrap();
    assert_eq!(
        error.suggest.as_deref(),
        Some("Provide --token <value> or set A")
    );
    // Either variable supplies the value.
    let resolved = app
        .execute([] as [&str; 0], env(&[("B", "from-b")]))
        .resolved
        .unwrap();
    assert_eq!(resolved.get(&token).unwrap(), "from-b");
}

#[test]
fn a_secret_prompt_marks_its_input_sensitive() {
    // Attached to the declaration.
    let token = flag::string("token").prompt(Prompt::input("Token").secret());
    assert!(token.schema().sensitive);
    let app = Cli::new("app").default(Command::new("login").flag(token.clone()).action(|_| Ok(())));
    let argv = [] as [&str; 0];
    let resolved = app
        .execute(argv, prompted(["s3cret".into()]))
        .resolved
        .unwrap();
    assert_eq!(resolved.get(&token).unwrap().as_deref(), Some("s3cret"));
    assert_eq!(resolved.json()["flags"]["token"], "[redacted]");
    assert!(!format!("{resolved:?}").contains("s3cret"));

    // Chosen for one run by the interactive callback.
    let plain = flag::string("token");
    assert!(!plain.schema().sensitive);
    let app = Cli::new("app").default(
        Command::new("login")
            .flag(plain.clone())
            .interactive(|_| {
                Ok(BTreeMap::from([(
                    "token".into(),
                    Some(Prompt::input("Token").secret()),
                )]))
            })
            .action(|_| Ok(())),
    );
    let resolved = app
        .execute(argv, prompted(["s3cret".into()]))
        .resolved
        .unwrap();
    assert_eq!(resolved.get(&plain).unwrap().as_deref(), Some("s3cret"));
    assert_eq!(resolved.json()["flags"]["token"], "[redacted]");
    assert!(!format!("{resolved:?}").contains("s3cret"));
}

// --- Review fixes: dispatch

#[test]
fn a_hyphen_value_is_owned_in_the_scope_of_the_routed_command() {
    // Sibling commands declare one name differently, in either order.
    let build = |hyphen_first: bool| {
        let raw = flag::string("raw").allow_hyphen_values();
        let key = raw.clone();
        let search = Command::new("search").flag(raw).action(move |ctx| {
            ctx.out.log(ctx.get(&key)?.unwrap_or_default());
            Ok(())
        });
        let show = Command::new("show")
            .flag(flag::boolean("raw"))
            .action(|ctx| {
                ctx.out.log("shown");
                Ok(())
            });
        let app = Cli::new("app").version("1.0.0");
        if hyphen_first {
            app.command(search).command(show)
        } else {
            app.command(show).command(search)
        }
    };
    for hyphen_first in [true, false] {
        let app = build(hyphen_first);
        let run = |argv: &[&str]| app.execute(argv.iter().copied(), RunOptions::default());
        for value in ["--help", "--json", "--version", "-q", "-h"] {
            let result = run(&["search", "--raw", value]);
            assert_eq!(
                result.stdout,
                format!("{value}\n"),
                "{hyphen_first} {value} {:?}",
                result.error
            );
        }
        let help = run(&["show", "--raw", "--help"]);
        assert!(
            help.stdout.contains("Usage: app show"),
            "{hyphen_first} {} {:?}",
            help.stdout,
            help.error
        );
        assert_eq!(run(&["show", "--raw", "--version"]).stdout, "1.0.0\n");
        let json = run(&["show", "--raw", "--json"]);
        assert_eq!(
            (json.stdout.as_str(), json.stderr.as_str()),
            ("", "shown\n"),
            "{hyphen_first} {:?}",
            json.error
        );
        // The flag may precede the command it belongs to.
        assert_eq!(run(&["--raw", "--help", "search"]).stdout, "--help\n");
    }
}

#[test]
fn hyphen_value_ownership_follows_inheritance_defaults_and_failed_routes() {
    let token = flag::string("token").alias("t").allow_hyphen_values();
    let run = || {
        let key = token.clone();
        Command::new("run")
            .alias("r")
            .flag(token.clone())
            .action(move |ctx| {
                ctx.out.log(ctx.get(&key)?.unwrap_or_default());
                Ok(())
            })
    };
    let inspect = |app: &Cli, argv: &[&str]| -> String {
        match app.inspect(argv.iter().copied(), RunOptions::default()) {
            Inspection::Match(found) => format!(
                "{} {}",
                found.path.join("/"),
                found.resolved.get(&token).unwrap().unwrap_or_default()
            ),
            Inspection::RootVersion { .. } => "version".into(),
            Inspection::CommandHelp { path, .. } => format!("help {}", path.join("/")),
            Inspection::DispatchError { error } | Inspection::CommandError { error, .. } => {
                error.code
            }
            other => format!("{other:?}"),
        }
    };
    // A propagated flag owns its value in the leaf that inherits it.
    let app = Cli::new("demo").version("1").command(
        Command::new("parent")
            .flag(token.clone().propagate())
            .command(Command::new("middle").command(Command::new("inherited").action(|_| Ok(())))),
    );
    assert_eq!(
        inspect(&app, &["parent", "middle", "-t", "--version", "inherited"]),
        "parent/middle/inherited --version"
    );
    // A named route's value is not the default command's option, and the
    // default's flags do not apply where routing fails.
    let app = Cli::new("demo")
        .version("1")
        .default(
            Command::new("fallback")
                .flag(flag::string("mode"))
                .action(|_| Ok(())),
        )
        .command(run())
        .command(Command::new("group").command(Command::new("child").action(|_| Ok(()))));
    assert_eq!(inspect(&app, &["--token", "--mode", "run"]), "run --mode");
    assert_eq!(inspect(&app, &["run", "-t", "--json"]), "run --json");
    assert_eq!(
        inspect(&app, &["group", "unknown", "-t", "--version"]),
        "version"
    );
    let app = Cli::new("demo").version("1").default(run());
    assert_eq!(inspect(&app, &["-t", "--quiet", "--version"]), "version");
    assert_eq!(inspect(&app, &["-t", "--version"]), " --version");
    // The `help` word and a real config path do not hide the route.
    let app = Cli::new("demo")
        .version("1")
        .config(ConfigSettings::new("demo"))
        .command(run());
    assert_eq!(
        inspect(&app, &["help", "r", "--token", "--version"]),
        "help run"
    );
    assert_eq!(inspect(&app, &["--token", "r", "--version"]), "version");
    for (argv, value) in [
        (
            &[
                "--config",
                "config.json",
                "--token",
                "--config=operand",
                "r",
            ][..],
            "--config=operand\n",
        ),
        (
            &["--token", "--config", "--config", "config.json", "r"],
            "--config\n",
        ),
    ] {
        let host = Host {
            files: BTreeMap::from([
                ("config.json".into(), "{}".into()),
                ("/project/config.json".into(), "{}".into()),
            ]),
            ..Host::default()
        };
        let result = app.run_with(argv.iter().copied(), RunOptions::default(), &host);
        assert_eq!(result.stdout, value, "{argv:?} {:?}", result.error);
        assert_eq!(host.read.lock().unwrap().len(), 1, "{argv:?}");
    }
}

#[test]
fn a_version_alias_cannot_take_an_enabled_built_in_short_flag() {
    let build = |alias: char| {
        Cli::new("app")
            .version("1.2.3")
            .version_alias(alias)
            .default(Command::new("app").action(|ctx| {
                ctx.out.log("ran");
                Ok(())
            }))
    };
    for alias in ['q', 'h'] {
        let app = build(alias);
        let error = app.validate().unwrap_err();
        assert_eq!(error.code, "RESERVED_FLAG", "{alias}");
        assert_eq!(
            error.message,
            format!("Version alias -{alias} conflicts with a built-in flag")
        );
        assert_eq!(app.schema().validate().unwrap_err().code, "RESERVED_FLAG");
        let result = app.execute([format!("-{alias}")], RunOptions::default());
        assert_eq!(code(&result), "RESERVED_FLAG", "{alias}");
        assert_eq!(result.stdout, "");
    }
    // Other letters stay valid, and a released built-in frees its letter.
    assert!(build('v').validate().is_ok());
    let freed = build('q').builtins(fujo::cli::Builtins {
        quiet: false,
        ..Default::default()
    });
    assert!(freed.schema().validate().is_ok());
    assert_eq!(
        freed.execute(["-q"], RunOptions::default()).stdout,
        "1.2.3\n"
    );
    // Without a version there is no version flag to collide.
    let unversioned = Cli::new("app")
        .version_alias('q')
        .default(Command::new("app").action(|_| Ok(())));
    assert!(unversioned.validate().is_ok());
    assert!(unversioned.schema().validate().is_ok());
}

#[test]
fn a_named_help_topic_is_shown_despite_a_config_flag_without_a_path() {
    let since = flag::string("since").group("Range");
    let app = Cli::new("app").config(ConfigSettings::new("app")).command(
        Command::new("log")
            .flag(since)
            .help_topic("range", "Range")
            .action(|_| Ok(())),
    );
    let run = |argv: &[&str]| app.execute(argv.iter().copied(), RunOptions::default());
    for argv in [
        &["log", "--help=range", "--config"][..],
        &["log", "--config", "--help=range"],
        &["log", "--help", "--config"],
    ] {
        let result = run(argv);
        assert!(result.success(), "{argv:?} {:?}", result.error);
        assert!(
            result.stdout.contains("--since"),
            "{argv:?} {}",
            result.stdout
        );
    }
    assert!(matches!(
        app.inspect(["log", "--help=range", "--config"], RunOptions::default()),
        Inspection::CommandHelp { scope: HelpScope::Topic { name, .. }, .. } if name == "range"
    ));
    // Without recognised help the config error stands.
    for argv in [
        &["log", "--config"][..],
        &["log", "--help=bogus", "--config"],
        &["nope", "--config"],
    ] {
        let result = run(argv);
        assert_eq!(code(&result), "MISSING_VALUE", "{argv:?}");
        assert_eq!(result.error.unwrap().message, "--config requires a path");
    }
}

#[test]
fn a_match_reports_the_inputs_it_executes_with() {
    let limit = flag::parse::<u32>("limit").default(20);
    let app = Cli::new("reports").command(Command::new("export").inputs(limit.clone()).action(
        |ctx, limit, ()| {
            ctx.out.log(format!("Exporting {limit} rows"));
            Ok(())
        },
    ));
    let inspect = || {
        let Inspection::Match(mut found) =
            app.inspect(["export", "--limit", "5"], RunOptions::default())
        else {
            panic!("expected a match");
        };
        // The public copy is for reading. Replacing it changes nothing.
        found.resolved = Default::default();
        found.parse = Default::default();
        found
    };
    let result = inspect().execute();
    assert_eq!(result.stdout, "Exporting 5 rows\n");
    assert_eq!(result.resolved.unwrap().get(&limit).unwrap(), 5);
    let result = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(inspect().execute_async());
    assert_eq!(result.stdout, "Exporting 5 rows\n");
    assert_eq!(result.resolved.unwrap().get(&limit).unwrap(), 5);
}

#[cfg(feature = "completion")]
#[test]
fn a_completion_fallback_status_stays_with_its_own_run() {
    let app = Cli::new("app")
        .completions()
        .command(Command::new("run").action(|_| Ok(())));
    let channel = fujo::Output::capture(OutputOptions::default());
    let options = || {
        let mut v = RunOptions::default();
        v.channel = Some(channel.clone());
        v
    };
    let fallback = app.execute(["__complete", "--", ""], options());
    assert_eq!((fallback.exit_code, fallback.error.is_none()), (1, true));
    let later = app.execute(["run"], options());
    assert_eq!(later.exit_code, 0);
    assert!(later.success());
    assert_eq!(channel.exit_code(), 0);
}

#[test]
fn an_interactive_secret_prompt_redacts_an_error_kept_from_before_it() {
    type Token = fujo::schema::Flag<String>;
    fn rejecting(token: Token) -> Token {
        token.env("TOKEN").validate(|value| {
            Err(fujo::CliError::validation(
                "CONSTRAINT_VIOLATED",
                format!("Rejected {value}"),
            ))
        })
    }
    let run = |token: Token, chosen: Option<Prompt>, argv: &[&str]| {
        let mut command = Command::new("login").flag(token);
        if let Some(prompt) = chosen {
            command = command
                .interactive(move |_| Ok(BTreeMap::from([("token".into(), Some(prompt.clone()))])));
        }
        let prompter = Arc::new(TestPrompter::new(["retyped".into()]));
        let mut options = RunOptions::default();
        options.resolve.prompter = Some(prompter.clone());
        options.resolve.env.insert("TOKEN".into(), "hunter2".into());
        let result = Cli::new("app")
            .default(command.action(|_| Ok(())))
            .execute(argv.iter().copied(), options);
        // The rejected value is final. Nothing asks for another one.
        assert!(prompter.prompts().is_empty());
        result
    };
    // Without a secret prompt the validator's own words are reported.
    let plain = run(rejecting(flag::string("token")), None, &[]);
    assert!(plain.stderr.contains("Rejected hunter2"), "{plain:?}");
    // A prompt attached to the declaration redacts them.
    let declared = run(
        rejecting(flag::string("token").prompt(Prompt::hidden("Token"))),
        None,
        &[],
    );
    let expected = declared.error.clone().unwrap();
    assert_eq!(expected.message, "Invalid value for --token: [redacted]");
    assert_eq!(expected.code, "CONSTRAINT_VIOLATED");
    assert_eq!(expected.details, Some(json!({ "flag": "token" })));
    for prompt in [Prompt::hidden("Token"), Prompt::input("Token").secret()] {
        for argv in [&[][..], &["--json"]] {
            let result = run(rejecting(flag::string("token")), Some(prompt.clone()), argv);
            assert!(!format!("{result:?}").contains("hunter2"), "{result:?}");
            // The failure and the input it belongs to are still reported.
            assert_eq!(result.error.as_ref(), Some(&expected), "{result:?}");
        }
    }
    // A prompt that hides nothing leaves the message alone.
    let visible = run(
        rejecting(flag::string("token")),
        Some(Prompt::input("Token")),
        &[],
    );
    assert!(visible.stderr.contains("Rejected hunter2"), "{visible:?}");
}

#[test]
fn an_interactive_secret_prompt_redacts_every_failure_of_its_input() {
    struct Unreadable;
    impl FileSystem for Unreadable {
        fn stat(&self, path: &Path) -> Result<Option<fujo::schema::PathType>> {
            Err(fujo::CliError::new(
                "IO_ERROR",
                format!("Cannot read {}", path.display()),
            ))
        }
        fn mkdir(&self, _: &Path) -> Result<()> {
            Ok(())
        }
    }
    let argv = [] as [&str; 0];
    let choosing = |command: Command, name: &'static str, prompt: Prompt| {
        noop(
            command.interactive(move |_| Ok(BTreeMap::from([(name.into(), Some(prompt.clone()))]))),
        )
    };

    // Only the input the prompt belongs to is redacted.
    let rejected = |name: &str, variable: &str| {
        flag::string(name).env(variable).validate(|value| {
            Err(fujo::CliError::validation(
                "CONSTRAINT_VIOLATED",
                format!("Rejected {value}"),
            ))
        })
    };
    let error = choosing(
        Command::new("app")
            .flag(rejected("region", "REGION"))
            .flag(rejected("token", "TOKEN")),
        "token",
        Prompt::hidden("Token"),
    )
    .execute(argv, env(&[("REGION", "eu-1"), ("TOKEN", "hunter2")]))
    .error
    .unwrap();
    assert_eq!(
        error.message,
        "Multiple validation errors (2):\n  - Invalid value for --region: Rejected eu-1\n  - Invalid value for --token: [redacted]"
    );
    assert!(!format!("{error:?}").contains("hunter2"), "{error:?}");

    // An indexed environment count is quoted by its own diagnostics.
    let keys = || {
        flag::array("key", value::string())
            .env_indexed(IndexedEnv::values("KEY_COUNT", "KEY_{index}"))
    };
    let secret = Prompt::multiselect("Keys", [Choice::new("a", "A")]).secret();
    for count in ["hunter2", "99999999999999999999"] {
        let options = || env(&[("KEY_COUNT", count)]);
        let declared = noop(Command::new("app").flag(keys().sensitive()))
            .execute(argv, options())
            .error
            .unwrap();
        assert!(declared.message.contains("'[redacted]'"), "{declared:?}");
        let chosen = choosing(Command::new("app").flag(keys()), "key", secret.clone())
            .execute(argv, options())
            .error
            .unwrap();
        assert_eq!(chosen, declared);
    }

    // A path check runs after the prompt and reports the same input.
    let checked = || flag::path("keyfile").path_checks(fujo::schema::PathChecks::file());
    let options = || {
        let mut options = prompted(["/vault/hunter2".into()]);
        options.resolve.filesystem = Some(Arc::new(Unreadable));
        options
    };
    let declared = noop(Command::new("app").flag(checked().prompt(Prompt::hidden("Key file"))))
        .execute(argv, options())
        .error
        .unwrap();
    assert_eq!(declared.message, "Invalid value for --keyfile: [redacted]");
    let chosen = choosing(
        Command::new("app").flag(checked()),
        "keyfile",
        Prompt::hidden("Key file"),
    )
    .execute(argv, options())
    .error
    .unwrap();
    assert_eq!(chosen, declared);
}

#[test]
fn a_question_with_an_explicit_skip_policy_yields_the_empty_string() {
    let ask = |prompt: &Prompt, answer: Answer| {
        PromptSession::new(Some(Arc::new(TestPrompter::new([answer])))).ask::<String>(prompt)
    };
    let skip = Prompt::input("Name").empty(EmptyAnswer::Skip);
    assert_eq!(ask(&skip, "".into()).unwrap(), "");
    assert_eq!(ask(&skip, "   ".into()).unwrap(), "");
    assert_eq!(ask(&skip, " Ada ".into()).unwrap(), "Ada");
    // A skipped answer is not an answer, so the validator never reads it.
    let checked = skip.clone().validate(|text| {
        if text.is_empty() {
            Err(fujo::CliError::validation("EMPTY", "Enter a name"))
        } else {
            Ok(())
        }
    });
    assert_eq!(ask(&checked, "".into()).unwrap(), "");
    assert_eq!(
        ask(&checked.clone().empty(EmptyAnswer::Accept), "".into())
            .unwrap_err()
            .code,
        "PROMPT_INVALID"
    );
    // An engine that gives no answer still cancels the question.
    let error = ask(&skip, Answer::Skip).unwrap_err();
    assert_eq!(
        (error.code.as_str(), error.exit_code),
        ("PROMPT_CANCELLED", 130)
    );
    let error = ask(&skip, Answer::Cancel).unwrap_err();
    assert_eq!(
        (error.code.as_str(), error.exit_code),
        ("PROMPT_CANCELLED", 130)
    );
    // On an input the same policy falls through to the default.
    let name = flag::string("name").prompt(skip).default("fallback".into());
    let resolved = noop(Command::new("app").flag(name.clone()))
        .execute([] as [&str; 0], prompted(["".into()]))
        .resolved
        .unwrap();
    assert_eq!(resolved.get(&name).unwrap(), "fallback");
    assert_eq!(resolved.sources.flags["name"].stage, Stage::Default);
}

#[test]
fn a_flag_order_set_for_the_run_outranks_a_flag_comparator_from_the_cli() {
    use fujo::help::FlagOrder;
    let app = noop(
        Command::new("app")
            .flag(flag::boolean("mango"))
            .flag(flag::boolean("zebra"))
            .flag(flag::boolean("apple")),
    )
    .help(HelpOptions::default().sort_flags(|a, b| b.cmp(a)));
    let order = |help: HelpOptions| {
        let options = {
            let mut v = RunOptions::default();
            v.help = help;
            v
        };
        let help = app.execute(["--help"], options).stdout;
        let mut names = ["apple", "mango", "zebra"];
        names.sort_by_key(|name| help.find(&format!("--{name}")).unwrap());
        names
    };
    let reversed = ["zebra", "mango", "apple"];
    assert_eq!(order(HelpOptions::default()), reversed);
    // Unlike DreamCLI, where an inherited `sortFlags` wins over the run's
    // `flagOrder`, a pinned order drops the CLI's comparator.
    assert_eq!(
        order(HelpOptions::default().flag_order(FlagOrder::Alphabetical)),
        ["apple", "mango", "zebra"]
    );
    assert_eq!(
        order(HelpOptions::default().flag_order(FlagOrder::Declaration)),
        ["mango", "zebra", "apple"]
    );
    // The run replaces the comparator with one of its own.
    assert_eq!(
        order(HelpOptions::default().sort_flags(|a, b| a.cmp(b))),
        ["apple", "mango", "zebra"]
    );
    // A comparator set for the run still wins over the run's own order.
    assert_eq!(
        order(
            HelpOptions::default()
                .flag_order(FlagOrder::Alphabetical)
                .sort_flags(|a, b| b.cmp(a))
        ),
        reversed
    );
}

#[test]
fn a_required_input_suggestion_names_every_source_but_a_prompt() {
    let suggestion = |name: fujo::schema::Flag<String, fujo::schema::Required>| {
        let error = noop(Command::new("x").flag(name))
            .execute([] as [&str; 0], RunOptions::default())
            .error
            .unwrap();
        assert_eq!(error.code, "REQUIRED_FLAG");
        error.suggest.unwrap()
    };
    let prompted = || flag::string("name").prompt(Prompt::input("Name"));
    assert_eq!(suggestion(prompted().required()), "Provide --name <value>");
    assert_eq!(
        suggestion(
            prompted()
                .stdin()
                .env("NAME")
                .config("user.name")
                .required()
        ),
        "Provide --name <value>, pipe a value to stdin or pass --name -, set NAME, or add user.name to config"
    );
}

#[test]
fn a_flag_shaped_variadic_value_does_not_take_the_word_after_it() {
    use fujo::parse::hyphen_operands;
    let items = flag::array("items", value::string()).variadic();
    let path = flag::string("path").alias("p").allow_hyphen_values();
    let verbose = flag::boolean("verbose");
    let build = || {
        Command::new("app")
            .flag(items.clone())
            .flag(path.clone())
            .flag(verbose.clone())
    };
    let flags = [
        items.clone().into_schema(),
        path.clone().into_schema(),
        verbose.clone().into_schema(),
    ];
    let owned = |argv: &[&str]| {
        let argv: Vec<OsString> = argv.iter().map(OsString::from).collect();
        hyphen_operands(&argv, &flags, ParseOptions::default())
    };
    let values = |argv: &[&str]| {
        let result = run(build(), argv);
        let resolved = result
            .resolved
            .unwrap_or_else(|| panic!("{argv:?} {:?}", result.error));
        (
            resolved.get(&items).unwrap(),
            resolved.get(&path).unwrap(),
            resolved.get(&verbose).unwrap(),
        )
    };
    // `-zp` is the first value of `--items`, so its `p` takes nothing.
    assert_eq!(owned(&["--items", "-zp", "--verbose"]), [false; 3]);
    assert_eq!(
        values(&["--items", "-zp", "--verbose"]),
        (vec!["-zp".to_owned()], None, true)
    );
    assert_eq!(
        values(&["--items", "-zp", "more", "--verbose"]),
        (vec!["-zp".to_owned(), "more".to_owned()], None, true)
    );
    // A cluster that is not a value of `--items` still owns the next word.
    assert_eq!(
        owned(&["--items", "a", "-p", "--verbose"]),
        [false, false, false, true]
    );
    assert_eq!(
        values(&["--items", "a", "-p", "--verbose"]),
        (vec!["a".to_owned()], Some("--verbose".to_owned()), false)
    );
    assert_eq!(
        owned(&["--items=a", "-p", "--verbose"]),
        [false, false, true]
    );
    // A known spelling is never the first value, so it keeps its operand.
    assert_eq!(owned(&["--items", "-p", "--verbose"]), [false, false, true]);
    assert_eq!(
        code(&run(build(), &["--items", "-p", "--verbose"])),
        "MISSING_VALUE"
    );
    // The built-in after such a value is read as a built-in.
    let help = run(build(), &["--items", "-zp", "--help"]);
    assert!(help.stdout.contains("Usage: app"), "{:?}", help.error);
}

#[test]
fn a_hyphen_value_is_owned_past_a_built_in_between_the_config_flag_and_its_path() {
    let token = flag::string("token").allow_hyphen_values();
    let key = token.clone();
    let app = Cli::new("demo")
        .builtins(fujo::cli::Builtins {
            explain: true,
            ..Default::default()
        })
        .config(ConfigSettings::new("demo"))
        .command(Command::new("run").flag(token).action(move |ctx| {
            ctx.out.log(ctx.get(&key)?.unwrap_or_default());
            Ok(())
        }));
    let host = || Host {
        files: BTreeMap::from([
            ("settings.json".into(), "{}".into()),
            ("/project/settings.json".into(), "{}".into()),
        ]),
        ..Host::default()
    };
    // Where the mode sits does not change which command owns `--help`.
    for argv in [
        &[
            "--config",
            "settings.json",
            "--json",
            "run",
            "--token",
            "--help",
        ][..],
        &[
            "--json",
            "--config",
            "settings.json",
            "run",
            "--token",
            "--help",
        ],
        &[
            "--config",
            "--json",
            "settings.json",
            "run",
            "--token",
            "--help",
        ],
        &[
            "--config",
            "-q",
            "settings.json",
            "run",
            "--token",
            "--help",
        ],
    ] {
        let host = host();
        let result = app.run_with(argv.iter().copied(), RunOptions::default(), &host);
        assert!(result.success(), "{argv:?} {:?}", result.error);
        let token = result
            .resolved
            .map(|resolved| resolved.json()["flags"]["token"].clone());
        assert_eq!(
            token,
            Some(json!("--help")),
            "{argv:?} {} {}",
            result.stdout,
            result.stderr
        );
        assert_eq!(host.read.lock().unwrap().len(), 1, "{argv:?}");
    }
    // The other built-ins the run removes before `--config` behave alike.
    let run = |argv: &[&str]| app.run_with(argv.iter().copied(), RunOptions::default(), &host());
    let explained = run(&[
        "--config",
        "--explain",
        "settings.json",
        "run",
        "--token",
        "--help",
    ]);
    assert!(
        explained.stdout.starts_with("Stages of run:\n"),
        "{} {:?}",
        explained.stdout,
        explained.error
    );
    let help = run(&[
        "--config",
        "--help",
        "settings.json",
        "run",
        "--token",
        "--json",
    ]);
    // `--json` is the token here, so the help is not written as JSON.
    assert!(
        help.stdout.contains("Usage: demo run"),
        "{} {:?}",
        help.stdout,
        help.error
    );
    // A mode that is a value elsewhere stays one, even where another
    // command declares the same flag without hyphen values.
    let raw = flag::string("raw").allow_hyphen_values();
    let key = raw.clone();
    let app = Cli::new("demo")
        .config(ConfigSettings::new("demo"))
        .command(Command::new("search").flag(raw).action(move |ctx| {
            ctx.out.log(ctx.get(&key)?.unwrap_or_default());
            Ok(())
        }))
        .command(
            Command::new("group").command(
                Command::new("show")
                    .flag(flag::boolean("raw"))
                    .action(|_| Ok(())),
            ),
        );
    for value in ["--json", "-q", "--help"] {
        let result = app.execute(["--raw", value, "search"], RunOptions::default());
        assert_eq!(result.stdout, format!("{value}\n"), "{:?}", result.error);
    }
}

#[test]
fn a_stdin_only_input_may_share_a_name_with_a_built_in_flag() {
    // It has no command-line spelling, so it cannot collide with one.
    let json = flag::string("json").stdin_with(StdinBinding::stdin_only());
    let key = json.clone();
    let build = || {
        let key = key.clone();
        Cli::new("demo").command(Command::new("load").flag(json.clone()).action(move |ctx| {
            ctx.out.log(ctx.get(&key)?.unwrap_or_default());
            Ok(())
        }))
    };
    build().validate().unwrap();
    let mut options = RunOptions::default();
    options.resolve.stdin = Some("piped".into());
    let result = build().execute(["load"], options);
    assert_eq!(result.stdout, "piped\n", "{:?}", result.error);
    // The built-in keeps its spelling.
    let mut options = RunOptions::default();
    options.resolve.stdin = Some("piped".into());
    let result = build().execute(["load", "--json"], options);
    assert!(result.error.is_none(), "{:?}", result.error);
    // An input the command line can spell is still refused.
    let app = Cli::new("demo").command(Command::new("load").flag(flag::string("json")));
    assert_eq!(app.validate().unwrap_err().code, "RESERVED_FLAG");
}

/// Records what a prompt engine is told about each rejected answer. A
/// terminal writes that text to stderr.
struct Recording {
    answers: TestPrompter,
    retries: Mutex<Vec<String>>,
}
impl Recording {
    fn new(answers: impl IntoIterator<Item = Answer>) -> Arc<Self> {
        Arc::new(Self {
            answers: TestPrompter::new(answers),
            retries: Mutex::new(vec![]),
        })
    }
    fn retries(&self) -> Vec<String> {
        self.retries.lock().unwrap().clone()
    }
}
impl fujo::prompt::PromptEngine for Recording {
    fn prompt(&self, prompt: &Prompt) -> Result<Option<Value>> {
        self.answers.prompt(prompt)
    }
    fn retry(&self, error: &fujo::CliError) -> bool {
        self.retries.lock().unwrap().push(error.message.clone());
        self.answers.retry(error)
    }
    fn supports_hidden(&self) -> bool {
        true
    }
}

#[test]
fn a_secret_prompt_never_repeats_an_answer_its_validator_rejected() {
    fn rejecting(prompt: Prompt) -> Prompt {
        prompt.validate(|text| {
            if text == "hunter2" {
                Err(fujo::CliError::validation(
                    "CONSTRAINT_VIOLATED",
                    format!("Rejected {text}"),
                ))
            } else {
                Ok(())
            }
        })
    }
    let secrets = || {
        [
            rejecting(Prompt::hidden("Token")),
            rejecting(Prompt::input("Token").secret()),
        ]
    };
    let argv = [] as [&str; 0];

    // A question asked by a handler.
    for prompt in secrets() {
        let engine = Recording::new(["hunter2".into(), "ok".into()]);
        let session = PromptSession::new(Some(engine.clone()));
        assert_eq!(session.ask::<String>(&prompt).unwrap(), "ok");
        assert_eq!(engine.retries().len(), 1);
        assert!(
            !engine.retries()[0].contains("hunter2"),
            "{:?}",
            engine.retries()
        );
        // Every answer rejected: the final error hides it too.
        let engine = Recording::new(["hunter2".into()]);
        let error = PromptSession::new(Some(engine.clone()))
            .ask::<String>(&prompt)
            .unwrap_err();
        assert_eq!(error.code, "PROMPT_INVALID");
        assert!(!format!("{error:?}{:?}", engine.retries()).contains("hunter2"));
        let error = prompt.normalize_answer(Some("hunter2".into())).unwrap_err();
        assert!(!format!("{error:?}").contains("hunter2"), "{error:?}");
    }

    // A prompt that resolves an input, attached or chosen for one run.
    for prompt in secrets() {
        let attached = Command::new("login").flag(flag::string("token").prompt(prompt.clone()));
        let chosen = Command::new("login")
            .flag(flag::string("token"))
            .interactive(move |_| Ok(BTreeMap::from([("token".into(), Some(prompt.clone()))])));
        for command in [attached, chosen] {
            for answers in [vec!["hunter2".into(), "ok".into()], vec!["hunter2".into()]] {
                for mode in [&[][..], &["--json"]] {
                    let engine = Recording::new(answers.clone());
                    let mut options = RunOptions::default();
                    options.resolve.prompter = Some(engine.clone());
                    let result = noop(command.clone()).execute(mode.iter().copied(), options);
                    assert_eq!(engine.retries().len(), 1);
                    let shown = format!("{result:?}{:?}", engine.retries());
                    assert!(!shown.contains("hunter2"), "{shown}");
                }
            }
        }
    }

    // An ordinary prompt keeps the validator's words.
    let engine = Recording::new(["hunter2".into(), "ok".into()]);
    let session = PromptSession::new(Some(engine.clone()));
    let name = session.ask::<String>(&rejecting(Prompt::input("Name")));
    assert_eq!(name.unwrap(), "ok");
    assert_eq!(engine.retries(), ["Rejected hunter2"]);
    let engine = Recording::new(["hunter2".into(), "ok".into()]);
    let mut options = RunOptions::default();
    options.resolve.prompter = Some(engine.clone());
    let name = flag::string("name").prompt(rejecting(Prompt::input("Name")));
    let result = noop(Command::new("x").flag(name)).execute(argv, options);
    assert!(result.error.is_none(), "{:?}", result.error);
    assert_eq!(engine.retries(), ["Rejected hunter2"]);
}

#[test]
fn a_text_prompt_on_an_enum_input_asks_again_after_an_answer_off_the_list() {
    let argv = [] as [&str; 0];
    let region = flag::enumeration("region", ["us", "eu"]).prompt(Prompt::input("Region"));
    let ask = |input: &fujo::schema::Flag<String>, answers: Vec<Answer>| {
        let engine = Recording::new(answers);
        let mut options = RunOptions::default();
        options.resolve.prompter = Some(engine.clone());
        let result = noop(Command::new("x").flag(input.clone())).execute(argv, options);
        (result, engine.retries())
    };
    let (result, retries) = ask(&region, vec!["typo".into(), " eu ".into()]);
    let resolved = result.resolved.expect("the correction is read");
    assert_eq!(resolved.get(&region).unwrap().as_deref(), Some("eu"));
    assert_eq!(resolved.sources.flags["region"].stage, Stage::Prompt);
    assert_eq!(retries, ["Please enter one of: us, eu."]);
    // A native answer is checked against the same list.
    let (result, retries) = ask(&region, vec![json!(7).into(), "us".into()]);
    let resolved = result.resolved.unwrap();
    assert_eq!(resolved.get(&region).unwrap().as_deref(), Some("us"));
    assert_eq!(retries.len(), 1);
    // The enum decoder reads text, so a number that spells a value asks again.
    let digits = flag::enumeration("region", ["7", "us"]).prompt(Prompt::input("Region"));
    let (result, retries) = ask(&digits, vec![json!(7).into(), "us".into()]);
    let resolved = result.resolved.unwrap();
    assert_eq!(resolved.get(&digits).unwrap().as_deref(), Some("us"));
    assert_eq!(retries.len(), 1);
    // Out of answers, the input falls back like any other rejected prompt.
    let (result, _) = ask(&region, vec!["typo".into()]);
    assert_eq!(result.resolved.unwrap().get(&region).unwrap(), None);
    let required = flag::enumeration("region", ["us", "eu"])
        .prompt(Prompt::input("Region"))
        .required();
    let engine = Recording::new(["typo".into()]);
    let mut options = RunOptions::default();
    options.resolve.prompter = Some(engine);
    let result = noop(Command::new("x").flag(required)).execute(argv, options);
    assert_eq!(code(&result), "REQUIRED_FLAG");
    // A blank answer still falls through to the input's default.
    let defaulted = flag::enumeration("region", ["us", "eu"])
        .prompt(Prompt::input("Region"))
        .default("eu".to_owned());
    let engine = Recording::new(["".into()]);
    let mut options = RunOptions::default();
    options.resolve.prompter = Some(engine.clone());
    let resolved = noop(Command::new("x").flag(defaulted.clone()))
        .execute(argv, options)
        .resolved
        .unwrap();
    assert_eq!(resolved.get(&defaulted).unwrap(), "eu");
    assert!(engine.retries().is_empty());
}

#[test]
fn an_input_prompt_fails_after_ten_rejected_answers() {
    let region = flag::enumeration("region", ["us", "eu"])
        .prompt(Prompt::input("Region"))
        .default("eu".to_owned());
    let run_with = |count: usize| {
        let engine = Recording::new((0..count).map(|_| Answer::from("typo")));
        let mut options = RunOptions::default();
        options.resolve.prompter = Some(engine);
        noop(Command::new("x").flag(region.clone())).execute([] as [&str; 0], options)
    };
    // Running out of retries ends the run, even though the input has a default.
    assert_eq!(code(&run_with(20)), "PROMPT_INVALID");
    // Running out of answers leaves the prompt unanswered, which uses the default.
    let result = run_with(3);
    assert_eq!(result.resolved.unwrap().get(&region).unwrap(), "eu");
}

#[test]
fn root_help_lists_the_commands_beside_a_default_command() {
    let app = Cli::new("app")
        .default(Command::new("app").describe("Do it").action(|_| Ok(())))
        .command(Command::new("sub").describe("A sub").action(|_| Ok(())))
        .command(
            Command::new("secret")
                .describe("Not listed")
                .hidden()
                .action(|_| Ok(())),
        );
    let help = app.execute(["--help"], RunOptions::default()).stdout;
    assert_eq!(
        fujo::help::root_help(app.schema(), &fujo::help::HelpOptions::default()),
        help
    );
    assert!(
        help.contains("Usage: app\n       app <command> [options]"),
        "{help}"
    );
    assert!(help.contains("Commands:\n  sub  A sub\n"), "{help}");
    assert!(!help.contains("secret"), "{help}");
    // A command's own help never lists its siblings.
    let own = app.execute(["sub", "--help"], RunOptions::default()).stdout;
    assert!(!own.contains("Commands:"), "{own}");
    // A default command alone has no command list.
    let alone = Cli::new("app").default(Command::new("app").action(|_| Ok(())));
    let help = alone.execute(["--help"], RunOptions::default()).stdout;
    assert!(!help.contains("Commands:"), "{help}");
}

#[test]
fn builtin_spelling_cannot_claim_a_following_builtin_as_an_application_operand() {
    let app =
        noop(Command::new("app").flag(flag::string("noConfig").allow_hyphen_values().optional()))
            .config(ConfigSettings::new("app").no_config_flag());
    let help = app.execute(["--no-config", "--help"], RunOptions::default());
    assert!(help.success(), "{help:?}");
    assert!(help.stdout.contains("Usage:"), "{help:?}");
    let result = app.execute(["--noConfig", "--help"], RunOptions::default());
    assert!(result.success(), "{result:?}");
    assert!(!result.stdout.contains("Usage:"), "{result:?}");
}

#[test]
fn root_help_only_advertises_global_spellings_that_work_on_every_route() {
    for default in [false, true] {
        let global = flag::boolean("colorMode");
        let local = flag::boolean("color-mode");
        let mut app = Cli::new("tool").flag(global.clone()).command(
            Command::new("group")
                .command(Command::new("build").flag(local.clone()).action(|_| Ok(()))),
        );
        if default {
            app = app.default(Command::new("run").action(|_| Ok(())));
        }
        let direct = fujo::help::root_help(app.schema(), &HelpOptions::default());
        let runtime = app.execute(["--help"], RunOptions::default()).stdout;
        assert_eq!(direct, runtime);
        assert!(direct.contains("--colorMode"), "{direct}");
        assert!(!direct.contains("--color-mode"), "{direct}");
        for (name, value) in [("--colorMode", true), ("--color-mode", false)] {
            let resolved = app
                .execute(["group", "build", name], RunOptions::default())
                .resolved
                .unwrap();
            assert_eq!(resolved.get(&global).unwrap(), value);
            assert_ne!(resolved.get(&local).unwrap(), value);
        }
    }
}

#[test]
fn root_help_inherits_environment_prefix_unless_overridden() {
    for default in [false, true] {
        let mut app = Cli::new("tool")
            .env_prefix_as("ACME_")
            .flag(flag::string("region").env("REGION"))
            .flag(flag::string("home").env("HOME").env_absolute())
            .command(Command::new("build"));
        if default {
            app = app.default(Command::new("run"));
        }
        let mut options = HelpOptions::default();
        let direct = fujo::help::root_help(app.schema(), &options);
        assert_eq!(
            direct,
            app.execute(["--help"], RunOptions::default()).stdout
        );
        assert!(
            direct.contains("ACME_REGION") && direct.contains("env: HOME"),
            "{direct}"
        );
        options.env_prefix = Some("ALT_".into());
        let overridden = fujo::help::root_help(app.schema(), &options);
        assert!(
            overridden.contains("ALT_REGION") && overridden.contains("env: HOME"),
            "{overridden}"
        );
    }
}

#[test]
fn default_commands_cannot_own_unreachable_children() {
    let app = Cli::new("demo").default(Command::new("run").command(Command::new("hidden-route")));
    let err = app.schema().validate().unwrap_err();
    assert_eq!(err.code, "INVALID_SCHEMA");
    assert!(err.message.contains("default command"));
    assert_eq!(app.validate().unwrap_err().message, err.message);
    assert_eq!(
        app.execute(["--help"], RunOptions::default())
            .error
            .unwrap()
            .code,
        "INVALID_SCHEMA"
    );
}

#[test]
fn descendants_keep_the_original_position_of_shared_globals() {
    let global = flag::boolean("verbose");
    let app = Cli::new("tool").flag(global.clone()).command(
        Command::new("group")
            .flag(flag::boolean("mode").propagate())
            .flag(global)
            .command(Command::new("leaf").action(|_| Ok(()))),
    );
    let args = ["group", "leaf", "--help"];
    let Inspection::CommandHelp { schema, .. } = app.inspect(args, RunOptions::default()) else {
        panic!("expected command help")
    };
    assert_eq!(
        schema
            .flags
            .iter()
            .map(|f| f.name.as_str())
            .collect::<Vec<_>>(),
        ["verbose", "mode"]
    );
    let mut options = RunOptions::default();
    options.help = HelpOptions::default().flag_order(fujo::help::FlagOrder::Declaration);
    let help = app.execute(args, options).stdout;
    assert!(
        help.find("--verbose").unwrap() < help.find("--mode").unwrap(),
        "{help}"
    );
}
