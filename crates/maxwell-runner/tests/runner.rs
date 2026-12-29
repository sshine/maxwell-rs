#![cfg(unix)]

use maxwell_core::Status;
use maxwell_runner::{
    CargoInvocation, RunOptions, RunOutcome, TestBinary, TestFilter, discover_binaries,
    discover_suites, list_suite, run_suites,
};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

static NEXT_DIR: AtomicU64 = AtomicU64::new(0);
static TEST_LOCK: Mutex<()> = Mutex::new(());

fn test_guard() -> MutexGuard<'static, ()> {
    TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let serial = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "maxwell-runner-test-{}-{label}-{serial}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("creating test temp directory");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn write_script(dir: &Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    fs::write(&path, body).expect("writing fixture script");
    let mut permissions = fs::metadata(&path)
        .expect("reading fixture metadata")
        .permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&path, permissions).expect("setting fixture executable bit");
    path
}

fn shell_quote(text: &str) -> String {
    if !text.is_empty()
        && text
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "-_./:@%+=,".contains(character))
    {
        text.to_string()
    } else {
        format!("'{}'", text.replace('\'', "'\\''"))
    }
}

fn binary(executable: &Path) -> TestBinary {
    TestBinary {
        package: Some("demo".to_string()),
        target: "fixture".to_string(),
        executable: executable.to_path_buf(),
        kind: vec!["test".to_string()],
    }
}

fn find<'a>(outcome: &'a RunOutcome, id: &str) -> &'a maxwell_runner::TestResultEntry {
    outcome
        .results
        .iter()
        .find(|entry| entry.test.info.id == id)
        .unwrap_or_else(|| panic!("missing result for `{id}`"))
}

fn native_fixture_script() -> &'static str {
    r#"#!/bin/sh
if [ "$1" = "--maxwell-list" ]; then
  cat <<'JSON'
{"protocol":1,"tests":[
 {"id":"suite::passes","name":"passes","module":"suite","file":"native.rs","line":1,"kind":"Unit"},
 {"id":"suite::fails","name":"fails","module":"suite","file":"native.rs","line":2,"kind":"Unit"},
 {"id":"suite::ignored","name":"ignored","module":"suite","file":"native.rs","line":3,"kind":"Unit","ignored":true,"ignore_reason":"later"}
]}
JSON
  exit 0
fi
if [ "$1" = "--maxwell-run" ]; then
  id="$2"
  report="$4"
  case "$id" in
    suite::passes)
      printf 'pass stdout\n'
      printf 'pass stderr\n' >&2
      printf '{"id":"%s","name":"passes","status":"passed","message":"","duration_ms":3}\n' "$id" > "$report"
      exit 0
      ;;
    suite::fails)
      printf 'failure stdout\n'
      printf 'failure stderr\n' >&2
      printf '{"id":"%s","name":"fails","status":"failed","message":"boom","duration_ms":4}\n' "$id" > "$report"
      exit 1
      ;;
    suite::ignored)
      printf 'ignored stdout\n'
      printf '{"id":"%s","name":"ignored","status":"passed","message":"","duration_ms":1}\n' "$id" > "$report"
      exit 0
      ;;
  esac
fi
exit 99
"#
}

