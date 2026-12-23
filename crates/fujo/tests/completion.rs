#![cfg(feature = "completion")]
use fujo::cli;
use fujo::command;
use fujo::completion::Shell;
use fujo::completion::generate;
use fujo::flag;
use fujo::group;
#[allow(dead_code)]
#[path = "../examples/repo.rs"]
mod repo;
#[cfg(feature = "shell-tests")]
use std::io::Write;
#[cfg(feature = "shell-tests")]
use std::process::Command;
#[cfg(feature = "shell-tests")]
use std::process::Stdio;

fn app() -> fujo::Cli {
    cli("demo")
        .version("1.0.0")
        .flag(flag::boolean("global"))
        .command(
            group("db")
                .flag(flag::enumeration("region", ["us", "eu"]).propagate())
                .command(
                    command("seed")
                        .alias("s")
                        .flag(flag::string("label"))
                        .flag(flag::boolean("hidden").hidden()),
                ),
        )
        .completions()
}
#[cfg(feature = "shell-tests")]
fn files_app() -> fujo::Cli {
    cli("demo")
        .config(fujo::config::ConfigSettings::new("demo"))
        .command(
            command("pack")
                .flag(flag::path("out"))
                .flag(flag::string("label"))
                .flag(flag::boolean("publish"))
                .flag(flag::parse::<bool>("cache").negatable())
                .flag(flag::enumeration("speed", ["fast", "slow"]))
                .arg(fujo::arg::path("input"))
                .arg(fujo::arg::enumeration("mode", ["fast", "slow"]))
                .arg(fujo::arg::string("text")),
        )
}
#[cfg(feature = "shell-tests")]
fn workspace() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("input.txt"), "").unwrap();
    dir
}
#[cfg(feature = "shell-tests")]
fn run(shell: &str, args: &[&str], script: &str) -> String {
    run_in(std::path::Path::new("."), shell, args, script)
}
#[cfg(feature = "shell-tests")]
fn run_in(dir: &std::path::Path, shell: &str, args: &[&str], script: &str) -> String {
    // Programs a test installs in `bin` are found before the system's.
    let path = std::env::join_paths(
        std::iter::once(dir.join("bin")).chain(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        )),
    )
    .unwrap();
    let mut child = Command::new(shell)
        .current_dir(dir)
        .env("PATH", path)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(script.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{shell} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}
#[cfg(feature = "shell-tests")]
fn run_powershell(script: &str) -> String {
    run_powershell_in(std::path::Path::new("."), script)
}
#[cfg(feature = "shell-tests")]
fn run_powershell_in(dir: &std::path::Path, script: &str) -> String {
    // `-Command -` enters PowerShell's stdin reader, which can emit terminal
    // control sequences even with redirected streams and `-NonInteractive`.
    run_in(
        dir,
        "pwsh",
        &[
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            &format!("$ErrorActionPreference = 'Stop'\n{script}"),
        ],
        "",
    )
}
#[test]
#[cfg(feature = "shell-tests")]
fn bash_script_parses_and_completes_flags_and_values() {
    let script = generate(app().schema(), Shell::Bash);
    run("bash", &["-n"], &script);
    let script = format!(
        "{script}\nCOMP_WORDS=(demo db seed --region e); COMP_CWORD=4; _demo_complete; printf '%s\\n' \"${{COMPREPLY[@]}}\"\n"
    );
    assert_eq!(run("bash", &[], &script), "eu\n");
}
#[test]
#[cfg(feature = "shell-tests")]
fn bash_completion_understands_aliases_inline_values_and_flag_operands() {
    let script = generate(app().schema(), Shell::Bash);
    let probe = format!(
        "{script}\nCOMP_WORDBREAKS=' '; COMP_WORDS=(demo db s --label seed --region=e); COMP_CWORD=5; _demo_complete; printf '%s\\n' \"${{COMPREPLY[@]}}\"\n"
    );
    assert_eq!(run("bash", &[], &probe), "--region=eu\n");
}
#[test]
#[cfg(feature = "shell-tests")]
fn bash_completion_reassembles_words_readline_split_at_equals() {
    let script = generate(app().schema(), Shell::Bash);
    let words = "COMP_WORDS=(demo db s --label seed --region = e); COMP_CWORD=7; COMP_LINE='demo db s --label seed --region=e'; COMP_POINT=${#COMP_LINE}";
    let probe =
        format!("{script}\n{words}; _demo_complete; printf '%s\\n' \"${{COMPREPLY[@]}}\"\n");
    assert_eq!(run("bash", &[], &probe), "eu\n");
    let probe = format!(
        "{script}\nCOMP_WORDS=(demo db s --label seed --region = ''); COMP_CWORD=7; _demo_complete; printf '%s\\n' \"${{COMPREPLY[@]}}\"\n"
    );
    assert_eq!(run("bash", &[], &probe), "us\neu\n");
    let library = "/usr/share/bash-completion/bash_completion";
    if std::path::Path::new(library).exists() {
        let probe = format!(
            "source {library}\n{script}\n{words}; _demo_complete; printf '%s\\n' \"${{COMPREPLY[@]}}\"\n"
        );
        assert_eq!(run("bash", &[], &probe), "eu\n");
    }
}
#[test]
#[cfg(feature = "shell-tests")]
fn bash_completion_inherits_root_flags_and_hides_private_options() {
    let script = generate(app().schema(), Shell::Bash);
    let probe = format!(
        "{script}\nCOMP_WORDS=(demo db seed --); COMP_CWORD=3; _demo_complete; printf '%s\\n' \"${{COMPREPLY[@]}}\"\n"
    );
    let output = run("bash", &[], &probe);
    assert!(output.contains("--region\n"));
    assert!(output.contains("--global\n"));
    assert!(!output.contains("--hidden"));
}
#[test]
#[cfg(feature = "shell-tests")]
fn zsh_script_parses_and_selects_enum_candidates() {
    let script = generate(app().schema(), Shell::Zsh);
    run("zsh", &["-n"], &script);
    let probe = format!(
        "compdef() {{ :; }}\ncompadd() {{ while [[ $1 != -- && $# -gt 0 ]]; do shift; done; shift; printf '%s\\n' \"$@\"; }}\n{script}\nwords=(demo db seed --region e); CURRENT=5; _demo_complete\n"
    );
    assert_eq!(run("zsh", &["-f"], &probe), "us\neu\n");
}
#[test]
#[cfg(feature = "shell-tests")]
fn fish_script_parses_and_completes_nested_enum_values() {
    let script = generate(app().schema(), Shell::Fish);
    run("fish", &["-n"], &script);
    let probe = format!("{script}\ncomplete -C 'demo db seed --region e'\n");
    assert!(
        run("fish", &[], &probe)
            .lines()
            .any(|line| line == "eu" || line.starts_with("eu\t"))
    );
}
#[test]
#[cfg(feature = "shell-tests")]
fn powershell_script_parses_and_completes_nested_enum_values() {
    let script = generate(app().schema(), Shell::PowerShell);
    let probe = format!(
        "{script}\n[System.Management.Automation.CommandCompletion]::CompleteInput('demo db seed --region e',23,$null).CompletionMatches | ForEach-Object {{ $_.CompletionText }}\n"
    );
    assert_eq!(run_powershell(&probe).trim(), "eu");
}
#[test]
#[cfg(feature = "shell-tests")]
fn fish_offers_enum_values_containing_spaces_as_single_candidates() {
    let program =
        cli("demo").command(command("send").flag(flag::enumeration("value", ["a b", "c'd", "e"])));
    let script = generate(program.schema(), Shell::Fish);
    let output = run(
        "fish",
        &[],
        &format!("{script}\ncomplete -C 'demo send --value '\n"),
    );
    let lines: Vec<&str> = output.lines().collect();
    assert_eq!(lines, ["a b", "c'd", "e"], "{output}");
}
#[test]
#[cfg(feature = "shell-tests")]
fn powershell_offers_no_flags_or_commands_after_a_free_text_flag() {
    let script = generate(app().schema(), Shell::PowerShell);
    let probe = format!(
        "{script}\n$text='demo db seed --label '; [System.Management.Automation.CommandCompletion]::CompleteInput($text,$text.Length,$null).CompletionMatches | ForEach-Object {{ $_.CompletionText }}\n"
    );
    let output = run_powershell(&probe);
    assert!(
        !output.contains("--") && !output.contains("seed"),
        "{output}"
    );
    let probe = format!(
        "{script}\n$text='demo db seed --label x --'; [System.Management.Automation.CommandCompletion]::CompleteInput($text,$text.Length,$null).CompletionMatches | ForEach-Object {{ $_.CompletionText }}\n"
    );
    assert!(run_powershell(&probe).contains("--region"));
}
#[test]
#[cfg(feature = "shell-tests")]
fn powershell_supports_inline_enum_values() {
    let script = generate(app().schema(), Shell::PowerShell);
    let probe = format!(
        "{script}\n$text='demo db seed --region=e'; [System.Management.Automation.CommandCompletion]::CompleteInput($text,$text.Length,$null).CompletionMatches | ForEach-Object {{ $_.CompletionText }}\n"
    );
    assert_eq!(run_powershell(&probe).trim(), "--region=eu");
}
#[cfg(all(feature = "shell-tests", unix))]
#[test]
fn bash_readline_replaces_only_the_suffix_of_a_directory() {
    use fujo::schema::PathChecks;
    let app = cli("demo")
        .default(command("run").arg(fujo::arg::path("dir").path_checks(PathChecks::directory())));
    let dir = workspace();
    std::fs::create_dir(dir.path().join("work:tree")).unwrap();
    let checker = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../scripts/check-completion-bash.py");
    let complete = |line: &str, setup: &str| {
        let script = format!("{setup}\n{}", generate(app.schema(), Shell::Bash));
        run_in(
            dir.path(),
            "python3",
            &[checker.to_str().unwrap(), line],
            &script,
        )
    };
    assert_eq!(complete("demo work:t", ""), "demo work:tree/\n");
    std::fs::create_dir(dir.path().join("Reports")).unwrap();
    let options = "shopt -s nocaseglob nocasematch";
    assert_eq!(complete("demo rep", options), "demo Reports/\n");

    std::fs::create_dir(dir.path().join("Report:txt")).unwrap();
    assert_eq!(complete("demo Report:T", options), "demo Report:txt/\n");
    // Readline cannot correct the part before the colon. Only insert the
    // suffix if the resulting path actually resolves on this filesystem.
    let expected = if dir.path().join("report:txt").is_dir() {
        "demo report:txt/\n"
    } else {
        "demo report:t\n"
    };
    assert_eq!(complete("demo report:t", options), expected);
}

