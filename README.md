# Maxwell

Maxwell is a Rust test framework and property-testing library in the Hedgehog
tradition, with its own process-per-test runner.

The project combines:

- **Hedgehog-style property testing** — generated inputs, integrated
  shrinking, and reproducible failures from a recorded seed.
- **Validity-inspired generation** — generators and derives that construct only
  values satisfying an invariant, so properties do not have to discard invalid
  cases by hand.
- **Hspec-style specs** — hierarchical specifications whose example names
  carry a `describe` path (`TestInfo` joins it with ` > `).
- **Golden tests** — output compared against checked-in golden files, with an
  explicit accept workflow.
- **Tasty-like reporting** — structured per-test results rendered by the runner.
- **A process-per-test runner** — each test can run in its own child process,
  isolated from other tests and from the runner itself.

Much of the framework is still being built. The current workspace contains a
working shared data model, native test macro, in-binary harness, and
libtest-compatible mode; the runner, CLI, libtest adapter, property testing,
validity derives, golden testing, and spec DSL are placeholders at the moment.
This README distinguishes what works today from what is planned.

## Workspace crate map

| Crate | Path | Current state |
| --- | --- | --- |
| `maxwell` | `crates/maxwell` | Facade crate: re-exports core types, the test attribute, the feature-gated `prop`, `golden`, and `spec` modules, the prelude, and `main!()`. Working. |
| `maxwell-core` | `crates/maxwell-core` | Shared, serializable vocabulary: `TestInfo`, `TestKind`, `RunReport`, `Status`, `TestResult`, `ListResponse`, `PROTOCOL_VERSION`, and environment-variable names. Working; no scheduling or process code. |
| `maxwell-macros` | `crates/maxwell-macros` | Procedural `#[test]` / `#[maxwell::test]` attribute. Registers tests with `linkme`, supports `Result` returns, `#[ignore]`, `#[should_panic]`, and opt-in Tokio tests. Working. |
| `maxwell-harness` | `crates/maxwell-harness` | In-binary half: linker-collected registrations, listing, single-test execution, panic catching, native JSON listing, and libtest-compatible CLI. Working. |
| `maxwell-runner` | `crates/maxwell-runner` | Process-per-test runner library (discovery, scheduling, execution, reporting). Placeholder; being implemented. |
| `maxwell-libtest` | `crates/maxwell-libtest` | Dedicated libtest adapter layer. Placeholder. |
| `maxwell-cli` | `crates/maxwell-cli` | The `cargo-maxwell` binary (a Cargo subcommand). Placeholder: currently prints `maxwell: runner is not implemented yet` and exits 101. |
| `maxwell-prop` | `crates/maxwell-prop` | Property-testing library and `prop!` / `for_all!` macros. Placeholder: macros expand to `compile_error!`; has `validity`/`derive` features wired for the planned validity layer. |
| `maxwell-prop-derive` | `crates/maxwell-prop-derive` | Planned validity derives for `maxwell-prop`. Placeholder. |
| `maxwell-golden` | `crates/maxwell-golden` | Golden-test support and accept workflow. Placeholder. |
| `maxwell-spec` | `crates/maxwell-spec` | Hspec-style spec builder integrated with the harness. Placeholder. |

The facade features are `macros`, `prop`, `golden`, `spec` (all default), and
an optional `tokio` feature for async tests.

## Quick start: native tests

Native Maxwell tests use Cargo's `harness = false` test target and call
`maxwell::main!()` once:

```toml
# Cargo.toml of the crate containing the tests
[[test]]
name = "native"
path = "tests/native.rs"
harness = false
```

```rust
// tests/native.rs
use maxwell::prelude::*;
use maxwell::test; // explicit import shadows the built-in #[test] attribute

#[test]
fn addition_works() {
    assert_eq!(2 + 2, 4);
}

#[maxwell::test]
fn fallible_test_works() -> Result<(), String> {
    Ok(())
}

#[maxwell::test]
#[ignore = "demonstration"]
fn ignored_test() {}

maxwell::main!();
```

