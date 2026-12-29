# Maxwell architecture

Maxwell is split into small crates so the test framework's vocabulary, its
in-binary harness, test authoring APIs, and the external runner can evolve
independently. The architecture is layered around a serialized data model:
every layer either produces or consumes `maxwell-core` values.

## Layers

```
                 test authoring
   maxwell facade / maxwell-macros / maxwell-prop (+derive)
        maxwell-golden / maxwell-spec
                      |
                      v
          in-binary registration & execution
                  maxwell-harness
                      |
                      v   ListResponse / RunReport (JSON, protocol v1)
          external orchestration & reporting
          maxwell-runner / maxwell-cli / maxwell-libtest
```

### 1. Vocabulary: `maxwell-core`

`maxwell-core` contains no scheduling, process management, or framework logic.
It defines the data shared by the harness, runner, and reporters:

- `TestInfo` — metadata known without running a test: stable `id`, hierarchical
  `name`, `module`, source `file`/`line`, `TestKind` (`Unit`, `Property`,
  `Golden`, `Spec`), tags, ignored state/reason, `should_panic`, and an
  optional logical concurrency `group`.
- `RunReport` — what happened when a test ran: id/name, `Status` (`passed`,
  `failed`, `timed_out`, `aborted`, `skipped`), failure message, duration, and
  optional captured stdout/stderr.
- `TestResult` — the simple pass/fail payload returned by test bodies.
- `ListResponse` — the listing payload, carrying `PROTOCOL_VERSION` (currently
  `1`) so incompatible protocol changes are explicit.
- `maxwell_core::env` — shared environment variable names used to pass runner
  configuration to child test processes: `MAXWELL_SEED`,
  `MAXWELL_GOLDEN_ACCEPT`, `MAXWELL_TEST_ID`, and `MAXWELL_REPORT_PATH`.

Keeping these types in one dependency-free-of-logic crate means reporters and
the runner never need to depend on the procedural macro or the in-binary
harness, and the harness never needs to depend on scheduling or process code.

### 2. Registration and in-binary execution: `maxwell-macros` + `maxwell-harness`

Test functions live inside ordinary Rust test binaries. `maxwell-macros`
generates, for each `#[test]` / `#[maxwell::test]` function, two functions
(one that returns the test's `TestInfo` listing, one that runs the test by id)
and a `Registration` value placed in a `linkme::distributed_slice` named
`REGISTRATIONS`. Listing is pure: enumerating tests must never execute a test
body or its side effects.

Each generated registration also takes the address of a symbol emitted only
by `maxwell::main!()`. That link guard turns a test target that forgot the
native harness entry point into a link error instead of a binary that silently
runs zero tests.

`maxwell-harness` consumes the collected registrations:

- `all_tests()` collects, sorts, and deduplicates test ids (duplicate ids are an
  explicit error).
- `run_test(id)` finds the owning registration and turns panics,
  `Result` errors, and `#[should_panic]` expectations into a `RunReport`.
- `harness_main()` implements the CLI surface. It supports the native
  process-per-test mode (`--maxwell-run <id> --report <path>`) and the native
  JSON listing (`--maxwell-list`), and otherwise behaves enough like a libtest
  binary for `cargo test` / `cargo nextest` to run the target.
- Single-test native mode writes a `RunReport` as JSON when `--report` is
  supplied and exits `0` on pass / `1` on failure. The normal libtest-compatible
  mode exits `0` / `101`.

### 3. Test authoring APIs

The `maxwell` facade re-exports the core types, the test attribute, the prelude,
and `main!()`, and gates optional layers behind Cargo features:

- `maxwell-prop` (+ `maxwell-prop-derive`) — property-testing generators,
  combinators, `prop!`/`for_all!`, and the validity layer.
- `maxwell-golden` — golden-file comparison and accept behavior.
- `maxwell-spec` — Hspec-style hierarchical specs that register their leaves
  with the harness.

Property tests use a lazy rose tree per generated value, SplitMix seeds and a
continuation-passing property monad. `flat_map` joins the outer and inner
trees, so shrinking a value re-runs the dependent generator and shrinking a
dependent value keeps its parent fixed. `prop!` rewrites top-level sequential
bindings into the same combinator API. The `validity` layer structurally
derives validation and unchecked/valid generation, then filters the entire
shrink tree for the valid generator. Golden tests and spec examples register
through the same `Registration` interface as ordinary tests; spec examples
are individually schedulable leaves.

### 4. Orchestration and reporting: `maxwell-runner`, `maxwell-cli`, `maxwell-libtest`

The runner is an external process that treats each test binary as a service:

1. Discover test binaries in the workspace (Cargo metadata/integration test
   targets).
2. Invoke each binary with `--maxwell-list` and parse `ListResponse` JSON.
3. Select tests from the union of listings.
4. For each selected test, spawn a child process running
   `--maxwell-run <id> --report <path>`, passing the run's environment (for
   example a seed or golden-accept flag), enforcing timeouts, and reading the
   resulting `RunReport`.
