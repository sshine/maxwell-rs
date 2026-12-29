//! Hspec-inspired specifications for Maxwell, written as ordinary functions.
//!
//! A suite is a function returning [`Spec`]. Grouping uses function calls
//! ([`describe`], [`describe_with`], [`group`], [`group_with`]); examples are
//! registered with `it` and configured through the returned [`Example`]
//! reference. [`#[spec]`](macro@spec) registers the function's examples as
//! separate native-harness leaves and uses the module path plus function name
//! as the outer describe group.
//!
//! ```ignore
//! use maxwell::spec::{Spec, describe_with};
//! use maxwell::spec;
//!
//! mod stack {
//!     use super::*;
//!
//!     struct Stack(Vec<i32>);
//!     impl Stack {
//!         fn new() -> Self { Self(Vec::new()) }
//!     }
//!
//!     #[spec]
//!     fn behaviour() -> Spec {
//!         describe_with("Stack", Stack::new, |stack| {
//!             stack.it("starts empty", |stack| {
//!                 assert!(stack.0.is_empty());
//!             });
//!
//!             stack.it("pushes", |stack| {
//!                 stack.0.push(1);
//!                 assert_eq!(stack.0, vec![1]);
//!             });
//!
//!             stack
//!                 .it("pops", |stack| {
//!                     stack.0.push(1);
//!                     assert_eq!(stack.0.pop(), Some(1));
//!                 })
//!                 .ignore("not implemented yet");
//!
//!             stack.describe("popping", |popping| {
//!                 popping.it("returns the last value", |stack| {
//!                     stack.0.extend([1, 2]);
//!                     assert_eq!(stack.0.pop(), Some(2));
//!                 });
//!             });
//!         })
//!     }
//! }
//! ```
//!
//! # Ownership
//!
//! * Group closures passed to `describe` run immediately while the spec is
//!   being built. They may borrow local setup code freely.
//! * Example bodies are stored in the tree and run later, so they are
//!   `FnOnce + 'static`. They can move owned values in, but cannot borrow
//!   stack locals. For complex state, put it in a fixture type returned by a
//!   `setup` function (for example `Stack::new`) and write the example against
//!   `&mut Stack`. Each example receives a fresh fixture.
//! * `setup` and `after_each` take function pointers, not capturing closures.
//!   There is no shared closure state between examples, which matters because
//!   each example can run in its own process.
//! * Teardown is `Drop` on the fixture plus optional `after_each` functions.
//!   Hooks run even when the example panics.
//!
//! # Assertions
//!
//! The standard `assert!`, `assert_eq!` and `assert_ne!` macros are not
//! rewritten. A panic is caught and reported with the example path and source
//! location; `assert_eq!` already includes both values. Use helper functions
//! for domain-specific comparison messages.
//!
//! # Ignoring examples
//!
//! Mark an example with `.ignore("reason")`, matching `#[ignore = "..."]` on
//! ordinary tests. The reason is shown in reports and stored as the harness
//! `ignore_reason`; there are no separate `pending`, `xit` or `focus` verbs.

extern crate self as maxwell_spec;

mod failure;
mod run;
mod spec;

pub use failure::{SpecCounts, SpecFailure, SpecFailureDetail};
pub use spec::{
    Example, IntoExampleResult, Spec, SpecBuilder, SpecWith, describe, describe_with, group,
    group_with,
};

/// Registers a function returning [`Spec`] as a native Maxwell specification.
///
/// The function's module path and name become the outer group, and every
/// example in the returned tree is registered as a separate leaf. Listing
/// rebuilds the tree but never executes example bodies. The suite function
/// should therefore construct specs without side effects; its example bodies
/// are what run tests.
///
/// Available as `#[maxwell::spec]`, or as `#[spec]` after importing the
/// attribute (`use maxwell::spec;`).
pub use maxwell_spec_macros::spec;

/// Implementation details for the attribute macro. Not a stable API.
#[doc(hidden)]
pub mod __private {
    pub use crate::Spec;
    pub use linkme;
    pub use linkme::distributed_slice;
    pub use maxwell_core::{RunReport, TestInfo};
    pub use maxwell_harness::{REGISTRATIONS, Registration};

    /// Build the listing for a suite function.
    pub fn list_spec(spec: &Spec) -> Vec<TestInfo> {
        spec.test_infos("")
    }

    /// Run one example of a suite function by harness id.
    pub fn run_spec(spec: Spec, id: &str) -> Option<RunReport> {
        spec.run_harness(id, "")
    }
}
