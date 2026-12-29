# Maxwell

Maxwell is a Rust test framework and property-testing library in the Hedgehog
tradition. It combines one authoring vocabulary with its own process-per-test
runner:

- **Hedgehog-style property testing** — explicit generators, integrated
  shrinking through lazy rose trees, deterministic SplitMix seeds, coverage
  labels, replayable failures and sequential state machines.
- **Validity-inspired generation** — explanatory `Validate` checks, unchecked
  versus valid generators, derives for structural generation pruning, and
  generic validity laws.
- **Hspec-style specs** — nested `describe`/`it` trees, per-example fixtures,
  pending and focused examples, and one harness leaf per example.
- **Golden tests** — explicit checked-in files, unified diffs, candidate files
  and a scoped accept workflow.
- **Tasty-like reporting** — a deterministic tree report from results collected
  in parallel.
- **A process-per-test runner** — `cargo maxwell` discovers every test binary in
  the workspace, lists tests, then runs tests concurrently in isolated child
  processes with per-test timeouts, retries and concurrency groups.

Ordinary libtest tests keep working: the runner adapts them without source
changes, and Maxwell's native test macro speaks enough of libtest's command
line for `cargo test` and custom-harness-aware runners.

## Workspace

| Crate | Role |
| --- | --- |
| `maxwell` | Facade: test attribute, prelude, `main!()`, and the `prop`, `golden`, `spec` re-exports. |
| `maxwell-core` | Serialized vocabulary: `TestInfo`, `TestKind`, `Status`, `RunReport`, `ListResponse`, environment names. |
| `maxwell-macros` | `#[test]` / `#[maxwell::test]` attribute with `ignore`, `should_panic`, `Result` returns and opt-in Tokio async. |
| `maxwell-harness` | In-binary registry, listing, single-test execution and libtest-compatible CLI. |
| `maxwell-runner` | Test-binary discovery, filtering, scheduling, process execution, timeouts, retries and groups. |
| `maxwell-libtest` | Parsing and invocation helpers for legacy libtest binaries. |
| `maxwell-cli` | The `cargo-maxwell` binary (`cargo maxwell run` / `list`). |
| `maxwell-prop` | Seeds, trees, ranges, generators, `Property`, macros, coverage, state machines, and the `validity` module. |
| `maxwell-prop-macros` | Proc-macro implementation of `prop!` and `for_all!`. |
| `maxwell-prop-derive` | `#[derive(Validate, GenUnchecked, GenValid)]`. |
| `maxwell-golden` | Golden comparison, diffs, candidates and accept mode. |
| `maxwell-spec` | Hspec-style builder and `spec!` macro with per-example harness registration. |
| `maxwell-example` | A library whose unit tests use `[lib] harness = false`, demonstrating replacement of the libtest harness. |

## Native tests

A native test target disables Cargo's libtest harness, imports the test
attribute explicitly, and calls `maxwell::main!()` once:

```toml
[[test]]
name = "native"
path = "tests/native.rs"
harness = false
```

```rust
use maxwell::test;

#[test]
fn keeps_the_ordinary_attribute_spelling() {
    assert_eq!(2 + 2, 4);
}

#[maxwell::test]
fn accepts_result() -> Result<(), String> {
    Ok(())
}

#[maxwell::test]
#[ignore = "demonstration"]
fn skipped_for_now() {}

#[maxwell::test]
#[should_panic(expected = "boom")]
fn panic_is_expected() {
    panic!("boom");
}

maxwell::main!();
```

Important details:

- **Shadowing needs an explicit import.** `use maxwell::test;` brings a
  procedural attribute named `test` into the macro namespace and shadows the
  built-in attribute in that module, so existing `#[test]` spelling keeps
  working. A glob import such as `use maxwell::prelude::*;` does **not** shadow
  a built-in attribute; Rust reports an ambiguity. Import `maxwell::test`
  explicitly in every module that uses bare `#[test]` with the native harness.
  `#[maxwell::test]` is always unambiguous.
- **`#[cfg(test)]` still belongs to the compiler.** It gates unit-test modules.
  To replace the libtest harness for a library target, set `[lib] harness =
  false` and invoke `maxwell::main!()` once under `#[cfg(test)]`. See
  `crates/maxwell-example`.
