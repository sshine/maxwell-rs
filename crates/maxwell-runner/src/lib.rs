//! Discovery, scheduling and process management for Maxwell.
//!
//! The runner finds Cargo test binaries, asks each binary for its tests
//! (native JSON listing first, legacy libtest listing as fallback), and runs
//! selected tests one child process at a time through a worker pool.

mod discovery;
mod execute;
mod scheduler;

pub use discovery::{
    CargoInvocation, TestBinary, TestSuite, discover_binaries, discover_suites, list_suite,
};
pub use scheduler::{
    RunOptions, RunOutcome, TestCase, TestResultEntry, default_workers, run_suites,
};

use maxwell_core::TestInfo;
use std::fmt;

/// Errors raised while discovering, listing or scheduling tests.
#[derive(Debug)]
pub enum RunnerError {
    Io {
        context: String,
        source: std::io::Error,
    },
    CommandFailed {
        command: String,
        status: Option<i32>,
        stderr: String,
    },
    Message(String),
}

impl RunnerError {
    pub fn io(context: impl Into<String>, source: std::io::Error) -> Self {
        Self::Io {
            context: context.into(),
            source,
        }
    }

    pub fn message(message: impl Into<String>) -> Self {
        Self::Message(message.into())
    }
}

impl fmt::Display for RunnerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { context, source } => write!(f, "{context}: {source}"),
            Self::CommandFailed {
                command,
                status,
                stderr,
            } => {
                match status {
                    Some(code) => write!(f, "`{command}` failed with status {code}")?,
                    None => write!(f, "`{command}` was terminated by a signal")?,
                }
                let stderr = stderr.trim();
                if !stderr.is_empty() {
                    write!(f, "\n{stderr}")?;
                }
                Ok(())
            }
            Self::Message(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for RunnerError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// Whether a test should run, be reported as skipped, or be left out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Disposition {
    Run,
    Skip,
    Exclude,
}

/// Substring/exact name filters plus libtest-compatible ignore handling.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TestFilter {
    pub patterns: Vec<String>,
    pub exact: bool,
    pub ignored: bool,
    pub include_ignored: bool,
}

impl TestFilter {
    pub fn matches(&self, info: &TestInfo) -> bool {
        if self.patterns.is_empty() {
            return true;
        }
        self.patterns.iter().any(|pattern| {
            if self.exact {
                info.id == *pattern || info.name == *pattern
            } else {
                info.id.contains(pattern) || info.name.contains(pattern)
            }
        })
    }

    pub fn disposition(&self, info: &TestInfo) -> Disposition {
        if !self.matches(info) {
            return Disposition::Exclude;
        }
        if info.ignored {
            if self.include_ignored || self.ignored {
                Disposition::Run
            } else {
                Disposition::Skip
            }
        } else if self.ignored {
            Disposition::Exclude
        } else {
            Disposition::Run
        }
    }

    pub fn includes(&self, info: &TestInfo) -> bool {
        self.disposition(info) != Disposition::Exclude
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(id: &str, name: &str, ignored: bool) -> TestInfo {
        let mut info = TestInfo::new(id, name, "module");
        info.ignored = ignored;
        info
    }

    #[test]
    fn substring_filters_match_id_or_name() {
        let filter = TestFilter {
            patterns: vec!["parse".to_string()],
            ..TestFilter::default()
        };
        assert_eq!(
            filter.disposition(&info("m::parse_empty", "parse_empty", false)),
            Disposition::Run
        );
        assert_eq!(
            filter.disposition(&info("m::other", "parse_other", false)),
            Disposition::Run
        );
        assert_eq!(
            filter.disposition(&info("m::other", "unrelated", false)),
            Disposition::Exclude
        );
    }

    #[test]
    fn exact_filters_match_whole_id_or_name() {
        let filter = TestFilter {
            patterns: vec!["parse".to_string()],
            exact: true,
            ..TestFilter::default()
        };
        assert_eq!(
            filter.disposition(&info("m::parse", "parse", false)),
            Disposition::Run
        );
        assert_eq!(
            filter.disposition(&info("m::parse_empty", "parse_empty", false)),
            Disposition::Exclude
        );
    }

    #[test]
    fn ignore_flags_mirror_libtest() {
        let normal = info("m::normal", "normal", false);
        let ignored = info("m::ignored", "ignored", true);

        let default = TestFilter::default();
        assert_eq!(default.disposition(&normal), Disposition::Run);
        assert_eq!(default.disposition(&ignored), Disposition::Skip);

        let only_ignored = TestFilter {
            ignored: true,
            ..TestFilter::default()
        };
        assert_eq!(only_ignored.disposition(&normal), Disposition::Exclude);
        assert_eq!(only_ignored.disposition(&ignored), Disposition::Run);

        let include_ignored = TestFilter {
            include_ignored: true,
            ..TestFilter::default()
        };
        assert_eq!(include_ignored.disposition(&normal), Disposition::Run);
        assert_eq!(include_ignored.disposition(&ignored), Disposition::Run);
    }
}