Important details:

- **Import the attribute explicitly.** `use maxwell::test;` shadows Rust's
  built-in `#[test]` attribute in that module, so existing test source keeps
  its spelling. A glob import such as `use maxwell::prelude::*;` does not
  shadow a built-in attribute (and can be ambiguous); keep `use maxwell::test;`
  alongside the prelude. The explicit path `#[maxwell::test]` always works.
- **`maxwell::main!()` is required.** Generated registrations reference a
  linker symbol that only `maxwell::main!()` emits. Omitting `main!()` is a
  link error, not a silent zero-test run. The macro also defines `fn main()`
  which calls the harness entry point.
- **Supported test signatures** are `fn()` and `fn() -> Result<(), E>` where
  `E: std::fmt::Debug`. With the facade's `tokio` feature, async tests can use
  `#[maxwell::test(tokio)]`.
- **Attributes** supported by the Maxwell attribute are `#[ignore]` (optionally
  with a reason) and `#[should_panic]` (optionally with
  `expected = "substring"`).

With `harness = false` and `maxwell::main!()`, the test binary behaves enough
like a libtest test binary for ordinary Cargo workflows:

```sh
cargo test --workspace
cargo test -p maxwell --test native
```

The harness also exposes a native protocol for the future runner:

```sh
# JSON ListResponse on stdout (protocol version 1)
./target/debug/deps/native --maxwell-list

# Run one test by id, optionally writing a RunReport JSON file
./target/debug/deps/native --maxwell-run '<module>::<test>' --report ./report.json
```

`--maxwell-run` exits `0` when the test passes and `1` otherwise; the normal
libtest-compatible mode exits `0` on success and `101` on failure.

### Running tests through `cargo maxwell` (planned)

The `maxwell-cli` crate builds the `cargo-maxwell` binary, intended to be
invoked as `cargo maxwell run` / `cargo maxwell list` (or `cargo-maxwell ...`)
once the runner is implemented. Right now the binary is a placeholder and
exits with status 101, so use `cargo test` for the time being. The runner work
in `crates/maxwell-runner` is responsible for discovery and selecting the
native process-per-test protocol.

## Property tests (planned, in progress)

`maxwell-prop` is currently a stub: both `prop!` and `for_all!` expand to
`compile_error!("maxwell-prop is not implemented yet")`. The agreed design has
two authoring styles:

1. **Macro-free combinators** for composing generators, validity constraints,
   transformations, and properties directly in Rust.
2. **`prop!` and `for_all!`** as convenience macros over the same combinators
   for declaring properties and universally quantified checks.

The facade re-exports the crate as `maxwell::prop` and exposes `prop` and
`for_all` through `maxwell::prelude` when the `prop` feature is enabled.
Concrete signatures and examples will be documented here once the
implementation lands; do not rely on the placeholder macros yet.

### Validity layer (planned)

`maxwell-prop` defines a default `validity` feature that gates the optional
`maxwell-prop-derive` crate, plus a `derive` feature alias. The intended
Validity-inspired layer lets types describe an invariant that generation
respects (and shrinking preserves), rather than generating arbitrary values
and filtering them. `maxwell-prop-derive` is still a placeholder, so no
derive API is available yet.

## Golden tests (planned)

`maxwell-golden` is a placeholder. The shared environment name
`MAXWELL_GOLDEN_ACCEPT` already exists in `maxwell_core::env` for an accept
run; the runner-level flag and the golden comparison/accept API are not
implemented yet. Other shared environment names reserved in `maxwell-core`
are `MAXWELL_SEED`, `MAXWELL_TEST_ID`, and `MAXWELL_REPORT_PATH`.

## Spec style (planned)

`maxwell-spec` is a placeholder. The intended Hspec-style API builds a
hierarchical tree of `describe`/example groups and registers its runnable
leaves with the harness. `TestInfo` already reserves `TestKind::Spec` and
documents that spec example names carry their `describe` path separated by
` > `. The concrete DSL will be documented when the crate is implemented.