- **`maxwell::main!()` is required.** Registrations reference a linker symbol
  emitted only by `main!()`. Forgetting it is a link error rather than a silent
  zero-test run.
- **Signatures and attributes.** Tests return `()` or `Result<(), E>` where
  `E: Debug + Display`. `#[ignore]` and `#[should_panic]` accept their usual
  forms. With the facade's `tokio` feature, `#[maxwell::test(tokio)] async fn`
  runs on a Tokio current-thread runtime.
- **A plain `#[test]` outside an imported module cannot be detected.** If a
  native target has a module that forgot `use maxwell::test;`, its built-in
  tests are not registered. Keep the explicit import or use `#[maxwell::test]`.
  Link guards cannot catch this case.

`cargo test` runs native targets through their libtest-compatible CLI, and
`cargo nextest` can list and invoke them the same way. The native private
protocol is used by Maxwell's own runner:

```sh
native --maxwell-list
native --maxwell-run '<module>::<test>' --report ./report.json
```

## The runner

Build the subcommand with `cargo install --path crates/maxwell-cli` (or use
`cargo run -p maxwell-cli --`). It is invoked as `cargo maxwell`:

```sh
cargo maxwell list [OPTIONS] [FILTER ...]
cargo maxwell run  [OPTIONS] [FILTER ...]   # `run` is the default
```

Discovery runs `cargo test --no-run --message-format=json` and collects every
test executable. Each binary is listed through `--maxwell-list`; ordinary
libtest binaries fall back to `--list --format terse`. For every selected test
the runner starts a fresh process, using package-relative working directories
and `CARGO_MANIFEST_DIR` just like `cargo test`. Native tests use
`--maxwell-run` plus a temporary report file; legacy tests use
`--exact <name> --nocapture`.

Run options include:

- worker count (`--test-threads`), per-test timeout (`--timeout`), retries
  (`--retries`, with later passes marked flaky), fail-fast;
- substring or exact filters, `--ignored` / `--include-ignored`, package
  selection (`-p`);
- concurrency groups (`--group-limit`), golden accept (`--accept`) and seed
  forwarding (`--seed`);
- compact output (`--compact` / `--hide-successes`) and `--json`.

The terminal report is a tree grouped by binary, module and test. Results are
rendered in deterministic order even though execution is concurrent. Failures
include captured output and a reproduction command. Invalid UTF-8 and aborted
or timed-out processes are reported as failed/aborted entries.

Design limits: there is no nextest-style filter-expression language, no test
dependency gating, no live progress bar, and `before_all` fixtures are not
part of process isolation. Group limits default to one concurrent test per
named group. Doctests remain with `cargo test --doc`.

## Property testing

`maxwell-prop` provides explicit, composable generators with integrated
shrinking. Generators may be written without macros using `Gen::for_all`,
`Property::and_then` and `Property::assert`:

```rust
use maxwell::prop::{Config, Property, r#gen, range};

fn reverse(xs: &[i32]) -> Vec<i32> {
    xs.iter().rev().copied().collect()
}

let prop = r#gen::vec(
        range::linear(0usize, 50),
        r#gen::i32(range::linear(-50, 50)),
    )
    .for_all()
    .and_then(|xs: &Vec<i32>| {
        Property::assert(reverse(&reverse(xs)) == *xs, "reverse twice")
    });
prop.check_with(Config::new().with_quiet(true)).unwrap();
```

`prop!` adds Hedgehog-like sequential binding as an optional convenience over
the same core:

```rust
use maxwell::test;

#[test]
fn reverse_twice() -> Result<(), maxwell::prop::Failure> {
    maxwell::prop::prop! {
        let xs = maxwell::prop::for_all!(gen::vec(
            range::linear(0usize, 100),
            gen::i32(range::linear(-100, 100)),
        ));
        let twice: Vec<i32> = xs.iter().rev().rev().copied().collect();
        maxwell::prop::assert_eq!(twice, *xs);
    }
    .named("reverse twice")
    .check_with(maxwell::prop::Config::new().with_quiet(true))
}
```

