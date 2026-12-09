#![cfg(feature = "completion")]
#[path = "../examples/async_build.rs"]
mod async_build;
#[path = "../examples/batch.rs"]
mod batch;
#[path = "../examples/deploy.rs"]
mod deploy;
#[path = "../examples/greet.rs"]
mod greet;
#[path = "../examples/manifest.rs"]
mod manifest;
#[cfg(feature = "url")]
#[path = "support/prompter.rs"]
mod prompter;
#[cfg(feature = "url")]
#[path = "../examples/release.rs"]
mod release;
#[path = "../examples/repo.rs"]
mod repo;
#[cfg(feature = "url")]
#[path = "../examples/settings.rs"]
mod settings;
#[cfg(feature = "terminal-activity")]
#[path = "../examples/terminal.rs"]
mod terminal;

use fujo::Cli;
use fujo::RunOptions;
use fujo::RunResult;
use fujo::Value;
use fujo::json;
#[cfg(feature = "url")]
use fujo::prompt::Answer;
use fujo::resolve::CheckPolicy;
use fujo::runtime::NativeRuntime;
use std::process::ExitCode;
use std::sync::Arc;

fn checked() -> RunOptions {
    checked_on(RunOptions::default())
}
fn checked_on(mut options: RunOptions) -> RunOptions {
    options.resolve.filesystem = Some(Arc::new(NativeRuntime));
    options.resolve.filesystem_policy = CheckPolicy::Required;
    options
}
fn invoke(app: Cli, args: &[&str], options: RunOptions) -> RunResult {
    app.execute(args.iter().copied(), options)
}
fn document(result: &RunResult) -> Value {
    assert!(result.success(), "{:?}: {}", result.error, result.stderr);
    serde_json::from_str(&result.stdout).unwrap()
}

#[test]
#[cfg(feature = "url")]
fn release_resolves_precedence_derives_a_typed_plan_and_redacts_credentials() {
    let dir = tempfile::tempdir().unwrap();
    let artifact = dir.path().join("package.tar");
    std::fs::write(&artifact, "artifact fixture").unwrap();
    let mut options = checked_on(prompter::prompted([Answer::from("PRIVATE_TOKEN")]));
    options.resolve.config = json!({"release":{"from":"1.2.3","bump":"minor"}});
    options
        .resolve
        .env
        .insert("SHIPYARD_VERSION".into(), "2.4.8".into());
    let result = invoke(
        release::app(),
        &["plan", artifact.to_str().unwrap(), "--publish", "--json"],
        options.clone(),
    );
    let plan = document(&result);
    assert_eq!(plan["current"], "2.4.8");
    assert_eq!(plan["next"], "2.5.0");
    assert_eq!(plan["publish"], true);
    assert!(result.skipped_checks.is_empty());
    assert!(!format!("{result:?}").contains("PRIVATE_TOKEN"));
    assert_eq!(result.activities.len(), 2);
    let result = invoke(
        release::app(),
        &["plan", artifact.to_str().unwrap(), "--from=3.0.0", "--json"],
        options,
    );
    assert_eq!(document(&result)["next"], "3.1.0");
    assert_eq!(
        std::fs::read_to_string(artifact).unwrap(),
        "artifact fixture"
    );
}

#[test]
#[cfg(feature = "url")]
fn release_reports_auth_filesystem_codec_and_version_overflow_errors() {
    let dir = tempfile::tempdir().unwrap();
    let artifact = dir.path().join("package.tar");
    std::fs::write(&artifact, "fixture").unwrap();
    let artifact = artifact.to_str().unwrap();
    for (args, code) in [
        (vec!["plan", artifact, "--publish"], "AUTH_REQUIRED"),
        (vec!["plan", artifact, "--from=1.02.3"], "INVALID_VALUE"),
        (
            vec!["plan", artifact, "--from=4294967295.0.0", "--bump=major"],
            "VERSION_OVERFLOW",
        ),
    ] {
        assert_eq!(
            invoke(release::app(), &args, checked()).error.unwrap().code,
            code
        );
    }
    let missing = dir.path().join("missing.tar");
    let result = invoke(
        release::app(),
        &["plan", missing.to_str().unwrap()],
        checked(),
    );
    assert_eq!(result.exit_code, 2);
    assert_eq!(result.error.unwrap().code, "CONSTRAINT_VIOLATED");
}

