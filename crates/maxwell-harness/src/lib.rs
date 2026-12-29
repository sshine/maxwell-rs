//! The in-binary half of Maxwell.
//!
//! Test attributes place [`Registration`] values in a linker-collected slice.
//! The harness can then list tests, run a single test by id (the runner's
//! process-per-test mode), or behave enough like libtest for `cargo test` and
//! `cargo nextest`.

use linkme::distributed_slice;
use maxwell_core::{ListResponse, RunReport, Status, TestId, TestInfo, TestResult};
use std::io::Write as _;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::Instant;

/// A registration is one statically-known test or a dynamically-built group
/// (for example a spec tree). Both operations are pure with respect to test
/// execution: listing must never run a test body.
#[derive(Clone, Copy)]
pub struct Registration {
    /// Called to enumerate this registration's runnable leaves.
    pub list: fn() -> Vec<TestInfo>,
    /// Called with a test id. Returns `None` for an id it does not own.
    pub run: fn(&str) -> Option<RunReport>,
    /// References a symbol emitted only by `maxwell::main!()`. Taking its
    /// address makes a target that forgot the native harness fail to link
    /// instead of silently running zero tests.
    pub harness_guard: &'static u8,
}

#[distributed_slice]
pub static REGISTRATIONS: [Registration];

/// Conversion used by generated test wrappers. Supported test signatures
/// return either `()` or `Result<(), E: Debug>`.
pub trait IntoTestResult {
    fn into_test_result(self) -> Result<(), String>;
}

impl IntoTestResult for () {
    fn into_test_result(self) -> Result<(), String> {
        Ok(())
    }
}

impl<E: std::fmt::Debug + std::fmt::Display> IntoTestResult for Result<(), E> {
    fn into_test_result(self) -> Result<(), String> {
        self.map_err(|error| format!("test returned an error:\n{error}"))
    }
}

/// Function form used by generated wrappers.
pub fn into_test_result<T: IntoTestResult>(value: T) -> Result<(), String> {
    value.into_test_result()
}

fn panic_message(payload: Box<dyn std::any::Any + Send>) -> String {
    if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else if let Some(message) = payload.downcast_ref::<&str>() {
        (*message).to_string()
    } else {
        "test panicked with a non-string payload".to_string()
    }
}

/// Run one test function, translating panics and `Result` errors into a
/// structured report.
///
/// `expected_panic` is `Some(None)` for a bare `#[should_panic]` and
/// `Some(Some(text))` for `#[should_panic(expected = "...")]`.
pub fn run_case<F>(
    id: &str,
    name: &str,
    should_panic: bool,
    expected_panic: Option<&str>,
    body: F,
) -> RunReport
where
    F: FnOnce() -> Result<(), String>,
{
    let started = Instant::now();
    let outcome = catch_unwind(AssertUnwindSafe(body));
    let elapsed = started.elapsed();
    let duration_ms = elapsed.as_millis() as u64;
    let duration_us = Some(elapsed.as_micros() as u64);
    let (status, mut message) = match (should_panic, outcome) {
        (false, Ok(Ok(()))) => (Status::Passed, String::new()),
        (false, Ok(Err(message))) => (Status::Failed, message),
        (false, Err(payload)) => (
            Status::Failed,
            format!("panicked: {}", panic_message(payload)),
        ),
        (true, Ok(Ok(()))) => (
            Status::Failed,
            "test did not panic, but #[should_panic] was declared".to_string(),
        ),
        (true, Ok(Err(message))) => (
            Status::Failed,
            format!("test returned an error instead of panicking: {message}"),
        ),
        (true, Err(payload)) => {
            let panic = panic_message(payload);
            match expected_panic {
                Some(expected) if !panic.contains(expected) => (
                    Status::Failed,
                    format!(
                        "test panicked with {panic:?}, which does not contain expected panic {expected:?}"
                    ),
                ),
                _ => (Status::Passed, String::new()),
            }
        }
    };
    if status == Status::Failed {
        message.push_str(&format!("\n  at {name}"));
    }
    RunReport {
        id: id.to_string(),
        name: name.to_string(),
        status,
        message,
        duration_ms,
        duration_us,
        stdout: String::new(),
        stderr: String::new(),
    }
}