#[test]
fn native_fixture_lists_runs_captures_and_skips_ignored() {
    let _guard = test_guard();
    let dir = TempDir::new("native");
    let script = write_script(dir.path(), "fixture.sh", native_fixture_script());
    let binary = binary(&script);

    let suite = list_suite(&binary).expect("listing native fixture");
    assert!(suite.native);
    assert_eq!(suite.tests.len(), 3);
    assert_eq!(suite.tests[0].id, "suite::fails");
    assert!(suite.tests[1].ignored);
    assert_eq!(suite.tests[1].ignore_reason.as_deref(), Some("later"));

    let outcome = run_suites(
        std::slice::from_ref(&suite),
        &RunOptions {
            workers: 2,
            ..RunOptions::default()
        },
    );
    assert!(!outcome.success());
    assert_eq!(outcome.total(), 3);
    assert_eq!(outcome.passed(), 1);
    assert_eq!(outcome.failed(), 1);
    assert_eq!(outcome.skipped(), 1);

    let passes = find(&outcome, "suite::passes");
    assert_eq!(passes.status, Status::Passed);
    assert_eq!(passes.duration_ms, 3);
    assert!(passes.stdout.contains("pass stdout"));
    assert!(passes.stderr.contains("pass stderr"));

    let fails = find(&outcome, "suite::fails");
    assert_eq!(fails.status, Status::Failed);
    assert_eq!(fails.message, "boom");
    assert!(fails.stdout.contains("failure stdout"));
    assert!(fails.stderr.contains("failure stderr"));

    let ignored = find(&outcome, "suite::ignored");
    assert_eq!(ignored.status, Status::Skipped);
    assert_eq!(ignored.message, "later");
    assert_eq!(ignored.attempts, 0);

    let only_passes = run_suites(
        std::slice::from_ref(&suite),
        &RunOptions {
            filter: TestFilter {
                patterns: vec!["passes".to_string()],
                ..TestFilter::default()
            },
            ..RunOptions::default()
        },
    );
    assert_eq!(only_passes.total(), 1);
    assert_eq!(only_passes.results[0].test.info.id, "suite::passes");

    let with_ignored = run_suites(
        std::slice::from_ref(&suite),
        &RunOptions {
            filter: TestFilter {
                include_ignored: true,
                ..TestFilter::default()
            },
            ..RunOptions::default()
        },
    );
    assert_eq!(find(&with_ignored, "suite::ignored").status, Status::Passed);
    assert_eq!(with_ignored.passed(), 2);

    let only_ignored = run_suites(
        std::slice::from_ref(&suite),
        &RunOptions {
            filter: TestFilter {
                ignored: true,
                ..TestFilter::default()
            },
            ..RunOptions::default()
        },
    );
    assert_eq!(only_ignored.total(), 1);
    assert_eq!(only_ignored.results[0].test.info.id, "suite::ignored");
}

#[test]
fn legacy_fixture_falls_back_to_terse_listing_and_captures_failure_output() {
    let _guard = test_guard();
    let dir = TempDir::new("legacy");
    let script = write_script(
        dir.path(),
        "legacy.sh",
        r#"#!/bin/sh
if [ "$1" = "--maxwell-list" ]; then
  echo "unrecognized option '--maxwell-list'" >&2
  exit 101
fi
if [ "$1" = "--list" ]; then
  cat <<'LIST'
legacy::passes: test
legacy::fails: test
top_level: test
LIST
  exit 0
fi
if [ "$1" = "--exact" ]; then
  name="$2"
  case "$name" in
    legacy::passes)
      echo "legacy pass out"
      exit 0
      ;;
    legacy::fails)
      echo "legacy fail out"
      echo "legacy fail err" >&2
      exit 101
      ;;
    top_level)
      echo "top level out"
      exit 0
      ;;
  esac
fi
exit 99
"#,
    );
    let binary = binary(&script);
    let suite = list_suite(&binary).expect("listing legacy fixture");
    assert!(!suite.native);
    assert_eq!(suite.tests.len(), 3);
    let fails_info = suite
        .tests
        .iter()
        .find(|test| test.id == "legacy::fails")
        .expect("legacy failure test listed");
    assert_eq!(fails_info.name, "fails");
    assert_eq!(fails_info.module, "legacy");
    let top_info = suite
        .tests
        .iter()
        .find(|test| test.id == "top_level")
        .expect("top-level test listed");
    assert_eq!(top_info.name, "top_level");
    assert_eq!(top_info.module, "");

    let outcome = run_suites(std::slice::from_ref(&suite), &RunOptions::default());
    assert!(!outcome.success());
    assert_eq!(outcome.total(), 3);
    assert_eq!(outcome.passed(), 2);
    assert_eq!(outcome.failed(), 1);

    let fails = find(&outcome, "legacy::fails");
    assert_eq!(fails.status, Status::Failed);
    assert!(fails.message.contains("legacy fail out"));
    assert!(fails.message.contains("legacy fail err"));
    assert!(fails.stdout.contains("legacy fail out"));
    assert!(fails.stderr.contains("legacy fail err"));

    let passes = find(&outcome, "legacy::passes");
    assert_eq!(passes.status, Status::Passed);
    assert!(passes.stdout.contains("legacy pass out"));
}