The macro supports top-level sequential `let` bindings and ordinary
statements/assertions. `for_all!` inside nested control flow is not rewritten;
use explicit `.and_then(...)` there. Generated bindings are references, and
property continuations are `'static`, so captures must be owned or `Copy`.
Inside `prop!`/`for_all!`, `gen` is accepted and rewritten to Rust 2024's
`r#gen`. Assertions attach source locations, diffs and annotations; failures
report seed, size, test count, shrink count, labels/coverage, minimal
counterexample values and a replayable configuration.

Other features:

- `Range::{constant, linear, linear_from, exponential, exponential_from}`;
  size grows bounds toward their maximum, and integer shrinking moves toward
  the range's origin.
- Generators for primitive integers/floats, bool, chars, strings, vectors,
  options, results, tuples, sets and maps; `filter`, `filter_map`, `flat_map`,
  `choice`, `frequency`, `recursive`, `prune`, and `shrink_with`.
- `Config` defaults to 100 tests, 100 discards, 1000 shrink attempts, a
  five-second shrink timeout and size up to 100. The default seed comes from
  `MAXWELL_SEED` when the runner sets it (decimal or `0x` hex), otherwise it is
  the built-in fixed seed. `Config::replay(seed, size)` replays one exact case;
  set `.with_quiet(true)` in tests that should not print reports to stderr.
- Sequential `StateMachine` testing via the `StateMachine` trait and
  `state_machine(...)`: command sequences are generated from the model and
  replayed through preconditions while shrinking, so invalid sequences are not
  proposed. Parallel state machines are not implemented.

Known limits: generated values require `Debug` for counterexample rendering;
collection/tuple generators require `Clone` for shared shrink branches; the
counterexample trace lists generated values without local variable names.
Coverage minima are checked after a successful run. Shrinking is greedy
depth-first within the configured budgets.

## Validity layer

The `validity` feature (default) adds `maxwell_prop::validity` and the derives
re-exported as `maxwell_prop::{Validate, GenUnchecked, GenValid}`:

```rust
use maxwell::prop::{GenValid, Seed, Validate, Validation};

#[derive(Debug, Clone, PartialEq)]
struct Even(i32);

impl Validate for Even {
    fn validate(&self) -> Validation {
        if self.0 % 2 == 0 {
            Validation::valid()
        } else {
            Validation::invalid(format!("{} is not even", self.0))
        }
    }
}

// GenUnchecked: structurally any representable value.
// GenValid: construct valid values directly, or filter the whole shrink tree.
impl maxwell::prop::GenUnchecked for Even {
    fn gen_unchecked() -> maxwell::prop::Gen<Self> {
        <i32 as maxwell::prop::GenUnchecked>::gen_unchecked().map(|v| Even(*v))
    }
}

impl GenValid for Even {
    fn gen_valid() -> maxwell::prop::Gen<Self> {
        maxwell::prop::validity::gen_valid_from(Self::gen_unchecked())
    }
}

#[derive(Debug, Clone, PartialEq, maxwell::prop::Validate,
         maxwell::prop::GenUnchecked, maxwell::prop::GenValid)]
struct Row {
    id: u32,
    values: Vec<Even>,
}

let row = Row::gen_valid().sample(10, Seed::from_word(7)).unwrap();
assert!(row.validate().is_valid());
```

`Validation` explains failures with paths such as `field \`values\` -> element
at index 1 -> violated: 3 is not even` and keeps up to 16 violations.
`GenUnchecked` assumes no user-defined semantic invariant; it cannot construct
values Rust itself forbids (for example `NonZeroU32(0)`). `GenValid` only emits
valid roots and prunes invalid shrink branches. For sparse outer invariants,
supply a direct generator with `#[gen_valid(from = path)]` or a manual
`GenValid` implementation; derived structural generation filters the whole
tree afterward.

Derive attributes: `#[validate(skip)]`, `#[validate(rename = "...")]`,
`#[gen_unchecked(weight = N)]`, `#[gen_valid(weight = N)]`, and
`#[gen_unchecked(from = path)]` / `#[gen_valid(from = path)]`. Structural
derives require fields to be `Clone`. Generated code resolves a direct
`maxwell-prop` dependency or, when only the facade is a dependency,
`maxwell::prop`.