#[test]
fn batch_combines_native_limits_collections_provenance_and_progress_without_writes() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("input.txt");
    let output = dir.path().join("out");
    std::fs::write(&input, "unchanged").unwrap();
    let result = invoke(
        batch::app(),
        &[
            "plan",
            input.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
            "-j8",
            "--timeout=1m30s",
            "--budget=2mb",
            "--tag=fast,fast,local",
            "--priority=input.txt=20",
            "--sources",
            "--json",
        ],
        checked(),
    );
    let plan = document(&result);
    assert_eq!(plan["workers"], 8);
    assert_eq!(plan["timeout_ms"], 90000);
    assert_eq!(plan["budget"], 2 * 1024 * 1024);
    assert_eq!(plan["tags"], json!(["fast", "local"]));
    assert_eq!(plan["jobs"][0]["priority"], 20);
    assert_eq!(plan["sources"]["flags"]["workers"]["stage"], "cli");
    assert!(result.activities.len() >= 3);
    assert!(result.skipped_checks.is_empty());
    assert!(!output.exists());
    assert_eq!(std::fs::read_to_string(input).unwrap(), "unchanged");
}

#[test]
fn batch_rejects_invalid_workers_and_target_collisions() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("input.txt");
    std::fs::write(&input, "fixture").unwrap();
    for (invalid, code) in [
        ("0", "INVALID_VALUE"),
        ("65", "TOO_MANY_WORKERS"),
        ("not-a-number", "INVALID_VALUE"),
    ] {
        let args = [
            "plan",
            input.to_str().unwrap(),
            "-o",
            "output",
            "--workers",
            invalid,
        ];
        assert_eq!(
            invoke(batch::app(), &args, checked()).error.unwrap().code,
            code,
            "{invalid}"
        );
    }
    let second = dir.path().join("nested");
    std::fs::create_dir(&second).unwrap();
    let duplicate = second.join("input.txt");
    std::fs::write(&duplicate, "fixture").unwrap();
    let result = invoke(
        batch::app(),
        &[
            "plan",
            input.to_str().unwrap(),
            duplicate.to_str().unwrap(),
            "-o",
            "output",
        ],
        checked(),
    );
    assert_eq!(result.error.unwrap().code, "TARGET_COLLISION");
}

#[test]
#[cfg(feature = "url")]
fn settings_resolves_nested_global_flags_stdin_config_and_redacted_provenance() {
    let mut options = RunOptions::default();
    options.resolve.config = json!({"profile":"prod","server":{"port":9000},"features":["cache"],"limits":{"requests":50}});
    options
        .resolve
        .env
        .insert("SETTINGS_PORT".into(), "9001".into());
    options.resolve.stdin = Some("PRIVATE_TOKEN\n".into());
    let result = invoke(
        settings::app(),
        &[
            "config",
            "show",
            "--port=9002",
            "--token=-",
            "--feature=metrics,metrics",
            "--json",
        ],
        options,
    );
    let settings = document(&result);
    assert_eq!(settings["address"], "localhost:9002");
    assert_eq!(settings["values"]["token"], "[redacted]");
    assert_eq!(settings["values"]["profile"], "prod");
    assert_eq!(settings["values"]["limit"]["requests"], 50);
    assert_eq!(settings["sources"]["flags"]["token"]["via"], "stdin");
    assert_eq!(settings["values"]["feature"], json!(["metrics"]));
    assert!(!format!("{result:?}").contains("PRIVATE_TOKEN"));
}