#[test]
fn timeout_kills_process_and_reports_timed_out() {
    let _guard = test_guard();
    let dir = TempDir::new("timeout");
    let script = write_script(
        dir.path(),
        "timeout.sh",
        r#"#!/bin/sh
if [ "$1" = "--maxwell-list" ]; then
  printf '%s\n' '{"protocol":1,"tests":[{"id":"suite::hangs","name":"hangs","module":"suite","file":"t.rs","line":1,"kind":"Unit"}]}'
  exit 0
fi
if [ "$1" = "--maxwell-run" ]; then
  printf 'before hanging\n'
  exec sleep 5
fi
exit 99
"#,
    );
    let suite = list_suite(&binary(&script)).expect("listing timeout fixture");
    let started = Instant::now();
    let outcome = run_suites(
        &[suite],
        &RunOptions {
            workers: 1,
            timeout: Some(Duration::from_millis(120)),
            ..RunOptions::default()
        },
    );
    assert!(started.elapsed() < Duration::from_secs(2));
    assert_eq!(outcome.total(), 1);
    let entry = &outcome.results[0];
    assert_eq!(entry.status, Status::TimedOut);
    assert!(entry.message.contains("timed out"));
    assert!(entry.stdout.contains("before hanging"));
    assert!(!outcome.success());
}

#[test]
fn missing_native_report_is_reported_as_aborted() {
    let _guard = test_guard();
    let dir = TempDir::new("abort");
    let script = write_script(
        dir.path(),
        "abort.sh",
        r#"#!/bin/sh
if [ "$1" = "--maxwell-list" ]; then
  printf '%s\n' '{"protocol":1,"tests":[{"id":"suite::aborts","name":"aborts","module":"suite","file":"t.rs","line":1,"kind":"Unit"}]}'
  exit 0
fi
if [ "$1" = "--maxwell-run" ]; then
  printf 'crash out\n'
  printf 'crash err\n' >&2
  exit 101
fi
exit 99
"#,
    );
    let suite = list_suite(&binary(&script)).expect("listing abort fixture");
    let outcome = run_suites(&[suite], &RunOptions::default());
    assert_eq!(outcome.total(), 1);
    let entry = &outcome.results[0];
    assert_eq!(entry.status, Status::Aborted);
    assert!(entry.message.contains("without writing a report"));
    assert!(entry.stdout.contains("crash out"));
    assert!(entry.stderr.contains("crash err"));
}

#[test]
fn fail_fast_cancels_not_yet_started_tests() {
    let _guard = test_guard();
    let dir = TempDir::new("failfast");
    let script = write_script(
        dir.path(),
        "failfast.sh",
        r#"#!/bin/sh
if [ "$1" = "--maxwell-list" ]; then
  printf '%s\n' '{"protocol":1,"tests":[{"id":"suite::first_fails","name":"first_fails","module":"suite","file":"t.rs","line":1,"kind":"Unit"},{"id":"suite::second_sleeps","name":"second_sleeps","module":"suite","file":"t.rs","line":2,"kind":"Unit"}]}'
  exit 0
fi
if [ "$1" = "--maxwell-run" ]; then
  id="$2"
  report="$4"
  if [ "$id" = "suite::first_fails" ]; then
    printf '{"id":"%s","name":"first_fails","status":"failed","message":"boom","duration_ms":1}\n' "$id" > "$report"
    exit 1
  fi
  exec sleep 5
fi
exit 99
"#,
    );
    let suite = list_suite(&binary(&script)).expect("listing fail-fast fixture");
    let started = Instant::now();
    let outcome = run_suites(
        &[suite],
        &RunOptions {
            workers: 1,
            fail_fast: true,
            timeout: Some(Duration::from_millis(500)),
            ..RunOptions::default()
        },
    );
    assert!(started.elapsed() < Duration::from_secs(1));
    assert!(outcome.fail_fast_triggered);
    assert_eq!(outcome.cancelled, 1);
    assert_eq!(outcome.total(), 2);
    assert_eq!(find(&outcome, "suite::first_fails").status, Status::Failed);
    let cancelled = find(&outcome, "suite::second_sleeps");
    assert_eq!(cancelled.status, Status::Skipped);
    assert!(cancelled.message.contains("cancelled by fail-fast"));
}

