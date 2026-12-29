//! Concurrent test scheduling across binaries, with fail-fast, retries and
//! group limits.

use crate::execute;
use crate::{Disposition, TestBinary, TestFilter, TestSuite};
use maxwell_core::{Status, TestInfo};
use std::collections::{HashMap, VecDeque};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// One test to run, together with the binary it belongs to.
#[derive(Clone, Debug)]
pub struct TestCase {
    pub binary: TestBinary,
    pub native: bool,
    pub info: TestInfo,
}

/// Result of running (or skipping) one test.
#[derive(Clone, Debug)]
pub struct TestResultEntry {
    pub test: TestCase,
    pub status: Status,
    pub message: String,
    pub stdout: String,
    pub stderr: String,
    pub duration_ms: u64,
    pub duration_us: u64,
    pub attempts: u32,
    pub flaky: bool,
}

impl TestResultEntry {
    fn skipped(test: TestCase, message: impl Into<String>) -> Self {
        Self {
            test,
            status: Status::Skipped,
            message: message.into(),
            stdout: String::new(),
            stderr: String::new(),
            duration_ms: 0,
            duration_us: 0,
            attempts: 0,
            flaky: false,
        }
    }
}

/// Options controlling execution and result selection.
#[derive(Clone, Debug)]
pub struct RunOptions {
    pub workers: usize,
    pub timeout: Option<Duration>,
    pub fail_fast: bool,
    pub no_capture: bool,
    pub filter: TestFilter,
    pub accept: bool,
    pub seed: Option<u64>,
    pub retries: u32,
    /// Maximum simultaneous tests inside one named test group.
    pub group_limit: usize,
}

impl Default for RunOptions {
    fn default() -> Self {
        Self {
            workers: default_workers(),
            timeout: None,
            fail_fast: false,
            no_capture: false,
            filter: TestFilter::default(),
            accept: false,
            seed: None,
            retries: 0,
            group_limit: 1,
        }
    }
}

/// Number of workers to use when the caller does not choose one.
pub fn default_workers() -> usize {
    std::thread::available_parallelism()
        .map(|parallelism| parallelism.get())
        .unwrap_or(1)
        .max(1)
}

/// Complete outcome of one runner invocation.
#[derive(Clone, Debug)]
pub struct RunOutcome {
    pub results: Vec<TestResultEntry>,
    pub cancelled: usize,
    pub fail_fast_triggered: bool,
    pub duration_ms: u64,
    pub duration_us: u64,
}

impl RunOutcome {
    pub fn total(&self) -> usize {
        self.results.len()
    }

    pub fn passed(&self) -> usize {
        self.results
            .iter()
            .filter(|entry| entry.status == Status::Passed)
            .count()
    }

    pub fn failed(&self) -> usize {
        self.results
            .iter()
            .filter(|entry| is_failure(entry.status))
            .count()
    }

    pub fn skipped(&self) -> usize {
        self.results
            .iter()
            .filter(|entry| entry.status == Status::Skipped)
            .count()
    }

    pub fn flaky(&self) -> usize {
        self.results.iter().filter(|entry| entry.flaky).count()
    }

    pub fn success(&self) -> bool {
        !self.results.iter().any(|entry| is_failure(entry.status))
    }
}

fn is_failure(status: Status) -> bool {
    matches!(status, Status::Failed | Status::TimedOut | Status::Aborted)
}

struct Planned {
    case: TestCase,
    disposition: Disposition,
}

struct Job {
    planned_index: usize,
    case: TestCase,
    group: Option<String>,
}

struct QueueState {
    pending: VecDeque<usize>,
    active: usize,
    group_active: HashMap<String, usize>,
    fail_fast_triggered: bool,
}

impl QueueState {
    fn new(job_count: usize) -> Self {
        Self {
            pending: (0..job_count).collect(),
            active: 0,
            group_active: HashMap::new(),
            fail_fast_triggered: false,
        }
    }
}