#[cfg(all(feature = "shell-tests", unix))]
#[test]
fn bash_readline_strips_dynamic_prefixes_before_escaping_the_suffix() {
    let dir = workspace();
    let app = cli("demo").default(
        command("run").arg(fujo::arg::string("target").complete(fixed(&[
            "space dir:tree",
            "other dir:two words",
            r#"money $HOME "dir""#,
            "apost'rophe",
        ]))),
    );
    install(
        &app,
        dir.path(),
        &[
            &["demo", "space dir:t"],
            &["demo", "other dir:t"],
            &["demo", "money"],
            &["demo", "apost"],
        ],
    );
    let script = generate(app.schema(), Shell::Bash);
    let checker = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../scripts/check-completion-bash.py");
    for (line, expected) in [
        (r"demo space\ dir:t", r"demo space\ dir:tree"),
        (r"demo other\ dir:t", r"demo other\ dir:two\ words"),
        (r#"demo "space dir:t"#, r#"demo "space dir:tree""#),
        ("demo 'other dir:t", "demo 'other dir:two words'"),
        (r#"demo "money"#, r#"demo "money \$HOME \"dir\"""#),
        ("demo 'apost", r"demo 'apost'\''rophe'"),
    ] {
        let output = run_in(
            dir.path(),
            "python3",
            &[checker.to_str().unwrap(), line],
            &script,
        );
        assert_eq!(output.trim_end(), expected);
    }
}

#[cfg(all(feature = "shell-tests", unix))]
#[test]
fn bash_readline_honors_filename_matching_settings() {
    let dir = workspace();
    for name in ["Report", "foo-bar", "other_name"] {
        std::fs::create_dir(dir.path().join(name)).unwrap();
    }
    let app = cli("demo").default(
        command("run")
            .arg(fujo::arg::path("dir").path_checks(fujo::schema::PathChecks::directory())),
    );
    let checker = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../scripts/check-completion-bash.py");
    let script = generate(app.schema(), Shell::Bash);
    let complete = |line: &str, ignore: &str, map: &str| {
        let script = format!(
            "shopt -u nocaseglob nocasematch\nbind 'set completion-ignore-case {ignore}'\nbind 'set completion-map-case {map}'\n{script}"
        );
        run_in(
            dir.path(),
            "python3",
            &[checker.to_str().unwrap(), line],
            &script,
        )
    };
    assert_eq!(complete("demo rep", "off", "off"), "demo rep\n");
    assert_eq!(complete("demo rep", "on", "off"), "demo Report/\n");
    assert_eq!(complete("demo foo_", "on", "off"), "demo foo_\n");
    assert_eq!(complete("demo foo_", "off", "on"), "demo foo_\n");
    assert_eq!(complete("demo foo_", "on", "on"), "demo foo-bar/\n");
    assert_eq!(complete("demo OTH-N", "on", "on"), "demo OTH-N\n");
    assert_eq!(complete("demo OTHER-N", "on", "on"), "demo other_name/\n");
}

#[cfg(all(feature = "shell-tests", unix))]
#[test]
fn bash_readline_completes_quoted_paths() {
    let dir = workspace();
    std::fs::create_dir(dir.path().join("space dir")).unwrap();
    let app = cli("demo").default(
        command("run")
            .flag(
                flag::path("dir")
                    .alias("d")
                    .path_checks(fujo::schema::PathChecks::directory()),
            )
            .arg(fujo::arg::path("file")),
    );
    let script = generate(app.schema(), Shell::Bash);
    let checker = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../scripts/check-completion-bash.py");
    for (line, ending) in [
        (r"demo space\ d", "ir/"),
        (r#"demo "space d"#, "ir\"/"),
        ("demo 'space d", "ir'/"),
        (r"demo --dir=space\ d", "ir/"),
        (r"demo -dspace\ d", "ir/"),
        (r#"demo --dir "space d"#, "ir\"/"),
        (r#"demo --dir="space d"#, "ir\"/"),
    ] {
        let output = run_in(
            dir.path(),
            "python3",
            &[checker.to_str().unwrap(), line],
            &script,
        );
        assert_eq!(output, format!("{line}{ending}\n"), "{line}");
    }
}

#[cfg(all(feature = "shell-tests", unix))]
#[test]
fn bash_readline_completes_parent_directories() {
    let dir = workspace();
    std::fs::create_dir(dir.path().join("nested")).unwrap();
    let app = cli("demo").default(
        command("run")
            .arg(fujo::arg::path("dir").path_checks(fujo::schema::PathChecks::directory())),
    );
    let script = generate(app.schema(), Shell::Bash);
    let checker = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../scripts/check-completion-bash.py");
    for line in ["demo ..", "demo nested/.."] {
        let output = run_in(
            dir.path(),
            "python3",
            &[checker.to_str().unwrap(), line],
            &script,
        );
        assert_eq!(output, format!("{line}/\n"));
    }
}

#[cfg(feature = "shell-tests")]
#[test]
fn bash_preserves_path_candidates_and_restores_glob_options() {
    use fujo::schema::PathChecks;
    let app = cli("demo").default(
        command("run")
            .flag(flag::path("dir").path_checks(PathChecks::directory()))
            .flag(flag::array("paths", fujo::value::path()).separator(fujo::delimiter!(",")))
            .arg(fujo::arg::path("dirarg").path_checks(PathChecks::directory())),
    );
    let dir = workspace();
    std::fs::create_dir(dir.path().join("broken\nname")).unwrap();
    let mut script = generate(app.schema(), Shell::Bash);
    script.push_str(
        r#"
check() {
  local expected=$1
  shift
  COMP_WORDS=(demo "$@"); COMP_CWORD=$#
  _demo_complete
  [[ ${#COMPREPLY[@]} == 1 && ${COMPREPLY[0]} == "$expected" ]] || {
    printf 'expected %q, got ' "$expected" >&2
    declare -p COMPREPLY >&2
    exit 1
  }
}
check $'broken\nname' bro
check $'broken\nname' --dir bro
check $'first,broken\nname' --paths first,bro
mkdir 'space dir' 'literal $HOME' 'test dir:2026'
COMP_WORDBREAKS=' =:'
check 'first,space dir' --paths 'first,space\ d'
check 'literal $HOME' --dir '"literal $H'
check '2026/' --dir 'test\ dir:2'
check 'test dir:2026' --dir '"test dir:2'
HOME=$PWD
check $'~/broken\nname' --dir '~/bro'
shopt -s failglob
COMP_WORDS=(demo absent); COMP_CWORD=1
_demo_complete
shopt -q failglob && [[ ${#COMPREPLY[@]} == 0 ]] || exit 1
mkdir -p config/.hidden
shopt -u dotglob
check config/.hidden --dir config/
shopt -q dotglob && exit 1
shopt -s dotglob nocaseglob
touch Report.txt
check Report.txt --paths rep
GLOBIGNORE=Report.txt
check Report.txt --paths Rep
[[ $GLOBIGNORE == Report.txt ]] || exit 1
check '~+/Report.txt' --paths '~+/Rep'
OLDPWD=$PWD
check '~-/Report.txt' --paths '~-/Rep'
check '~/Report.txt' --paths '~/rep'
shopt -q dotglob && shopt -q nocaseglob && shopt -q failglob || exit 1
set -f
check Report.txt --paths Rep
[[ $- == *f* ]] || exit 1
# Reach the fixture through a named home without relying on its contents.
user=$(id -un)
base="~$user"
home=$(compgen -W "$base")
[[ $home == /* ]] || exit 1
while [[ -n $home ]]; do base+=/..; home="${home%/*}"; done
check "$base$PWD/Report.txt" --paths "$base$PWD/Rep"
"#,
    );
    run_in(dir.path(), "bash", &["--noprofile", "--norc"], &script);
}

#[test]
#[cfg(feature = "shell-tests")]
fn bash_completes_files_only_for_path_values_and_positionals() {
    let dir = workspace();
    let script = generate(files_app().schema(), Shell::Bash);
    let probe = format!(
        "{script}\nt() {{ echo \"== $*\"; COMP_WORDS=(\"$@\"); COMP_CWORD=$(($#-1)); COMPREPLY=(); _demo_complete 2>/dev/null; printf '%s\\n' \"${{COMPREPLY[@]}}\"; }}\nt demo pack --label ''\nt demo pack --out in\nt demo pack in\nt demo pack input.txt ''\nt demo pack -- in\n"
    );
    let output = run_in(dir.path(), "bash", &[], &probe);
    let sections: Vec<&str> = output.split("== ").skip(1).collect();
    assert_eq!(sections[0], "demo pack --label \n\n", "{output}");
    assert_eq!(sections[1], "demo pack --out in\ninput.txt\n", "{output}");
    assert_eq!(sections[2], "demo pack in\ninput.txt\n", "{output}");
    let (header, mode) = sections[3].split_once('\n').unwrap();
    assert_eq!(header, "demo pack input.txt ", "{output}");
    assert!(mode.ends_with("fast\nslow\n"), "{output}");
    assert!(!mode.contains("input.txt"), "{output}");
    assert_eq!(sections[4], "demo pack -- in\ninput.txt\n", "{output}");
}
#[test]
#[cfg(feature = "shell-tests")]
fn zsh_completes_on_the_first_autoloaded_call_and_every_later_one() {
    let dir = workspace();
    let functions = dir.path().join("functions");
    std::fs::create_dir(&functions).unwrap();
    let script = generate(files_app().schema(), Shell::Zsh);
    std::fs::write(functions.join("_demo"), &script).unwrap();
    let stubs = "compadd() { local p=''; while [[ $1 != -- && $# -gt 0 ]]; do [[ $1 == -P ]] && { p=$2; shift; }; shift; done; shift; for w in \"$@\"; do print -r -- \"$p$w\"; done; }\ncompset() { print -r -- \"compset $*\"; }\n_files() { print -r -- FILES; }\ncompdef() { print -r -- \"compdef $*\"; }\n_describe() { local spec; for spec in \"${(@P)${@[-1]}}\"; do print -r -- \"${spec%%:*}\"; done; }\n";
    let probe = format!(
        "{stubs}fpath=({} $fpath); autoload -Uz _demo\nprint '== out'; words=(demo pack --out=in); CURRENT=3; _demo\nprint '== mode'; words=(demo pack input.txt ''); CURRENT=4; _demo\nprint '== label'; words=(demo pack --label ''); CURRENT=4; _demo; print status=$?\nprint '== source'; source {}\n",
        functions.display(),
        functions.join("_demo").display()
    );
    let output = run_in(dir.path(), "zsh", &["-f"], &probe);
    let sections: Vec<&str> = output.split("== ").skip(1).collect();
    assert_eq!(sections[0], "out\ncompset -P --out=\nFILES\n", "{output}");
    assert!(sections[1].contains("\nfast\nslow\n"), "{output}");
    assert!(!sections[1].contains("FILES"), "{output}");
    assert_eq!(sections[2], "label\nstatus=1\n", "{output}");
    assert_eq!(
        sections[3], "source\ncompdef _demo_complete demo\n",
        "{output}"
    );
}
#[test]
#[cfg(feature = "shell-tests")]
fn fish_completes_files_only_for_path_values_and_positionals() {
    let dir = workspace();
    let script = generate(files_app().schema(), Shell::Fish);
    let probe = format!(
        "{script}\nfor line in 'demo pack --label ' 'demo pack --out in' 'demo pack in' 'demo pack input.txt ' 'demo pack -- in'\n  echo \"== $line\"\n  complete -C $line\nend\n"
    );
    let output = run_in(dir.path(), "fish", &["--no-config"], &probe);
    let sections: Vec<&str> = output.split("== ").skip(1).collect();
    assert_eq!(sections[0], "demo pack --label \n", "{output}");
    assert_eq!(sections[1], "demo pack --out in\ninput.txt\n", "{output}");
    assert_eq!(sections[2], "demo pack in\ninput.txt\n", "{output}");
    assert_eq!(
        sections[3], "demo pack input.txt \nfast\nslow\n",
        "{output}"
    );
    assert_eq!(sections[4], "demo pack -- in\ninput.txt\n", "{output}");
}

#[test]
#[cfg(feature = "shell-tests")]
fn fish_counts_positionals_after_boolean_and_inline_flags() {
    let dir = workspace();
    let script = generate(files_app().schema(), Shell::Fish);
    for line in [
        "demo pack --publish in",
        "demo pack --no-cache in",
        "demo pack --cache=true in",
        "demo pack --label=value in",
    ] {
        let output = run_in(
            dir.path(),
            "fish",
            &["--no-config"],
            &format!("{script}\ncomplete -C '{line}'\n"),
        );
        assert_eq!(output, "input.txt\n", "{line}: {output}");
    }
    for line in [
        "demo pack --no-cache input.txt f",
        "demo pack -- --label f",
        "demo pack - f",
    ] {
        let output = run_in(
            dir.path(),
            "fish",
            &["--no-config"],
            &format!("{script}\ncomplete -C '{line}'\n"),
        );
        assert_eq!(output, "fast\n", "{line}: {output}");
    }
}

#[test]
#[cfg(feature = "shell-tests")]
fn powershell_completes_inline_paths_and_preserves_quoted_filenames() {
    let dir = workspace();
    std::fs::write(dir.path().join("space name.txt"), "").unwrap();
    let script = generate(files_app().schema(), Shell::PowerShell);
    for (line, expected) in [
        ("demo pack --config=in", "--config=./input.txt"),
        ("demo pack --out=in", "--out=./input.txt"),
        ("demo pack --out=spa", "--out='./space name.txt'"),
        ("demo pack --out spa", "'./space name.txt'"),
    ] {
        let output = run_powershell_in(
            dir.path(),
            &format!(
                "{script}\n$t='{line}'; [System.Management.Automation.CommandCompletion]::CompleteInput($t,$t.Length,$null).CompletionMatches | ForEach-Object CompletionText\n"
            ),
        );
        // PowerShell uses the host platform's directory separator.
        assert_eq!(
            output.trim().replace('\\', "/"),
            expected,
            "{line}: {output}"
        );
    }
}

#[test]
#[cfg(feature = "shell-tests")]
fn powershell_does_not_offer_files_for_text_or_unmatched_choices() {
    let dir = workspace();
    let script = generate(files_app().schema(), Shell::PowerShell);
    for line in [
        "demo pack --label in",
        "demo pack --label=in",
        "demo pack --speed in",
        "demo pack --speed=in",
        "demo pack input.txt in",
        "demo pack input.txt fast in",
        "demo pack -- input.txt fast in",
    ] {
        let output = run_powershell_in(
            dir.path(),
            &format!(
                "{script}\n$t='{line}'; [System.Management.Automation.CommandCompletion]::CompleteInput($t,$t.Length,$null).CompletionMatches | ForEach-Object CompletionText\n"
            ),
        );
        let word = line.rsplit(' ').next().unwrap();
        assert!(
            output.trim().is_empty() || output.trim() == word,
            "{line}: {output}"
        );
    }
}

#[test]
#[cfg(feature = "shell-tests")]
fn powershell_suppresses_empty_results_when_the_runtime_supports_them() {
    let dir = workspace();
    let script = generate(files_app().schema(), Shell::PowerShell);
    let output = run_powershell_in(
        dir.path(),
        &format!(
            r#"
$probe = 'empty-result-test '
$options = @{{ NativeArgumentCompleters = @{{ 'empty-result-test' = {{ '' }} }} }}
try {{
    $supported = [System.Management.Automation.CommandCompletion]::CompleteInput($probe,$probe.Length,$options).CompletionMatches.Count -eq 0
}} catch {{ $supported = $false }}
$before = $Error.Count
{script}
if ($Error.Count -ne $before) {{ throw 'Loading completions left an error in the session' }}
$t = 'demo pack --label '
$matches = @([System.Management.Automation.CommandCompletion]::CompleteInput($t,$t.Length,$null).CompletionMatches | ForEach-Object CompletionText)
@{{ supported = $supported; matches = $matches }} | ConvertTo-Json -Compress
"#
        ),
    );
    let result: serde_json::Value = serde_json::from_str(output.trim()).unwrap();
    if result["supported"] == true {
        assert_eq!(result["matches"], serde_json::json!([]));
    } else {
        assert_eq!(
            result["matches"][0].as_str().unwrap().replace('\\', "/"),
            "./input.txt"
        );
    }
}

#[test]
#[cfg(feature = "shell-tests")]
fn powershell_completes_files_only_for_path_values() {
    let dir = workspace();
    let script = generate(files_app().schema(), Shell::PowerShell);
    let probe = format!(
        "{script}\nforeach ($t in 'demo pack --label ab', 'demo pack --out in', 'demo pack input.txt ') {{ '== ' + $t; [System.Management.Automation.CommandCompletion]::CompleteInput($t,$t.Length,$null).CompletionMatches | ForEach-Object {{ $_.CompletionText }} }}\n"
    );
    let output = run_powershell_in(dir.path(), &probe);
    let sections: Vec<&str> = output.split("== ").skip(1).collect();
    assert!(
        ["demo pack --label ab", "demo pack --label ab\nab"].contains(&sections[0].trim_end()),
        "{output}"
    );
    assert_eq!(
        sections[1].trim_end(),
        "demo pack --out in\n./input.txt",
        "{output}"
    );
    let (header, mode) = sections[2].split_once('\n').unwrap();
    assert_eq!(header, "demo pack input.txt ", "{output}");
    assert!(mode.trim_end().ends_with("fast\nslow"), "{output}");
    assert!(!mode.contains("input.txt"), "{output}");
}
#[test]
fn cli_completion_command_uses_the_same_generator() {
    let app = app();
    assert_eq!(
        app.execute(["completions", "bash"], Default::default())
            .stdout,
        generate(app.schema(), Shell::Bash)
    );
    assert_eq!(
        app.execute(["--completions=zsh"], Default::default())
            .stdout,
        generate(app.schema(), Shell::Zsh)
    );
}
#[test]
fn shell_names_are_explicit_and_validated() {
    assert_eq!("pwsh".parse::<Shell>().unwrap(), Shell::PowerShell);
    assert!("unknown".parse::<Shell>().is_err());
}
#[test]
#[cfg(feature = "shell-tests")]
fn generated_scripts_quote_schema_strings_as_data() {
    let program = cli("demo-tool").command(
        command("send").flag(
            flag::enumeration("value", ["a'b", "a b", "$(echo unsafe)"])
                .describe("Quoted 'description'"),
        ),
    );
    for shell in [Shell::Bash, Shell::Zsh, Shell::Fish] {
        let script = generate(program.schema(), shell);
        run(
            match shell {
                Shell::Bash => "bash",
                Shell::Zsh => "zsh",
                _ => "fish",
            },
            &["-n"],
            &script,
        );
    }
}

#[test]
#[cfg(feature = "shell-tests")]
fn fish_does_not_treat_a_flag_operand_as_a_subcommand() {
    let app = cli("demo")
        .flag(flag::string("label"))
        .command(group("db").command(command("seed")));
    let script = generate(app.schema(), Shell::Fish);
    let output = run(
        "fish",
        &[],
        &format!("{script}\ncomplete -C 'demo --label db s'\n"),
    );
    assert!(
        !output
            .lines()
            .any(|line| line == "seed" || line.starts_with("seed\t"))
    );
}

#[cfg(feature = "shell-tests")]
fn review_app() -> fujo::Cli {
    use fujo::{arg, value};
    cli("demo")
        .command(
            command("hiddenarg")
                .arg(arg::string("secret").hidden())
                .arg(arg::enumeration("mode", ["fast", "slow"])),
        )
        .command(
            command("flags")
                .flag(flag::string("internal").hidden().alias("i"))
                .flag(flag::boolean("verbose").alias("v"))
                .flag(flag::path("out").alias("o").hidden_alias("x"))
                .flag(flag::enumeration("speed", ["fast", "slow"]).alias("s"))
                .flag(
                    flag::parse::<bool>("cache")
                        .negatable()
                        .alias("c")
                        .negated_name("N"),
                )
                .arg(arg::enumeration("mode", ["fast", "slow"]))
                .arg(arg::enumeration("next", ["foo", "bar"])),
        )
        .command(
            command("collections")
                .flag(flag::boolean("verbose").alias("v"))
                .flag(flag::key_value_of("dest", value::path()).alias("d"))
                .flag(flag::key_value_of("mode", value::enumeration(["fast", "slow"])).alias("m"))
                .flag(
                    flag::array("paths", value::path())
                        .separator(fujo::delimiter!("::"))
                        .alias("p"),
                )
                .flag(
                    flag::array("modes", value::enumeration(["fast", "slow"]))
                        .separator(fujo::delimiter!("::")),
                )
                .arg(
                    arg::enumeration("items", ["fast", "slow"])
                        .variadic()
                        .separator(fujo::delimiter!("::")),
                ),
        )
}

#[cfg(feature = "shell-tests")]
fn review_results(shell: Shell, cases: &[&[&str]]) -> Vec<Vec<String>> {
    completion_results(&review_app(), shell, cases)
}

#[cfg(feature = "shell-tests")]
fn completion_results(app: &fujo::Cli, shell: Shell, cases: &[&[&str]]) -> Vec<Vec<String>> {
    completion_script_results(shell, cases, generate(app.schema(), shell))
}

#[cfg(feature = "shell-tests")]
fn completion_script_results(shell: Shell, cases: &[&[&str]], script: String) -> Vec<Vec<String>> {
    let dir = workspace();
    script_results_in(dir.path(), shell, cases, script)
}

#[cfg(feature = "shell-tests")]
fn script_results_in(
    dir: &std::path::Path,
    shell: Shell,
    cases: &[&[&str]],
    script: String,
) -> Vec<Vec<String>> {
    struct Workspace<'a>(&'a std::path::Path);
    impl Workspace<'_> {
        fn path(&self) -> &std::path::Path {
            self.0
        }
    }
    let dir = Workspace(dir);
    let program = cases.first().map_or("demo", |words| words[0]);
    if shell == Shell::Zsh {
        let checker = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../scripts/check-completion-zsh.py");
        let output = run_in(
            dir.path(),
            "python3",
            &[checker.to_str().unwrap()],
            &serde_json::to_string(&(script, cases)).unwrap(),
        );
        return serde_json::from_str(&output).unwrap();
    }
    let quote = |value: &str| format!("'{}'", value.replace('\'', "'\\''"));
    let mut probe = script;
    for words in cases {
        match shell {
            Shell::Bash => {
                let argv = words
                    .iter()
                    .map(|word| quote(word))
                    .collect::<Vec<_>>()
                    .join(" ");
                probe.push_str(&format!("\necho '==CASE'; COMP_WORDBREAKS=' '; COMP_WORDS=({argv}); COMP_CWORD={}; COMPREPLY=(); _{program}_complete; printf '%s\\n' \"${{COMPREPLY[@]}}\"\n", words.len()-1));
            }
            Shell::Fish => {
                let line = words.join(" ");
                probe.push_str(&format!("\necho '==CASE'; complete -C {}\n", quote(&line)));
            }
            Shell::PowerShell => {
                let line = words.join(" ").replace('\'', "''");
                probe.push_str(&format!("\n'==CASE'; $t='{line}'; [System.Management.Automation.CommandCompletion]::CompleteInput($t,$t.Length,$null).CompletionMatches | ForEach-Object CompletionText\n"));
            }
            Shell::Zsh => unreachable!(),
        }
    }
    let output = match shell {
        Shell::Bash => run_in(dir.path(), "bash", &["--noprofile", "--norc"], &probe),
        Shell::Fish => run_in(dir.path(), "fish", &["--no-config"], &probe),
        Shell::PowerShell => run_powershell_in(dir.path(), &probe),
        Shell::Zsh => unreachable!(),
    };
    output
        .split("==CASE\n")
        .skip(1)
        .map(|section| {
            section
                .lines()
                .filter(|line| !line.is_empty())
                .map(|line| {
                    line.split('\t')
                        .next()
                        .unwrap()
                        .replace('\\', "/")
                        .replace("./", "")
                })
                .collect()
        })
        .collect()
}

#[cfg(feature = "shell-tests")]
fn assert_review_completions(cases: &[&[&str]], expected: &[&str]) {
    assert_eq!(cases.len(), expected.len());
    for shell in [Shell::Bash, Shell::Zsh, Shell::Fish, Shell::PowerShell] {
        let results = review_results(shell, cases);
        assert_eq!(results.len(), cases.len(), "{shell:?}: {results:?}");
        for ((case, actual), expected) in cases.iter().zip(results).zip(expected) {
            if expected.is_empty() {
                assert!(
                    actual.is_empty()
                        || (shell == Shell::PowerShell
                            && actual == [case.last().unwrap().to_string()]),
                    "{shell:?} {case:?}: {actual:?}"
                );
            } else {
                assert_eq!(actual, [*expected], "{shell:?} {case:?}");
            }
        }
    }
}

#[test]
#[cfg(feature = "shell-tests")]
fn hidden_inputs_participate_in_completion_state_without_being_suggested() {
    assert_review_completions(
        &[
            &["demo", "hiddenarg", "f"],
            &["demo", "hiddenarg", "secret", "f"],
            &["demo", "flags", "--internal", "value", "f"],
            &["demo", "flags", "-i", "value", "f"],
            &["demo", "flags", "-x", "input.txt", "f"],
            &["demo", "flags", "--internal", "f"],
            &["demo", "flags", "--int"],
            &["demo", "flags", "-x"],
        ],
        &["", "fast", "fast", "fast", "fast", "", "", ""],
    );
}

#[test]
#[cfg(feature = "shell-tests")]
fn short_clusters_consume_attached_and_separate_operands() {
    // The parser accepts the same lookup key in both -o and --o.
    let app = review_app();
    let parsed = fujo_core::parse::parse(
        app.schema()
            .commands
            .iter()
            .find(|c| c.name == "flags")
            .unwrap(),
        &list(&["--o", "input.txt", "fast", "foo"]),
        Default::default(),
    )
    .unwrap();
    assert!(parsed.flag("out").present);
    assert_review_completions(
        &[
            &["demo", "flags", "-vo", "input.txt", "f"],
            &["demo", "flags", "-voinput.txt", "f"],
            &["demo", "flags", "-vi", "value", "f"],
            &["demo", "flags", "-vovalue", "f"],
            &["demo", "flags", "-vs", "f"],
            &["demo", "flags", "-vsf"],
            &["demo", "flags", "-vs=f"],
            &["demo", "flags", "-vo=in"],
            &["demo", "flags", "-v", "f"],
            &["demo", "flags", "-vc", "true", "f"],
            &["demo", "flags", "-vN", "f"],
            &["demo", "flags", "--o", "input.txt", "f"],
            &["demo", "flags", "--", "-vo", "f"],
        ],
        &[
            "fast",
            "fast",
            "fast",
            "fast",
            "fast",
            "-vsfast",
            "-vs=fast",
            "-vo=input.txt",
            "fast",
            "fast",
            "fast",
            "fast",
            "foo",
        ],
    );
}

#[test]
#[cfg(feature = "shell-tests")]
fn collection_completions_preserve_keys_and_prior_elements() {
    assert_review_completions(
        &[
            &["demo", "collections", "--dest", "output=in"],
            &["demo", "collections", "--dest=output=in"],
            &["demo", "collections", "--mode", "output=f"],
            &["demo", "collections", "--mode=output=f"],
            &["demo", "collections", "--paths", "old::in"],
            &["demo", "collections", "--paths=old::in"],
            &["demo", "collections", "--modes", "slow::f"],
            &["demo", "collections", "slow::f"],
            &["demo", "collections", "--", "slow::f"],
            &["demo", "collections", "-vmoutput=f"],
            &["demo", "collections", "-vm=output=f"],
            &["demo", "collections", "--mode", "output"],
        ],
        &[
            "output=input.txt",
            "--dest=output=input.txt",
            "output=fast",
            "--mode=output=fast",
            "old::input.txt",
            "--paths=old::input.txt",
            "slow::fast",
            "slow::fast",
            "slow::fast",
            "-vmoutput=fast",
            "-vm=output=fast",
            "",
        ],
    );
}

#[test]
#[cfg(feature = "shell-tests")]
fn collection_completion_handles_empty_elements_and_literal_delimiters() {
    for shell in [Shell::Bash, Shell::Fish, Shell::PowerShell] {
        let results = review_results(
            shell,
            &[
                &["demo", "collections", "--mode", "output="],
                &["demo", "collections", "--modes", "slow::"],
                &["demo", "collections", "--paths", "old::::in"],
            ],
        );
        assert_eq!(results[0], ["output=fast", "output=slow"], "{shell:?}");
        assert_eq!(results[1], ["slow::fast", "slow::slow"], "{shell:?}");
        assert_eq!(results[2], ["old::::input.txt"], "{shell:?}");
    }
}

#[test]
#[cfg(feature = "shell-tests")]
fn bash_collection_completion_respects_readline_word_breaks() {
    let dir = workspace();
    let script = generate(review_app().schema(), Shell::Bash);
    let probe = format!(
        r#"{script}
COMP_WORDBREAKS=' =:'
COMP_WORDS=(demo collections --dest output = in); COMP_CWORD=5
_demo_complete; printf '%s\n' "${{COMPREPLY[@]}}"
COMP_WORDS=(demo collections --mode = output = f); COMP_CWORD=6
_demo_complete; printf '%s\n' "${{COMPREPLY[@]}}"
COMP_WORDS=(demo collections --paths old : : in); COMP_CWORD=6
_demo_complete; printf '%s\n' "${{COMPREPLY[@]}}"
"#
    );
    let output = run_in(dir.path(), "bash", &["--noprofile", "--norc"], &probe);
    assert_eq!(output, "input.txt\nfast\ninput.txt\n");
}

#[cfg(feature = "shell-tests")]
#[test]
#[ignore = "PowerShell does not invoke native completers for dash-prefixed strings after -- (issue #24)"]
fn powershell_completes_dash_prefixed_files_after_separator() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("-dash.sh"), "").unwrap();
    let app = cli("demo").default(command("run").arg(fujo::arg::path("files").variadic()));
    let script = generate(app.schema(), Shell::PowerShell);
    let output = run_powershell_in(
        dir.path(),
        &format!(
            "{script}\n$line = 'demo -- -d'; [System.Management.Automation.CommandCompletion]::CompleteInput($line, $line.Length, $null).CompletionMatches | ForEach-Object CompletionText"
        ),
    );
    assert!(output.contains("-dash.sh"), "{output:?}");
}

#[cfg(feature = "shell-tests")]
#[test]
fn optional_values_only_complete_attached_operands() {
    let app = cli("demo").default(
        command("run")
            .flag(
                flag::enumeration("color", ["auto", "always", "never"])
                    .alias("C")
                    .optional_value("auto".into()),
            )
            .flag(flag::boolean("all").alias("a"))
            .arg(fujo::arg::path("files").variadic()),
    );
    let cases: &[&[&str]] = &[
        &["demo", "--color", "in"],
        &["demo", "-C", "in"],
        &["demo", "--color=al"],
        &["demo", "-Cal"],
        &["demo", "-C=al"],
    ];
    for shell in [Shell::Bash, Shell::Zsh, Shell::Fish, Shell::PowerShell] {
        let results = completion_results(&app, shell, cases);
        assert_eq!(
            results,
            vec![
                vec!["input.txt"],
                vec!["input.txt"],
                vec!["--color=always"],
                vec!["-Calways"],
                vec!["-C=always"]
            ],
            "{shell:?}"
        );
    }
}

#[cfg(feature = "shell-tests")]
#[test]
fn powershell_tooltips_preserve_descriptions_and_candidate_types() {
    let description = "Output's \"format\": $value [x] `tick` \\ slash";
    let app = cli("demo")
        .flag(flag::string("format").describe(description))
        .command(command("build").describe(description));
    let script = generate(app.schema(), Shell::PowerShell);
    let output = run_powershell(&format!(
        "{script}\nforeach ($line in 'demo --for', 'demo bu') {{ [System.Management.Automation.CommandCompletion]::CompleteInput($line, $line.Length, $null).CompletionMatches | ForEach-Object {{ $_.ToolTip; $_.ResultType.ToString() }} }}"
    ));
    assert_eq!(
        output,
        format!("{description}\nParameterName\n{description}\nCommand\n")
    );
}

#[cfg(feature = "shell-tests")]
#[test]
fn powershell_completer_handles_literal_dash_paths_when_invoked() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("-dash.sh"), "").unwrap();
    let app = cli("demo").default(command("run").arg(fujo::arg::path("files").variadic()));
    let script = generate(app.schema(), Shell::PowerShell);
    let output = run_powershell_in(
        dir.path(),
        &format!(
            "function Register-ArgumentCompleter {{ param([switch]$Native, $CommandName, $ScriptBlock); $script:completer = $ScriptBlock }}\n{script}\n$line = 'demo -- -d'; $ast = [System.Management.Automation.Language.Parser]::ParseInput($line, [ref]$null, [ref]$null).EndBlock.Statements[0].PipelineElements[0]; & $script:completer '-d' $ast $line.Length | ForEach-Object CompletionText"
        ),
    );
    assert!(output.contains("-dash.sh"), "{output:?}");
}

#[cfg(all(feature = "shell-tests", unix))]
#[test]
fn zsh_displays_escaped_flag_and_command_descriptions() {
    let description = "Say 'hi': $x [ok] \\ yes";
    let app = cli("demo")
        .flag(flag::string("format").describe(description))
        // Two commands: a single match would be inserted instead of listed,
        // and Zsh offers no option before a `-`.
        .command(command("build").describe(description))
        .command(command("check").describe(description));
    let dir = workspace();
    let checker = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../scripts/check-completion-zsh.py");
    let output = run_in(
        dir.path(),
        "python3",
        &[checker.to_str().unwrap()],
        &serde_json::to_string(&(
            generate(app.schema(), Shell::Zsh),
            vec![vec!["demo", "--"], vec!["demo", ""]],
            true,
        ))
        .unwrap(),
    );
    let displays: Vec<String> = serde_json::from_str(&output).unwrap();
    for display in displays {
        assert!(display.contains(description), "{display:?}");
    }
}

/// What Zsh's line editor prints for `buffer` after `widget`, through zpty.
#[cfg(all(feature = "shell-tests", unix))]
fn zsh_editor(app: &fujo::Cli, buffer: &str, widget: &str) -> String {
    let dir = workspace();
    std::fs::create_dir(dir.path().join("functions")).unwrap();
    std::fs::write(
        dir.path().join("functions/_demo"),
        generate(app.schema(), Shell::Zsh),
    )
    .unwrap();
    std::fs::write(dir.path().join("buffer"), buffer).unwrap();
    std::fs::write(dir.path().join("widget"), widget).unwrap();
    // `"DO""NE"` echoes with its quotes, so only the widget prints `DONE`.
    let probe = r#"
zmodload zsh/zpty
zpty -b child zsh -f -i
zpty -w child "PROMPT=''; fpath=(\$PWD/functions \$fpath); autoload -Uz compinit; compinit -D -u; probe() { BUFFER=\$(<buffer); CURSOR=\$#BUFFER; eval \"\$(<widget)\"; print -r -- \"DO\"\"NE\"; }; zle -N probe; bindkey '^X' probe"
zpty -w -n child $'\x18'
output=''
for ((i = 0; i < 400; i++)); do
  if zpty -rt child line; then
    output+=$line
    [[ $output == *DONE* ]] && break
  else
    sleep 0.05
  fi
done
zpty -d child
print -r -- "$output"
"#;
    run_in(dir.path(), "zsh", &["-f"], probe)
}

#[cfg(all(feature = "shell-tests", unix))]
#[test]
fn zsh_lists_the_spellings_of_one_flag_on_one_line() {
    let app = cli("demo")
        .flag(flag::boolean("color").alias("C").describe("Use color"))
        .flag(flag::boolean("norc").describe("Skip the rc file"));
    let listing = zsh_editor(&app, "demo -", "zle list-choices; zle -R");
    assert!(listing.contains("DONE"), "{listing:?}");
    assert_eq!(listing.matches("Use color").count(), 1, "{listing:?}");
    let line = listing
        .lines()
        .find(|line| line.contains("Use color"))
        .unwrap_or_default();
    assert!(
        line.contains("--color") && line.contains("-C "),
        "{listing:?}"
    );
    assert!(listing.contains("Skip the rc file"), "{listing:?}");
}

#[cfg(all(feature = "shell-tests", unix))]
#[test]
fn zsh_lists_and_inserts_choices_holding_colons_and_backslashes() {
    let app =
        cli("demo").default(command("run").arg(fujo::arg::enumeration("mode", ["a:b", "c\\d"])));
    let listing = zsh_editor(&app, "demo ", "zle list-choices; zle -R");
    assert!(
        listing.contains("a:b") && listing.contains("c\\d"),
        "{listing:?}"
    );
    for (buffer, expected) in [("demo a", "demo a:b"), ("demo c", "demo c\\\\d")] {
        let output = zsh_editor(
            &app,
            buffer,
            "zle complete-word; print -r -- \"BUFFER=$BUFFER\"",
        );
        assert!(
            output.contains(&format!("BUFFER={expected} ")),
            "{output:?}"
        );
    }
}

#[cfg(feature = "shell-tests")]
#[test]
fn fish_preserves_description_escapes_and_optional_choice_data() {
    let description = "It's C:\\";
    let app = cli("demo")
        .command(command("build").describe(description))
        .flag(
            flag::enumeration("mode", ["safe -raw", "safe -xray"])
                .describe(description)
                .optional_value("safe -raw".into()),
        );
    let script = generate(app.schema(), Shell::Fish);
    run("fish", &["-n"], &script);
    let output = run(
        "fish",
        &["--no-config"],
        &format!("{script}\ncomplete -C 'demo bu'\ncomplete -C 'demo --mode=safe'\n"),
    );
    assert!(output.contains(description), "{output:?}");
    assert!(output.contains("safe -raw"), "{output:?}");
    assert!(output.contains("safe -xray"), "{output:?}");
}

#[cfg(feature = "shell-tests")]
#[test]
fn abbreviated_long_options_complete_values_without_suggesting_prefixes() {
    use fujo::completion::{CompletionOptions, generate_with_config};
    let app = cli("demo").default(
        command("run")
            .flag(flag::enumeration("format", ["json", "yaml"]).hidden_alias("fmt"))
            .flag(flag::boolean("files-from"))
            .flag(flag::enumeration("generate-completions", ["bash", "zsh"]))
            .flag(flag::enumeration("color", ["always", "auto"]).optional_value("auto".into())),
    );
    let cases: &[&[&str]] = &[
        &["demo", "--for", "j"],
        &["demo", "--for=j"],
        &["demo", "--g", "b"],
        &["demo", "--g=b"],
        &["demo", "--fmt", "j"],
        &["demo", "--col=al"],
        &["demo", "--fo"],
        &["demo", "--f", "j"],
    ];
    for shell in [Shell::Bash, Shell::Zsh, Shell::Fish, Shell::PowerShell] {
        let script = generate_with_config(
            app.schema(),
            shell,
            CompletionOptions {
                abbreviate_long_options: true,
                ..Default::default()
            },
        );
        let results = completion_script_results(shell, cases, script);
        for (i, expected) in [
            vec!["json"],
            vec!["--for=json"],
            vec!["bash"],
            vec!["--g=bash"],
            vec!["json"],
            vec!["--col=always"],
        ]
        .iter()
        .enumerate()
        {
            assert_eq!(&results[i], expected, "{shell:?} {:?}", cases[i]);
        }
        if shell == Shell::Fish {
            // Fish versions differ in fuzzy matching of visible option names.
            assert!(results[6].iter().any(|name| name == "--format"));
            assert!(
                results[6]
                    .iter()
                    .all(|name| matches!(name.as_str(), "--format" | "--files-from")),
                "{:?}",
                results[6]
            );
        } else {
            assert_eq!(results[6], ["--format"], "{shell:?}");
        }
        assert!(
            !results[7].iter().any(|s| s == "json" || s == "json1"),
            "{shell:?}: {:?}",
            results[7]
        );
        let exact = completion_script_results(shell, &cases[..1], generate(app.schema(), shell));
        assert!(
            !exact[0].iter().any(|s| s == "json" || s == "json1"),
            "default {shell:?}: {exact:?}"
        );
    }
}

#[cfg(feature = "shell-tests")]
#[test]
#[ignore = "requires Docker with the bash:3.2 image; run explicitly in shell CI"]
fn bash_32_completes_paths_with_spaces() {
    let app = cli("demo").default(
        command("run")
            .flag(flag::path("rcfile"))
            .flag(flag::string("target").complete(fixed(&["apost'rophe"])))
            .flag(flag::path("dir").path_checks(fujo::schema::PathChecks::directory()))
            .arg(fujo::arg::path("files").variadic()),
    );
    let script = generate(app.schema(), Shell::Bash);
    let mut probe = format!(
        "{script}\ntouch 'my file.txt'\nCOMP_WORDBREAKS=' '\nCOMP_WORDS=(demo my); COMP_CWORD=1; _demo_complete; printf '%s\\n' \"${{COMPREPLY[@]}}\"\nCOMP_WORDS=(demo --rcfile my); COMP_CWORD=2; _demo_complete; printf '%s\\n' \"${{COMPREPLY[@]}}\"\nCOMP_WORDS=(demo --rcfile=my); COMP_CWORD=1; _demo_complete; printf '%s\\n' \"${{COMPREPLY[@]}}\"\n"
    );
    probe.push_str(
        r#"
COMP_WORDS=(demo --rcfile 'my\ f'); COMP_CWORD=2; _demo_complete
[[ ${#COMPREPLY[@]} == 1 && ${COMPREPLY[0]} == 'my file.txt' ]] || exit 1
mkdir $'my\nfolder'
COMP_WORDS=(demo --dir my); COMP_CWORD=2; _demo_complete
[[ ${#COMPREPLY[@]} == 1 && ${COMPREPLY[0]} == $'my\nfolder' ]] || exit 1
COMP_WORDS=(demo --dir ..); COMP_CWORD=2; _demo_complete
[[ ${#COMPREPLY[@]} == 1 && ${COMPREPLY[0]} == .. ]] || exit 1
# Bash 3.2 handles quoting in pattern replacements differently.
printf '%s\n' '#!/bin/sh' 'echo "apost'\''rophe"' > demo
chmod +x demo
PATH="$PWD:$PATH"
COMP_WORDS=(demo --target "'apost"); COMP_CWORD=2; _demo_complete
[[ ${#COMPREPLY[@]} == 1 && ${COMPREPLY[0]} == "apost'\\''rophe" ]]
"#,
    );
    assert_eq!(
        run(
            "docker",
            &[
                "run",
                "--rm",
                "-i",
                "bash:3.2",
                "bash",
                "--noprofile",
                "--norc"
            ],
            &probe
        ),
        "my file.txt\nmy file.txt\n--rcfile=my file.txt\n"
    );
}

#[cfg(feature = "shell-tests")]
#[test]
fn abbreviated_options_respect_exact_names_and_command_scope() {
    use fujo::completion::{CompletionOptions, generate_with_config};
    let app = cli("demo")
        .command(
            command("one")
                .flag(flag::enumeration("generate-completions", ["bash", "zsh"]))
                .flag(flag::enumeration("format", ["json"]))
                .flag(flag::enumeration("formatter", ["pretty"]))
                .flag(flag::enumeration("color", ["always", "auto"]).optional_value("auto".into())),
        )
        .command(command("two").flag(flag::enumeration("genre", ["jazz"])));
    let cases: &[&[&str]] = &[
        &["demo", "one", "--g", "b"],
        &["demo", "two", "--g", "j"],
        &["demo", "one", "--format", "j"],
        &["demo", "one", "--form", "j"],
        &["demo", "one", "--col", "al"],
        &["demo", "one", "--", "--g=b"],
    ];
    for shell in [Shell::Bash, Shell::Zsh, Shell::Fish, Shell::PowerShell] {
        let script = generate_with_config(
            app.schema(),
            shell,
            CompletionOptions {
                abbreviate_long_options: true,
                ..Default::default()
            },
        );
        let results = completion_script_results(shell, cases, script);
        assert_eq!(results[0], ["bash"], "{shell:?}");
        assert_eq!(results[1], ["jazz"], "{shell:?}");
        assert_eq!(results[2], ["json"], "{shell:?}");
        assert!(
            !results[3].iter().any(|s| s == "json"),
            "{shell:?}: {:?}",
            results[3]
        );
        assert!(
            !results[4].iter().any(|s| s == "always"),
            "{shell:?}: {:?}",
            results[4]
        );
        assert!(
            !results[5].iter().any(|s| s == "--g=bash"),
            "{shell:?}: {:?}",
            results[5]
        );
    }
}

#[test]
#[cfg(feature = "shell-tests")]
fn standalone_completions_preserve_shared_globals_at_root_and_descendants() {
    use fujo_core::command::{CommandSchema, ProgramSchema};

    // Exercise the standalone generator used by external parsers, without
    // using Cli to resolve the declarations or a dynamic completion callback.
    let global = flag::enumeration("globalMode", ["shared"]).into_schema();
    let propagated = flag::enumeration("parentMode", ["propagated"])
        .propagate()
        .into_schema();
    let program = ProgramSchema::new("demo")
        .flag(global.clone())
        .default(CommandSchema::new("default").flag(global.clone()))
        .command(
            CommandSchema::new("group")
                .flag(global.clone())
                .flag(propagated.clone())
                .flag(flag::boolean("localOnly").into_schema())
                .command(
                    CommandSchema::new("middle")
                        .flag(global.clone())
                        .flag(propagated)
                        .command(CommandSchema::new("leaf")),
                ),
        );
    program.validate().unwrap();

    let cases: &[&[&str]] = &[
        &["demo", "--global-m"],
        &["demo", "--global-mode", "s"],
        &["demo", "group", "middle", "leaf", "--global-m"],
        &["demo", "group", "middle", "leaf", "--global-mode", "s"],
        &["demo", "group", "middle", "leaf", "--parent-m"],
        &["demo", "group", "middle", "leaf", "--parent-mode", "p"],
        &["demo", "group", "middle", "leaf", "--local-o"],
    ];
    let expected = [
        list(&["--global-mode"]),
        list(&["shared"]),
        list(&["--global-mode"]),
        list(&["shared"]),
        list(&["--parent-mode"]),
        list(&["propagated"]),
    ];
    for shell in [Shell::Bash, Shell::Zsh, Shell::Fish, Shell::PowerShell] {
        let actual =
            completion_script_results(shell, cases, fujo_complete::generate(&program, shell));
        assert_eq!(&actual[..expected.len()], &expected, "{shell:?}");
        let local = &actual[expected.len()];
        assert!(
            local.is_empty() || (shell == Shell::PowerShell && local == &["--local-o"]),
            "{shell:?}: {local:?}"
        );
    }
}

// --- Dynamic completion

fn request(mode: &[&str], words: &[&str]) -> Vec<std::ffi::OsString> {
    mode.iter()
        .chain(&["--"])
        .chain(words)
        .map(Into::into)
        .collect()
}
fn ask(app: &fujo::Cli, mode: &[&str], words: &[&str]) -> (i32, Vec<String>) {
    let reply = app.complete(
        &request(mode, words),
        Default::default(),
        &Default::default(),
    );
    (reply.exit_code, reply.candidates)
}
fn list(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_owned()).collect()
}

#[test]
fn the_complete_protocol_answers_values_and_leaves_the_rest_to_scripts() {
    let app = repo::app();
    assert_eq!(
        ask(&app, &[], &["switch", ""]),
        (0, list(&["main", "next", "release/1.0"]))
    );
    assert_eq!(ask(&app, &[], &["switch", "ne"]), (0, list(&["next"])));
    // The callback reads the completing shell's environment.
    let env = [(
        "REPO_BRANCHES".to_owned(),
        "topic/a topic/b main".to_owned(),
    )]
    .into();
    let reply = app.complete(
        &request(&[], &["switch", "-c", "topic"]),
        Default::default(),
        &env,
    );
    assert_eq!(reply.candidates, ["topic/a", "topic/b"]);
    // Exit code 1 hands a word without a callback back to the static script.
    assert_eq!(ask(&app, &[], &["switch", "--remote", ""]), (1, vec![]));
    assert_eq!(ask(&app, &[], &["sw"]), (1, vec![]));
    assert_eq!(ask(&app, &[], &["log", "--since", ""]), (1, vec![]));
    assert_eq!(ask(&app, &[], &["switch", "--cr"]), (1, vec![]));
    assert_eq!(ask(&app, &[], &[]), (1, vec![]));
    // Nothing is offered once the positional is filled or after a bad word.
    assert_eq!(ask(&app, &[], &["switch", "main", ""]), (1, vec![]));
    assert_eq!(ask(&app, &[], &["switch", "--bogus", ""]), (1, vec![]));
    // After `--` a word is always the argument.
    assert_eq!(ask(&app, &[], &["switch", "--", "m"]), (0, list(&["main"])));
}

#[test]
fn constraints_do_not_treat_missing_or_off_inputs_as_known_active() {
    use fujo::command::Constraint;
    use fujo::schema::DuplicatePolicy;
    let left = flag::string("left").env("LEFT");
    let cache = flag::boolean("cache")
        .alias("c")
        .separate_value()
        .duplicate(DuplicatePolicy::First);
    let loud = flag::boolean("loud");
    let app = cli("demo").completions().command(
        command("run")
            .flag(left.clone())
            .flag(cache.clone())
            .flag(loud.clone())
            .constrain(Constraint::exactly_one((&left, &cache, &loud))),
    );
    let blocked = |words: &[&str]| ask(&app, &["--blocked-flags"], words);
    assert_eq!(blocked(&["run"]), (0, vec![])); // LEFT may come from env, but unknown.
    assert_eq!(blocked(&["run", "--left"]), (0, vec![])); // Missing operand.
    assert_eq!(
        blocked(&["run", "--left", "value"]),
        (0, list(&["cache", "loud"]))
    );
    assert_eq!(
        blocked(&["run", "--cache", "false", "--cache"]),
        (0, vec![])
    );
    assert_eq!(blocked(&["run", "-c"]), (0, list(&["left", "loud"])));
}

#[test]
fn accumulating_collection_constraints_keep_known_activity_across_stdin() {
    use fujo::command::Constraint;
    let items = flag::array("items", fujo::value::string()).stdin();
    let other = flag::boolean("other");
    let app = cli("demo").completions().command(
        command("run")
            .flag(items.clone())
            .flag(other.clone())
            .constrain(Constraint::conflicts(&items, &other)),
    );
    let blocked = |words: &[&str]| ask(&app, &["--blocked-flags"], words);
    assert_eq!(blocked(&["run", "--items", "-"]), (0, vec![]));
    for words in [
        ["run", "--items", "foo", "--items", "-"],
        ["run", "--items", "-", "--items", "foo"],
    ] {
        assert_eq!(blocked(&words), (0, list(&["other"])), "{words:?}");
    }
}

#[test]
fn variadic_collection_constraints_consider_all_operands_in_one_occurrence() {
    use fujo::command::Constraint;
    let items = flag::array("items", fujo::value::string())
        .stdin()
        .variadic();
    let other = flag::boolean("other");
    let app = cli("demo").completions().command(
        command("run")
            .flag(items.clone())
            .flag(other.clone())
            .constrain(Constraint::conflicts(&items, &other)),
    );
    let blocked = |words: &[&str]| ask(&app, &["--blocked-flags"], words);
    for words in [
        &["run", "--items=-", "foo"][..],
        &["run", "--items=foo", "-"],
        &["run", "--items", "-", "foo"],
        &["run", "--items", "foo", "-"],
        &["run", "--items=-", "-", "foo"],
    ] {
        assert_eq!(blocked(words), (0, list(&["other"])), "{words:?}");
    }
    for words in [
        &["run", "--items"][..],
        &["run", "--items=-"],
        &["run", "--items=-", "-"],
        &["run", "--items", "-", "-"],
    ] {
        assert_eq!(blocked(words), (0, vec![]), "{words:?}");
    }
}

#[test]
fn the_complete_protocol_drops_flags_a_constraint_rules_out() {
    let app = repo::app();
    let (code, flags) = ask(&app, &[], &["switch", "--create", "-"]);
    assert_eq!(code, 0);
    assert!(flags.contains(&"--remote".to_owned()), "{flags:?}");
    assert!(flags.contains(&"--create".to_owned()), "{flags:?}");
    assert!(flags.contains(&"--help".to_owned()), "{flags:?}");
    assert!(!flags.contains(&"--detach".to_owned()), "{flags:?}");
    assert_eq!(
        ask(&app, &["--blocked-flags"], &["switch", "-c"]),
        (0, list(&["detach"]))
    );
    assert_eq!(
        ask(&app, &["--blocked-flags"], &["switch", "--detach", "main"]),
        (0, list(&["create"]))
    );
    assert_eq!(ask(&app, &["--blocked-flags"], &["switch"]), (0, vec![]));
    // A flag switched off again blocks nothing, and `requires` never does.
    assert_eq!(
        ask(&app, &["--blocked-flags"], &["switch", "--create=false"]),
        (0, vec![])
    );
    assert_eq!(
        ask(&app, &["--blocked-flags"], &["log", "--until", "x"]),
        (0, vec![])
    );
    // Without a rule in play the static script lists the flags.
    assert_eq!(ask(&app, &[], &["switch", "-"]), (1, vec![]));
    // Values come without the flag prefix when a shell asks for that.
    let branch = flag::string("branch").complete(|_| Ok(vec!["main".into(), "next".into()]));
    let inline = cli("demo")
        .completions()
        .command(command("push").flag(branch));
    assert_eq!(
        ask(&inline, &[], &["push", "--branch=m"]),
        (0, list(&["--branch=main"]))
    );
    assert_eq!(
        ask(&inline, &["--value-only"], &["push", "--branch=m"]),
        (0, list(&["main"]))
    );
}

#[test]
fn the_complete_command_prints_candidates_and_reports_fallback() {
    let app = repo::app();
    let run = |argv: &[&str]| app.execute(argv.iter().copied(), fujo::RunOptions::default());
    let result = run(&["__complete", "--", "switch", "re"]);
    assert_eq!(
        (result.exit_code, result.stdout.as_str()),
        (0, "release/1.0\n")
    );
    assert_eq!(result.stderr, "");
    let result = run(&["__complete", "--", "switch", "--remote", ""]);
    assert_eq!((result.exit_code, result.stdout.as_str()), (1, ""));
    assert_eq!(result.stderr, "");
    // Without completions the word is an ordinary argument.
    let plain = cli("demo").command(command("run"));
    let result = plain.execute(["__complete", "--", "run"], fujo::RunOptions::default());
    assert_eq!(result.error.unwrap().code, "UNKNOWN_COMMAND");
}

#[test]
fn scripts_ask_the_program_only_when_completions_are_dynamic() {
    for shell in [Shell::Bash, Shell::Zsh, Shell::Fish, Shell::PowerShell] {
        assert!(
            !generate(app().schema(), shell).contains("__complete"),
            "{shell:?}"
        );
        let script = generate(repo::app().schema(), shell);
        assert!(script.contains("__complete"), "{shell:?}");
        // Static suggestions are part of the script itself.
        assert!(
            script.contains("origin") && script.contains("upstream"),
            "{shell:?}"
        );
    }
}

#[test]
fn scripts_omit_stdin_only_inputs_and_terminal_styling() {
    let body = flag::string("body").stdin_with(fujo::schema::StdinBinding::stdin_only());
    let note = fujo::arg::enumeration("note", ["never-offered"])
        .optional()
        .stdin_with(fujo::schema::StdinBinding::stdin_only());
    let app = cli("demo").completions().command(
        command("add")
            .describe(
                "\x1b[1mAdd\x1b[0m a \x1b]8;;https://example.com\x1b\\note\x1b]8;;\x1b\\\nnow",
            )
            .flag(body)
            .flag(flag::boolean("force").describe("\x1b[31mOverwrite\x1b[39m"))
            .arg(note)
            .arg(fujo::arg::enumeration("kind", ["text", "link"])),
    );
    for shell in [Shell::Bash, Shell::Zsh, Shell::Fish, Shell::PowerShell] {
        let script = generate(app.schema(), shell);
        assert!(!script.contains("body"), "{shell:?}");
        assert!(!script.contains("never-offered"), "{shell:?}");
        assert!(!script.contains('\x1b'), "{shell:?}");
        if shell != Shell::Bash {
            assert!(script.contains("Add a note now"), "{shell:?}: {script}");
            assert!(script.contains("Overwrite"), "{shell:?}");
        }
    }
}

#[test]
fn scripts_list_the_configured_version_alias_and_no_config_flag() {
    let app = cli("demo")
        .version("1.0.0")
        .version_alias('v')
        .config(fujo::config::ConfigSettings::new("demo").no_config_flag())
        .command(command("run"));
    for shell in [Shell::Bash, Shell::Zsh, Shell::Fish, Shell::PowerShell] {
        let script = generate(app.schema(), shell);
        assert!(script.contains("no-config"), "{shell:?}");
        assert!(
            !script.contains("'-V'") && !script.contains("-s 'V'"),
            "{shell:?}"
        );
    }
}

/// Install a program that answers `__complete` from the application itself.
/// It records the requests it answered in `<program>.matched` and any request
/// the cases did not predict in `<program>.missed`.
#[cfg(feature = "shell-tests")]
fn install(app: &fujo::Cli, dir: &std::path::Path, cases: &[&[&str]]) {
    let quote = |value: &str| format!("'{}'", value.replace('\'', "'\\''"));
    let mut table = std::collections::BTreeMap::new();
    for words in cases {
        let (line, before) = (&words[1..], &words[1..words.len() - 1]);
        for (mode, words) in [
            (&[][..], line),
            (&["--value-only"], line),
            (&["--blocked-flags"], before),
        ] {
            let key: Vec<_> = mode.iter().chain(&["--"]).chain(words).copied().collect();
            table.insert(key.join("\x1f"), ask(app, mode, words));
        }
    }
    let mut stub = String::from(
        "#!/bin/sh\n[ \"$1\" = __complete ] || exit 64\nshift\nIFS=$(printf '\\037')\nkey=\"$*\"\ncase \"$key\" in\n",
    );
    for (key, (code, candidates)) in table {
        stub.push_str(&format!(
            "  {}) printf '%s\\n' \"$key\" | tr '\\037' ' ' >> \"$0.matched\"; ",
            quote(&key)
        ));
        if !candidates.is_empty() {
            let lines: Vec<_> = candidates.iter().map(|value| quote(value)).collect();
            stub.push_str(&format!("printf '%s\\n' {}; ", lines.join(" ")));
        }
        stub.push_str(&format!("exit {code} ;;\n"));
    }
    stub.push_str(
        "  *) printf '%s\\n' \"$key\" | tr '\\037' ' ' >> \"$0.missed\"; exit 1 ;;\nesac\n",
    );
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let program = bin.join(app.schema().name.as_str());
    std::fs::write(&program, stub).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

#[cfg(feature = "shell-tests")]
fn dynamic_results(shell: Shell, cases: &[&[&str]]) -> Vec<Vec<String>> {
    let app = repo::app();
    let dir = workspace();
    install(&app, dir.path(), cases);
    let results = script_results_in(dir.path(), shell, cases, generate(app.schema(), shell));
    let missed = std::fs::read_to_string(dir.path().join("bin/repo.missed")).unwrap_or_default();
    assert_eq!(
        missed, "",
        "{shell:?} sent requests the cases do not explain"
    );
    results
}

#[test]
#[cfg(feature = "shell-tests")]
fn fish_completes_dynamic_short_values() {
    let app = cli("demo").completions().command(
        command("run")
            .flag(flag::boolean("verbose").alias("v"))
            .flag(
                flag::string("color")
                    .alias("c")
                    .suggestions(["never"])
                    .complete(fixed(&["always", "auto"])),
            ),
    );
    let cases: &[&[&str]] = &[
        &["demo", "run", "-cal"],
        &["demo", "run", "-c=al"],
        &["demo", "run", "-vc=al"],
        &["demo", "run", "-c="],
        &["demo", "run", "-c", "al"],
        &["demo", "run", "--color=al"],
        &["demo", "run", "-c=ne"],
    ];
    // Missing callback falls back to static choices, a successful empty reply does not.
    assert_eq!(
        completion_results(&app, Shell::Fish, &[&["demo", "run", "-c=ne"]]),
        [vec!["-c=never"]]
    );
    let dir = workspace();
    install(&app, dir.path(), cases);
    let results = script_results_in(
        dir.path(),
        Shell::Fish,
        cases,
        generate(app.schema(), Shell::Fish),
    );
    assert_eq!(
        results,
        [
            vec!["-calways"],
            vec!["-c=always"],
            vec!["-vc=always"],
            vec!["-c=always", "-c=auto"],
            vec!["always"],
            vec!["--color=always"],
            vec![],
        ]
    );
}

#[test]
#[cfg(feature = "shell-tests")]
fn every_shell_completes_dynamic_and_suggested_values() {
    let cases: &[&[&str]] = &[
        &["repo", "switch", "ma"],
        &["repo", "switch", "-c", "rel"],
        &["repo", "switch", "--remote", "up"],
        &["repo", "switch", "--remote=or"],
        &["repo", "sw"],
        &["repo", "switch", "--det"],
        &["repo", "switch", "main", "ne"],
        &["repo", "log", "--no-c"],
    ];
    let expected = [
        "main",
        "release/1.0",
        "upstream",
        "--remote=origin",
        "switch",
        "--detach",
        "",
        "",
    ];
    for shell in [Shell::Bash, Shell::Zsh, Shell::Fish, Shell::PowerShell] {
        let results = dynamic_results(shell, cases);
        for ((case, actual), expected) in cases.iter().zip(results).zip(expected) {
            if expected.is_empty() {
                assert!(
                    actual.is_empty()
                        || (shell == Shell::PowerShell
                            && actual == [case.last().unwrap().to_string()]),
                    "{shell:?} {case:?}: {actual:?}"
                );
            } else {
                assert_eq!(actual, [expected], "{shell:?} {case:?}");
            }
        }
    }
}

#[test]
#[cfg(feature = "shell-tests")]
fn shells_list_every_dynamic_candidate_and_hide_conflicting_flags() {
    for shell in [Shell::Bash, Shell::Fish, Shell::PowerShell] {
        let results = dynamic_results(
            shell,
            &[
                &["repo", "switch", ""],
                &["repo", "switch", "--create", "--"],
                &["repo", "switch", "--"],
            ],
        );
        for branch in ["main", "next", "release/1.0"] {
            assert!(
                results[0].contains(&branch.to_owned()),
                "{shell:?}: {:?}",
                results[0]
            );
        }
        assert!(
            results[1].contains(&"--remote".to_owned()),
            "{shell:?}: {:?}",
            results[1]
        );
        assert!(
            !results[1].contains(&"--detach".to_owned()),
            "{shell:?}: {:?}",
            results[1]
        );
        assert!(
            results[2].contains(&"--detach".to_owned()),
            "{shell:?}: {:?}",
            results[2]
        );
    }
}

#[cfg(feature = "shell-tests")]
fn spread_app() -> fujo::Cli {
    use fujo::{arg, value};
    cli("demo").command(
        command("build")
            .flag(
                flag::array("target", value::enumeration(["linux", "macos", "windows"])).variadic(),
            )
            .flag(flag::boolean("cache").separate_value())
            .flag(flag::boolean("verbose").alias("v"))
            .arg(arg::enumeration("profile", ["debug", "release"]))
            .arg(arg::enumeration("mode", ["fast", "slow"])),
    )
}

#[test]
#[cfg(feature = "shell-tests")]
fn scripts_follow_variadic_flags_and_separate_boolean_values() {
    let cases: &[&[&str]] = &[
        // Every word after a variadic flag is another of its values.
        &["demo", "build", "--target", "li"],
        &["demo", "build", "--target", "linux", "ma"],
        &["demo", "build", "--target", "linux", "macos", "wi"],
        &["demo", "build", "--target=linux", "ma"],
        &["demo", "build", "--target", "linux", "de"],
        // The next flag or `--` ends them.
        &["demo", "build", "--target", "linux", "-v", "de"],
        &["demo", "build", "--target", "linux", "--", "re"],
        &["demo", "build", "--target", "linux", "--ver"],
        // A boolean literal after the flag is its value, and any other word is not.
        &["demo", "build", "--cache", "false", "de"],
        &["demo", "build", "--cache", "false", "debug", "fa"],
        &["demo", "build", "--cache", "de"],
        &["demo", "build", "--cache", "debug", "sl"],
        // A flag without the option leaves the literal to the arguments.
        &["demo", "build", "-v", "true", "fa"],
    ];
    let expected = [
        "linux",
        "macos",
        "windows",
        "macos",
        "",
        "debug",
        "release",
        "--verbose",
        "debug",
        "fast",
        "debug",
        "slow",
        "fast",
    ];
    for shell in [Shell::Bash, Shell::Zsh, Shell::Fish, Shell::PowerShell] {
        let results = completion_results(&spread_app(), shell, cases);
        for ((case, actual), expected) in cases.iter().zip(results).zip(expected) {
            if expected.is_empty() {
                assert!(
                    actual.is_empty()
                        || (shell == Shell::PowerShell
                            && actual == [case.last().unwrap().to_string()]),
                    "{shell:?} {case:?}: {actual:?}"
                );
            } else {
                assert_eq!(actual, [expected], "{shell:?} {case:?}");
            }
        }
    }
}

fn fixed(
    values: &'static [&'static str],
) -> impl Fn(&fujo::schema::CompletionRequest<'_>) -> fujo::Result<Vec<String>> + Clone {
    move |_| Ok(list(values))
}

#[test]
fn the_short_form_of_a_variadic_flag_takes_one_completed_value() {
    use fujo::{arg, value};
    let include = flag::array("include", value::string())
        .alias("i")
        .variadic()
        .complete(fixed(&["src", "tests"]));
    let profile = arg::string("profile").complete(fixed(&["debug", "release"]));
    let app = cli("demo")
        .completions()
        .command(command("build").flag(include).arg(profile));
    let paths = (0, list(&["src", "tests"]));
    let profiles = (0, list(&["debug", "release"]));
    // The long form keeps taking values, as the parser does.
    assert_eq!(ask(&app, &[], &["build", "--include", ""]), paths);
    assert_eq!(ask(&app, &[], &["build", "--include", "src", ""]), paths);
    assert_eq!(ask(&app, &[], &["build", "--include=src", ""]), paths);
    // The short form takes one value, so the next word is the argument.
    assert_eq!(ask(&app, &[], &["build", "-i", ""]), paths);
    assert_eq!(ask(&app, &[], &["build", "-i", "src", ""]), profiles);
    assert_eq!(ask(&app, &[], &["build", "-isrc", ""]), profiles);
    assert_eq!(ask(&app, &[], &["build", "-i=s"]), (0, list(&["-i=src"])));
    assert_eq!(ask(&app, &[], &["build", "-i=", ""]), profiles);
    // A dash-prefixed word is never the short form's value.
    assert_eq!(ask(&app, &[], &["build", "-i", "--x"]), (1, vec![]));
}

#[test]
fn a_declared_flag_with_a_released_builtin_spelling_keeps_its_arity() {
    use fujo::arg;
    let topic = || arg::string("topic").complete(fixed(&["main", "manual"]));
    let topics = (0, list(&["main", "manual"]));
    let app = cli("demo")
        .builtins(fujo::Builtins::none())
        .completions()
        .command(
            command("run")
                .flag(flag::string("help").alias("h"))
                .flag(flag::string("version"))
                .flag(flag::string("explain"))
                .arg(topic()),
        );
    // Each flag takes the next word, which leaves the argument to complete.
    for flag in ["--help", "-h", "--version", "--explain"] {
        assert_eq!(
            ask(&app, &[], &["run", flag, "topic", "ma"]),
            topics,
            "{flag}"
        );
        assert_eq!(
            ask(&app, &[], &["run", flag, "topic", "x", ""]),
            (1, vec![]),
            "{flag}"
        );
    }
    assert_eq!(ask(&app, &[], &["run", "--help=topic", "ma"]), topics);
    // Built-ins the program keeps are still skipped without a value.
    let app = cli("demo")
        .version("1.0.0")
        .version_alias('v')
        .builtins(fujo::Builtins {
            explain: true,
            ..Default::default()
        })
        .completions()
        .command(command("run").arg(topic()));
    for flag in ["--help", "-h", "--help=all", "--version", "-v", "--explain"] {
        assert_eq!(ask(&app, &[], &["run", flag, "ma"]), topics, "{flag}");
    }
    // A spelling nothing owns does not parse, so the script answers.
    let app = cli("demo")
        .builtins(fujo::Builtins::none())
        .completions()
        .command(command("run").arg(topic()));
    for flag in ["--help", "-h", "--version", "--explain"] {
        assert_eq!(ask(&app, &[], &["run", flag, "ma"]), (1, vec![]), "{flag}");
    }
}

#[test]
fn a_variadic_flag_claims_a_dash_prefixed_word_only_as_its_first_value() {
    use fujo::value;
    let candidates = &["--", "--quiet", "--unknown", "-", "plain"];
    let items = flag::array("items", fujo::value::string())
        .variadic()
        .allow_hyphen_values()
        .complete(fixed(candidates));
    let list_flag = flag::array("list", value::string())
        .variadic()
        .complete(fixed(candidates));
    let token = flag::string("token")
        .allow_hyphen_values()
        .complete(fixed(candidates));
    let label = flag::string("label").complete(fixed(candidates));
    let app = cli("demo").completions().command(
        command("take")
            .flag(items)
            .flag(list_flag)
            .flag(token)
            .flag(label)
            .flag(flag::boolean("verbose").alias("v")),
    );
    let ask = |words: &[&str]| ask(&app, &[], &[&["take"], words].concat());
    let dashed = (0, list(&["--quiet", "--unknown", "-", "plain"]));
    let fallback = (1, vec![]);
    // A candidate is kept only where the parser would take it as a value.
    assert_eq!(ask(&["--items", ""]), dashed);
    assert_eq!(ask(&["--items", "first", "-"]), (0, list(&["-"])));
    assert_eq!(ask(&["--items=first", "-"]), (0, list(&["-"])));
    assert_eq!(ask(&["--token", ""]), dashed);
    assert_eq!(ask(&["--label", ""]), (0, list(&["-", "plain"])));
    assert_eq!(
        ask(&["--items=--"]),
        (
            0,
            list(&["--items=--", "--items=--quiet", "--items=--unknown"])
        )
    );
    // Only a first value may start with a dash, so the script completes the
    // flag name after one. A standalone `--` is always the separator.
    assert_eq!(ask(&["--items", "--un"]), (0, list(&["--unknown"])));
    for words in [
        &["--items", "first", "--un"][..],
        &["--items=first", "--un"],
        &["--items", "first", "-v"],
        &["--items", "--"],
        &["--token", "--"],
    ] {
        assert_eq!(ask(words), fallback, "{words:?}");
    }
    // Without the option a first value still may, unless it spells a flag.
    assert_eq!(ask(&["--list", "--un"]), (0, list(&["--unknown"])));
    for words in [
        &["--list", "-v"][..],
        &["--list", "--"],
        &["--list", "first", "--un"],
    ] {
        assert_eq!(ask(words), fallback, "{words:?}");
    }
}

#[test]
fn a_lone_dash_is_a_value_prefix_only_where_a_value_is_due() {
    let values = &["-", "main"];
    let app = cli("demo").completions().command(
        command("push")
            .flag(flag::string("branch").complete(fixed(values)))
            .arg(fujo::arg::string("remote").complete(fixed(values))),
    );
    // Where an argument could go, the dash starts a flag name.
    assert_eq!(ask(&app, &[], &["push", "-"]), (1, vec![]));
    // A flag waiting for its value takes the dash, and so does an argument
    // after the separator.
    assert_eq!(
        ask(&app, &[], &["push", "--branch", "-"]),
        (0, list(&["-"]))
    );
    assert_eq!(ask(&app, &[], &["push", "--", "-"]), (0, list(&["-"])));
}

#[test]
fn a_blocked_flags_request_reads_every_word_as_typed() {
    let app = repo::app();
    assert_eq!(
        ask(&app, &["--blocked-flags"], &["switch", "--create"]),
        (0, list(&["detach"]))
    );
    // There is no cursor word, so an unfinished one does not parse.
    assert_eq!(
        ask(&app, &["--blocked-flags"], &["switch", "--create", "--det"]),
        (0, vec![])
    );
    // An ordinary request takes its last word as the cursor.
    let (code, flags) = ask(&app, &[], &["switch", "--create", "--de"]);
    assert_eq!((code, flags.contains(&"--detach".to_owned())), (0, false));
}

fn suggested_collections_app() -> fujo::Cli {
    use fujo::{arg, value};
    cli("demo").command(
        command("fetch")
            .flag(flag::array("remote", value::string()).suggestions(["origin", "upstream"]))
            .flag(
                flag::array("mirror", value::string())
                    .variadic()
                    .suggestions(["east", "west"]),
            )
            .flag(
                flag::array("tags", value::string())
                    .separator(fujo::delimiter!("::"))
                    .suggestions(["stable", "beta"]),
            )
            .arg(
                arg::string("branch")
                    .suggestions(["main", "next"])
                    .variadic(),
            ),
    )
}

#[test]
fn scripts_keep_the_suggestions_of_collection_inputs() {
    for shell in [Shell::Bash, Shell::Zsh, Shell::Fish, Shell::PowerShell] {
        let script = generate(suggested_collections_app().schema(), shell);
        for value in [
            "origin", "upstream", "east", "west", "stable", "beta", "main", "next",
        ] {
            assert!(script.contains(value), "{shell:?}: {value}");
        }
    }
}

#[test]
#[cfg(feature = "shell-tests")]
fn every_shell_completes_the_suggestions_of_collection_inputs() {
    let cases: &[&[&str]] = &[
        &["demo", "fetch", "--remote", "or"],
        &["demo", "fetch", "--remote=up"],
        &["demo", "fetch", "--mirror", "ea"],
        &["demo", "fetch", "--mirror", "east", "we"],
        &["demo", "fetch", "--tags", "stable::be"],
        &["demo", "fetch", "ma"],
        &["demo", "fetch", "main", "ne"],
    ];
    let expected = [
        "origin",
        "--remote=upstream",
        "east",
        "west",
        "stable::beta",
        "main",
        "next",
    ];
    for shell in [Shell::Bash, Shell::Zsh, Shell::Fish, Shell::PowerShell] {
        let results = completion_results(&suggested_collections_app(), shell, cases);
        for ((case, actual), expected) in cases.iter().zip(results).zip(expected) {
            assert_eq!(actual, [expected], "{shell:?} {case:?}");
        }
    }
}

#[test]
#[cfg(feature = "shell-tests")]
fn later_values_of_a_variadic_flag_keep_their_earlier_elements() {
    use fujo::value;
    let app = cli("demo").command(
        command("build")
            .flag(
                flag::array("target", value::enumeration(["linux", "macos", "windows"]))
                    .variadic()
                    .separator(fujo::delimiter!("::")),
            )
            .flag(
                flag::array("paths", value::path())
                    .variadic()
                    .separator(fujo::delimiter!("::")),
            ),
    );
    let cases: &[&[&str]] = &[
        &["demo", "build", "--target", "linux::ma"],
        &["demo", "build", "--target", "linux", "ma"],
        &["demo", "build", "--target", "linux", "linux::ma"],
        &["demo", "build", "--target", "linux", "linux::macos::wi"],
        &["demo", "build", "--paths", "old", "in"],
        &["demo", "build", "--paths", "old", "old::in"],
    ];
    let expected = [
        "linux::macos",
        "macos",
        "linux::macos",
        "linux::macos::windows",
        "input.txt",
        "old::input.txt",
    ];
    for shell in [Shell::Bash, Shell::Zsh, Shell::Fish, Shell::PowerShell] {
        let results = completion_results(&app, shell, cases);
        for ((case, actual), expected) in cases.iter().zip(results).zip(expected) {
            assert_eq!(actual, [expected], "{shell:?} {case:?}");
        }
    }
}

/// Inputs that declare both a completer and values a script can hold.
fn fallback_app() -> fujo::Cli {
    use fujo::arg;
    let dynamic = || fixed(&["dynamic"]);
    cli("fallbackdemo").completions().command(
        command("push")
            .flag(
                flag::string("branch")
                    .suggestions(["main", "next"])
                    .complete(dynamic()),
            )
            .flag(flag::enumeration("speed", ["fast", "slow"]).complete(dynamic()))
            .flag(flag::path("file").complete(dynamic()))
            .arg(
                arg::string("remote")
                    .suggestions(["origin", "upstream"])
                    .complete(dynamic()),
            ),
    )
}

#[test]
fn scripts_keep_static_values_beside_a_completer() {
    for shell in [Shell::Bash, Shell::Zsh, Shell::Fish, Shell::PowerShell] {
        let script = generate(fallback_app().schema(), shell);
        assert!(script.contains("__complete"), "{shell:?}");
        for value in ["main", "next", "fast", "slow", "origin", "upstream"] {
            assert!(script.contains(value), "{shell:?}: {value}");
        }
    }
}

#[test]
#[cfg(feature = "shell-tests")]
fn static_values_answer_when_the_program_does_not() {
    let app = fallback_app();
    let cases: &[&[&str]] = &[
        &["fallbackdemo", "push", "--branch", "ma"],
        &["fallbackdemo", "push", "--branch=ne"],
        &["fallbackdemo", "push", "--speed", "sl"],
        &["fallbackdemo", "push", "--file", "in"],
        &["fallbackdemo", "push", "or"],
        &["fallbackdemo", "push", "--branch", "main", "up"],
    ];
    let expected = [
        "main",
        "--branch=next",
        "slow",
        "input.txt",
        "origin",
        "upstream",
    ];
    // The words that do not parse make the program answer status 1.
    let declined: &[&[&str]] = &[
        &["fallbackdemo", "push", "--bogus", "--branch", "ma"],
        &["fallbackdemo", "push", "--bogus", "--branch=ne"],
        &["fallbackdemo", "push", "--bogus", "--speed", "sl"],
        &["fallbackdemo", "push", "--bogus", "--file", "in"],
        &["fallbackdemo", "push", "--bogus", "or"],
        &["fallbackdemo", "push", "--bogus", "--branch", "main", "up"],
    ];
    for case in declined {
        for mode in [&[][..], &["--value-only"]] {
            assert_eq!(ask(&app, mode, &case[1..]), (1, vec![]), "{case:?}");
        }
    }
    for shell in [Shell::Bash, Shell::Zsh, Shell::Fish, Shell::PowerShell] {
        // No program is installed, so every request fails.
        let missing = completion_results(&app, shell, cases);
        let dir = workspace();
        install(&app, dir.path(), declined);
        let refused = script_results_in(dir.path(), shell, declined, generate(app.schema(), shell));
        // A request the stub does not know also exits 1, and so would a
        // script that never asked. Neither may stand in for the decline.
        let log = |name: &str| {
            std::fs::read_to_string(dir.path().join(format!("bin/fallbackdemo.{name}")))
                .unwrap_or_default()
        };
        assert_eq!(
            log("missed"),
            "",
            "{shell:?} sent requests the cases do not explain"
        );
        let matched = log("matched");
        for case in declined {
            let words = case[1..].join(" ");
            let asked = [format!("-- {words}"), format!("--value-only -- {words}")];
            assert!(
                matched
                    .lines()
                    .any(|line| asked.iter().any(|request| request == line)),
                "{shell:?} never asked the program about {case:?}: {matched}"
            );
        }
        for (results, cases) in [(missing, cases), (refused, declined)] {
            for ((case, actual), expected) in cases.iter().zip(results).zip(expected) {
                assert_eq!(actual, [expected], "{shell:?} {case:?}");
            }
        }
    }
}

#[test]
#[cfg(feature = "shell-tests")]
fn an_answer_from_the_program_is_final_even_when_empty() {
    let app = fallback_app();
    let cases: &[&[&str]] = &[
        &["fallbackdemo", "push", "--branch", "dy"],
        &["fallbackdemo", "push", "--branch", "ma"],
        &["fallbackdemo", "push", "--branch=ne"],
        &["fallbackdemo", "push", "--speed", "sl"],
        &["fallbackdemo", "push", "--file", "in"],
        &["fallbackdemo", "push", "or"],
    ];
    let expected = ["dynamic", "", "", "", "", ""];
    for shell in [Shell::Bash, Shell::Zsh, Shell::Fish, Shell::PowerShell] {
        let dir = workspace();
        install(&app, dir.path(), cases);
        let results = script_results_in(dir.path(), shell, cases, generate(app.schema(), shell));
        let missed = dir.path().join("bin/fallbackdemo.missed");
        assert_eq!(
            std::fs::read_to_string(missed).unwrap_or_default(),
            "",
            "{shell:?} sent requests the cases do not explain"
        );
        for ((case, actual), expected) in cases.iter().zip(results).zip(expected) {
            if expected.is_empty() {
                assert!(
                    actual.is_empty()
                        || (shell == Shell::PowerShell
                            && actual == [case.last().unwrap().to_string()]),
                    "{shell:?} {case:?}: {actual:?}"
                );
            } else {
                assert_eq!(actual, [expected], "{shell:?} {case:?}");
            }
        }
    }
}

#[test]
#[cfg(feature = "shell-tests")]
fn powershell_leaves_no_error_behind_when_the_program_is_missing() {
    let script = generate(fallback_app().schema(), Shell::PowerShell);
    let probe = format!(
        "{script}\n$Error.Clear(); $t='fallbackdemo push or'; [System.Management.Automation.CommandCompletion]::CompleteInput($t,$t.Length,$null).CompletionMatches | ForEach-Object CompletionText; \"errors=$($Error.Count)\"\n"
    );
    let output = run_powershell_in(workspace().path(), &probe);
    assert_eq!(output.replace('\r', ""), "origin\nerrors=0\n");
}

#[test]
fn a_variadic_flag_is_not_offered_a_word_the_program_reads_itself() {
    use fujo::RunOptions;
    use fujo::config::ConfigSettings;
    use fujo::value;
    let others = &["--unknown", "--version=1", "-x", "plain"];
    let candidates: &'static [&'static str] = &[
        "--version",
        "-v",
        "--json",
        "--json=false",
        "--quiet",
        "-q",
        "--explain",
        "--completions",
        "--completions=bash",
        "--config",
        "--config=app.json",
        "--no-config",
        "--unknown",
        "--version=1",
        "-x",
        "plain",
    ];
    let take = || {
        command("take")
            .flag(
                flag::array("items", fujo::value::string())
                    .variadic()
                    .complete(fixed(candidates)),
            )
            .flag(
                flag::array("raw", value::string())
                    .variadic()
                    .allow_hyphen_values()
                    .complete(fixed(candidates)),
            )
            .action(|ctx| {
                ctx.out.log("ran");
                Ok(())
            })
    };
    let app = cli("demo")
        .version("1.0.0")
        .version_alias('v')
        .builtins(fujo::Builtins {
            explain: true,
            ..Default::default()
        })
        .config(ConfigSettings::new("demo").no_config_flag())
        .completions()
        .command(take());
    // The run reads each built-in before `--items` could take it.
    assert_eq!(ask(&app, &[], &["take", "--items", ""]), (0, list(others)));
    assert_eq!(
        app.execute(["take", "--items", "--version"], RunOptions::default())
            .stdout,
        "1.0.0\n"
    );
    assert_eq!(
        app.execute(["take", "--items", "--unknown"], RunOptions::default())
            .stdout,
        "ran\n"
    );
    // Written in the flag's own word, or owned by it, the value is the flag's.
    assert_eq!(
        ask(&app, &[], &["take", "--items=--version"]),
        (0, list(&["--items=--version", "--items=--version=1"]))
    );
    assert_eq!(
        ask(&app, &[], &["take", "--raw", ""]),
        (0, list(candidates))
    );
    // A program that keeps none of them leaves every word to the flag.
    let bare = cli("demo")
        .builtins(fujo::Builtins::none())
        .completions()
        .command(take());
    let free: Vec<_> = candidates
        .iter()
        .filter(|value| !value.starts_with("--completions"))
        .copied()
        .collect();
    assert_eq!(ask(&bare, &[], &["take", "--items", ""]), (0, list(&free)));
}

#[test]
fn a_long_run_of_variadic_values_filters_candidates_like_a_short_one() {
    use fujo::value;
    let candidates = &["--", "--unknown", "-", "-x", "plain", "more"];
    let app = cli("demo").completions().command(
        command("take")
            .flag(
                flag::array("items", fujo::value::string())
                    .variadic()
                    .complete(fixed(candidates)),
            )
            .flag(
                flag::array("raw", value::string())
                    .variadic()
                    .allow_hyphen_values()
                    .complete(fixed(candidates)),
            ),
    );
    let later = (0, list(&["-", "plain", "more"]));
    for flag in ["--items", "--raw"] {
        // Only the first value may start with a dash, however many follow.
        let mut words = vec!["take", flag, "--unknown"];
        for length in 1..40 {
            let line = [&words[..], &[""]].concat();
            assert_eq!(ask(&app, &[], &line), later, "{flag} {length}");
            let dashed = [&words[..], &["--un"]].concat();
            assert_eq!(ask(&app, &[], &dashed), (1, vec![]), "{flag} {length}");
            words.push("plain");
        }
        let inline = format!("{flag}=first");
        let line = ["take", inline.as_str(), "second", "third", ""];
        assert_eq!(ask(&app, &[], &line), later, "{flag}");
    }
}

/// Conflicting flags in front of positionals that only the script completes.
fn conflict_positionals_app() -> fujo::Cli {
    use fujo::arg;
    use fujo::command::Constraint;
    let create = flag::boolean("create");
    let detach = flag::boolean("detach").alias("d");
    cli("pickdemo").completions().command(
        command("pick")
            .constrain(Constraint::conflicts(&create, &detach))
            .flag(create)
            .flag(detach)
            .flag(flag::boolean("force"))
            .arg(arg::enumeration("kind", ["alpha", "beta"]))
            .arg(arg::path("file").complete(|_| Err(fujo::CliError::new("FAILED", "Unavailable"))))
            .arg(
                arg::string("remote")
                    .suggestions(["origin", "upstream"])
                    .variadic(),
            ),
    )
}

#[test]
fn a_ruled_out_flag_leaves_the_static_values_of_an_empty_word() {
    let app = conflict_positionals_app();
    // The script completes the word and leaves out the spellings listed.
    for words in [
        &["pick", "--create", ""][..],
        &["pick", "--create", "alpha", ""],
        &["pick", "--create", "alpha", "x", ""],
    ] {
        assert_eq!(
            ask(&app, &[], words),
            (1, list(&["--detach", "-d"])),
            "{words:?}"
        );
    }
    // A flag-shaped word still gets the allowed flags from the program.
    let (code, flags) = ask(&app, &[], &["pick", "--create", "-"]);
    assert_eq!(code, 0);
    assert!(flags.contains(&"--force".to_owned()), "{flags:?}");
    assert!(!flags.contains(&"--detach".to_owned()), "{flags:?}");
    // Without a rule in play the reply names nothing.
    assert_eq!(ask(&app, &[], &["pick", ""]), (1, vec![]));
}

#[test]
#[cfg(feature = "shell-tests")]
fn every_shell_keeps_positional_values_beside_a_ruled_out_flag() {
    let app = conflict_positionals_app();
    let cases: &[&[&str]] = &[
        &["pickdemo", "pick", "--create", ""],
        &["pickdemo", "pick", "--create", "alpha", ""],
        &["pickdemo", "pick", "--create", "alpha", "x", ""],
        &["pickdemo", "pick", ""],
    ];
    let expected: [&[&str]; 4] = [
        &["alpha", "beta"],
        &["input.txt"],
        &["origin", "upstream"],
        &["alpha", "beta"],
    ];
    for shell in [Shell::Bash, Shell::Zsh, Shell::Fish, Shell::PowerShell] {
        let dir = workspace();
        install(&app, dir.path(), cases);
        let script = generate(app.schema(), shell);
        let results = if shell == Shell::Zsh {
            // An empty word has several candidates, so read Zsh's listing.
            let checker = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../scripts/check-completion-zsh.py");
            let input = serde_json::to_string(&(script, cases, true)).unwrap();
            let listings: Vec<String> = serde_json::from_str(&run_in(
                dir.path(),
                "python3",
                &[checker.to_str().unwrap()],
                &input,
            ))
            .unwrap();
            listings
                .iter()
                .map(|listing| {
                    listing
                        .split_whitespace()
                        .map(str::to_owned)
                        .collect::<Vec<_>>()
                })
                .collect()
        } else {
            script_results_in(dir.path(), shell, cases, script)
        };
        let missed = dir.path().join("bin/pickdemo.missed");
        assert_eq!(
            std::fs::read_to_string(missed).unwrap_or_default(),
            "",
            "{shell:?} sent requests the cases do not explain"
        );
        for ((case, actual), expected) in cases.iter().zip(&results).zip(expected) {
            // Zsh's listing wraps its entries in terminal sequences.
            let has = |value: &str| {
                actual
                    .iter()
                    .any(|word| word == value || (shell == Shell::Zsh && word.contains(value)))
            };
            for value in expected {
                assert!(has(value), "{shell:?} {case:?}: {actual:?}");
            }
            if case.contains(&"--create") {
                for flag in ["--detach", "-d"] {
                    assert!(
                        !has(flag) || (shell == Shell::Zsh && flag == "-d"),
                        "{shell:?} {case:?}: {actual:?}"
                    );
                }
            }
        }
    }
}

fn root_flag_app() -> fujo::Cli {
    cli("rootdemo")
        .completions()
        .flag(flag::string("profile").complete(fixed(&["main", "maint", "dev", "prod"])))
        .command(command("run"))
        .command(command("list"))
}

#[test]
fn a_cli_wide_flag_completes_before_a_command_is_named() {
    let app = root_flag_app();
    assert_eq!(
        ask(&app, &[], &["--profile", "ma"]),
        (0, list(&["main", "maint"]))
    );
    assert_eq!(
        ask(&app, &[], &["--profile=ma"]),
        (0, list(&["--profile=main", "--profile=maint"]))
    );
    assert_eq!(
        ask(&app, &["--value-only"], &["--profile=ma"]),
        (0, list(&["main", "maint"]))
    );
    // Once the value is given a command name is due, which the script offers.
    assert_eq!(ask(&app, &[], &["--profile", "dev", "ru"]), (1, vec![]));
    assert_eq!(ask(&app, &[], &["ru"]), (1, vec![]));
    assert_eq!(ask(&app, &[], &["--bogus", "x"]), (1, vec![]));
    assert_eq!(ask(&app, &[], &["bogus", "--profile", "x"]), (1, vec![]));
    // After the command the flag completes as before.
    assert_eq!(
        ask(&app, &[], &["run", "--profile", "d"]),
        (0, list(&["dev"]))
    );
}

#[test]
#[cfg(feature = "shell-tests")]
fn every_shell_completes_a_cli_wide_flag_before_a_command() {
    let app = root_flag_app();
    let cases: &[&[&str]] = &[
        &["rootdemo", "--profile", "pr"],
        &["rootdemo", "--profile=de"],
        &["rootdemo", "--profile", "dev", "ru"],
    ];
    let expected = ["prod", "--profile=dev", "run"];
    for shell in [Shell::Bash, Shell::Zsh, Shell::Fish, Shell::PowerShell] {
        let dir = workspace();
        install(&app, dir.path(), cases);
        let results = script_results_in(dir.path(), shell, cases, generate(app.schema(), shell));
        let missed = dir.path().join("bin/rootdemo.missed");
        assert_eq!(
            std::fs::read_to_string(missed).unwrap_or_default(),
            "",
            "{shell:?} sent requests the cases do not explain"
        );
        for ((case, actual), expected) in cases.iter().zip(results).zip(expected) {
            assert_eq!(actual, [expected], "{shell:?} {case:?}");
        }
    }
}

#[test]
fn a_bare_boolean_that_stands_for_false_rules_nothing_out() {
    use fujo::command::Constraint;
    let quiet = flag::boolean("calm").optional_value(false);
    let loud = flag::boolean("loud");
    let app = cli("optdemo").completions().command(
        command("go")
            .constrain(Constraint::conflicts(&quiet, &loud))
            .flag(quiet)
            .flag(loud),
    );
    // `--calm --loud` runs, so `--loud` stays offered.
    let (code, flags) = ask(&app, &[], &["go", "--calm", "-"]);
    assert!(
        code == 1 || flags.contains(&"--loud".to_owned()),
        "{flags:?}"
    );
    assert_eq!(ask(&app, &[], &["go", "--calm", ""]), (1, vec![]));
    // Spelled out as true, it rules the other flag out.
    assert_eq!(
        ask(&app, &[], &["go", "--calm=true", ""]),
        (1, list(&["--loud"]))
    );
}

#[test]
fn an_output_mode_between_config_and_its_path_keeps_the_command() {
    let app = cli("cfgdemo")
        .config(fujo::config::ConfigSettings::new("cfgdemo"))
        .completions()
        .command(command("run").flag(flag::string("branch").complete(fixed(&["main", "next"]))));
    // The run takes `--json` out first and reads `cfg.toml` as the path.
    assert_eq!(
        ask(
            &app,
            &[],
            &["--config", "--json", "cfg.toml", "run", "--branch", "ma"]
        ),
        (0, list(&["main"]))
    );
}

#[test]
fn a_cli_wide_variadic_flag_is_not_offered_a_flag_of_a_command() {
    let app = cli("rootdemo")
        .completions()
        .flag(
            flag::array("items", fujo::value::string())
                .variadic()
                .complete(fixed(&["--force", "plain"])),
        )
        .command(command("run").flag(flag::boolean("force")));
    // Routing reads `--force` as the command's flag, so it is no value.
    assert_eq!(ask(&app, &[], &["--items", ""]), (0, list(&["plain"])));
}

#[test]
fn a_parsed_flag_that_stands_for_false_still_rules_a_flag_out() {
    use fujo::command::Constraint;
    let cache = flag::parse::<bool>("cache").optional_value(false);
    let loud = flag::boolean("loud");
    let app = cli("optdemo").completions().command(
        command("go")
            .constrain(Constraint::conflicts(&cache, &loud))
            .flag(cache)
            .flag(loud),
    );
    // The run counts any written flag that is not a boolean as supplied.
    assert_eq!(
        ask(&app, &[], &["go", "--cache", ""]),
        (1, list(&["--loud"]))
    );
}

#[cfg(all(feature = "shell-tests", unix))]
#[test]
fn zsh_directory_listings_exclude_ambiguous_file_matches() {
    use fujo::schema::PathChecks;
    let app = cli("demo").default(
        command("run")
            .flag(flag::path("any"))
            .arg(fujo::arg::path("dir").path_checks(PathChecks::directory())),
    );
    let dir = workspace();
    for file in ["only-a", "only-b"] {
        std::fs::write(dir.path().join(file), "").unwrap();
    }
    let checker = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../scripts/check-completion-zsh.py");
    let cases: &[&[&str]] = &[&["demo", "--any", "only-"], &["demo", "only-"]];
    let input = serde_json::to_string(&(generate(app.schema(), Shell::Zsh), cases, true)).unwrap();
    let output = run_in(dir.path(), "python3", &[checker.to_str().unwrap()], &input);
    let [all, directories]: [String; 2] = serde_json::from_str(&output).unwrap();
    for file in ["only-a", "only-b"] {
        assert!(all.contains(file), "{all:?}");
        assert!(!directories.contains(file), "{directories:?}");
    }
}

#[cfg(all(feature = "shell-tests", windows))]
#[test]
fn powershell_directory_completion_excludes_registry_keys() {
    let app = cli("demo").default(
        command("run").flag(flag::path("dir").path_checks(fujo::schema::PathChecks::directory())),
    );
    let mut script = generate(app.schema(), Shell::PowerShell);
    script.push_str(r#"
$prefix = 'HKLM:\SOFT'
$raw = [System.Management.Automation.CompletionCompleters]::CompleteFilename($prefix)
if (-not ($raw | Where-Object { $_.ResultType -eq 'ProviderContainer' -and $_.ListItemText -eq 'SOFTWARE' })) {
  throw 'Expected a registry container in native results'
}
$line = "demo --dir $prefix"
$results = [System.Management.Automation.CommandCompletion]::CompleteInput($line,$line.Length,$null).CompletionMatches
if ($results | Where-Object ResultType -eq 'ProviderContainer') { throw 'Unexpected registry completion' }
"#);
    run_powershell(&script);
}

#[cfg(all(feature = "shell-tests", unix))]
#[test]
fn directory_providers_distinguish_answers_from_fallback() {
    use fujo::schema::PathChecks;
    let directory = |name| flag::path(name).path_checks(PathChecks::directory());
    let app = cli("demo").default(
        command("run")
            .flag(directory("suggest").complete(fixed(&["item-suggested"])))
            .flag(directory("empty").complete(fixed(&[])))
            .flag(directory("decline"))
            .flag(
                directory("error").complete(|_| Err(fujo::CliError::new("FAILED", "Unavailable"))),
            ),
    );
    let cases: &[&[&str]] = &[
        &["demo", "--suggest", "ite"],
        &["demo", "--empty", "ite"],
        &["demo", "--decline", "ite"],
        &["demo", "--error", "ite"],
    ];
    assert_eq!(
        ask(&app, &[], &cases[0][1..]),
        (0, list(&["item-suggested"]))
    );
    assert_eq!(ask(&app, &[], &cases[1][1..]), (0, vec![]));
    for case in &cases[2..] {
        assert_eq!(ask(&app, &[], &case[1..]), (1, vec![]));
    }
    let dir = workspace();
    std::fs::create_dir(dir.path().join("itemdir")).unwrap();
    std::fs::write(dir.path().join("item.txt"), "").unwrap();
    install(&app, dir.path(), cases);
    for shell in [Shell::Bash, Shell::Zsh, Shell::Fish, Shell::PowerShell] {
        let results = script_results_in(dir.path(), shell, cases, generate(app.schema(), shell));
        assert_eq!(results[0], ["item-suggested"], "{shell:?}");
        assert!(
            results[1].is_empty() || (shell == Shell::PowerShell && results[1] == ["ite"]),
            "{shell:?} {results:?}"
        );
        let expected = if matches!(shell, Shell::Zsh | Shell::Fish) {
            "itemdir/"
        } else {
            "itemdir"
        };
        assert_eq!(results[2], [expected], "{shell:?}");
        assert_eq!(results[3], [expected], "{shell:?}");
    }
}

#[test]
#[cfg(feature = "shell-tests")]
fn path_checks_restrict_directories_and_keep_file_navigation() {
    use fujo::schema::PathChecks;
    let app = cli("demo").default(
        command("run")
            .flag(
                flag::path("root")
                    .alias("r")
                    .path_checks(PathChecks::directory()),
            )
            .flag(flag::path("cache").path_checks(PathChecks::directory().create()))
            .flag(flag::path("file").path_checks(PathChecks::file()))
            .flag(flag::path("out").path_checks(PathChecks::file().allow_missing()))
            .flag(flag::path("any"))
            .flag(
                flag::path("dynamic")
                    .path_checks(PathChecks::directory())
                    .complete(fixed(&["other"])),
            )
            .arg(fujo::arg::path("first").path_checks(PathChecks::directory()))
            .arg(
                fujo::arg::path("dirs")
                    .path_checks(PathChecks::directory().allow_missing())
                    .variadic(),
            ),
    );
    let dir = workspace();
    std::fs::create_dir(dir.path().join("item dir")).unwrap();
    std::fs::write(dir.path().join("item.txt"), "").unwrap();
    std::fs::create_dir(dir.path().join("nested")).unwrap();
    std::fs::write(dir.path().join("nested/input.txt"), "").unwrap();
    for shell in [Shell::Bash, Shell::Zsh, Shell::Fish, Shell::PowerShell] {
        let directory = match shell {
            Shell::Bash => "item dir",
            Shell::Zsh => r"item\ dir/",
            Shell::Fish => "item dir/",
            Shell::PowerShell => "'item dir'",
        };
        let nested = match shell {
            Shell::Fish | Shell::Zsh => "nested/",
            _ => "nested",
        };
        let inline = format!("--root={directory}");
        let cases: &[(&[&str], &str)] = &[
            (&["demo", "--root", "ite"], directory),
            (&["demo", "--root=ite"], &inline),
            (&["demo", "-r", "ite"], directory),
            (&["demo", "--cache", "ite"], directory),
            (&["demo", "--cache", "absent"], ""),
            (&["demo", "ite"], directory),
            (&["demo", "nested", "ite"], directory),
            (&["demo", "--dynamic", "ite"], directory),
            (&["demo", "--root", "inp"], ""),
            (&["demo", "inp"], ""),
            (&["demo", "--file", "inp"], "input.txt"),
            (&["demo", "--out", "inp"], "input.txt"),
            (&["demo", "--any", "inp"], "input.txt"),
            (&["demo", "--file", "nes"], nested),
            (&["demo", "--file", "nested/inp"], "nested/input.txt"),
        ];
        let inputs = cases.iter().map(|&(words, _)| words).collect::<Vec<_>>();
        let results = script_results_in(dir.path(), shell, &inputs, generate(app.schema(), shell));
        assert_eq!(results.len(), cases.len(), "{shell:?}");
        assert!(
            !dir.path().join("absent").exists(),
            "{shell:?} created a directory"
        );
        for (&(words, want), actual) in cases.iter().zip(results) {
            if want.is_empty() {
                assert!(
                    actual.is_empty()
                        || (shell == Shell::PowerShell && actual == [*words.last().unwrap()]),
                    "{shell:?} {words:?}: {actual:?}"
                );
            } else {
                assert_eq!(actual, [want], "{shell:?} {words:?}");
            }
        }
    }
}

fn builtin_collision_app() -> fujo::Cli {
    cli("demo")
        .config(fujo::config::ConfigSettings::new("demo").no_config_flag())
        .default(
            command("demo")
                .flag(
                    flag::string("noConfig")
                        .choices(["application"])
                        .complete(|_| Ok(vec!["application".into()])),
                )
                .arg(
                    fujo::arg::string("target")
                        .choices(["fallback"])
                        .complete(|_| Ok(vec!["fallback".into()])),
                ),
        )
}

#[test]
fn dynamic_completion_does_not_assign_builtin_spelling_to_application_flag() {
    let app = builtin_collision_app();
    assert_eq!(
        ask(&app, &[], &["--noConfig", "a"]),
        (0, list(&["application"]))
    );
    assert_eq!(
        ask(&app, &[], &["--no-config", "f"]),
        (0, list(&["fallback"]))
    );
    assert_eq!(ask(&app, &[], &["--no-config=a"]), (1, vec![]));
}

#[test]
#[cfg(feature = "shell-tests")]
fn static_completion_does_not_assign_builtin_spelling_to_application_flag() {
    // No executable is installed in the shell test workspace; the scripts
    // must use their own static rules, not the dynamic callback.
    let app = builtin_collision_app();
    let cases: &[&[&str]] = &[&["demo", "--noConfig", "a"], &["demo", "--no-config", "f"]];
    for shell in [Shell::Bash, Shell::Zsh, Shell::Fish, Shell::PowerShell] {
        assert_eq!(
            completion_results(&app, shell, cases),
            [list(&["application"]), list(&["fallback"])],
            "{shell:?}"
        );
    }
}

// The same declarations exercise runtime, direct help and both completion paths.
fn interface_contract_app(default: bool, named: bool) -> fujo::Cli {
    let global = flag::string("globalMode")
        .alias("g")
        .hidden_alias("globalSecret")
        .choices(["shared"])
        .complete(|_| Ok(vec!["shared".into()]))
        .optional();
    let mut app = cli("demo")
        .flag(global.clone())
        .flag(flag::boolean("advancedFlag").advanced())
        .flag(flag::boolean("hiddenFlag").hidden())
        .flag(
            flag::string("stdinFlag")
                .stdin_with(fujo::schema::StdinBinding::stdin_only())
                .optional(),
        );
    if default {
        app = app.default(
            command("demo")
                .describe("Default description")
                .flag(global.clone())
                .flag(flag::boolean("defaultOnly").group("Default"))
                .help_topic("default", "Default")
                .example("demo --default-only", "Example")
                .arg(fujo::arg::string("target").optional())
                .action(|_| Ok(())),
        );
    }
    if named {
        app = app.command(
            group("group")
                .flag(global.clone())
                .flag(
                    flag::string("parentMode")
                        .choices(["propagated"])
                        .propagate()
                        .optional(),
                )
                .flag(flag::boolean("localOnly"))
                .command(group("middle").command(command("leaf").alias("l").action(|_| Ok(())))),
        );
    }
    app
}

#[test]
fn command_interface_contract_across_program_shapes() {
    use fujo::RunOptions;
    use fujo::help::{HelpOptions, root_help};
    for (default, named) in [(false, true), (true, false), (true, true)] {
        let app = interface_contract_app(default, named);
        app.validate().unwrap();
        for advanced in [false, true] {
            let help = root_help(
                app.schema(),
                &HelpOptions::default().show_advanced(advanced),
            );
            let runtime = app.execute(
                [if advanced { "--help=all" } else { "--help" }],
                RunOptions::default(),
            );
            assert!(runtime.success(), "{runtime:?}");
            assert_eq!(help, runtime.stdout);
            assert_eq!(help.matches("--global-mode").count(), 1, "{help}");
            assert_eq!(help.contains("--advanced-flag"), advanced, "{help}");
            for hidden in [
                "--hidden-flag",
                "--stdin-flag",
                "--globalSecret",
                "--parent-mode",
                "--local-only",
            ] {
                assert!(!help.contains(hidden), "{help}");
            }
            assert_eq!(help.contains("--default-only"), default, "{help}");
            assert_eq!(help.contains("Default description"), default, "{help}");
            assert_eq!(help.contains("Commands:"), named, "{help}");
        }
        let direct = if default {
            vec!["--global-mode", "shared"]
        } else {
            vec!["group", "middle", "l", "--global-mode", "shared"]
        };
        assert!(app.execute(direct, RunOptions::default()).success());
        if named {
            let help = app
                .execute(["group", "middle", "l", "--help"], RunOptions::default())
                .stdout;
            assert!(
                help.contains("--parent-mode") && help.contains("--global-mode"),
                "{help}"
            );
            assert!(
                !help.contains("--local-only") && !help.contains("--default-only"),
                "{help}"
            );
            assert!(
                app.execute(
                    [
                        "group",
                        "middle",
                        "l",
                        "--global-mode",
                        "shared",
                        "--parent-mode",
                        "propagated"
                    ],
                    RunOptions::default()
                )
                .success()
            );
            assert!(
                !app.execute(
                    ["group", "middle", "l", "--local-only"],
                    RunOptions::default()
                )
                .success()
            );
            assert_eq!(
                ask(&app, &[], &["group", "middle", "l", "--global-mode", "s"]),
                (0, list(&["shared"]))
            );
        }
        if default {
            assert_eq!(
                ask(&app, &[], &["--global-mode", "s"]),
                (0, list(&["shared"]))
            );
        }
    }
}

#[test]
#[cfg(feature = "shell-tests")]
fn generated_shells_follow_the_same_inheritance_contract() {
    for (default, named) in [(false, true), (true, false), (true, true)] {
        let app = interface_contract_app(default, named);
        let mut cases: Vec<&[&str]> = vec![
            &["demo", "--global-m"],
            &["demo", "--global-mode", "s"],
            &["demo", "--globalSecret", "s"],
            &["demo", "--advanced-f"],
        ];
        let mut expected = vec![
            list(&["--global-mode"]),
            list(&["shared"]),
            list(&["shared"]),
            list(&["--advanced-flag"]),
        ];
        if named {
            cases.extend([
                &["demo", "group", "middle", "l", "--global-m"][..],
                &["demo", "group", "middle", "l", "--global-mode", "s"],
                &["demo", "group", "middle", "l", "--parent-mode", "p"],
            ]);
            expected.extend([
                list(&["--global-mode"]),
                list(&["shared"]),
                list(&["propagated"]),
            ]);
        }
        let visible: &[&[&str]] = &[
            &["demo", "--hidden-f"],
            &["demo", "--stdin-f"],
            &["demo", "--globalS"],
        ];
        for shell in [Shell::Bash, Shell::Zsh, Shell::Fish, Shell::PowerShell] {
            assert_eq!(
                completion_results(&app, shell, &cases),
                expected,
                "{shell:?} {default} {named}"
            );
            for (case, actual) in visible.iter().zip(completion_results(&app, shell, visible)) {
                assert!(
                    actual.is_empty()
                        || (shell == Shell::PowerShell
                            && actual == [case.last().unwrap().to_string()]),
                    "{shell:?} {case:?}: {actual:?}"
                );
            }
        }
    }
}

#[test]
fn sibling_flag_arity_does_not_change_routing_or_dynamic_completion() {
    use fujo::{Cli, Command, RunOptions, flag};
    for reversed in [false, true] {
        let alpha = Command::new("alpha")
            .alias("a")
            .flag(flag::boolean("mode").alias("m"))
            .flag(flag::string("branch").complete(|_| Ok(vec!["main".into()])))
            .action(|_| Ok(()));
        let beta = Command::new("beta")
            .flag(flag::string("mode").alias("m"))
            .action(|_| Ok(()));
        for nested in [false, true] {
            let children = if reversed {
                [beta.clone(), alpha.clone()]
            } else {
                [alpha.clone(), beta.clone()]
            };
            let app = if nested {
                Cli::new("demo").command(
                    Command::new("group")
                        .command(children[0].clone())
                        .command(children[1].clone()),
                )
            } else {
                Cli::new("demo")
                    .command(children[0].clone())
                    .command(children[1].clone())
            };
            let prefix = if nested { vec!["group"] } else { vec![] };
            for tail in [["--mode", "alpha"], ["-m", "a"], ["alpha", "--mode"]] {
                let argv: Vec<_> = prefix.iter().copied().chain(tail).collect();
                let result = app.execute(argv.clone(), RunOptions::default());
                assert!(result.success(), "{argv:?}: {:?}", result.error);
                let words: Vec<_> = argv.into_iter().chain(["--branch", "ma"]).collect();
                assert_eq!(ask(&app, &[], &words), (0, list(&["main"])));
            }
            let argv: Vec<_> = prefix
                .iter()
                .copied()
                .chain(["--mode", "alpha", "beta"])
                .collect();
            assert_eq!(
                app.execute(argv, RunOptions::default()).error.unwrap().code,
                "AMBIGUOUS_COMMAND"
            );
        }
    }
}

#[test]
fn released_help_is_an_unknown_variadic_operand_in_runtime_and_completion() {
    use fujo::{Cli, Command, RunOptions, flag, value};
    let items = flag::array("items", value::string())
        .variadic()
        .complete(fixed(&["--help", "-h", "plain"]));
    let app = Cli::new("demo")
        .builtins(fujo::Builtins::none())
        .command(Command::new("take").flag(items.clone()).action(|_| Ok(())));
    for word in ["--help", "-h"] {
        let run = app.execute(["take", "--items", word], RunOptions::default());
        assert!(run.success(), "{:?}", run.error);
        assert_eq!(
            run.resolved.unwrap().get(&items).unwrap(),
            vec![word.to_owned()]
        );
    }
    assert_eq!(
        ask(&app, &[], &["take", "--items", ""]),
        (0, list(&["--help", "-h", "plain"]))
    );
}

#[test]
#[cfg(feature = "shell-tests")]
fn external_parser_abbreviations_keep_variadic_operand_semantics() {
    use fujo::completion::{CompletionOptions, generate_with_config};
    use fujo::value;
    let app = cli("demo")
        .builtins(fujo::Builtins::none())
        .default(command("demo").flag(
            flag::array("targets", value::enumeration(["linux", "macos", "windows"])).variadic(),
        ));
    let cases: &[&[&str]] = &[
        &["demo", "--tar", "linux", "m"],
        &["demo", "--targets", "linux", "m"],
        &["demo", "--tar=m"],
    ];
    for shell in [Shell::Bash, Shell::Zsh, Shell::Fish, Shell::PowerShell] {
        let script = generate_with_config(
            app.schema(),
            shell,
            CompletionOptions {
                abbreviate_long_options: true,
                ..Default::default()
            },
        );
        let actual = completion_script_results(shell, cases, script);
        assert_eq!(actual[0], ["macos"], "{shell:?}");
        assert_eq!(actual[0], actual[1], "{shell:?}");
        assert_eq!(actual[2], ["--tar=macos"], "{shell:?}");
    }
}

#[test]
#[cfg(feature = "shell-tests")]
fn long_aliases_and_pending_operands_in_every_shell() {
    use fujo::completion::{CompletionOptions, generate_with_config};
    use fujo::{arg, value};
    let targets = flag::array("t", value::enumeration(["linux", "macos"]))
        .alias("targets")
        .alias("target-list")
        .variadic();
    let app = cli("demo")
        .version("1.0")
        .flag(targets)
        .flag(flag::boolean("b").alias("boolean").separate_value())
        .flag(flag::boolean("verbose").alias("v"))
        .default(
            command("demo")
                .arg(arg::enumeration("name", ["moon"]))
                .arg(arg::enumeration("extra", ["mars"])),
        )
        .command(command("build").arg(arg::enumeration("profile", ["minimal"])));
    let cases: &[(&[&str], &str)] = &[
        (&["demo", "-t", "linux", "m"], "moon"),
        (&["demo", "--targets", "linux", "m"], "macos"),
        (&["demo", "--tar", "linux", "m"], "macos"),
        (&["demo", "--tar=linux", "m"], "macos"),
        (&["demo", "--tar", "--", "m"], "moon"),
        (&["demo", "--targets", "--verbose", "m"], "moon"),
        (&["demo", "--tar", "-v", "m"], "moon"),
        (&["demo", "--tar", "-unknown", "m"], "macos"),
        (&["demo", "--tar", "--version=1", "m"], "macos"),
        (&["demo", "--tar", "--version", "m"], "moon"),
        (&["demo", "--tar", "--json=false", "m"], "moon"),
        (&["demo", "--tar", "--verbose", "build", "m"], "minimal"),
        (&["demo", "--t", "--v", "build", "m"], "minimal"),
        (&["demo", "--tar=linux", "-v", "build", "m"], "minimal"),
        (&["demo", "--boolean", "true", "m"], "moon"),
        (&["demo", "--boo", "true", "m"], "moon"),
    ];
    let words = cases.iter().map(|(words, _)| *words).collect::<Vec<_>>();
    for shell in [Shell::Bash, Shell::Zsh, Shell::Fish, Shell::PowerShell] {
        let script = generate_with_config(
            app.schema(),
            shell,
            CompletionOptions {
                abbreviate_long_options: true,
                ..Default::default()
            },
        );
        let actual = completion_script_results(shell, &words, script);
        assert_eq!(actual.len(), cases.len());
        for ((words, expected), values) in cases.iter().zip(actual) {
            assert_eq!(values, [*expected], "{shell:?} {words:?}");
        }
    }
}

#[test]
#[cfg(all(feature = "shell-tests", unix))]
fn fish_retries_constraints_on_the_same_command_line() {
    use std::os::unix::fs::PermissionsExt;
    let dir = workspace();
    let bin = dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let provider = bin.join("repo");
    std::fs::write(
        &provider,
        r#"#!/bin/sh
[ "$2" = --blocked-flags ] || exit 1
echo query >>queries
test -f available || exit 1
echo detach
"#,
    )
    .unwrap();
    std::fs::set_permissions(&provider, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut script = generate(repo::app().schema(), Shell::Fish);
    script.push_str(
        r#"
for attempt in 1 2 3
  complete -C 'repo switch --create --' | string match -q -- '--detach*'
  echo $status
  if test $attempt = 1
    touch available
  else
    rm -f available
  end
end
"#,
    );
    let output = run_in(dir.path(), "fish", &["--no-config"], &script);
    assert_eq!(output.trim(), "0\n1\n0");
    assert_eq!(
        std::fs::read_to_string(dir.path().join("queries"))
            .unwrap()
            .lines()
            .count(),
        3
    );
}
