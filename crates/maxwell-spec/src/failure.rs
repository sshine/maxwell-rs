//! Failure and count types produced by the in-process spec runner.

use std::fmt;

/// Counts of examples in a spec run.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SpecCounts {
    pub total: usize,
    pub passed: usize,
    pub failed: usize,
    pub pending: usize,
    pub skipped: usize,
}

/// One failed example in an in-process spec run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpecFailureDetail {
    /// Full hierarchical name, e.g. `Stack > pushes`.
    pub name: String,
    /// Failure message as returned by the example (or the caught panic).
    pub message: String,
    pub file: String,
    pub line: u32,
}

/// Error returned by [`crate::Spec::check`] when a spec has failures or no
/// examples at all.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpecFailure {
    counts: SpecCounts,
    failures: Vec<SpecFailureDetail>,
    empty: bool,
}

impl SpecFailure {
    pub(crate) fn empty(counts: SpecCounts) -> Self {
        Self {
            counts,
            failures: Vec::new(),
            empty: true,
        }
    }

    pub(crate) fn failed(counts: SpecCounts, failures: Vec<SpecFailureDetail>) -> Self {
        Self {
            counts,
            failures,
            empty: false,
        }
    }

    /// Summary counts for the run that produced this failure.
    pub fn counts(&self) -> &SpecCounts {
        &self.counts
    }

    /// Details for each failed example.
    pub fn failures(&self) -> &[SpecFailureDetail] {
        &self.failures
    }

    /// Whether the spec contained zero examples.
    pub fn is_empty_spec(&self) -> bool {
        self.empty
    }
}

impl fmt::Display for SpecFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.empty {
            return f.write_str("spec contains no examples");
        }
        write!(
            f,
            "{} of {} examples failed",
            self.counts.failed, self.counts.total
        )?;
        for failure in &self.failures {
            write!(f, "\n\n{}: {}", failure.name, failure.message)?;
            if !failure.file.is_empty() {
                write!(f, "\n  at {}:{}", failure.file, failure.line)?;
            }
        }
        Ok(())
    }
}

impl std::error::Error for SpecFailure {}
