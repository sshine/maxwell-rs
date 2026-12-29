# Compatibility notes

This document covers Rust attribute shadowing, the native test harness contract,
and how the harness approximates libtest for Cargo and friends.

## Shadowing `#[test]`

Rust has a built-in `#[test]` attribute. Maxwell wants existing test modules to
keep spelling tests `#[test]`, so `maxwell-macros` exports an attribute macro
also named `test`.

- **Explicit import shadows the built-in:** `use maxwell::test;` brings the
  attribute macro into the module's macro namespace and shadows the built-in
  `#[test]` for that module. This is the intended spelling alongside
  `use maxwell::prelude::*;`.
- **Glob imports do not shadow:** a glob import such as
  `use maxwell::prelude::*;` does not reliably shadow a built-in attribute; Rust
  reports an ambiguity rather than preferring the imported item. (The current
  prelude does not export `test` for this reason.) Import the attribute
  explicitly and separately from the prelude.
- **Explicit path always works:** `#[maxwell::test]` has no ambiguity and is
  useful when you do not want to shadow the built-in attribute, or when the
  test target is not a normal test module.
- **Attribute ordering:** the Maxwell attribute consumes `#[ignore]` and
  `#[should_panic]` attributes on the same function and removes any residual
  `#[test]` it sees. Write the Maxwell attribute and those attributes on the
  same item, as in `crates/maxwell/tests/native.rs`:

  ```rust
  #[maxwell::test]
  #[ignore = "demonstration"]
  fn ignored_test() {}
  ```

## Native test target contract

A native Maxwell test target must:

1. Set `harness = false` in its `[[test]]` target (or equivalent Cargo
   configuration), because Maxwell supplies its own `main`.
2. Import the attribute explicitly (`use maxwell::test;`) or use
   `#[maxwell::test]`.
3. Call `maxwell::main!();` once at crate/module top level.

`maxwell::main!()` emits the exported symbol `__maxwell_harness_present` and
defines `fn main()` calling `maxwell::harness_main()`. Every generated
registration takes the address of `__maxwell_harness_present`, so omitting
`maxwell::main!()` produces a linker error. This guard is deliberate: a test
target that forgets the harness fails loudly instead of running zero tests.

Generated helper items are named `__maxwell_list_<ident>`,
`__maxwell_run_<ident>`, and `__MAXWELL_TEST_<IDENT>`; they live in the same
module as the test function. Test ids are
`module_path!()::function_name`, so distinct modules avoid collisions and the
harness reports duplicate ids as an explicit error.

### Supported test signatures and attributes

- `fn()` — passes unless it panics.
- `fn() -> Result<(), E>` with `E: std::fmt::Debug + std::fmt::Display` —
  `Ok(())` passes; `Err` fails and is rendered with `Display`, so golden,
  property and spec failures show their readable report rather than a debug
  struct dump.
- `#[ignore]` or `#[ignore = "reason"]` — listed but skipped unless the
  libtest-compatible `--ignored` / `--include-ignored` options select it.
- `#[should_panic]` / `#[should_panic(expected = "substring")]` — a panic is
  required; with `expected`, the panic message must contain the substring. A
  test returning `Err` instead of panicking fails even with `should_panic`.
- `#[maxwell::test(tokio)] async fn ...` — requires the `maxwell` facade's
  `tokio` feature; the macro builds a current-thread Tokio runtime. Async tests
  without `(tokio)` are a compile error, not silently polled.
- Unknown attribute options are compile errors (`supported: tokio`).

`catch_unwind` is used in-process for panic reporting. A binary compiled with
`panic = "abort"` cannot catch panics that way; the native process-per-test
runner still observes the process exit/abort as a failed/aborted report, but
the in-process libtest-compatible path cannot.

## Libtest compatibility

`maxwell-harness` does not link libtest. Instead, when the binary is invoked
without `--maxwell-run`, `harness_main` parses a useful subset of libtest's
command line and prints libtest-like text:

- Recognized/consumed options: `--list`, `--exact`, `--ignored`,
  `--include-ignored`, `--format <format>`, `--test-threads <n>`,
  `--color <choice>`, `--logfile <path>`, `--report-time`; accepted no-ops
  include `--nocapture`, `--show-output`, `--quiet`/`-q`, `--test`, `--bench`,
  and unknown flags starting with `-`.
- Positional arguments are substring filters over `id` and `name`; with
  `--exact` they must equal `id` or `name`. Multiple filters are OR-ed.
- Listing (`--list`) prints `<id>: test` for each listed test. The native
  `--maxwell-list` instead prints the JSON `ListResponse` with `protocol: 1`.
- Running prints `test <id> ... ok|FAILED|ignored` lines, failure details on
  stderr, and a libtest-style `test result: ok/FAILED. ...` summary. Exit code
  is `0` on success and `101` on any failure or listing error.
- `--maxwell-run <id>` selects the native single-test mode instead; it prints
  failure messages to stderr, can write a JSON `RunReport` to `--report <path>`,
  and exits `0` on pass / `1` on failure (the runner reads the report file).

This is enough for ordinary `cargo test` invocations and basic `cargo nextest`
execution against the target. It is not a byte-for-byte reimplementation of
libtest: formatting, color, JSON output, doctest orchestration, benchmarks, and
the full libtest CLI are out of scope. The runner's legacy adapter lives in
`maxwell-libtest`; it parses terse listings and builds `--exact`/`--nocapture`
invocations for binaries that do not implement `--maxwell-list`.

## Environment variables

`maxwell_core::env` reserves these names for the runner/harness agreement:

| Variable | Purpose |
| --- | --- |
| `MAXWELL_SEED` | Seed used to make property-test generation reproducible. |
| `MAXWELL_GOLDEN_ACCEPT` | Requests that golden tests accept new output. |
| `MAXWELL_TEST_ID` | Identifies the single test a child process is running. |
| `MAXWELL_REPORT_PATH` | Suggested path for the child's `RunReport` JSON. |

The harness reads `--maxwell-run`, `--report`, and `--maxwell-list` from its
command line. The runner sets `MAXWELL_SEED`, `MAXWELL_GOLDEN_ACCEPT`,
`MAXWELL_TEST_ID`, and `MAXWELL_REPORT_PATH` for each child. `maxwell-prop`'s
default `Config` reads `MAXWELL_SEED` as a decimal or `0x`-prefixed seed, so
`cargo maxwell run --seed N` changes property generation without test code
changes; invalid values fall back to the built-in default. `maxwell-golden`
reads `MAXWELL_GOLDEN_ACCEPT` at assert time unless a mode is forced. Child
processes run with their owning package directory as the working directory and
as `CARGO_MANIFEST_DIR`, matching `cargo test`.

## Cargo features

The `maxwell` facade enables `macros`, `prop`, `golden`, and `spec` by default;
`tokio` is optional. Disabling `macros` removes both the test attribute and
`main!()`, so a native target cannot be compiled without the macro layer.
`prop` enables the default `validity` feature of `maxwell-prop` and its derive
crate. `maxwell-prop` can also be used directly without the facade.
