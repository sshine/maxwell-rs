//! Structured property failures and rich reports.

use std::collections::BTreeMap;
use std::fmt;

use crate::{Seed, Size};

/// A source location captured at an assertion site.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Location {
    file: &'static str,
    line: u32,
    column: u32,
}

impl Location {
    /// Creates a location from a file, line and column.
    pub const fn new(file: &'static str, line: u32, column: u32) -> Location {
        Location { file, line, column }
    }

    /// Captures the caller's source location.
    #[track_caller]
    pub fn caller() -> Location {
        let loc = std::panic::Location::caller();
        Location {
            file: loc.file(),
            line: loc.line(),
            column: loc.column(),
        }
    }

    /// The source file.
    pub fn file(&self) -> &'static str {
        self.file
    }

    /// The 1-based line number.
    pub fn line(&self) -> u32 {
        self.line
    }

    /// The 1-based column number.
    pub fn column(&self) -> u32 {
        self.column
    }
}

impl fmt::Display for Location {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}:{}", self.file, self.line, self.column)
    }
}

/// A structured "left versus right" difference attached to a failed equality
/// assertion.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Diff {
    /// The left-hand expression as written in the source.
    pub left_expr: String,
    /// The right-hand expression as written in the source.
    pub right_expr: String,
    /// The debug-rendered left-hand value.
    pub left: String,
    /// The debug-rendered right-hand value.
    pub right: String,
}

impl Diff {
    /// Creates a diff from expression labels and rendered values.
    pub fn new(
        left_expr: impl Into<String>,
        right_expr: impl Into<String>,
        left: impl Into<String>,
        right: impl Into<String>,
    ) -> Diff {
        Diff {
            left_expr: left_expr.into(),
            right_expr: right_expr.into(),
            left: left.into(),
            right: right.into(),
        }
    }
}

/// Coverage statistics for one requirement label.
#[derive(Clone, Debug, PartialEq)]
pub struct CoverageSummary {
    /// The minimum percentage required by [`crate::cover`].
    pub required_percentage: f64,
    /// Number of completed tests where the condition held.
    pub hits: usize,
    /// Number of completed tests over which coverage was measured.
    pub tests: usize,
}

impl CoverageSummary {
    /// The achieved percentage, or `0.0` when no tests were run.
    pub fn percentage(&self) -> f64 {
        if self.tests == 0 {
            0.0
        } else {
            self.hits as f64 * 100.0 / self.tests as f64
        }
    }
}

/// A rich report attached to a failure by the checker.
#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    /// The property's name, if one was supplied.
    pub test_name: String,
    /// Number of completed (non-discarded) tests, including the failing one.
    pub tests_run: usize,
    /// Number of discarded generation attempts.
    pub discards: usize,
    /// Number of shrink attempts made.
    pub shrinks: usize,
    /// The exact seed of the failing test case, usable with
    /// [`Config::replay`](crate::Config::replay).
    pub seed: Seed,
    /// The size of the failing test case.
    pub size: Size,
    /// Rendered generated values along the path to the minimal counterexample.
    pub counterexample: Vec<String>,
    /// Sorted label counts from completed tests.
    pub distribution: BTreeMap<String, usize>,
    /// Coverage requirements observed and their hit counts.
    pub coverage: BTreeMap<String, CoverageSummary>,
}

/// A property failure: a message, an optional source location, annotations
/// collected before the failure, an optional diff, and (after checking) a rich
/// report.
#[derive(Clone, PartialEq)]
pub struct Failure {
    message: String,
    location: Option<Location>,
    annotations: Vec<String>,
    diff: Option<Diff>,
    report: Option<Box<Report>>,
}

impl Failure {
    /// Creates a failure with a message.
    pub fn new(message: impl Into<String>) -> Failure {
        Failure {
            message: message.into(),
            location: None,
            annotations: Vec::new(),
            diff: None,
            report: None,
        }
    }

    /// Attaches a source location.
    pub fn with_location(mut self, location: Location) -> Failure {
        self.location = Some(location);
        self
    }

    /// Appends an annotation.
    pub fn with_annotation(mut self, annotation: impl Into<String>) -> Failure {
        self.annotations.push(annotation.into());
        self
    }