Generic law helpers include `validity_property::<T>()`,
`gen_valid_only_produces_valid::<T>()`, `roundtrip`, `inverse_functions` and
`preserves_validity`. They return properties that can be checked normally.

## Golden tests

```rust
use maxwell::test;

#[maxwell::test]
fn greeting_is_stable() -> Result<(), maxwell::golden::GoldenFailure> {
    maxwell::golden::assert_text("tests/golden/greeting.txt", "hello\n")
}
```

- Relative paths resolve against `CARGO_MANIFEST_DIR`.
- Text comparison is exact bytes unless an opt-in normalizer is supplied
  (`normalize_crlf`, workspace-path helpers, or a custom function).
- A missing golden fails and is never created implicitly. A mismatch fails
  with a unified text diff or an offset/hex dump for bytes, and writes the
  actual output to `<golden>.new` atomically for inspection.
- Accept mode is enabled by `cargo maxwell run --accept`, which sets
  `MAXWELL_GOLDEN_ACCEPT=1`. It creates or atomically overwrites the golden,
  removes stale candidates, and still reports `Created` or `Updated`.
- `Golden::new(path)` exposes `.normalize_text(...)`, `.actual_suffix(...)`,
  `.mode(Mode::{Compare, Accept, ReadOnly})`, `.assert_text(...)` and
  `.assert_bytes(...)`. `assert_bytes` compares binary data.

Diff output falls back to whole-section replacement when an LCS table would
exceed four million cells. Atomic writes do not explicitly `fsync`.

## Spec style

`spec!` declares nested Hspec-style groups; each example becomes a separate
native harness leaf with a `describe` path in its display name:

```rust
use maxwell::spec::spec;

spec! {
    describe "A vector stack" {
        it "starts empty" {
            let stack: Vec<i32> = Vec::new();
            assert!(stack.is_empty());
        }
        it "pushes and pops" {
            let mut stack = Vec::new();
            stack.push(7);
            assert_eq!(stack.pop(), Some(7));
        }
        pending "reports its length" {
            assert_eq!(vec![1, 2, 3].len(), 3);
        }
    }
}

maxwell::main!();
```

The builder API (`Spec::describe`, `Spec::describe_with`, `it`, `fit`,
`pending`, `xit`, `after_each`, `it_should_panic*`, `Spec::check`) additionally
supports per-group typed `before_each` fixtures: a fresh fixture is made for
each example, passed by mutable reference, and dropped after teardown hooks.
Teardown runs even after panics. Pending examples are skipped; if anything is
focused, other examples are skipped as focused-out. An empty spec fails.
Examples return `()` or `Result<(), E: Debug>`; panics are captured with the
example name and location.

Limits: `spec!` covers plain examples, focus, pending and result-returning
bodies; typed fixtures, `after_each` and should-panic options are builder-only.
Macro examples record the macro invocation line rather than each declaration.
`after_each` hooks are shared `Fn` closures taking `&mut Fixture`. There is no
`before_all` or Gherkin layer. The in-process `Spec::check` renderer is
separate from the process-per-example native runner.

## Nix

The repository uses a dendritic flake: `flake.nix` contains inputs and one
`mkFlake` call, and every `.nix` file under `nix/` is a flake-parts module
imported with `import-tree`.

```sh
nix develop          # Rust toolchain, rustfmt, clippy, git, jq
nix build            # builds result/bin/cargo-maxwell and runs workspace tests
nix flake check      # evaluates checks and runs the workspace test check
nix flake show
```

Modules cover systems, the rust-overlay toolchain, a devshell, the
`cargo-maxwell` package and checks. The package uses
`rustPlatform.buildRustPackage` with `cargoLock.lockFile`; the check phase runs
`cargo test --workspace --locked`.

`nix/systems.nix` lists `x86_64-linux`, `aarch64-linux`, `x86_64-darwin` and
`aarch64-darwin`. The current `nixpkgs` unstable channel no longer supports
`x86_64-darwin`, so that attribute fails to evaluate on this input; supporting
Intel macOS would require an additional pinned channel. On Linux,
`nix flake show`, `nix build`, and `nix flake check` succeed.

`.envrc` contains `use flake` for direnv. There is no CI workflow.

## License

Dual-licensed under MIT OR Apache-2.0, as declared in the workspace manifest.