#[test]
fn retries_mark_a_retried_pass_as_flaky() {
    let _guard = test_guard();
    let dir = TempDir::new("retry");
    let counter = dir.path().join("counter.txt");
    let body = format!(
        r#"#!/bin/sh
if [ "$1" = "--maxwell-list" ]; then
  printf '%s\n' '{{"protocol":1,"tests":[{{"id":"suite::flaky","name":"flaky","module":"suite","file":"t.rs","line":1,"kind":"Unit"}}]}}'
  exit 0
fi
if [ "$1" = "--maxwell-run" ]; then
  id="$2"
  report="$4"
  counter_file={counter}
  count=0
  if [ -f "$counter_file" ]; then
    count=$(cat "$counter_file")
  fi
  count=$((count + 1))
  printf '%s' "$count" > "$counter_file"
  if [ "$count" -eq 1 ]; then
    printf '{{"id":"%s","name":"flaky","status":"failed","message":"first try","duration_ms":2}}\n' "$id" > "$report"
    exit 1
  fi
  printf '{{"id":"%s","name":"flaky","status":"passed","message":"","duration_ms":2}}\n' "$id" > "$report"
  exit 0
fi
exit 99
"#,
        counter = shell_quote(&counter.to_string_lossy())
    );
    let script = write_script(dir.path(), "retry.sh", &body);
    let suite = list_suite(&binary(&script)).expect("listing retry fixture");
    let outcome = run_suites(
        &[suite],
        &RunOptions {
            workers: 1,
            retries: 1,
            ..RunOptions::default()
        },
    );
    assert!(outcome.success());
    assert_eq!(outcome.total(), 1);
    let entry = &outcome.results[0];
    assert_eq!(entry.status, Status::Passed);
    assert!(entry.flaky);
    assert_eq!(entry.attempts, 2);
    assert_eq!(outcome.flaky(), 1);
}

#[test]
fn group_limit_serializes_tests_in_the_same_group() {
    let _guard = test_guard();
    let dir = TempDir::new("group");
    let log = dir.path().join("events.log");
    let body = format!(
        r#"#!/bin/sh
if [ "$1" = "--maxwell-list" ]; then
  printf '%s\n' '{{"protocol":1,"tests":[{{"id":"suite::a","name":"a","module":"suite","file":"t.rs","line":1,"kind":"Unit","group":"database"}},{{"id":"suite::b","name":"b","module":"suite","file":"t.rs","line":2,"kind":"Unit","group":"database"}}]}}'
  exit 0
fi
if [ "$1" = "--maxwell-run" ]; then
  id="$2"
  report="$4"
  log_file={log}
  printf 'start %s\n' "$id" >> "$log_file"
  sleep 0.08
  printf 'end %s\n' "$id" >> "$log_file"
  printf '{{"id":"%s","name":"%s","status":"passed","message":"","duration_ms":80}}\n' "$id" "$id" > "$report"
  exit 0
fi
exit 99
"#,
        log = shell_quote(&log.to_string_lossy())
    );
    let script = write_script(dir.path(), "group.sh", &body);
    let suite = list_suite(&binary(&script)).expect("listing group fixture");
    let outcome = run_suites(
        &[suite],
        &RunOptions {
            workers: 2,
            group_limit: 1,
            ..RunOptions::default()
        },
    );
    assert!(outcome.success());
    assert_eq!(outcome.passed(), 2);
    let events = fs::read_to_string(&log).expect("reading group event log");
    let lines: Vec<&str> = events.lines().collect();
    assert_eq!(
        lines,
        vec![
            "start suite::a",
            "end suite::a",
            "start suite::b",
            "end suite::b",
        ]
    );
}

#[test]
fn discovery_runs_the_configured_cargo_command_and_lists_its_artifacts() {
    let _guard = test_guard();
    let dir = TempDir::new("discover");
    let fixture = write_script(dir.path(), "fixture.sh", native_fixture_script());
    let body = format!(
        r#"#!/bin/sh
printf '%s\n' '{{"reason":"compiler-artifact","package_id":"path+file:///work/demo#demo@0.1.0","manifest_path":"/work/demo/Cargo.toml","target":{{"name":"fixture","kind":["test"]}},"profile":{{"test":true}},"executable":"{}"}}'
"#,
        fixture.display()
    );
    let cargo = write_script(dir.path(), "fake-cargo.sh", &body);
    let invocation =
        CargoInvocation::new(cargo.to_string_lossy().into_owned(), Vec::<String>::new());
    let binaries = discover_binaries(&invocation).expect("discovering fixture binary");
    assert_eq!(binaries.len(), 1);
    assert_eq!(binaries[0].package.as_deref(), Some("demo"));
    assert_eq!(binaries[0].target, "fixture");
    assert_eq!(binaries[0].executable, fixture);

    let suites = discover_suites(&invocation).expect("discovering fixture suites");
    assert_eq!(suites.len(), 1);
    assert!(suites[0].native);
    assert_eq!(suites[0].tests.len(), 3);
}