5. Feed reports to reporters (terminal, JSON, future Tasty-like frontends).

`maxwell-cli` owns the `cargo-maxwell` binary and exposes `run` and `list`.
The scheduler runs one worker pool across all binaries, enforces per-test
timeouts, applies named group limits, supports fail-fast and retries, and
turns child output and reports into structured results for the terminal or
JSON reporter. `maxwell-libtest` parses libtest's terse listing and builds its
legacy invocation arguments. Standard libtest binaries go through that adapter;
native binaries use the richer protocol.

Test processes inherit the owning package's manifest directory both as their
working directory and as `CARGO_MANIFEST_DIR`, matching `cargo test`. This is
what makes relative paths in tests, especially golden files, independent of
the directory from which `cargo maxwell` was invoked.

## Why process-per-test?

Running each test in its own process is the core design choice of the native
runner:

- **Crash containment.** A panic is already caught in-process by
  `catch_unwind`, but aborts, stack overflows, and segfaults cannot be caught
  safely. Process isolation turns them into `aborted`/`failed` reports for one
  test instead of killing the whole test binary.
- **Global state isolation.** Tests that mutate process environment, current
  directory, signal handlers, locale, or global caches do not leak state into
  one another.
- **Hard timeouts.** The runner can kill a stuck test process and report
  `timed_out`; an in-process test loop cannot be forcibly interrupted.
- **Deterministic per-test configuration.** The runner supplies environment
  such as `MAXWELL_SEED`, `MAXWELL_GOLDEN_ACCEPT`, `MAXWELL_TEST_ID`, and
  `MAXWELL_REPORT_PATH` for exactly one test, so a seed-reproducing rerun and
  a golden accept apply to the intended case only.
- **Reliable capture and timing.** Output, exit status, and duration belong to
  one process and one `RunReport`, with no interleaving between concurrent
  tests.
- **Scheduling freedom.** The runner can parallelize across tests, map logical
  groups to concurrency limits, and isolate slow or flaky tests without
  changing test code.
- **Cheap listing.** Listing never executes a body, so the runner can build a
  complete test inventory before deciding what to run.

The tradeoff is process startup overhead and per-test setup cost. Maxwell
keeps the libtest-compatible in-process path working so `cargo test` remains
fast for day-to-day work, while the native runner uses process-per-test mode
when isolation, timeouts, and structured reporting matter.

## Protocol and invariants

- Protocol version is carried in `ListResponse.protocol` and must be bumped
  whenever an incompatible field changes.
- `--maxwell-list` writes JSON to stdout; the libtest-compatible `--list`
  remains text-oriented for Cargo/nextest.
- `--maxwell-run <id>` runs exactly that test id and returns a non-zero exit
  status on failure. With `--report <path>`, it also writes a JSON `RunReport`
  file (pretty-printed) for the runner to read.
- Listing is deterministic (sorted by id, then name) and errors on duplicate
  ids.
- Test ids are `module_path!()::function_name` for attribute tests; spec
  examples are expected to carry their `describe` path in `TestInfo.name`
  separated by ` > `.

## Current status

All crates in the workspace are implemented: core model and harness, test
attribute with a link guard, libtest adapter, process runner and CLI, property
testing with lazy integrated shrinking and sequential state machines, the
validity traits and derives, golden files, and Hspec-style specs.

Deliberate limits remain: parallel state machines, dependency gating,
nextest-style filter expressions, `before_all` fixtures, a Gherkin layer and
inline snapshot rewriting are out of scope. Doctests stay with `cargo test`.
See the README for usage and the compatibility document for shadowing and
runner details.
