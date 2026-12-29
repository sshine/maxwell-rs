//! Running one test process with output capture and a per-test timeout.

use crate::scheduler::{RunOptions, TestCase};
use maxwell_core::{RunReport, Status};
use std::fs;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

static NEXT_REPORT: AtomicU64 = AtomicU64::new(0);

#[derive(Debug)]
pub(crate) struct AttemptResult {
    pub status: Status,
    pub message: String,
    pub stdout: String,
    pub stderr: String,
    pub duration_ms: u64,
    pub duration_us: u64,
}

impl AttemptResult {
    fn aborted(message: impl Into<String>, duration_ms: u64, duration_us: u64) -> Self {
        Self {
            status: Status::Aborted,
            message: message.into(),
            stdout: String::new(),
            stderr: String::new(),
            duration_ms,
            duration_us,
        }
    }
}

enum WaitResult {
    Exited(ExitStatus),
    TimedOut,
    WaitFailed(std::io::Error),
}

pub(crate) fn execute_attempt(case: &TestCase, options: &RunOptions) -> AttemptResult {
    let report_path = next_report_path();
    if case.native {
        let _ = fs::remove_file(&report_path);
    }

    let mut command = Command::new(&case.binary.executable);
    crate::discovery::configure_package_command(&mut command, &case.binary);
    if case.native {
        command
            .arg("--maxwell-run")
            .arg(&case.info.id)
            .arg("--report")
            .arg(&report_path);
    } else {
        command.args(maxwell_libtest::run_arguments(
            &case.info.id,
            case.info.ignored,
        ));
    }
    command.stdin(Stdio::null());
    command.stdout(Stdio::piped());
    command.stderr(Stdio::piped());

    match options.seed {
        Some(seed) => {
            command.env(maxwell_core::env::SEED, seed.to_string());
        }
        None => {
            command.env_remove(maxwell_core::env::SEED);
        }
    }
    if options.accept {
        command.env(maxwell_core::env::ACCEPT_GOLDEN, "1");
    } else {
        command.env_remove(maxwell_core::env::ACCEPT_GOLDEN);
    }
    command.env(maxwell_core::env::TEST_ID, &case.info.id);
    if case.native {
        command.env(maxwell_core::env::REPORT_PATH, &report_path);
    }

    let started = Instant::now();
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            return AttemptResult::aborted(
                format!(
                    "failed to spawn `{}`: {error}",
                    case.binary.executable.display()
                ),
                elapsed_ms(started),
                elapsed_us(started),
            );
        }
    };

    let live = options.no_capture;
    let stdout_handle = child
        .stdout
        .take()
        .map(|pipe| spawn_reader(pipe, live, StreamKind::Stdout));
    let stderr_handle = child
        .stderr
        .take()
        .map(|pipe| spawn_reader(pipe, live, StreamKind::Stderr));

    let wait_result = wait_for_child(&mut child, started, options.timeout);
    let duration = started.elapsed();
    let duration_ms = duration.as_millis() as u64;
    let duration_us = duration.as_micros() as u64;
    let stdout = join_reader(stdout_handle);
    let stderr = join_reader(stderr_handle);

    match wait_result {
        WaitResult::TimedOut => {
            if case.native {
                let _ = fs::remove_file(&report_path);
            }
            let timeout = options.timeout.unwrap_or_default();
            AttemptResult {
                status: Status::TimedOut,
                message: format!("test timed out after {}", format_duration(timeout)),
                stdout,
                stderr,
                duration_ms,
                duration_us,
            }
        }
        WaitResult::WaitFailed(error) => {
            if case.native {
                let _ = fs::remove_file(&report_path);
            }
            AttemptResult {
                status: Status::Aborted,
                message: format!("failed while waiting for test process: {error}"),
                stdout,
                stderr,
                duration_ms,
                duration_us,
            }
        }
        WaitResult::Exited(status) if case.native => {
            let outcome = finish_native(
                &report_path,
                &case.info.id,
                status,
                stdout,
                stderr,
                duration_ms,
                duration_us,
            );
            let _ = fs::remove_file(&report_path);
            outcome
        }
        WaitResult::Exited(status) => {
            finish_legacy(status, stdout, stderr, duration_ms, duration_us)
        }
    }
}

