#![cfg(unix)]

use serde_json::Value;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};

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
            "maxwell-cli-test-{}-{label}-{serial}",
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
    fs::write(&path, body).expect("writing script");
    let mut permissions = fs::metadata(&path)
        .expect("reading script metadata")
        .permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&path, permissions).expect("making script executable");
    path
}

fn write_fixture(dir: &Path) -> PathBuf {
    write_script(
        dir,
        "fixture.sh",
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
      printf 'seed=%s accept=%s\n' "$MAXWELL_SEED" "$MAXWELL_GOLDEN_ACCEPT"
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
      printf '{"id":"%s","name":"ignored","status":"passed","message":"","duration_ms":1}\n' "$id" > "$report"
      exit 0
      ;;
  esac
fi
exit 99
"#,
    )
}

fn write_fake_cargo(dir: &Path, fixture: &Path) -> PathBuf {
    let body = format!(
        r#"#!/bin/sh
printf '%s\n' '{{"reason":"compiler-artifact","package_id":"path+file:///work/demo#demo@0.1.0","manifest_path":"/work/demo/Cargo.toml","target":{{"name":"fixture","kind":["test"]}},"profile":{{"test":true}},"executable":"{}"}}'
"#,
        fixture.display()
    );
    write_script(dir, "cargo", &body)
}

fn run_cli(dir: &Path, args: &[&str]) -> Output {
    let binary = env!("CARGO_BIN_EXE_cargo-maxwell");
    let path = format!(
        "{}:{}",
        dir.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    Command::new(binary)
        .args(args)
        .env("PATH", path)
        .env_remove("NO_COLOR")
        .output()
        .expect("running cargo-maxwell")
}

#[test]
fn list_prints_fully_qualified_names_and_honors_filters() {
    let _guard = test_guard();
    let dir = TempDir::new("list");
    let fixture = write_fixture(dir.path());
    write_fake_cargo(dir.path(), &fixture);

    let output = run_cli(dir.path(), &["maxwell", "list"]);
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("demo::fixture::suite::passes"));
    assert!(stdout.contains("demo::fixture::suite::fails"));
    assert!(stdout.contains("demo::fixture::suite::ignored"));

    let exact = run_cli(dir.path(), &["maxwell", "list", "--exact", "suite::passes"]);
    assert!(exact.status.success());
    let exact_stdout = String::from_utf8_lossy(&exact.stdout);
    assert!(exact_stdout.contains("suite::passes"));
    assert!(!exact_stdout.contains("suite::fails"));
    assert!(!exact_stdout.contains("suite::ignored"));
}

#[test]
fn run_renders_report_exit_codes_json_and_environment_flags() {
    let _guard = test_guard();
    let dir = TempDir::new("run");
    let fixture = write_fixture(dir.path());
    write_fake_cargo(dir.path(), &fixture);

    let failing = run_cli(dir.path(), &[]);
    assert_eq!(failing.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&failing.stdout);
    assert!(stdout.contains("demo::fixture"));
    assert!(stdout.contains("suite"));
    assert!(stdout.contains("passes"));
    assert!(stdout.contains("fails"));
    assert!(stdout.contains("ignored"));
    assert!(stdout.contains("1 passed, 1 failed, 1 skipped"));
    assert!(stdout.contains("boom"));
    assert!(stdout.contains("failure stdout"));
    assert!(stdout.contains("failure stderr"));
    assert!(stdout.contains("--maxwell-run"));
    assert!(stdout.contains("suite::fails"));

    let filtered = run_cli(
        dir.path(),
        &["run", "--seed", "7", "--accept", "--json", "passes"],
    );
    assert!(filtered.status.success());
    let value: Value =
        serde_json::from_slice(&filtered.stdout).expect("CLI --json output should be JSON");
    assert_eq!(value["success"], Value::Bool(true));
    assert_eq!(value["summary"]["passed"], Value::from(1));
    assert_eq!(value["tests"][0]["id"], Value::from("suite::passes"));
    assert_eq!(value["tests"][0]["status"], Value::from("passed"));
    let captured_stdout = value["tests"][0]["stdout"]
        .as_str()
        .expect("test stdout should be a string");
    assert!(captured_stdout.contains("seed=7"));
    assert!(captured_stdout.contains("accept=1"));

    let ignored = run_cli(dir.path(), &["run", "--ignored"]);
    assert!(ignored.status.success());
    let ignored_stdout = String::from_utf8_lossy(&ignored.stdout);
    assert!(ignored_stdout.contains("1 passed, 0 failed, 0 skipped"));

    let compact = run_cli(dir.path(), &["run", "--compact"]);
    assert_eq!(compact.status.code(), Some(1));
    let compact_stdout = String::from_utf8_lossy(&compact.stdout);
    assert!(!compact_stdout.contains("✓ passes"));
    assert!(compact_stdout.contains("fails"));
}

#[test]
fn no_matching_tests_is_success_with_a_clear_message() {
    let _guard = test_guard();
    let dir = TempDir::new("empty");
    let fixture = write_fixture(dir.path());
    write_fake_cargo(dir.path(), &fixture);

    let output = run_cli(dir.path(), &["run", "definitely_not_a_test"]);
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("no tests to run"));

    let list = run_cli(dir.path(), &["list", "definitely_not_a_test"]);
    assert!(list.status.success());
    let stderr = String::from_utf8_lossy(&list.stderr);
    assert!(stderr.contains("no tests found"));
}
