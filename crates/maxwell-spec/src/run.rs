//! Native-harness projection and the in-process Hspec-style runner.

use std::fmt::Write as _;
use std::io::Write;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::Instant;

use maxwell_core::{RunReport, Status, TestInfo, TestKind};

use crate::failure::{SpecCounts, SpecFailure, SpecFailureDetail};
use crate::spec::{Example, ExampleMeta, Item, Spec, panic_message};

fn any_focus(spec: &Spec<'_>) -> bool {
    spec.items.iter().any(|item| match item {
        Item::Example(example) => example.meta.focused,
        Item::Group(group) => any_focus(group),
    })
}

fn make_id(module: &str, segments: &[String]) -> String {
    let path = segments.join("::");
    if module.is_empty() {
        path
    } else {
        format!("{module}::{path}")
    }
}

fn format_failure(full_name: &str, meta: &ExampleMeta, raw: &str) -> String {
    if meta.file.is_empty() {
        format!("{full_name}: {raw}")
    } else {
        format!("{full_name}: {raw}\n  at {}:{}", meta.file, meta.line)
    }
}

fn collect_infos<'a>(
    spec: &Spec<'a>,
    module: &str,
    segments: &mut Vec<String>,
    any_focus: bool,
    out: &mut Vec<TestInfo>,
) {
    if let Some(description) = &spec.description {
        segments.push(description.clone());
    }
    for item in &spec.items {
        match item {
            Item::Example(example) => {
                segments.push(example.meta.name.clone());
                let full_name = segments.join(" > ");
                let id = make_id(module, segments);
                let mut info = TestInfo::new(id, full_name, module);
                info.kind = TestKind::Spec;
                info.file = example.meta.file.clone();
                info.line = example.meta.line;
                info.should_panic = example.meta.should_panic.is_some();

                let reason = if let Some(reason) = &example.meta.pending {
                    Some(reason.clone())
                } else if any_focus && !example.meta.focused {
                    Some("focused out (another example is focused)".to_string())
                } else {
                    None
                };
                if let Some(reason) = reason {
                    info.ignored = true;
                    info.ignore_reason = Some(reason);
                }
                out.push(info);
                segments.pop();
            }
            Item::Group(group) => {
                collect_infos(group, module, segments, any_focus, out);
            }
        }
    }
    if spec.description.is_some() {
        segments.pop();
    }
}

enum LeafOutcome {
    Passed { duration_us: u64 },
    Failed { message: String, duration_us: u64 },
    Pending { reason: String },
    FocusedOut,
}

fn execute_run<'a>(
    run: crate::spec::ExampleRun<'a>,
    pending: Option<&str>,
    focused: bool,
    any_focus: bool,
) -> LeafOutcome {
    if let Some(reason) = pending {
        return LeafOutcome::Pending {
            reason: reason.to_string(),
        };
    }
    if any_focus && !focused {
        return LeafOutcome::FocusedOut;
    }
    let started = Instant::now();
    let outcome = catch_unwind(AssertUnwindSafe(run));
    let duration_us = started.elapsed().as_micros() as u64;
    match outcome {
        Ok(Ok(())) => LeafOutcome::Passed { duration_us },
        Ok(Err(message)) => LeafOutcome::Failed {
            message,
            duration_us,
        },
        Err(payload) => LeafOutcome::Failed {
            message: format!("panicked: {}", panic_message(payload)),
            duration_us,
        },
    }
}

fn report_for_example(
    id: &str,
    full_name: &str,
    meta: &ExampleMeta,
    outcome: LeafOutcome,
) -> RunReport {
    match outcome {
        LeafOutcome::Passed { duration_us } => RunReport {
            id: id.to_string(),
            name: full_name.to_string(),
            status: Status::Passed,
            message: String::new(),
            duration_ms: duration_us / 1000,
            duration_us: Some(duration_us),
            stdout: String::new(),
            stderr: String::new(),
        },
        LeafOutcome::Failed {
            message,
            duration_us,
        } => RunReport {
            id: id.to_string(),
            name: full_name.to_string(),
            status: Status::Failed,
            message: format_failure(full_name, meta, &message),
            duration_ms: duration_us / 1000,
            duration_us: Some(duration_us),
            stdout: String::new(),
            stderr: String::new(),
        },
        LeafOutcome::Pending { reason } => RunReport {
            id: id.to_string(),
            name: full_name.to_string(),
            status: Status::Skipped,
            message: format!("pending: {reason}"),
            duration_ms: 0,
            duration_us: None,
            stdout: String::new(),
            stderr: String::new(),
        },
        LeafOutcome::FocusedOut => RunReport {
            id: id.to_string(),
            name: full_name.to_string(),
            status: Status::Skipped,
            message: "focused out: another example is focused".to_string(),
            duration_ms: 0,
            duration_us: None,
            stdout: String::new(),
            stderr: String::new(),
        },
    }
}

impl<'a> Spec<'a> {
    /// Metadata for the native harness: one `TestInfo` per example, with
    /// `TestKind::Spec` and ids `<module>::<describe path>::<example>`.
    ///
    /// Example bodies are never executed while listing.
    pub fn test_infos(&self, module: &str) -> Vec<TestInfo> {
        let any_focus = any_focus(self);
        let mut out = Vec::new();
        let mut segments = Vec::new();
        collect_infos(self, module, &mut segments, any_focus, &mut out);
        out
    }

    /// Run a single example by its harness id. Returns `None` when this spec
    /// tree does not contain that id.
    pub fn run_harness(self, id: &str, module: &str) -> Option<RunReport> {
        let any_focus = any_focus(&self);
        let mut segments = Vec::new();
        self.run_harness_inner(id, module, &mut segments, any_focus)
    }