fn finish_native(
    report_path: &PathBuf,
    expected_id: &str,
    exit_status: ExitStatus,
    stdout: String,
    stderr: String,
    duration_ms: u64,
    duration_us: u64,
) -> AttemptResult {
    let bytes = match fs::read(report_path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let exit = match exit_status.code() {
                Some(code) => format!("exited with status {code}"),
                None => "terminated by signal".to_string(),
            };
            return AttemptResult {
                status: Status::Aborted,
                message: format!("test process {exit} without writing a report"),
                stdout,
                stderr,
                duration_ms,
                duration_us,
            };
        }
        Err(error) => {
            return AttemptResult {
                status: Status::Aborted,
                message: format!(
                    "could not read test report `{}`: {error}",
                    report_path.display()
                ),
                stdout,
                stderr,
                duration_ms,
                duration_us,
            };
        }
    };

    let report: RunReport = match serde_json::from_slice(&bytes) {
        Ok(report) => report,
        Err(error) => {
            return AttemptResult {
                status: Status::Aborted,
                message: format!(
                    "could not parse test report `{}`: {error}",
                    report_path.display()
                ),
                stdout,
                stderr,
                duration_ms,
                duration_us,
            };
        }
    };
    if report.id != expected_id {
        return AttemptResult {
            status: Status::Aborted,
            message: format!(
                "test report id `{}` did not match requested id `{expected_id}`",
                report.id
            ),
            stdout,
            stderr,
            duration_ms,
            duration_us,
        };
    }

    AttemptResult {
        status: report.status,
        message: report.message,
        stdout: merge_stream(report.stdout, stdout),
        stderr: merge_stream(report.stderr, stderr),
        duration_ms: report.duration_ms,
        duration_us: report
            .duration_us
            .unwrap_or(report.duration_ms.saturating_mul(1000)),
    }
}

fn finish_legacy(
    exit_status: ExitStatus,
    stdout: String,
    stderr: String,
    duration_ms: u64,
    duration_us: u64,
) -> AttemptResult {
    if exit_status.success() {
        return AttemptResult {
            status: Status::Passed,
            message: String::new(),
            stdout,
            stderr,
            duration_ms,
            duration_us,
        };
    }
    let code = exit_status.code();
    let message = maxwell_libtest::failure_message(code, &stdout, &stderr);
    let status = if code.is_some() {
        Status::Failed
    } else {
        Status::Aborted
    };
    AttemptResult {
        status,
        message,
        stdout,
        stderr,
        duration_ms,
        duration_us,
    }
}

fn wait_for_child(child: &mut Child, started: Instant, timeout: Option<Duration>) -> WaitResult {
    let Some(timeout) = timeout else {
        return match child.wait() {
            Ok(status) => WaitResult::Exited(status),
            Err(error) => WaitResult::WaitFailed(error),
        };
    };
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return WaitResult::Exited(status),
            Ok(None) => {
                if started.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    return WaitResult::TimedOut;
                }
                thread::sleep(Duration::from_millis(5));
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return WaitResult::WaitFailed(error);
            }
        }
    }
}

enum StreamKind {
    Stdout,
    Stderr,
}

fn spawn_reader<R>(mut reader: R, live: bool, kind: StreamKind) -> JoinHandle<String>
where
    R: Read + Send + 'static,
{
    thread::spawn(move || {
        let mut collected = Vec::new();
        let mut buffer = [0u8; 8192];
        loop {
            match reader.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => {
                    let chunk = &buffer[..count];
                    collected.extend_from_slice(chunk);
                    if live {
                        match kind {
                            StreamKind::Stdout => {
                                let mut output = std::io::stdout().lock();
                                let _ = output.write_all(chunk);
                                let _ = output.flush();
                            }
                            StreamKind::Stderr => {
                                let mut output = std::io::stderr().lock();
                                let _ = output.write_all(chunk);
                                let _ = output.flush();
                            }
                        }
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
        String::from_utf8_lossy(&collected).into_owned()
    })
}

fn join_reader(handle: Option<JoinHandle<String>>) -> String {
    match handle {
        Some(handle) => handle.join().unwrap_or_default(),
        None => String::new(),
    }
}

fn next_report_path() -> PathBuf {
    let serial = NEXT_REPORT.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "maxwell-report-{}-{serial}.json",
        std::process::id()
    ))
}

fn elapsed_ms(started: Instant) -> u64 {
    started.elapsed().as_millis() as u64
}

fn elapsed_us(started: Instant) -> u64 {
    started.elapsed().as_micros() as u64
}

fn merge_stream(harness: String, process: String) -> String {
    match (harness.is_empty(), process.is_empty()) {
        (true, _) => process,
        (false, true) => harness,
        (false, false) => {
            let mut merged = harness;
            if !merged.ends_with('\n') {
                merged.push('\n');
            }
            merged.push_str(&process);
            merged
        }
    }
}

fn format_duration(duration: Duration) -> String {
    if duration.subsec_millis() == 0 && duration.as_secs() > 0 {
        format!("{}s", duration.as_secs())
    } else if duration.as_secs() > 0 {
        format!("{}ms", duration.as_millis())
    } else {
        format!("{:.0}ms", duration.as_secs_f64() * 1000.0)
    }
}
