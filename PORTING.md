# Port contract

Fujo ports [DreamCLI](https://github.com/kjanat/dreamcli) to Rust. The initial
reference was commit
[`f87c1672e10b27c066524a0715bfea0f714dd5bc`](https://github.com/kjanat/dreamcli/commit/f87c1672e10b27c066524a0715bfea0f714dd5bc)
in `../dreamcli`. The current reference is commit
[`8aa25ee85f78f2adba105c82e54cf79952db6aed`](https://github.com/kjanat/dreamcli/commit/8aa25ee85f78f2adba105c82e54cf79952db6aed),
which follows DreamCLI 5.7.0. Fujo uses Rust types and explicit host interfaces
across five crates.

## Preserved behavior

- Flags and arguments resolve from CLI, stdin, environment, configuration,
  prompts, then defaults.
- Source records distinguish explicit stdin selection from fallback stdin.
- Parsing supports aliases, inline values, short clusters, boolean negation,
  duplicate policies, counts, repeated arrays, key/value records, and case rules.
- Validation covers values, collection elements, splitting, stdin insertion,
  and declared defaults.
- Commands support required and optional inputs, variadic arguments, nesting,
  defaults, flag propagation, middleware, conditional prompts, and derived state.
- Builtins provide help and version priority, JSON and quiet modes, separators,
  structured errors, configuration, completions, tables, and terminal activities.
- In-process execution accepts injected environment variables, stdin, prompt
  answers, filesystem access, and output writers.
- Flags can be variadic, take a separate boolean value, or accept values that
  start with a dash. Negation accepts kebab-case and camelCase spellings.
  Handlers can read each flag's occurrences. Inputs can be stdin-only.
- Environment bindings support a CLI-wide namespace, names derived from the
  input, absolute names, empty-as-missing values, and indexed families.
- Commands declare constraints between inputs and checks over all resolved
  values. Both run before any stage or action.
- Help supports input groups, advanced flags with `--help=all`, help topics,
  detail paragraphs, choice lists, flag spelling, and a command header.
- The CLI supports a configurable short version flag, `--no-config`, argv
  transforms in plugins, a color option, and inspection without execution.
- Output reports the terminal size, pretty-prints JSON when stdout is a
  terminal, draws concurrent activities, and finishes a spinner from a result.
  JSON mode and `TableFormat::Json` stay one compact line, even on a terminal.
- Prompts include hidden input, trim and empty-answer policies, selection
  bounds, an attempt limit, and questions asked from a handler.
- Completions offer static suggestions, call the program for dynamic
  candidates through `__complete`, and hide flags that a constraint rules out.

Reference tests compare 139 parsing and resolution cases and 26 lifecycle cases
with the recorded DreamCLI revision. CI checks the TypeScript generators before
running the Rust comparisons. Rust integration tests also cover plugin failures,
suspension, cancellation, and host operations. The fixtures define the tested
compatibility scope; text layout can differ between implementations.

## Rust API choices

| TypeScript API                          | Rust API                                                             |
| --------------------------------------- | -------------------------------------------------------------------- |
| Inferred object keys                    | Tuples, `inputs!` structs, or handles accessed with `ctx.get()`      |
| `undefined`                             | `Option<T>`                                                          |
| Required/defaulted inference            | Presence marker types; `get` returns `T` or `Option<T>`              |
| `number`                                | `f64` for compatibility, or any native integer through `parse::<T>`  |
| String paths                            | `PathBuf`                                                            |
| Millisecond numbers                     | `std::time::Duration`                                                |
| Byte size numbers                       | `u64`, rounded and range checked                                     |
| JavaScript `URL` / `Date`               | `url::Url` / `chrono::DateTime<Utc>`                                 |
| Standard Schema / custom callbacks      | `FromStr`, native decoder closures, and typed validators             |
| Context object intersections            | Typed owned state transformations, or a dynamic type-indexed store   |
| Runtime-specific Node/Bun/Deno adapters | `Runtime`, `FileSystem`, `ConfigReader`, `PromptEngine`, and `Write` |
| `package.json` discovery                | Explicit metadata or `cargo_manifest!()`                             |
| Process exit calls                      | Return `std::process::ExitCode` from `main`                          |

Applications provide an executor for async callbacks. See the
[async execution rules](README.md#async-execution). Configuration, prompts,
filesystem preparation, and stdio use synchronous operations. TTY spinners use a
standard-library timer thread, which stops and joins on completion or drop.
Terminal prompts read lines; secret prompts use a password reader.

`Command::inputs` connects declarations to borrowed handler parameters and owned
state. The callback receives a `Scope` with output and metadata. Derivations
replace the previous state; use tuples or structs to retain earlier values.
`inputs!` and `flags!` declare named bundles with the same type checks.

Typed middleware receives state and a continuation for later stages. Synchronous
middleware permits only synchronous later stages. `Middleware` and `Derive`
implementations can be reused across commands. Pipelines can be inherited by
commands or run once at the root. `--explain` lists the stages.

The dynamic API checks input and state access at runtime. `ctx.get()` looks up
an input by kind and name, then checks its Rust type. `ctx.state()` looks up state
by type; inserting another value of that type replaces the previous one.

Rust's activity guard records a failed finish when dropped after an action error.
DreamCLI capture omits that cleanup event. The lifecycle test checks this
difference. DreamCLI's unanswered `PROMPT_CANCEL` sentinel maps to `Answer::Skip`,
which permits a default. `Answer::Cancel` aborts with exit code 130.

`array()` defaults to an empty vector. `.optional()` removes that default and
represents absence as `None`. DreamCLI supplies empty collections even for
optional collection declarations.

Collections use `ValueParser<T>` elements from `value::string()`,
`value::parse::<T>()`, and related factories. Element parsers hold constraints
and encodings. Source bindings and defaults belong to the input. `InputSchema`
exposes declarations for reading and keeps codecs private. Collection methods
are available only on suitable types.

Framework diagnostics redact sensitive values. Handlers receive full values.
`Resolved::json()` redacts sensitive inputs and omits custom values without JSON
encodings. Common `FromStr` primitives have built-in encodings and schema
metadata. Other types can provide `encode_json` and `json_schema`. Help default
descriptions can differ from the runtime defaults.

Process-free runs need injected filesystem access. See the
[filesystem policies](README.md#configuration-and-testing). Filesystem interfaces
use `&Path`, including non-Unicode paths and custom native defaults. Converting a
positional input with `.variadic()` wraps its scalar default in a one-element
vector and preserves required-value access.

## Differences from DreamCLI 5.7

These DreamCLI features depend on JavaScript and have no Fujo counterpart:

| DreamCLI                                         | Fujo                                                            |
| ------------------------------------------------ | --------------------------------------------------------------- |
| Executable config modules (`configModule()`)     | Config loaders are Rust closures registered on `ConfigSettings` |
| Standard Schema validators (`.validate(schema)`) | `.check(...)` closures returning `Issue` values                 |
| `.flags(record)` bulk registration               | Tuples, `inputs!`, and `flags!` bundles                         |
| `RuntimeAdapter.flush` and Deno adapter fixes    | Output writes through `Write`; `Runtime` covers the host        |
| Subpath exports and tree-shaking                 | Cargo features and separate crates                              |

Fujo also differs in behavior:

- The parser does not record argv boundaries. `ctx.parse` reports each flag's
  occurrences with their spelling, position, and negation.
- A help topic lists the arguments of its group as well as the flags. Help
  leaves out a constraint that names a stdin-only input, which has no spelling
  to show.
- Help keeps Fujo's layout. Groups, topics, details, and constraints appear as
  sections of that layout, so text differs from DreamCLI's.
- `HelpOptions::flag_order(...)` on a run drops a `sort_flags` comparator
  inherited from the CLI. Setting the `flag_order` field alone keeps it.
- A missing required input reports `Required --name is missing`. The suggestion
  names the command line, stdin, environment, and configuration sources that
  can supply it, as DreamCLI's does. It never names a prompt: a flag with a
  prompt and no other binding gets `Provide --name <value>` alone. It names only
  the first of several environment variables: for `.env("A").env("B")` it says
  `set A`, although either variable supplies the value.
- The hidden-input prompt is `Prompt::hidden` and `PromptKind::Hidden`, and a
  definition reports its kind as `hidden`. DreamCLI calls it `password`.
- A custom prompt engine is asked a hidden prompt only when its
  `supports_hidden()` returns `true`. DreamCLI passes its `password` prompts to
  any custom engine.
- A hidden or secret prompt whose validator rejects an answer shows a
  generic message. DreamCLI prints the validator's message, which can quote the
  secret.
- An input prompt for an enum input asks again after an answer that is not one
  of the values. DreamCLI accepts the answer and fails with `INVALID_ENUM`.
  A prompt that lists its own choices is checked against those instead, so one
  of those choices that is not an enum value still fails with `INVALID_ENUM`.
- The terminal size is read once when a run starts. Concurrent activities do
  not follow later resizes, and print static lines when the size is unknown.
- Completion scripts do not complete `--help=<topic>` values.
- During dynamic completion a lone `-` where an argument could go completes
  flag names. It is not passed to the argument's completer as a value prefix.
  A flag that is waiting for its value still receives it, and so does an
  argument after `--`.
- When a constraint rules out a flag, an empty word at an argument still
  completes the argument's choices, suggestions, or paths. DreamCLI answers
  such a word with the allowed flags alone.
- Dynamic completers are Rust closures that run in the program. Scripts reach
  them through `<program> __complete`, so the program must be on `PATH`.
- An indexed env family whose templates or count can name one variable, such
  as `M{index}1` and `M1{index}`, is a schema error. DreamCLI rejects only
  identical templates.

## Optional integrations

Cargo features control `regex`, `url`, and `chrono`. DreamCLI includes these
integrations by default. See [Cargo features](README.md#cargo-features).
`scripts/check-features.py` verifies behavior and dependencies for each build.

## Schema documents and formats

Rust definitions use `format: "fujo"` and `version: 1`. This format describes
Rust schema metadata rather than serializing handlers or reconstructing custom
Rust types. It differs from DreamCLI's definition format. Input schemas use
JSON Schema draft 2020-12 for values with JSON representations.

CLI arguments must be valid UTF-8. Invalid OS arguments produce a structured
parse error. String patterns use Rust regex syntax. Native help and terminal
renderers may differ in spacing, wrapping, and decoration. Compatibility tests
compare error categories, stable codes, exit statuses, and resolved values.