/// Run all selected tests from `suites`.
pub fn run_suites(suites: &[TestSuite], options: &RunOptions) -> RunOutcome {
    let started = Instant::now();
    let mut planned = Vec::new();
    for suite in suites {
        for info in &suite.tests {
            let disposition = options.filter.disposition(info);
            if disposition == Disposition::Exclude {
                continue;
            }
            planned.push(Planned {
                case: TestCase {
                    binary: suite.binary.clone(),
                    native: suite.native,
                    info: info.clone(),
                },
                disposition,
            });
        }
    }

    let mut results: Vec<Option<TestResultEntry>> = vec![None; planned.len()];
    let mut jobs = Vec::new();
    for (planned_index, item) in planned.iter().enumerate() {
        match item.disposition {
            Disposition::Run => jobs.push(Job {
                planned_index,
                case: item.case.clone(),
                group: item.case.info.group.clone(),
            }),
            Disposition::Skip => {
                let reason = match &item.case.info.ignore_reason {
                    Some(reason) if !reason.is_empty() => reason.clone(),
                    _ => "ignored".to_string(),
                };
                results[planned_index] = Some(TestResultEntry::skipped(item.case.clone(), reason));
            }
            Disposition::Exclude => {}
        }
    }

    let mut cancelled = 0usize;
    let mut fail_fast_triggered = false;

    if !jobs.is_empty() {
        let group_limit = options.group_limit.max(1);
        let worker_count = options.workers.max(1).min(jobs.len());
        let jobs = Arc::new(jobs);
        let options = Arc::new(options.clone());
        let queue = Arc::new((Mutex::new(QueueState::new(jobs.len())), Condvar::new()));
        let (sender, receiver) = mpsc::channel::<(usize, TestResultEntry)>();

        let mut handles = Vec::with_capacity(worker_count);
        for _ in 0..worker_count {
            let queue = Arc::clone(&queue);
            let jobs = Arc::clone(&jobs);
            let options = Arc::clone(&options);
            let sender = sender.clone();
            handles.push(std::thread::spawn(move || {
                worker_loop(&queue, &jobs, &options, group_limit, &sender);
            }));
        }
        drop(sender);

        for (planned_index, entry) in receiver {
            results[planned_index] = Some(entry);
        }
        for handle in handles {
            let _ = handle.join();
        }

        let (lock, _) = &*queue;
        let mut state = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        fail_fast_triggered = state.fail_fast_triggered;
        while let Some(job_index) = state.pending.pop_front() {
            let job = &jobs[job_index];
            cancelled += 1;
            results[job.planned_index] = Some(TestResultEntry::skipped(
                job.case.clone(),
                "not run: cancelled by fail-fast",
            ));
        }
    }

    let finished = planned
        .into_iter()
        .enumerate()
        .filter_map(|(index, item)| {
            results[index].take().or_else(|| {
                Some(TestResultEntry {
                    test: item.case,
                    status: Status::Aborted,
                    message: "test did not produce a result".to_string(),
                    stdout: String::new(),
                    stderr: String::new(),
                    duration_ms: 0,
                    duration_us: 0,
                    attempts: 0,
                    flaky: false,
                })
            })
        })
        .collect();

    let elapsed = started.elapsed();
    RunOutcome {
        results: finished,
        cancelled,
        fail_fast_triggered,
        duration_ms: elapsed.as_millis() as u64,
        duration_us: elapsed.as_micros() as u64,
    }
}

fn worker_loop(
    queue: &(Mutex<QueueState>, Condvar),
    jobs: &[Job],
    options: &RunOptions,
    group_limit: usize,
    sender: &mpsc::Sender<(usize, TestResultEntry)>,
) {
    let (lock, condvar) = queue;
    loop {
        let job_index = {
            let mut state = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            loop {
                if state.fail_fast_triggered {
                    if state.active == 0 {
                        return;
                    }
                    state = condvar
                        .wait(state)
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    continue;
                }
                if state.pending.is_empty() {
                    if state.active == 0 {
                        return;
                    }
                    state = condvar
                        .wait(state)
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    continue;
                }
                if let Some(position) = find_runnable(&state, jobs, group_limit) {
                    let Some(job_index) = state.pending.remove(position) else {
                        continue;
                    };
                    if let Some(group) = &jobs[job_index].group {
                        *state.group_active.entry(group.clone()).or_insert(0) += 1;
                    }
                    state.active += 1;
                    break job_index;
                }
                state = condvar
                    .wait(state)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
            }
        };

        let job = &jobs[job_index];
        let result = run_with_retries(&job.case, options);
        let failed = is_failure(result.status);
        let _ = sender.send((job.planned_index, result));

        let mut state = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        state.active = state.active.saturating_sub(1);
        if let Some(group) = &jobs[job_index].group {
            let mut remove_group = false;
            if let Some(count) = state.group_active.get_mut(group) {
                *count = count.saturating_sub(1);
                remove_group = *count == 0;
            }
            if remove_group {
                state.group_active.remove(group);
            }
        }
        if failed && options.fail_fast {
            state.fail_fast_triggered = true;
        }
        condvar.notify_all();
    }
}

fn find_runnable(state: &QueueState, jobs: &[Job], group_limit: usize) -> Option<usize> {
    state
        .pending
        .iter()
        .position(|&job_index| match &jobs[job_index].group {
            Some(group) => state.group_active.get(group).copied().unwrap_or(0) < group_limit,
            None => true,
        })
}

fn run_with_retries(case: &TestCase, options: &RunOptions) -> TestResultEntry {
    let max_attempts = options.retries.saturating_add(1).max(1);
    let mut attempts = 0u32;
    let mut total_duration_ms = 0u64;
    let mut total_duration_us = 0u64;
    loop {
        attempts += 1;
        let attempt = execute::execute_attempt(case, options);
        total_duration_ms = total_duration_ms.saturating_add(attempt.duration_ms);
        total_duration_us = total_duration_us.saturating_add(attempt.duration_us);
        let retryable = is_failure(attempt.status);
        if retryable && attempts < max_attempts {
            continue;
        }
        let flaky = attempts > 1 && attempt.status == Status::Passed;
        return TestResultEntry {
            test: case.clone(),
            status: attempt.status,
            message: attempt.message,
            stdout: attempt.stdout,
            stderr: attempt.stderr,
            duration_ms: total_duration_ms,
            duration_us: total_duration_us,
            attempts,
            flaky,
        };
    }
}