#[test]
#[cfg(feature = "url")]
fn settings_supports_validation_schema_and_cross_input_policy() {
    let result = invoke(
        settings::app(),
        &[
            "config",
            "validate",
            "--profile=prod",
            "--endpoint=http://localhost",
        ],
        RunOptions::default(),
    );
    assert_eq!(result.error.unwrap().code, "HTTPS_REQUIRED");
    let result = invoke(
        settings::app(),
        &[
            "config",
            "validate",
            "--profile=dev",
            "--endpoint=http://localhost",
        ],
        RunOptions::default(),
    );
    assert_eq!(document(&result)["valid"], true);
    let result = invoke(
        settings::app(),
        &["config", "schema"],
        RunOptions::default(),
    );
    assert_eq!(
        document(&result)["properties"]["flags"]["properties"]["profile"]["enum"],
        json!(["dev", "prod"])
    );
}

#[test]
fn every_example_has_non_executing_json_help_and_four_shell_completions() {
    for app in [
        #[cfg(feature = "url")]
        release::app(),
        batch::app(),
        #[cfg(feature = "url")]
        settings::app(),
        #[cfg(feature = "terminal-activity")]
        terminal::app(),
        async_build::app(),
        manifest::app(),
        greet::app(),
        deploy::app(),
        repo::app(),
    ] {
        let result = invoke(app.clone(), &["--help", "--json"], RunOptions::default());
        assert_eq!(document(&result)["format"], "fujo");
        assert!(result.stderr.is_empty());
        for shell in ["bash", "zsh", "fish", "powershell"] {
            let result = invoke(app.clone(), &["completions", shell], RunOptions::default());
            assert!(result.success());
            assert!(!result.stdout.is_empty());
        }
    }
}

#[tokio::test(flavor = "current_thread")]
async fn async_build_example_uses_the_applications_executor_and_output_modes() {
    for (modes, expected_stderr) in [(vec!["--json"], true), (vec!["--quiet", "--json"], false)] {
        let mut args = vec!["--delay=0ms", "--jobs=2", "--profile=prod"];
        args.extend(modes);
        let result = async_build::app()
            .execute_async(args, RunOptions::default())
            .await;
        assert_eq!(
            document(&result),
            json!({"profile":"prod", "jobs":2, "status":"passed"})
        );
        assert_eq!(!result.stderr.is_empty(), expected_stderr);
        assert_eq!(result.activities.len(), 6);
    }
    let result = async_build::app()
        .execute_async(["--delay=0ms", "--jobs=1"], RunOptions::default())
        .await;
    assert!(result.success());
    assert_eq!(result.stdout, "dev: 1 jobs passed\n");
    let result = async_build::app()
        .execute_async(["--jobs=101"], RunOptions::default())
        .await;
    assert_eq!(result.error.unwrap().code, "INVALID_JOBS");
    assert!(result.activities.is_empty());
}

#[test]
fn every_example_main_returns_the_process_exit_code() {
    let _: fn() -> ExitCode = async_build::main;
    let _: fn() -> ExitCode = batch::main;
    let _: fn() -> ExitCode = deploy::main;
    let _: fn() -> ExitCode = greet::main;
    let _: fn() -> ExitCode = manifest::main;
    let _: fn() -> ExitCode = repo::main;
    #[cfg(feature = "url")]
    let _: fn() -> ExitCode = release::main;
    #[cfg(feature = "url")]
    let _: fn() -> ExitCode = settings::main;
    #[cfg(feature = "terminal-activity")]
    let _: fn() -> ExitCode = terminal::main;
}

