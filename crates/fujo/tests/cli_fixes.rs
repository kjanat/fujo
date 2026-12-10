use fujo::RunOptions;
use fujo::cli;
use fujo::command;
use fujo::config::ConfigReader;
use fujo::output::Output;
use fujo::output::OutputOptions;
use fujo::resolve::FileSystem;
use fujo::runtime::NativeRuntime;
use fujo::runtime::Runtime;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;

struct Host {
    stdout_tty: bool,
    stderr_tty: bool,
    seen: Mutex<Option<OutputOptions>>,
}
impl Host {
    fn new(stdout_tty: bool, stderr_tty: bool) -> Self {
        Self {
            stdout_tty,
            stderr_tty,
            seen: Mutex::new(None),
        }
    }
    fn options(&self) -> OutputOptions {
        self.seen.lock().unwrap().clone().unwrap()
    }
}
impl ConfigReader for Host {
    fn read(&self, _: &Path) -> fujo::Result<Option<String>> {
        Ok(None)
    }
}
impl Runtime for Host {
    fn env(&self, _: &str) -> Option<String> {
        None
    }
    fn stdin_is_tty(&self) -> bool {
        false
    }
    fn stdout_is_tty(&self) -> bool {
        self.stdout_tty
    }
    fn stderr_is_tty(&self) -> bool {
        self.stderr_tty
    }
    fn read_stdin(&self) -> fujo::Result<String> {
        Ok(String::new())
    }
    fn cwd(&self) -> fujo::Result<PathBuf> {
        Ok(PathBuf::from("/"))
    }
    fn reader(&self) -> &dyn ConfigReader {
        self
    }
    fn filesystem(&self) -> Arc<dyn FileSystem> {
        Arc::new(NativeRuntime)
    }
    fn output(&self, options: OutputOptions) -> Output {
        *self.seen.lock().unwrap() = Some(options.clone());
        Output::capture(options)
    }
}

#[test]
fn activity_follows_the_stderr_terminal_and_color_follows_stdout() {
    let app = cli("demo").default(command("run").action(|ctx| {
        ctx.out.log(ctx.out.color(31, "red"));
        Ok(())
    }));
    let host = Host::new(true, false);
    let result = app.run_with(Vec::<String>::new(), RunOptions::default(), &host);
    assert!(result.success(), "{:?}", result.error);
    assert_eq!(result.stdout, "\x1b[31mred\x1b[0m\n");
    let options = host.options();
    assert!(!options.tty);
    assert!(options.color);
    let host = Host::new(false, true);
    let result = app.run_with(Vec::<String>::new(), RunOptions::default(), &host);
    assert!(result.success(), "{:?}", result.error);
    assert_eq!(result.stdout, "red\n");
    let options = host.options();
    assert!(options.tty);
    assert!(!options.color);
}

#[test]
fn the_config_flag_appears_in_help_and_completions_only_when_configured() {
    let plain = cli("demo").default(command("run").action(|_| Ok(())));
    let help = plain.execute(["--help"], RunOptions::default()).stdout;
    assert!(!help.contains("--config"), "{help}");
    let configured = cli("demo")
        .config(fujo::config::ConfigSettings::new("demo"))
        .default(command("run").action(|_| Ok(())));
    let help = configured.execute(["--help"], RunOptions::default()).stdout;
    assert!(
        help.contains("--config <path>  Read configuration from this file\n"),
        "{help}"
    );
    #[cfg(feature = "completion")]
    {
        use fujo::completion::Shell;
        use fujo::completion::generate;
        assert!(!generate(plain.schema(), Shell::Bash).contains("--config"));
        assert!(generate(configured.schema(), Shell::Bash).contains("'--config'"));
        assert!(generate(configured.schema(), Shell::Fish).contains("-l 'config' -r -F\n"));
    }
}

#[test]
fn json_layout_follows_the_stdout_terminal() {
    let app = cli("demo").default(command("run").action(|ctx| {
        ctx.out.json(&fujo::json!({"name": "a", "n": 1}))?;
        ctx.out.json(&fujo::json!({"name": "b", "n": 2}))
    }));
    let plain = || {
        let mut v = RunOptions::default();
        v.color = Some(false);
        v
    };
    let lines = "{\"n\":1,\"name\":\"a\"}\n{\"n\":2,\"name\":\"b\"}\n";
    let indented = "{\n  \"n\": 1,\n  \"name\": \"a\"\n}\n{\n  \"n\": 2,\n  \"name\": \"b\"\n}\n";
    // A pipe gets one value per line even while stderr is a terminal.
    let host = Host::new(false, true);
    let result = app.run_with(Vec::<String>::new(), plain(), &host);
    assert_eq!(result.stdout, lines, "{:?}", result.error);
    assert!(host.options().tty, "activities still follow stderr");
    // A terminal gets indented values even while stderr is redirected.
    let host = Host::new(true, false);
    let result = app.run_with(Vec::<String>::new(), plain(), &host);
    assert_eq!(result.stdout, indented, "{:?}", result.error);
    assert!(!host.options().tty);
    assert_eq!(
        app.run_with(Vec::<String>::new(), plain(), &Host::new(true, true))
            .stdout,
        indented
    );
    assert_eq!(
        app.run_with(Vec::<String>::new(), plain(), &Host::new(false, false))
            .stdout,
        lines
    );
    // JSON mode stays compact on a terminal.
    let result = app.run_with(["--json"], plain(), &Host::new(true, true));
    assert_eq!(result.stdout, lines, "{:?}", result.error);
}