    /// Appends several annotations.
    pub fn with_annotations<I, S>(mut self, annotations: I) -> Failure
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.annotations
            .extend(annotations.into_iter().map(Into::into));
        self
    }

    /// Attaches a diff.
    pub fn with_diff(mut self, diff: Diff) -> Failure {
        self.diff = Some(diff);
        self
    }

    /// Attaches the checker's report.
    pub fn with_report(mut self, report: Report) -> Failure {
        self.report = Some(Box::new(report));
        self
    }

    pub(crate) fn extend_annotations(&mut self, annotations: &[String]) {
        for annotation in annotations {
            if !self.annotations.contains(annotation) {
                self.annotations.push(annotation.clone());
            }
        }
    }

    /// The failure message.
    pub fn message(&self) -> &str {
        &self.message
    }

    /// The source location of the failing assertion, if available.
    pub fn location(&self) -> Option<Location> {
        self.location
    }

    /// Annotations collected before the assertion failed.
    pub fn annotations(&self) -> &[String] {
        &self.annotations
    }

    /// The diff of a failed equality assertion, if any.
    pub fn diff(&self) -> Option<&Diff> {
        self.diff.as_ref()
    }

    /// The full checker report, if this failure came from `check`.
    pub fn report(&self) -> Option<&Report> {
        self.report.as_deref()
    }

    /// The failing test's seed, if this failure came from `check`.
    pub fn seed(&self) -> Option<Seed> {
        self.report.as_ref().map(|r| r.seed)
    }

    /// The failing test's size, if this failure came from `check`.
    pub fn size(&self) -> Option<Size> {
        self.report.as_ref().map(|r| r.size)
    }

    /// The number of completed tests before the failure, if reported.
    pub fn tests_run(&self) -> Option<usize> {
        self.report.as_ref().map(|r| r.tests_run)
    }

    /// The number of shrink attempts made, if reported.
    pub fn shrinks(&self) -> Option<usize> {
        self.report.as_ref().map(|r| r.shrinks)
    }

    /// The minimal counterexample values, if reported.
    pub fn counterexample(&self) -> Option<&[String]> {
        self.report.as_ref().map(|r| r.counterexample.as_slice())
    }

    /// The label distribution, if reported.
    pub fn distribution(&self) -> Option<&BTreeMap<String, usize>> {
        self.report.as_ref().map(|r| &r.distribution)
    }

    fn write_body(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "message: {}", self.message)?;
        if let Some(location) = self.location {
            writeln!(f, "location: {location}")?;
        }
        if !self.annotations.is_empty() {
            writeln!(f, "annotations:")?;
            for annotation in &self.annotations {
                writeln!(f, "  - {annotation}")?;
            }
        }
        if let Some(diff) = &self.diff {
            writeln!(f, "diff:")?;
            writeln!(f, "  left  ({}): {}", diff.left_expr, diff.left)?;
            writeln!(f, "  right ({}): {}", diff.right_expr, diff.right)?;
        }
        Ok(())
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(report) = &self.report {
            writeln!(
                f,
                "property '{}' failed after {} test(s) and {} shrink(s)",
                report.test_name, report.tests_run, report.shrinks
            )?;
            if report.discards > 0 {
                writeln!(f, "discards: {}", report.discards)?;
            }
            writeln!(f, "seed: {}", report.seed)?;
            writeln!(
                f,
                "replay: Config::replay(Seed::from_parts({:#018x}, {:#018x}), {})",
                report.seed.value(),
                report.seed.gamma(),
                report.size
            )?;
            writeln!(f, "size: {}", report.size)?;
            self.write_body(f)?;
            if report.counterexample.is_empty() {
                writeln!(f, "minimal counterexample: <no generated values>")?;
            } else {
                writeln!(f, "minimal counterexample:")?;
                for (i, value) in report.counterexample.iter().enumerate() {
                    writeln!(f, "  [{i}] {value}")?;
                }
            }
            if !report.distribution.is_empty() {
                writeln!(f, "distribution:")?;
                let total = report.tests_run.max(1) as f64;
                for (label, count) in &report.distribution {
                    writeln!(
                        f,
                        "  {label}: {count} ({:.1}%)",
                        *count as f64 * 100.0 / total
                    )?;
                }
            }
            if !report.coverage.is_empty() {
                writeln!(f, "coverage:")?;
                for (label, summary) in &report.coverage {
                    writeln!(
                        f,
                        "  {label}: {}/{} ({:.1}%) required {:.1}%",
                        summary.hits,
                        summary.tests,
                        summary.percentage(),
                        summary.required_percentage
                    )?;
                }
            }
            Ok(())
        } else {
            writeln!(f, "property failed")?;
            self.write_body(f)
        }
    }
}

impl fmt::Debug for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl std::error::Error for Failure {}
