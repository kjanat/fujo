# fujo-complete

`fujo-complete` generates Bash, Zsh, Fish, and PowerShell completion scripts
from `fujo-core` schemas. You can use it with Fujo or an existing argument parser.

## Install

```toml
[dependencies]
fujo-complete = "0.4.3"
fujo-core     = "0.4.3"
```

This crate requires Rust 1.99 or newer. It has no Cargo feature flags.

## Generate a script

```rust
use fujo_complete::{Shell, generate_with_options};
use fujo_core::command::{CommandSchema, ProgramSchema};
use fujo_core::parse::ParseOptions;
use fujo_core::{arg, flag};

let program = ProgramSchema::new("formatter")
    .completion_version("1.2.3")
    .default(CommandSchema::new("format")
        .flag(flag::enumeration("profile", ["compact", "pretty"]).into_schema())
        .arg(arg::path("files").variadic().optional().into_schema()));
program.validate()?;

let script = generate_with_options(
    &program,
    Shell::Bash,
    ParseOptions { case_parity: false },
);
assert!(script.contains("formatter"));
# Ok::<(), fujo_core::CliError>(())
```

Write the returned script to a file and load it through your shell's completion
configuration. Choose `Shell::Zsh`, `Shell::Fish`, or `Shell::PowerShell` for
those shells.

Schemas describe commands, flags, aliases, value choices, suggestions, and paths.
The generator uses that metadata to complete arguments for the current command.
Scripts follow variadic flags and separate boolean values, and leave out
stdin-only inputs.

## Path completion

Use `flag::path("root").path_checks(PathChecks::directory())` to offer only
directories. The same check works on `arg::path` and on each element of a
variadic argument when applied before `.variadic()`. Import `PathChecks`
from `fujo_core::schema`.

File checks and unrestricted paths use native filename completion so you can
navigate into directories to select a file. The shell suggests existing paths
even when `.allow_missing()` or `.create()` permits a new name. Completion
never creates a directory. Explicit suggestions and dynamic results still
take precedence over filesystem candidates.

## Dynamic candidates

When a schema declares a completer or a constraint that excludes inputs, the
script calls the program before using its static completions:

```text
<program> __complete [--value-only | --blocked-flags] -- <words...>
```

The last word is the one being completed. The program prints one candidate per
line and exits with status 0. Status 1, or a missing program, selects the static
completions. An input with a completer keeps its choices, suggestions, or path
completion for that case. With status 1 the program may print flag spellings
that a constraint rules out, and the static completions leave them out. It does
so for an empty word, which can be a choice or a path only the script offers.
`--value-only` strips a `--flag=` prefix from candidates.

`--blocked-flags` asks for the names of flags the words rule out. It has no
word being completed: every word counts as already typed, so pass only the
words before the cursor. An unfinished word such as `--det` does not parse, and
the reply then names no flags.

`ProgramSchema::has_dynamic_completion()` reports whether a script contains
this call. Fujo applications answer these requests automatically.

## Match your parser

`generate()` uses Fujo's default parsing options, which accept kebab-case and
camelCase spellings of long options. Use `generate_with_options()` to disable
case parity for a parser that only accepts declared spellings.

`ProgramSchema::new()` starts without built-ins or configuration and completion
commands. Enable those explicitly when your parser supports them.
`.completion_version()` stamps the script header. `.version()` also enables
`--version` and `-V` in the schema.

Use `generate_with_config()` and set
`CompletionOptions::abbreviate_long_options` to `true` if your parser accepts
unique prefixes of long option names. Ambiguous prefixes do not select an option.
Completions suggest full visible names.

For a Fujo application, enable the `fujo` crate's `completion` feature and call
`Cli::completions()` to register its completion command.

## Documentation

- [API reference](https://docs.rs/fujo-complete)
- [Schema builders](https://docs.rs/fujo-core)
- [Completion guide](https://github.com/kjanat/fujo#completion-only-use)

## License

MIT. See [LICENSE](https://github.com/kjanat/fujo/blob/master/LICENSE).