#[test]
fn a_hyphen_value_is_owned_when_a_sibling_declares_the_flag_plainly() {
    // `take` reads hyphen values for `token`; `keep` declares an ordinary
    // `token`. Either declaration order and either flag position works.
    let build = |hyphen_first: bool| {
        let token = fujo::flag::string("token").allow_hyphen_values();
        let key = token.clone();
        let take = command("take")
            .flag(token)
            .arg(
                fujo::arg::string("target")
                    .optional()
                    .complete(|_| Ok(vec!["x".to_owned(), "y".to_owned()])),
            )
            .action(move |ctx| {
                ctx.out.log(ctx.get(&key)?.unwrap_or_default());
                Ok(())
            });
        let keep = command("keep")
            .flag(fujo::flag::string("token"))
            .action(|_| Ok(()));
        let app = cli("demo").version("1.0.0");
        #[cfg(feature = "completion")]
        let app = app.completions();
        if hyphen_first {
            app.command(take).command(keep)
        } else {
            app.command(keep).command(take)
        }
    };
    for hyphen_first in [true, false] {
        let app = build(hyphen_first);
        for value in ["--json", "--help", "--version", "-q", "-h"] {
            for argv in [["take", "--token", value], ["--token", value, "take"]] {
                let result = app.execute(argv, RunOptions::default());
                assert_eq!(
                    result.stdout,
                    format!("{value}\n"),
                    "{hyphen_first} {argv:?} {:?}",
                    result.error
                );
            }
        }
        // The ordinary declaration still leaves the built-in to the run.
        let result = app.execute(["keep", "--token", "--json"], RunOptions::default());
        assert_eq!(result.error.unwrap().code, "MISSING_VALUE");
        // Completion reads the value as the run does, so the argument is next.
        #[cfg(feature = "completion")]
        for value in ["--json", "-q"] {
            let words: Vec<std::ffi::OsString> =
                ["--", "take", "--token", value, ""].map(Into::into).into();
            let reply = app.complete(&words, Default::default(), &Default::default());
            assert_eq!(
                (reply.exit_code, reply.candidates),
                (0, vec!["x".to_owned(), "y".to_owned()]),
                "{hyphen_first} {value}"
            );
        }
    }
}

#[test]
fn indexed_env_templates_that_can_name_one_variable_are_schema_errors() {
    use fujo::schema::IndexedEnv;
    let check = |family: IndexedEnv| {
        let run = if family.value.is_some() {
            command("run")
                .flag(fujo::flag::array("items", fujo::value::string()).env_indexed(family))
        } else {
            command("run")
                .flag(fujo::flag::custom("items", |raw: fujo::Value| Ok(raw)).env_indexed(family))
        };
        cli("demo").command(run.action(|_| Ok(()))).validate()
    };
    let records = |x: &str, y: &str| IndexedEnv::records("ITEM_COUNT", [("x", x), ("y", y)]);
    let clash = "Indexed env binding 'fields.y' can name the same variable as 'fields.x'";
    // One entry: `M{index}1` and `M1{index}` are both M11 at index 1, two
    // entries: A10 is x of entry 10 and y of entry 0, and repeated
    // placeholders: 11 is x of entry 1 and y of entry 1.
    for (x, y) in [
        ("M{index}1", "M1{index}"),
        ("A{index}", "A1{index}"),
        ("{index}{index}", "1{index}"),
    ] {
        let error = check(records(x, y)).unwrap_err();
        assert_eq!(
            (error.code.as_str(), error.message.as_str()),
            ("INVALID_SCHEMA", clash),
            "{x} {y}"
        );
    }
    // The count variable is entry 1 of the value template.
    let error = check(IndexedEnv::values("N1", "N{index}")).unwrap_err();
    assert_eq!(
        error.message,
        "Indexed env binding 'value' can name the same variable as 'count'"
    );
    // Distinct names stay valid; an index never has a leading zero.
    for (x, y) in [
        ("KEY_{index}", "VALUE_{index}"),
        ("A{index}", "A0{index}"),
        ("X{index}_", "X{index}"),
        ("A_{index}", "A{index}_"),
    ] {
        check(records(x, y)).unwrap();
    }
    check(IndexedEnv::values("N_COUNT", "N_{index}")).unwrap();
}