## Reporting and the process-per-test runner

`maxwell-core` and `maxwell-harness` already define the wire shape:

- `TestInfo` describes a test without running it (id, hierarchical name,
  module, file/line, kind, tags, ignored state, panic expectation, group).
- `RunReport` records the result (`passed`, `failed`, `timed_out`, `aborted`,
  `skipped`), duration, message, and optional captured output.
- `ListResponse` is the `--maxwell-list` JSON payload with `protocol: 1`.
- `--maxwell-run <id> --report <path>` runs exactly one test in the child
  process and writes a `RunReport` JSON file.

The planned Tasty-like runner in `maxwell-runner` will discover test binaries,
list tests without executing them, schedule processes per test (with
concurrency groups and timeouts), and feed the reports to terminal/JSON
reporters. `cargo maxwell` will expose that as `run` and `list`. See
[docs/design.md](docs/design.md) for the layered architecture and rationale,
and [docs/compatibility.md](docs/compatibility.md) for shadowing and libtest
compatibility notes.

## Nix

The repository uses a dendritic (flake-parts + import-tree) flake. `flake.nix`
contains only inputs and the `mkFlake` call; every `.nix` file under `nix/` is
a flake-parts module. The inputs are `nixpkgs` (unstable channel tarball),
`flake-parts`, `import-tree`, and `rust-overlay` (for the Rust toolchain).
Non-module helper files, if added, belong outside `nix/` (for example in
`nix-lib/`).

Modules currently under `nix/`:

- `systems.nix` — `x86_64-linux`, `aarch64-linux`, `x86_64-darwin`,
  `aarch64-darwin`.
- `nixpkgs.nix` — applies `rust-overlay` to the per-system `pkgs`.
- `toolchain.nix` — `maxwell.rustToolchain` (stable Rust with `rustfmt` and
  `clippy`).
- `devshell.nix` — default devshell with the Rust toolchain, `git`, and `jq`.
- `packages.nix` — `cargo-maxwell` package (also the default package), built
  with `rustPlatform.buildRustPackage`, `cargoLock.lockFile = ../Cargo.lock`,
  and a workspace test check.
- `checks.nix` — `workspace-tests` and `default` checks, both backed by the
  package derivation's `cargo test --workspace --locked` check phase.

Common commands:

```sh
nix develop          # devshell with rustc, cargo, rustfmt, clippy, git, jq
nix build            # builds result/bin/cargo-maxwell (runs workspace tests)
nix flake check      # evaluates all systems and runs the workspace test check
nix flake show       # inspect packages, devShells, and checks
nix flake lock       # update flake.lock
```

The package build currently targets `maxwell-cli`'s `cargo-maxwell` binary
(`cargoBuildFlags = [ "--package" "maxwell-cli" "--bin" "cargo-maxwell" ... ]`)
so extra workspace binaries, if added later, are not installed accidentally.
`cargo test --workspace --locked` exercises all workspace crates in the check
phase.

The devshell includes `rustfmt` and `clippy`, but they are not wired as Nix
checks yet because the current Rust baseline is not rustfmt-clean and fails
`clippy -D warnings`; once the Rust sources are formatted/lint-clean, add
matching `checks` derivations.

`.envrc` contains `use flake` for direnv users. There is intentionally no CI
workflow yet (no unpinned GitHub Actions are used).

Note on `x86_64-darwin`: `nix/systems.nix` lists all four systems as requested,
but the current `nixpkgs` unstable channel (27.05pre) has dropped support for
`x86_64-darwin`. On this Linux host, `nix flake show`, `nix build`, and
`nix flake check` succeed for the current system; `nix flake show --all-systems`
reaches `x86_64-darwin` and fails with nixpkgs' "dropped support for
x86_64-darwin" error (the other three systems evaluate). Supporting Intel macOS
would require pinning a separate `nixpkgs-26.05-darwin` input for that system.

## License

Dual-licensed under MIT OR Apache-2.0, as declared in the workspace
`Cargo.toml`.