#[test]
fn repo_checks_constraints_and_completes_branches() {
    let run = |args: &[&str]| invoke(repo::app(), args, RunOptions::default());
    assert_eq!(run(&["switch", "main"]).stdout, "Switched to main\n");
    let result = run(&["switch", "-c", "topic", "--remote", "origin"]);
    assert_eq!(
        result.stdout,
        "Created and switched to topic\nTracking origin/topic\n"
    );
    let result = run(&["switch", "--create", "--detach", "main"]);
    assert_eq!(result.exit_code, 1);
    assert_eq!(result.stderr, "--create conflicts with --detach\n");
    assert_eq!(
        run(&["-v"]).stdout,
        concat!(env!("CARGO_PKG_VERSION"), "\n")
    );
    let result = run(&["__complete", "--", "switch", "re"]);
    assert_eq!(result.stdout, "release/1.0\n");
    let result = run(&["__complete", "--blocked-flags", "--", "switch", "--detach"]);
    assert_eq!(result.stdout, "create\n");
}

#[test]
fn repo_log_reads_variadic_separate_and_hyphen_values() {
    let run = |args: &[&str]| invoke(repo::app(), args, RunOptions::default());
    let result = run(&[
        "log",
        "--path",
        "src",
        "tests",
        "--grep",
        "-fix",
        "--decorate",
        "false",
        "--since",
        "v1",
    ]);
    assert_eq!(
        document(&result),
        json!({
            "paths": ["src", "tests"], "range": ["v1", null], "graph": false,
            "decorate": false, "raw": false, "grep": "-fix", "limit": 10,
        })
    );
    let result = run(&["log", "--until", "v2"]);
    assert_eq!(result.error.unwrap().code, "MISSING_DEPENDENT_FLAG");
    let result = run(&["log", "--since", "v2", "--until", "v2"]);
    let error = result.error.unwrap();
    assert_eq!(error.code, "COMMAND_VALIDATION_FAILED");
    assert_eq!(error.message, "--since and --until name the same commit");
    let help = run(&["log", "--help"]).stdout;
    assert!(help.find("Range options:").unwrap() < help.find("Format options:").unwrap());
    assert!(!help.contains("--raw"), "{help}");
    assert!(run(&["log", "--help=all"]).stdout.contains("--raw"));
    assert_eq!(
        run(&["log", "--help=range"]).stdout,
        "Range options:\n  --since <value>  Oldest commit to show\n  --until <value>  Newest commit to show\n"
    );
}

#[test]
fn repo_login_reads_its_namespace_and_asks_for_the_rest() {
    let mut options = RunOptions::default();
    for (name, value) in [
        ("REPO_HOST", ""),
        ("REPO_MIRROR_COUNT", "2"),
        ("REPO_MIRROR_0", "eu.example.com"),
        ("REPO_MIRROR_1", "us.example.com"),
        ("HOST", "ignored.example.com"),
    ] {
        options.resolve.env.insert(name.into(), value.into());
    }
    let mut scripted = options.clone();
    scripted.resolve.prompter = Some(Arc::new(fujo::prompt::TestPrompter::new([
        fujo::prompt::Answer::from("s3cret"),
        fujo::prompt::Answer::from(true),
    ])));
    let result = invoke(repo::app(), &["login"], scripted);
    assert_eq!(
        result.stdout,
        "Signed in to example.com with a 6-character token\nRegistered mirror eu.example.com\nRegistered mirror us.example.com\nThis device will stay signed in\n"
    );
    assert!(!format!("{result:?}").contains("s3cret"));
    // Without a terminal the token comes from the environment and nothing is asked.
    options
        .resolve
        .env
        .insert("REPO_TOKEN".into(), "abc".into());
    let result = invoke(
        repo::app(),
        &["login", "--host", "git.example.com"],
        options,
    );
    assert!(
        result
            .stdout
            .starts_with("Signed in to git.example.com with a 3-character token\n")
    );
    assert!(!result.stdout.contains("stay signed in"));
    let error = invoke(repo::app(), &["login"], RunOptions::default())
        .error
        .unwrap();
    assert_eq!(
        error.suggest.as_deref(),
        Some("Provide --token <value> or set REPO_TOKEN")
    );
}

