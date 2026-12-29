//! Native-harness projection and the in-process Hspec-style runner.

use std::fmt::Write as _;
use std::io::Write;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::Instant;

use maxwell_core::{RunReport, Status, TestInfo, TestKind};

use crate::failure::{SpecCounts, SpecFailure, SpecFailureDetail};
use crate::spec::{Example, ExampleMeta, Item, Spec, panic_message};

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

fn collect_infos(spec: &Spec, module: &str, segments: &mut Vec<String>, out: &mut Vec<TestInfo>) {
    if let Some(description) = &spec.description {
        segments.push(description.clone());
    }
    for item in &spec.items {
        match item {
            Item::Example(example) => {
                let meta = example.meta.borrow();
                segments.push(meta.name.clone());
                let full_name = segments.join(" > ");
                let id = make_id(module, segments);
                let mut info = TestInfo::new(id, full_name, module);
                info.kind = TestKind::Spec;
                info.file = meta.file.clone();
                info.line = meta.line;
                info.should_panic = meta.should_panic.is_some();
                if let Some(reason) = &meta.ignored {
                    info.ignored = true;
                    info.ignore_reason = Some(reason.clone());
                }
                out.push(info);
                segments.pop();
            }
            Item::Group(group) => collect_infos(group, module, segments, out),
        }
    }
    if spec.description.is_some() {
        segments.pop();
    }
}

enum LeafOutcome {
    Passed { duration_us: u64 },
    Failed { message: String, duration_us: u64 },
    Ignored { reason: String },
}

fn execute_run(run: crate::spec::ExampleRun, ignored: Option<&str>) -> LeafOutcome {
    if let Some(reason) = ignored {
        return LeafOutcome::Ignored {
            reason: reason.to_string(),
        };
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
        LeafOutcome::Ignored { reason } => RunReport {
            id: id.to_string(),
            name: full_name.to_string(),
            status: Status::Skipped,
            message: if reason.is_empty() {
                "ignored".to_string()
            } else {
                format!("ignored: {reason}")
            },
            duration_ms: 0,
            duration_us: None,
            stdout: String::new(),
            stderr: String::new(),
        },
    }
}

impl Spec {
    /// Metadata for the native harness: one `TestInfo` per example, with
    /// `TestKind::Spec`.
    ///
    /// The effective module is this spec's [`Spec::with_module`] value when
    /// set, otherwise the `module` argument. Example bodies are never executed
    /// while listing.
    pub fn test_infos(&self, module: &str) -> Vec<TestInfo> {
        let effective = self.module.as_deref().unwrap_or(module);
        let mut out = Vec::new();
        let mut segments = Vec::new();
        collect_infos(self, effective, &mut segments, &mut out);
        out
    }

    /// Run a single example by its harness id. Returns `None` when this spec
    /// tree does not contain that id.
    pub fn run_harness(self, id: &str, module: &str) -> Option<RunReport> {
        let effective = self.module.as_deref().unwrap_or(module).to_string();
        let mut segments = Vec::new();
        self.run_harness_inner(id, &effective, &mut segments)
    }

    fn run_harness_inner(
        self,
        target_id: &str,
        module: &str,
        segments: &mut Vec<String>,
    ) -> Option<RunReport> {
        let Spec {
            module: _,
            description,
            items,
        } = self;
        if let Some(description) = &description {
            segments.push(description.clone());
        }
        for item in items {
            match item {
                Item::Example(example) => {
                    let Example { meta, run } = example;
                    let meta = meta.borrow().clone();
                    segments.push(meta.name.clone());
                    let full_name = segments.join(" > ");
                    let id = make_id(module, segments);
                    if id == target_id {
                        let outcome = execute_run(run, meta.ignored.as_deref());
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
                    if let Some(report) = group.run_harness_inner(target_id, module, segments) {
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
    /// contains zero examples. Ignored examples are skipped, not failures.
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
        let mut execution = Execution {
            output: String::new(),
            counts: SpecCounts::default(),
            failures: Vec::new(),
        };
        let mut segments = Vec::new();
        execution.execute_spec(self, 0, &mut segments);

        execution.write_failures();
        let _ = writeln!(
            execution.output,
            "\n{} examples: {} passed, {} failed, {} ignored",
            execution.counts.total,
            execution.counts.passed,
            execution.counts.failed,
            execution.counts.ignored,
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
    fn execute_spec(&mut self, spec: Spec, depth: usize, segments: &mut Vec<String>) {
        let Spec {
            module,
            description,
            items,
        } = spec;
        let mut depth = depth;
        if let Some(module) = &module {
            let _ = writeln!(self.output, "{}{}", "  ".repeat(depth), module);
            segments.push(module.clone());
            depth += 1;
        }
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
                    let meta = meta.borrow().clone();
                    segments.push(meta.name.clone());
                    let full_name = segments.join(" > ");
                    let indent = "  ".repeat(child_depth);
                    let outcome = execute_run(run, meta.ignored.as_deref());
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
                        LeafOutcome::Ignored { reason } => {
                            self.counts.ignored += 1;
                            if reason.is_empty() {
                                let _ = writeln!(self.output, "{indent}- {}", meta.name);
                            } else {
                                let _ = writeln!(
                                    self.output,
                                    "{indent}- {} (ignored: {reason})",
                                    meta.name
                                );
                            }
                        }
                    }
                    segments.pop();
                }
                Item::Group(group) => {
                    self.execute_spec(group, child_depth, segments);
                }
            }
        }

        if description.is_some() {
            segments.pop();
        }
        if module.is_some() {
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
