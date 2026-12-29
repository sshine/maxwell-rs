//! Per-evaluation journals for annotations, labels and coverage.
//!
//! The journal is implicit so assertion helpers such as [`annotate`] and
//! [`label`] can be called as ordinary statements inside property blocks.
//! Every property tree node is evaluated with its own journal scope, so
//! shrinking a value re-runs the continuation and collects fresh labels
//! instead of leaking them into the root run.

use std::cell::RefCell;
use std::fmt::Display;

use crate::failure::Location;

/// A coverage requirement observed during a test.
#[derive(Clone, Debug, PartialEq)]
pub struct CoverRecord {
    pub percentage: f64,
    pub label: String,
    pub hit: bool,
    pub location: Location,
}

/// Labels, annotations and coverage records collected while evaluating one
/// property node.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Journal {
    pub labels: Vec<String>,
    pub annotations: Vec<String>,
    pub covers: Vec<CoverRecord>,
}

impl Journal {
    /// Creates an empty journal.
    pub fn new() -> Journal {
        Journal::default()
    }
}

thread_local! {
    static STACK: RefCell<Vec<Journal>> = const { RefCell::new(Vec::new()) };
}

struct PopGuard {
    active: bool,
}

impl Drop for PopGuard {
    fn drop(&mut self) {
        if self.active {
            STACK.with(|stack| {
                let _ = stack.borrow_mut().pop();
            });
        }
    }
}

pub(crate) fn push_journal(base: Journal) {
    STACK.with(|stack| stack.borrow_mut().push(base));
}

pub(crate) fn pop_journal() -> Journal {
    STACK.with(|stack| {
        stack
            .borrow_mut()
            .pop()
            .unwrap_or_else(Journal::default)
    })
}

pub(crate) fn current_journal() -> Journal {
    STACK.with(|stack| stack.borrow().last().cloned().unwrap_or_default())
}

/// Runs `f` with a fresh journal seeded from `base`, returning both the
/// result and the journal accumulated during the call.
pub(crate) fn with_journal<R>(base: Journal, f: impl FnOnce() -> R) -> (R, Journal) {
    push_journal(base);
    let mut guard = PopGuard { active: true };
    let result = f();
    guard.active = false;
    let journal = pop_journal();
    (result, journal)
}

fn update_current(f: impl FnOnce(&mut Journal)) {
    STACK.with(|stack| {
        if let Some(journal) = stack.borrow_mut().last_mut() {
            f(journal);
        }
    });
}

/// Adds an annotation to the current property evaluation. Annotations are
/// shown in the failure report if an assertion fails later.
///
/// Outside a property evaluation this is a no-op.
pub fn annotate(message: impl Into<String>) {
    let message = message.into();
    update_current(|journal| journal.annotations.push(message));
}

/// Adds a label to the current property evaluation for distribution
/// reporting.
///
/// Outside a property evaluation this is a no-op.
pub fn label(label: impl Into<String>) {
    let label = label.into();
    update_current(|journal| journal.labels.push(label));
}

/// Records `value.to_string()` as a distribution label.
///
/// Outside a property evaluation this is a no-op.
pub fn collect(value: impl Display) {
    label(value.to_string());
}

/// Records a coverage requirement.
///
/// After a successful run, `percentage` of the completed tests must have
/// evaluated `condition` to true, or checking fails with the captured
/// location. Outside a property evaluation this is a no-op.
#[track_caller]
pub fn cover(percentage: f64, label: impl Into<String>, condition: bool) {
    let record = CoverRecord {
        percentage,
        label: label.into(),
        hit: condition,
        location: Location::caller(),
    };
    update_current(|journal| journal.covers.push(record));
}