#[test]
fn greet_repeats_and_shouts_a_bound_greeting() {
    let result = invoke(greet::app(), &["Ada"], RunOptions::default());
    assert!(result.success(), "{:?}", result.error);
    assert_eq!(result.stdout, "Hello, Ada!\n");
    let result = invoke(
        greet::app(),
        &["Ada", "--loud", "-t", "2"],
        RunOptions::default(),
    );
    assert_eq!(result.stdout, "HELLO, ADA!\nHELLO, ADA!\n");
    assert_eq!(
        invoke(greet::app(), &["Ada", "--times=-1"], RunOptions::default())
            .error
            .unwrap()
            .code,
        "INVALID_VALUE"
    );
}

#[test]
fn deploy_requires_a_token_reads_the_environment_and_seeds_without_one() {
    let result = invoke(deploy::app(), &["deploy", "prod"], RunOptions::default());
    assert_eq!(result.error.unwrap().code, "AUTH_REQUIRED");
    let mut options = RunOptions::default();
    options
        .resolve
        .env
        .insert("DEPLOY_TOKEN".into(), "PRIVATE_TOKEN".into());
    options
        .resolve
        .env
        .insert("DEPLOY_REGION".into(), "eu".into());
    let result = invoke(
        deploy::app(),
        &["deploy", "prod", "--timeout=5s", "--json"],
        options,
    );
    assert_eq!(
        document(&result),
        json!({"target":"prod", "region":"eu", "status":"deployed"})
    );
    assert_eq!(result.stderr, "Deploying with a 5s timeout\n");
    assert!(!format!("{result:?}").contains("PRIVATE_TOKEN"));
    let result = invoke(
        deploy::app(),
        &["--region=ap", "deploy", "prod"],
        RunOptions::default(),
    );
    assert_eq!(result.error.unwrap().code, "INVALID_VALUE");
    let result = invoke(
        deploy::app(),
        &["db", "seed", "--json"],
        RunOptions::default(),
    );
    assert_eq!(document(&result), json!({"seeded":true}));
}

#[test]
#[cfg(feature = "terminal-activity")]
fn terminal_demo_supports_tables_json_quiet_and_failure_without_waiting() {
    let args = ["--steps=3", "--delay=0ms"];
    let plain = invoke(terminal::app(), &args, RunOptions::default());
    assert!(plain.success());
    assert!(plain.stdout.contains("Phase"));
    assert!(plain.stdout.contains("Build"));
    assert!(!plain.stdout.contains('\x1b'));
    assert!(!plain.stderr.contains('\x1b'));
    assert_eq!(plain.activities.len(), 9);

    let machine = invoke(
        terminal::app(),
        &["--steps=3", "--delay=0ms", "--json"],
        RunOptions::default(),
    );
    assert_eq!(
        document(&machine),
        json!([
            {"phase":"Build", "items":3, "status":"passed"},
            {"phase":"Verify", "items":3, "status":"passed"},
        ])
    );
    assert!(!machine.stderr.contains('\x1b'));

    let quiet = invoke(
        terminal::app(),
        &["--steps=3", "--delay=0ms", "--quiet", "--verbose"],
        RunOptions::default(),
    );
    assert!(quiet.success());
    assert!(quiet.stderr.is_empty());
    assert!(!quiet.stdout.contains("Found local inputs"));
    assert!(quiet.stdout.contains("Build"));

    let failed = invoke(
        terminal::app(),
        &["--steps=3", "--delay=0ms", "--fail-at=2", "--json"],
        RunOptions::default(),
    );
    assert_eq!(failed.exit_code, 2);
    let error: Value = serde_json::from_str(&failed.stdout).unwrap();
    assert_eq!(error["code"], "DEMO_FAILURE");
    assert_eq!(failed.activities.len(), 5);
    assert!(matches!(
        failed.activities.last(),
        Some(fujo::output::ActivityEvent::Finish { success: false, .. })
    ));
}