    fn run_harness_inner(
        self,
        target_id: &str,
        module: &str,
        segments: &mut Vec<String>,
        any_focus: bool,
    ) -> Option<RunReport> {
        let Spec { description, items } = self;
        if let Some(description) = &description {
            segments.push(description.clone());
        }
        for item in items {
            match item {
                Item::Example(example) => {
                    let Example { meta, run } = example;
                    segments.push(meta.name.clone());
                    let full_name = segments.join(" > ");
                    let id = make_id(module, segments);
                    if id == target_id {
                        let outcome =
                            execute_run(run, meta.pending.as_deref(), meta.focused, any_focus);
                        let report = report_for_example(&id, &full_name, &meta, outcome);
                        segments.pop();
                        if description.is_some() {
                            segments.pop();
                        }
                        return Some(report);
                    }
                    segments.pop();
                }
                Item::Group(group) => {
                    if let Some(report) =
                        group.run_harness_inner(target_id, module, segments, any_focus)
                    {
                        if description.is_some() {
                            segments.pop();
                        }
                        return Some(report);
                    }
                }
            }
        }
        if description.is_some() {
            segments.pop();
        }
        None
    }

    /// Run the whole spec in-process, printing an Hspec-style tree and
    /// summary to stdout.
    ///
    /// Returns `Ok(())` when no example failed and the spec is non-empty.
    /// Returns `Err(SpecFailure)` when any example failed or when the spec
    /// contains zero examples. Pending and focused-out examples are skipped,
    /// not failures.
    pub fn check(self) -> Result<(), SpecFailure> {
        let mut stdout = std::io::stdout().lock();
        self.check_to(&mut stdout)
    }

    /// Alias for [`Spec::check`].
    pub fn run(self) -> Result<(), SpecFailure> {
        self.check()
    }

    /// Like [`Spec::check`], but writes the human-readable report to `out`.
    pub fn check_to<W: Write>(self, out: &mut W) -> Result<(), SpecFailure> {
        let any_focus = any_focus(&self);
        let mut execution = Execution {
            output: String::new(),
            counts: SpecCounts::default(),
            failures: Vec::new(),
        };
        let mut segments = Vec::new();
        execution.execute_spec(self, any_focus, 0, &mut segments);

        execution.write_failures();
        let _ = writeln!(
            execution.output,
            "\n{} examples: {} passed, {} failed, {} pending, {} skipped",
            execution.counts.total,
            execution.counts.passed,
            execution.counts.failed,
            execution.counts.pending,
            execution.counts.skipped
        );

        let failure = if execution.counts.total == 0 {
            Some(SpecFailure::empty(execution.counts.clone()))
        } else if execution.counts.failed > 0 {
            Some(SpecFailure::failed(
                execution.counts.clone(),
                execution.failures.clone(),
            ))
        } else {
            None
        };

        let _ = out.write_all(execution.output.as_bytes());
        match failure {
            Some(failure) => Err(failure),
            None => Ok(()),
        }
    }
}

struct Execution {
    output: String,
    counts: SpecCounts,
    failures: Vec<SpecFailureDetail>,
}

impl Execution {
    fn execute_spec<'a>(
        &mut self,
        spec: Spec<'a>,
        any_focus: bool,
        depth: usize,
        segments: &mut Vec<String>,
    ) {
        let Spec { description, items } = spec;
        let child_depth = if let Some(description) = &description {
            let _ = writeln!(self.output, "{}{}", "  ".repeat(depth), description);
            segments.push(description.clone());
            depth + 1
        } else {
            depth
        };

        for item in items {
            match item {
                Item::Example(example) => {
                    let Example { meta, run } = example;
                    segments.push(meta.name.clone());
                    let full_name = segments.join(" > ");
                    let indent = "  ".repeat(child_depth);
                    let outcome =
                        execute_run(run, meta.pending.as_deref(), meta.focused, any_focus);
                    self.counts.total += 1;
                    match outcome {
                        LeafOutcome::Passed { .. } => {
                            self.counts.passed += 1;
                            let _ = writeln!(self.output, "{indent}✓ {}", meta.name);
                        }
                        LeafOutcome::Failed { message, .. } => {
                            self.counts.failed += 1;
                            let _ = writeln!(self.output, "{indent}✗ {}", meta.name);
                            self.failures.push(SpecFailureDetail {
                                name: full_name,
                                message,
                                file: meta.file.clone(),
                                line: meta.line,
                            });
                        }
                        LeafOutcome::Pending { reason } => {
                            self.counts.pending += 1;
                            if reason.is_empty() || reason == "pending" {
                                let _ = writeln!(self.output, "{indent}- pending: {}", meta.name);
                            } else {
                                let _ = writeln!(
                                    self.output,
                                    "{indent}- pending: {} ({reason})",
                                    meta.name
                                );
                            }
                        }
                        LeafOutcome::FocusedOut => {
                            self.counts.skipped += 1;
                            let _ = writeln!(
                                self.output,
                                "{indent}- skipped: {} (focused out)",
                                meta.name
                            );
                        }
                    }
                    segments.pop();
                }
                Item::Group(group) => {
                    self.execute_spec(group, any_focus, child_depth, segments);
                }
            }
        }

        if description.is_some() {
            segments.pop();
        }
    }

    fn write_failures(&mut self) {
        if self.failures.is_empty() {
            return;
        }
        self.output.push_str("\nFailures:\n");
        for (index, failure) in self.failures.iter().enumerate() {
            let _ = writeln!(self.output, "\n  {}) {}", index + 1, failure.name);
            let _ = writeln!(self.output, "     {}", failure.message);
            if !failure.file.is_empty() {
                let _ = writeln!(self.output, "       at {}:{}", failure.file, failure.line);
            }
        }
    }
}
