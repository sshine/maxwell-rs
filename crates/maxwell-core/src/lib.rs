//! Shared data model for Maxwell's harness, runner and reporters.
//!
//! This crate deliberately contains no scheduling or process-management code:
//! it is the vocabulary spoken by every other Maxwell crate.

use serde::{Deserialize, Serialize};
use std::fmt;

/// Version of the private JSON protocol between the runner and a native test
/// binary. Bump this whenever an incompatible field changes.
pub const PROTOCOL_VERSION: u32 = 1;

/// The stable identity of one runnable test inside one test binary.
///
/// The same path is used by the native harness and, where possible, by the
/// libtest-compatible projection of that harness.
pub type TestId = String;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum TestKind {
    #[default]
    Unit,
    Property,
    Golden,
    Spec,
}

/// Metadata available without executing a test.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct TestInfo {
    /// Fully qualified path, e.g. `my_crate::parser::accepts_empty_input`.
    pub id: TestId,
    /// Human-facing hierarchical name. For spec examples this contains the
    /// describe path, separated by ` > `.
    pub name: String,
    /// Module or suite this test belongs to.
    pub module: String,
    /// Source file relative to the workspace where known.
    pub file: String,
    pub line: u32,
    pub kind: TestKind,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub ignored: bool,
    #[serde(default)]
    pub ignore_reason: Option<String>,
    #[serde(default)]
    pub should_panic: bool,
    /// Optional logical concurrency group. The runner maps groups to limits.
    #[serde(default)]
    pub group: Option<String>,
}

impl TestInfo {
    pub fn new(id: impl Into<String>, name: impl Into<String>, module: impl Into<String>) -> Self {
        let id = id.into();
        let name = name.into();
        let module = module.into();
        Self {
            id,
            name,
            module,
            file: String::new(),
            line: 0,
            kind: TestKind::Unit,
            tags: Vec::new(),
            ignored: false,
            ignore_reason: None,
            should_panic: false,
            group: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Passed,
    Failed,
    TimedOut,
    Aborted,
    Skipped,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RunReport {
    pub id: TestId,
    pub name: String,
    pub status: Status,
    /// Failure text as it should be shown in a terminal report. Empty on pass.
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub duration_ms: u64,
    /// Optional finer-grained duration in microseconds.
    #[serde(default)]
    pub duration_us: Option<u64>,
    /// Captured stdout when a harness chooses to capture it in-process.
    #[serde(default)]
    pub stdout: String,
    /// Captured stderr when a harness chooses to capture it in-process.
    #[serde(default)]
    pub stderr: String,
}

impl RunReport {
    pub fn passed(id: impl Into<String>, name: impl Into<String>, duration_ms: u64) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            status: Status::Passed,
            message: String::new(),
            duration_ms,
            duration_us: None,
            stdout: String::new(),
            stderr: String::new(),
        }
    }

    pub fn failed(
        id: impl Into<String>,
        name: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            status: Status::Failed,
            message: message.into(),
            duration_ms: 0,
            duration_us: None,
            stdout: String::new(),
            stderr: String::new(),
        }
    }
}

/// Text and structured payload returned by a test body.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TestResult {
    pub passed: bool,
    #[serde(default)]
    pub message: String,
}

impl TestResult {
    pub fn pass() -> Self {
        Self {
            passed: true,
            message: String::new(),
        }
    }
    pub fn fail(message: impl Into<String>) -> Self {
        Self {
            passed: false,
            message: message.into(),
        }
    }
}

/// Listing protocol response written by a native binary.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ListResponse {
    pub protocol: u32,
    pub tests: Vec<TestInfo>,
}

impl ListResponse {
    pub fn new(tests: Vec<TestInfo>) -> Self {
        Self {
            protocol: PROTOCOL_VERSION,
            tests,
        }
    }
}

/// Configuration passed from the runner to test processes through the
/// environment. Kept in core so harness and runner agree on names.
pub mod env {
    pub const SEED: &str = "MAXWELL_SEED";
    pub const ACCEPT_GOLDEN: &str = "MAXWELL_GOLDEN_ACCEPT";
    pub const TEST_ID: &str = "MAXWELL_TEST_ID";
    pub const REPORT_PATH: &str = "MAXWELL_REPORT_PATH";
}

impl fmt::Display for Status {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Status::Passed => "passed",
            Status::Failed => "failed",
            Status::TimedOut => "timed out",
            Status::Aborted => "aborted",
            Status::Skipped => "skipped",
        };
        f.write_str(text)
    }
}
