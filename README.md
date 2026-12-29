# Maxwell

Maxwell is a Rust test framework and property-testing library.

Its defining features are:

- **Tasty-like reporting** with **spec-style** and **golden** tests.
- **A process-per-test runner** — `cargo maxwell` discovers every test binary in the workspace,
  lists tests, then runs tests concurrently in isolated child processes with per-test timeouts,
  retries and concurrency groups.
- **Hedgehog-style property testing** —
  - [explicit generators](#explicit-generators),
  - [integrated shrinking through lazy rose trees](#integrated-shrinking-through-lazy-rose-trees),
  - [deterministic SplitMix seeds](#deterministic-splitmix-seeds),
  - [coverage labels](#coverage-labels),
  - [replayable failures](#replayable-failures),
  - [sequential state machines](#sequential-state-machines).
- **Validity-style auto-generated properties** —
  - [explanatory `Validate` checks](#explanatory-validate-checks),
  - [unchecked versus valid generators](#unchecked-versus-valid-generators),
  - [derives for structural generation pruning](#derives-for-structural-generation-pruning),
  - [generic validity laws](#generic-validity-laws).

Ordinary libtest tests keep working: `cargo maxwell` adapts them without source changes.

Maxwell's native test macro speaks libtest's command line for `cargo test`.

See [`crates/maxwell-example/`](./crates/maxwell-example/) for example usage.

## How does it look?

![cargo maxwell showing colored, aligned test output](docs/screenshot.png)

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
| `maxwell-spec` | Function-built specs with `describe`/`describe_with` calls, typed setup functions and the `#[spec]` attribute. |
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

`maxwell-prop` implements Hedgehog-style property testing: properties generate
values explicitly, shrink failures through integrated trees, and report enough
context to reproduce them. The core is available without macros through
`Gen::for_all`, `Property::and_then` and `Property::assert`; `prop!` and
`for_all!` add sequential binding as an optional convenience.

### Explicit generators

Generators are composable `Gen<T>` values rather than implicit reflection.
Primitive generators accept `Range`s whose bounds grow with test size
(`constant`, `linear`, `linear_from`, `exponential`, `exponential_from`), and
combinators cover vectors, strings, options, results, tuples, sets and maps
plus `filter`, `filter_map`, `flat_map`, `choice`, `frequency`, `recursive`,
`prune` and `shrink_with`. Inside `prop!`/`for_all!`, `gen` is rewritten to
Rust 2024's `r#gen`; outside, import `maxwell::prop::r#gen`.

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
prop.check_with(Config::new().with_quiet(true)).expect("expected value");
```

The sequential form binds generated values as references and runs ordinary
statements against them:

```rust
let prop = maxwell::prop::prop! {
    let xs = maxwell::prop::for_all!(gen::vec(
        range::linear(0usize, 100),
        gen::i32(range::linear(-100, 100)),
    ));
    let twice: Vec<i32> = xs.iter().rev().rev().copied().collect();
    maxwell::prop::assert_eq!(twice, *xs);
};
```

`for_all!` inside nested control flow is not rewritten; use explicit
`.and_then(...)` there. Generated bindings are references, and property
continuations are `'static`, so captured values must be owned or `Copy`.

### Integrated shrinking through lazy rose trees

Each generator produces a lazy `Tree<T>`: a root value plus lazily expanded
children that are smaller candidates for the same value. A `Property`
continuation is re-run for each shrunk candidate, so dependent binds and
assertions stay coherent while shrinking. Filters prune invalid branches from
the tree instead of proposing them as candidates. Shrinking is greedy
depth-first within the configured attempt and time budgets.

```rust
let prop = maxwell::prop::prop! {
    let x = maxwell::prop::for_all!(gen::i32(range::linear(0, 100)));
    assert!(*x < 50);
};
let failure = prop
    .named("less than fifty")
    .check_with(maxwell::prop::Config::new().with_quiet(true))
    .expect_err("property should fail");
assert_eq!(failure.counterexample().expect("expected value"), &["50".to_string()]);
```

Known limits: generated values require `Debug` for counterexample rendering,
and collection/tuple generators require `Clone` for shared shrink branches.
The counterexample trace lists generated values without local variable names.

### Deterministic SplitMix seeds

All randomness flows from a `Seed` using SplitMix64. `Config` defaults to a
fixed built-in seed, overridden by `MAXWELL_SEED` when the runner passes
`--seed` (decimal or `0x` hex), so runs and failures are reproducible.
`Config::with_seed(seed)` fixes a full run; `Config::default` uses 100 tests,
100 discards, 1000 shrink attempts, a five-second shrink timeout and size up
to 100.

```rust
use maxwell::prop::{Config, Seed};

let config = Config::new()
    .with_seed(Seed::from_word(0x5eed))
    .with_tests(50)
    .with_quiet(true);
```

### Coverage labels

A journal collected during each property evaluation records distribution
labels, annotations and coverage requirements. `label!` adds a formatted label,
`collect(value)` records `value`'s display form, and `cover(percentage, label,
condition)` requires a percentage of successful tests to satisfy the
condition. Coverage minima are checked after a successful run; failure reports
include the sorted label distribution and coverage totals.

```rust
let prop = maxwell::prop::prop! {
    let x = maxwell::prop::for_all!(gen::bool());
    maxwell::prop::label!("a bool");
    maxwell::prop::collect(*x);
    maxwell::prop::cover(90.0, "saw a bool", *x || !*x);
    assert!(true);
};
```

### Replayable failures

A failed check produces a `Failure` carrying the message, source location,
annotations, equality diff, minimal counterexample and a `Report` with the
exact seed, size, test count, shrink count, label distribution and coverage.
The runner prints a replay configuration unless quiet mode is set.
`Config::replay(seed, size)` reruns one exact case instead of the normal loop.

```rust
let failing = maxwell::prop::prop! {
    let x = maxwell::prop::for_all!(gen::i32(range::linear(0, 100)));
    assert!(*x < 50);
};
let failure = failing
    .clone()
    .named("less than fifty")
    .check_with(maxwell::prop::Config::new().with_quiet(true))
    .expect_err("property should fail");
let report = failure.report().expect("expected value");
let replayed = failing.named("less than fifty").check_with(
    maxwell::prop::Config::replay(report.seed, report.size),
);
assert_eq!(
    replayed.expect_err("property should fail").counterexample(),
    failure.counterexample()
);
```

### Sequential state machines

`StateMachine` describes a model with an initial state, a `commands(state)`
generator, `precondition`, `transition` returning the next state and expected
response, an optional `postcondition`, and `execute` against a system under
test. `state_machine(machine, length_range, new_system)` or
`machine.property(...)` generates command sequences, creates a fresh system
for every test and shrink candidate, and checks responses and postconditions.
Shrinking explores shorter sequences and smaller commands while replaying
preconditions, so invalid sequences are pruned rather than proposed. Parallel
state machines are not implemented.

```rust
use maxwell::prop::{Config, Gen, StateMachine, r#gen, range};

#[derive(Clone, Debug)]
enum Cmd {
    Set(bool),
    Read,
}

struct Flag;

impl StateMachine for Flag {
    type State = bool;
    type Command = Cmd;
    type Response = bool;
    type System = bool;

    fn initial_state(&self) -> bool {
        false
    }

    fn commands(&self, _state: &bool) -> Gen<Cmd> {
        r#gen::choice(vec![
            r#gen::bool().map(|value| Cmd::Set(*value)),
            r#gen::constant(Cmd::Read),
        ])
    }

    fn precondition(&self, _state: &bool, _command: &Cmd) -> bool {
        true
    }

    fn transition(&self, state: &bool, command: &Cmd) -> (bool, bool) {
        let next = match command {
            Cmd::Set(value) => *value,
            Cmd::Read => *state,
        };
        (next, next)
    }

    fn execute(&self, system: &mut bool, command: &Cmd) -> bool {
        if let Cmd::Set(value) = command {
            *system = *value;
        }
        *system
    }
}

Flag.property(range::linear(0usize, 20), || false)
    .named("flag")
    .check_with(Config::new().with_quiet(true))
    .expect("expected value");
```

## Validity layer

The `validity` feature (default) adds `maxwell_prop::validity` and the derives
re-exported as `maxwell_prop::{Validate, GenUnchecked, GenValid}`. It is a Rust
take on Validity and genvalidity: validation explains why a value is invalid,
and generation separates unchecked from valid values.

### Explanatory `Validate` checks

`Validate::validate` returns a `Validation` value rather than a boolean. A
violation carries a path and message, and `Validation::{declare, and, delve,
all}` compose checks while keeping up to `MAX_VIOLATIONS` (16) failures.
Displaying a `Validation` shows paths such as
`field \`values\` -> element at index 1 -> violated: value must be even`.

```rust
use maxwell::prop::{Validate, Validation};

#[derive(Debug, Clone, PartialEq)]
struct Even(i32);

impl Validate for Even {
    fn validate(&self) -> Validation {
        Validation::declare("value must be even", self.0 % 2 == 0)
    }
}

let bad = Even(3);
assert_eq!(bad.validate().to_string(), "violated: value must be even");
let nested = Validation::valid().delve("field `count`", &bad);
assert!(nested.to_string().contains("field `count` -> violated"));
```

### Unchecked versus valid generators

`GenUnchecked` generates structurally without assuming user-defined semantic
invariants; it still cannot construct values Rust itself forbids, such as
`NonZeroU32(0)`. `GenValid` emits only values accepted by `Validate` and prunes
invalid shrink branches. `gen_valid_from(generator)` is the building block: it
filters roots with retries and filters the whole shrink tree. For sparse outer
invariants, implement `GenValid` directly or use `#[gen_valid(from = path)]`.

```rust
use maxwell::prop::{Gen, GenUnchecked, GenValid, Seed, Validate};

impl GenUnchecked for Even {
    fn gen_unchecked() -> Gen<Self> {
        <i32 as GenUnchecked>::gen_unchecked().map(|value| Even(*value))
    }
}

impl GenValid for Even {
    fn gen_valid() -> Gen<Self> {
        maxwell::prop::validity::gen_valid_from(<Even as GenUnchecked>::gen_unchecked())
    }
}

let value = Even::gen_valid().sample(10, Seed::from_word(7)).expect("expected value");
assert!(value.validate().is_valid());
```

### Derives for structural generation pruning

`#[derive(Validate)]`, `#[derive(GenUnchecked)]` and `#[derive(GenValid)]`
generate field-wise validation and generation. Derived `GenValid` composes the
fields' valid generators and applies `gen_valid_from`, so invalid roots are
retried and every invalid shrink branch is pruned; an outer invariant not
visible in the fields can still be enforced by implementing `Validate`
manually while deriving `GenValid`. Derive attributes are `#[validate(skip)]`,
`#[validate(rename = "...")]`, `#[gen_unchecked(weight = N)]`,
`#[gen_valid(weight = N)]`, `#[gen_unchecked(from = path)]` and
`#[gen_valid(from = path)]`. Structural derives require fields to be `Clone`.
Generated code resolves a direct `maxwell-prop` dependency or, through the
facade, `maxwell::prop`.

```rust
use maxwell::prop::{GenValid, Seed, Validate};

#[derive(Debug, Clone, PartialEq, maxwell::prop::Validate,
         maxwell::prop::GenUnchecked, maxwell::prop::GenValid)]
struct Row {
    id: u32,
    values: Vec<Even>,
}

let bad = Row { id: 1, values: vec![Even(2), Even(3)] };
let message = bad.validate().to_string();
assert!(message.contains("field `values`"));
assert!(message.contains("element at index 1"));

let row = Row::gen_valid().sample(10, Seed::from_word(7)).expect("expected value");
assert!(row.validate().is_valid());
```

### Generic validity laws

The validity module provides reusable generic properties:
`gen_valid_only_produces_valid::<T>()` (aliased as `validity_property::<T>()`)
checks roots and shrink-tree nodes; `roundtrip(encode, decode)` and its alias
`inverse_functions(f, g)` check `decode(encode(value)) == value`;
`preserves_validity(f)` checks that a valid input maps to a valid output.
Each returns a normal `Property<()>` checked with `Config`.

```rust
use maxwell::prop::{Config, Validate};

let config = Config::new().with_quiet(true);
maxwell::prop::validity_property::<Even>()
    .check_with(config.clone())
    .expect("expected value");
maxwell::prop::roundtrip(
    |value: &Even| value.0,
    |encoded: &i32| Even(*encoded),
)
.check_with(config)
.expect("expected value");
```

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

Specs are ordinary functions returning `Spec`. Groups come from `describe` /
`describe_with` calls, examples from `it`, and the `#[spec]` attribute registers
each example as its own harness leaf:

```rust
use maxwell::spec::{self, Spec};

mod stack {
    use super::*;

    struct Stack(Vec<i32>);

    fn new_stack() -> Stack {
        Stack(Vec::new())
    }

    fn after(stack: &mut Stack) {
        assert!(stack.0.len() <= 1, "fixture leaked between examples");
    }

    #[spec]
    fn behaviour() -> Spec {
        spec::group_with(new_stack, |stack| {
            stack.after_each(after);

            stack.it("starts empty", |stack| {
                assert!(stack.0.is_empty());
            });

            stack.describe("pushing and popping", |group| {
                group.it("pushes and pops", |stack| {
                    stack.0.push(7);
                    assert_eq!(stack.0.pop(), Some(7));
                });
            });

            stack
                .it("reports its length", |stack| {
                    stack.0.extend([1, 2, 3]);
                    assert_eq!(stack.0.len(), 3);
                })
                .ignore("length reporting is not implemented yet");
        })
    }
}

maxwell::main!();
```

The module path and suite function name form the outer group
(`stack::behaviour`), so `#[spec]` is the only macro needed. `use
maxwell::spec;` imports both the module and the attribute: Rust resolves `spec`
in the type namespace for `spec::group_with` and in the macro namespace for
`#[spec]`; `#[maxwell::spec]` and `#[maxwell_spec::spec]` also work.

Naming and ownership rules:

- `describe(name, |group| ...)` and `describe_with(name, setup, |group| ...)`
  are free functions; `group` / `group_with` make an unnamed root when the
  module path already provides the description. `Spec::describe*` methods are
  equivalent.
- `setup` and `after_each` take function pointers such as `Stack::new`, not
  capturing closures. Each example gets a fresh fixture by value and receives
  `&mut C`. Teardown is `Drop` plus hooks, which run even after a panic.
- Group closures run immediately while building the tree and may borrow local
  setup values. Example bodies are stored for later, are `FnOnce + 'static`,
  and can move owned values in. Complex test state belongs in the fixture type
  rather than in captured locals; this also keeps examples independent when
  each runs in its own process.
- `.ignore("reason")` matches `#[ignore = "..."]`. The reason is shown in
  reports and stored as `ignore_reason` on the harness leaf. There are no
  separate `pending`, `xit` or `focus` verbs.
- Built-in `assert!`, `assert_eq!` and `assert_ne!` are used as written. The
  spec runner catches the panic and adds the example path and source location;
  `assert_eq!` already reports both values. Assertion macros are not rewritten.
- Examples return `()` or `Result<(), E: Debug + Display>`. An empty spec is an
  error. `Spec::check` renders the tree in-process; the `#[spec]` attribute
  projects the same tree to one harness leaf per example.

Limits: there is no `before_all` or Gherkin layer, no focus shortcut (filter
the leaf instead), and a suite function is called both to list and to run
leaves, so it should only build the tree. The in-process `Spec::check` renderer
is separate from the process-per-example native runner.

## How to use this repository

The repository uses a dendritic flake: `flake.nix` contains inputs and one `mkFlake` call, and every
`.nix` file under `nix/` is a [flake-parts][flake-parts] module imported with [`import-tree`][it].

[flake-parts]: https://flake.parts
[it]: https://github.com/denful/import-tree

```sh
nix develop          # Rust toolchain, rustfmt, clippy, crate2nix, git, jq, just
nix build            # builds result/bin/cargo-maxwell through crate2nix
nix flake check      # builds the package, runs workspace tests and per-crate clippy
nix build .#clippy   # per-crate clippy over every workspace member, tests included
nix flake show
just screenshot      # regenerates docs/screenshot.png with headless Ghostty
just test-screenshot # checks the screenshot content and 800x480 dimensions
```

Modules cover systems, the rust-overlay toolchain, a devshell, the
`cargo-maxwell` package and checks. `Cargo.nix` is generated by crate2nix from
`Cargo.lock`; regenerate it with `crate2nix generate` after changing Cargo
manifests or the lockfile.

Crate2nix builds each dependency separately. Its generated derivations do not
carry Cargo workspace lints or `rust-version`, so the Nix module passes them to
`buildRustCrate` for workspace members and swaps `rustc` for `clippy-driver`
when building `.#clippy`. Each member is linted with all of its manifest
features, its test crate is built too, and the test binaries are invoked with
`--list` so linting and listing share one compile. Dependencies stay on the
normal cached Rust builds.

The workspace lints live in the root `Cargo.toml`:

```toml
[workspace.lints.clippy]
# Clippy spells the lint `expect_used`; `.expect()` stays allowed.
expect_used = "allow"
unwrap_used = "deny"
```

Every member inherits them with `[lints] workspace = true`. `unwrap_used`
also covers test targets: `cargo clippy --workspace --all-targets --all-features
-- -D warnings` and `nix build .#clippy` fail on an `.unwrap()` in a test.
Tests use `.expect("...")` instead. This was confirmed by planting an
`.unwrap()` in a test and observing the crate2nix clippy check fail with
`-A clippy::expect_used -D clippy::unwrap_used` before removing it.

## License

Dual-licensed under MIT OR Apache-2.0.