/// Re-export so generated code can build `TestResult` without depending on
/// `maxwell-core` directly.
pub fn pass() -> TestResult {
    TestResult::pass()
}

/// Run a body and return a failure report rather than panicking. Useful for
/// property helpers and custom test adapters.
pub fn run_function<F>(id: &str, name: &str, body: F) -> RunReport
where
    F: FnOnce() -> Result<(), String>,
{
    run_case(id, name, false, None, body)
}

/// All registered tests, deduplicated by id and sorted for deterministic
/// listing. A duplicate id is a programming error and is reported explicitly.
pub fn all_tests() -> Result<Vec<TestInfo>, String> {
    let mut tests: Vec<TestInfo> = Vec::new();
    for registration in REGISTRATIONS.iter() {
        tests.extend((registration.list)());
    }
    tests.sort_by(|a, b| a.id.cmp(&b.id).then_with(|| a.name.cmp(&b.name)));
    for pair in tests.windows(2) {
        if pair[0].id == pair[1].id {
            return Err(format!(
                "duplicate test id `{}` (from `{}` and `{}`)",
                pair[0].id, pair[0].name, pair[1].name
            ));
        }
    }
    Ok(tests)
}

/// Run one registered test by id.
pub fn run_test(id: &str) -> Result<RunReport, String> {
    let info = all_tests()?
        .into_iter()
        .find(|test| test.id == id)
        .ok_or_else(|| format!("no test registered with id `{id}`"))?;
    for registration in REGISTRATIONS.iter() {
        if let Some(mut report) = (registration.run)(&info.id) {
            if report.name.is_empty() {
                report.name = info.name;
            }
            return Ok(report);
        }
    }
    Err(format!(
        "test `{id}` was listed but no registration could run it"
    ))
}

/// Native protocol: write a JSON listing to stdout.
pub fn print_native_listing() -> Result<(), String> {
    let response = ListResponse::new(all_tests()?);
    println!(
        "{}",
        serde_json::to_string(&response).map_err(|e| e.to_string())?
    );
    Ok(())
}

fn print_libtest_listing(tests: &[TestInfo]) {
    for test in tests {
        println!("{}: test", test.id);
    }
}