#[test]
#[cfg(feature = "terminal-activity")]
fn terminal_demo_rejects_invalid_native_limits_before_work() {
    for (args, code) in [
        (vec!["--steps=0"], "INVALID_VALUE"),
        (vec!["--steps=101"], "INVALID_STEPS"),
        (vec!["--delay=2s"], "INVALID_DELAY"),
        (
            vec!["--steps=2", "--fail-at=3", "--delay=0ms"],
            "INVALID_FAIL_AT",
        ),
    ] {
        let result = invoke(terminal::app(), &args, RunOptions::default());
        assert_eq!(result.error.unwrap().code, code);
        assert!(result.activities.is_empty());
    }
}

fn tree(root: &std::path::Path, files: &[(&str, &str)]) {
    for (path, content) in files {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }
}

#[tokio::test(flavor = "current_thread")]
async fn manifest_build_records_fingerprints_and_verify_reports_drift() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("tree");
    tree(
        &root,
        &[
            ("hello.txt", "hello"),
            ("sub/b.txt", "b"),
            (".git/HEAD", "ref"),
            ("target/out", "x"),
        ],
    );
    let out = dir.path().join("manifest.json");
    let (tree_root, root, out) = (root.clone(), root.to_str().unwrap(), out.to_str().unwrap());
    let explained = manifest::app()
        .execute_async(["build", root, "--out", out, "--explain"], checked())
        .await;
    assert!(explained.success(), "{:?}", explained.error);
    assert!(explained.stdout.starts_with("Stages of build:\n"));
    assert!(explained.activities.is_empty());
    assert!(!std::path::Path::new(out).exists());
    let result = manifest::app()
        .execute_async(["build", root, "--out", out, "--json"], checked())
        .await;
    let summary = document(&result);
    assert_eq!(summary["files"], 2);
    assert_eq!(summary["bytes"], 6);
    assert_eq!(result.activities.len(), 6);
    assert!(result.stderr.contains("Processed 2 files"));
    let written: Value = serde_json::from_slice(&std::fs::read(out).unwrap()).unwrap();
    assert_eq!(
        written["files"]["hello.txt"],
        json!({"size": 5, "digest": "a430d84680aabd0b"})
    );
    assert_eq!(written["files"]["sub/b.txt"]["size"], 1);
    assert_eq!(written["files"].as_object().unwrap().len(), 2);
    let explained = manifest::app()
        .execute_async(["build", root, "--explain", "--json"], checked())
        .await;
    let explained = document(&explained);
    assert_eq!(explained["command"], "build");
    let kinds: Vec<_> = explained["stages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|stage| {
            (
                stage["kind"].as_str().unwrap(),
                stage["asynchronous"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        kinds,
        [
            ("derive", false),
            ("tap", false),
            ("shared", false),
            ("derive", false),
            ("middleware", true),
            ("derive", true),
        ]
    );
    assert_eq!(explained["action"]["asynchronous"], false);

    let result = manifest::app()
        .execute_async(["verify", root, "--manifest", out, "--json"], checked())
        .await;
    assert_eq!(
        document(&result),
        json!({"changed": [], "missing": [], "added": [], "unchanged": 2})
    );
    let result = manifest::app()
        .execute_async(["verify", root, "--manifest", out], checked())
        .await;
    assert!(result.success(), "{:?}", result.error);
    assert_eq!(result.stdout, "2 files match the manifest\n");
    assert!(
        result
            .stderr
            .contains("0 changed, 0 missing, 0 added, 2 unchanged")
    );

    tree(&tree_root, &[("hello.txt", "changed"), ("new.txt", "n")]);
    std::fs::remove_file(tree_root.join("sub/b.txt")).unwrap();
    let result = manifest::app()
        .execute_async(["verify", root, "--manifest", out, "--json"], checked())
        .await;
    assert_eq!(result.exit_code, 1);
    assert!(result.error.is_none());
    let report: Value = serde_json::from_str(&result.stdout).unwrap();
    assert_eq!(
        report,
        json!({"changed": ["hello.txt"], "missing": ["sub/b.txt"], "added": ["new.txt"], "unchanged": 0})
    );
    let result = manifest::app()
        .execute_async(["verify", root, "--manifest", out], checked())
        .await;
    assert_eq!(result.exit_code, 1);
    assert!(result.stdout.contains("hello.txt"));
    assert!(result.stdout.contains("missing"));
    assert!(!result.stdout.contains('\x1b'));
}

#[tokio::test(flavor = "current_thread")]
async fn manifest_inside_the_tree_is_left_out_of_its_own_fingerprints() {
    let dir = tempfile::tempdir().unwrap();
    tree(dir.path(), &[("a.txt", "a")]);
    let root = dir.path().to_str().unwrap();
    let out = dir.path().join("manifest.json");
    let out = out.to_str().unwrap();
    let verify = async || {
        document(
            &manifest::app()
                .execute_async(["verify", root, "--manifest", out, "--json"], checked())
                .await,
        )
    };
    let clean = json!({"changed": [], "missing": [], "added": [], "unchanged": 1});
    let built = manifest::app()
        .execute_async(["build", root, "--out", out, "--json"], checked())
        .await;
    assert_eq!(document(&built)["files"], 1);
    assert_eq!(verify().await, clean);
    let rebuilt = manifest::app()
        .execute_async(
            ["build", root, "--out", out, "--force", "--json"],
            checked(),
        )
        .await;
    assert_eq!(document(&rebuilt)["files"], 1);
    assert_eq!(verify().await, clean);
}

#[tokio::test(flavor = "current_thread")]
async fn manifest_resolves_globals_from_cli_env_and_config_and_guards_overwrites() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("tree");
    tree(
        &root,
        &[("a.txt", "a"), ("skip/b.txt", "b"), ("c.txt", "c")],
    );
    let out = dir.path().join("manifest.json");
    let (root, out) = (root.to_str().unwrap(), out.to_str().unwrap());
    let build = async |extra: &[&str], options: RunOptions| {
        let mut args = vec!["build", root, "--out", out, "--json"];
        args.extend_from_slice(extra);
        manifest::app().execute_async(args, options).await
    };
    assert_eq!(document(&build(&["--jobs=1"], checked()).await)["files"], 3);
    let repeated = build(&[], checked()).await;
    assert_eq!(repeated.error.unwrap().code, "MANIFEST_EXISTS");
    assert_eq!(
        document(&build(&["--force", "-j8"], checked()).await)["files"],
        3
    );

    let mut options = checked();
    options
        .resolve
        .env
        .insert("MANIFEST_JOBS".into(), "65".into());
    let result = build(&["--force"], options).await;
    assert_eq!(result.error.unwrap().code, "INVALID_JOBS");
    assert!(result.activities.is_empty());
    assert_eq!(
        build(&["--force", "--jobs=0"], checked())
            .await
            .error
            .unwrap()
            .code,
        "INVALID_VALUE"
    );

    let mut options = checked();
    options.resolve.config = json!({"jobs": 2, "ignore": ["skip"]});
    options
        .resolve
        .env
        .insert("MANIFEST_IGNORE".into(), "c.txt".into());
    let result = build(&["--force"], options).await;
    assert_eq!(document(&result)["files"], 2);
    assert_eq!(
        result.resolved.as_ref().unwrap().sources.flags["jobs"].stage,
        fujo::Stage::Config
    );
    assert_eq!(
        result.resolved.as_ref().unwrap().sources.flags["ignore"].stage,
        fujo::Stage::Env
    );
    let written: Value = serde_json::from_slice(&std::fs::read(out).unwrap()).unwrap();
    assert_eq!(
        written["files"]
            .as_object()
            .unwrap()
            .keys()
            .collect::<Vec<_>>(),
        ["a.txt", "skip/b.txt"]
    );
}