/// The libtest-compatible runner used by `cargo test`, `cargo nextest` and a
/// bare invocation of a native test binary. Maxwell's own runner uses
/// `--maxwell-run` instead, so it can keep progress and user output separate.
fn run_libtest_compatible(args: &[String]) -> i32 {
    if args.iter().any(|arg| arg == "--maxwell-list") {
        return match print_native_listing() {
            Ok(()) => 0,
            Err(error) => {
                eprintln!("maxwell: {error}");
                101
            }
        };
    }

    let tests = match all_tests() {
        Ok(tests) => tests,
        Err(error) => {
            eprintln!("maxwell: {error}");
            return 101;
        }
    };

    let mut list = false;
    let mut exact = false;
    let mut ignored = false;
    let mut include_ignored = false;
    let mut filters: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--list" => list = true,
            "--exact" => exact = true,
            "--ignored" => ignored = true,
            "--include-ignored" => include_ignored = true,
            "--format" => {
                if i + 1 < args.len() {
                    i += 1;
                }
            }
            "--test-threads" | "--color" | "--logfile" | "--report-time" => {
                if i + 1 < args.len() {
                    i += 1;
                }
            }
            "--nocapture" | "--show-output" | "--quiet" | "-q" | "--test" | "--bench" => {}
            arg if arg.starts_with('-') => {}
            arg => filters.push(arg.to_string()),
        }
        i += 1;
    }

    if list {
        print_libtest_listing(&tests);
        return 0;
    }

    let selected: Vec<TestInfo> = tests
        .into_iter()
        .filter(|test| {
            // Default: non-ignored tests run and ignored ones are reported as
            // ignored. `--ignored`: only ignored tests are selected and run.
            // `--include-ignored`: everything is selected and run.
            if ignored && !include_ignored && !test.ignored {
                return false;
            }
            filters.is_empty()
                || filters.iter().any(|filter| {
                    if exact {
                        test.id == *filter || test.name == *filter
                    } else {
                        test.id.contains(filter) || test.name.contains(filter)
                    }
                })
        })
        .collect();

    if selected.is_empty() {
        println!(
            "running 0 tests\n\ntest result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out"
        );
        return 0;
    }

    let mut failed = 0usize;
    let mut passed = 0usize;
    let mut skipped = 0usize;
    println!("running {} tests", selected.len());
    for test in selected {
        if test.ignored && !ignored && !include_ignored {
            match &test.ignore_reason {
                Some(reason) if !reason.is_empty() => {
                    println!("test {} ... ignored, {reason}", test.id)
                }
                _ => println!("test {} ... ignored", test.id),
            }
            skipped += 1;
            continue;
        }
        match run_test(&test.id) {
            Ok(report) => match report.status {
                Status::Passed => {
                    println!("test {} ... ok", test.id);
                    passed += 1;
                }
                _ => {
                    println!("test {} ... FAILED", test.id);
                    if !report.message.is_empty() {
                        eprintln!("\n---- {} ----\n{}\n", report.name, report.message);
                    }
                    failed += 1;
                }
            },
            Err(error) => {
                println!("test {} ... FAILED", test.id);
                eprintln!("{error}");
                failed += 1;
            }
        }
    }
    println!(
        "\ntest result: {}. {passed} passed; {failed} failed; {skipped} ignored; 0 measured; 0 filtered out",
        if failed == 0 { "ok" } else { "FAILED" }
    );
    if failed == 0 { 0 } else { 101 }
}

fn run_one_native(id: &str, report_path: Option<&str>) -> i32 {
    let report = match run_test(id) {
        Ok(report) => report,
        Err(error) => {
            eprintln!("maxwell: {error}");
            return 101;
        }
    };
    if let Some(path) = report_path {
        match std::fs::write(path, serde_json::to_vec_pretty(&report).unwrap_or_default()) {
            Ok(()) => {}
            Err(error) => {
                eprintln!("maxwell: could not write report to {path}: {error}");
                return 101;
            }
        }
    }
    if !report.message.is_empty() {
        eprintln!("{}", report.message);
    }
    if report.status == Status::Passed {
        0
    } else {
        1
    }
}

/// Entry point called by `maxwell::main!()`. Parses the small CLI surface
/// shared with libtest and the private single-test mode used by the runner.
pub fn harness_main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = if let Some(position) = args.iter().position(|arg| arg == "--maxwell-run") {
        let id = args.get(position + 1).cloned().unwrap_or_default();
        let report_path = args
            .iter()
            .position(|arg| arg == "--report")
            .and_then(|index| args.get(index + 1))
            .map(String::as_str);
        run_one_native(&id, report_path)
    } else {
        run_libtest_compatible(&args)
    };
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();
    std::process::exit(code);
}

/// Read a report written by `--maxwell-run`, for the runner and tests.
pub fn read_report(path: &std::path::Path) -> Result<RunReport, String> {
    let bytes =
        std::fs::read(path).map_err(|e| format!("reading report {}: {e}", path.display()))?;
    serde_json::from_slice(&bytes).map_err(|e| format!("parsing report {}: {e}", path.display()))
}

/// The id type used by registration wrappers.
pub fn test_id(module_path: &str, name: &str) -> TestId {
    format!("{module_path}::{name}")
}
