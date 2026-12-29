//! Hedgehog-style property testing with integrated shrinking.
//!
//! `maxwell-prop` provides deterministic SplitMix64 seeds, lazy rose trees,
//! size-aware generators with integrated shrinking, a continuation-passing
//! property monad with structured failures, coverage and label budgets, and a
//! sequential state-machine testing harness. It does not depend on the
//! Maxwell facade.
//!
//! # Quick start
//!
//! ```
//! use maxwell_prop::Config;
//!
//! fn reverse(xs: &[i32]) -> Vec<i32> {
//!     xs.iter().rev().copied().collect()
//! }
//!
//! let prop = maxwell_prop::prop! {
//!     let xs = maxwell_prop::for_all!(gen::vec(
//!         range::linear(0usize, 50),
//!         gen::i32(range::linear(-50, 50)),
//!     ));
//!     assert_eq!(reverse(&reverse(&xs)), *xs);
//! };
//!
//! prop.named("reverse twice")
//!     .check_with(Config::new().with_quiet(true))
//!     .expect("reverse twice holds");
//! ```
//!
//! The same property can be written without macros using
//! [`Gen::for_all`], [`Property::and_then`] and [`Property::assert`]:
//!
//! ```
//! use maxwell_prop::{r#gen, range, Config, Property};
//!
//! fn reverse(xs: &[i32]) -> Vec<i32> {
//!     xs.iter().rev().copied().collect()
//! }
//!
//! let prop = r#gen::vec(
//!         range::linear(0usize, 50),
//!         r#gen::i32(range::linear(-50, 50)),
//!     )
//!     .for_all()
//!     .and_then(|xs: &Vec<i32>| {
//!         Property::assert(reverse(&reverse(xs)) == *xs, "reverse twice")
//!     });
//!
//! prop.check_with(Config::new().with_quiet(true)).unwrap();
//! ```
//!
//! Note that `gen` is a reserved keyword in Rust 2024, so the generator
//! module is exposed as `r#gen` (importable as e.g. `use maxwell_prop::r#gen
//! as generators;`). Inside [`prop!`] and [`for_all!`] tokens, `gen::...` is
//! rewritten automatically and the module is in scope.
//!
//! # Checking and replay
//!
//! [`Property::check`] uses [`Config::default`]: 100 tests, 100 discards,
//! 1000 shrink attempts, a 5 second shrink timeout, size growth from 0 to 100
//! and a fixed default seed. [`Property::check_with`] accepts a custom
//! [`Config`]; set [`Config::with_seed`] for a deterministic full run or use
//! [`Config::replay`] with the seed and size from a failure report to replay
//! one exact case. A failure report includes the test name, tests run,
//! discards, shrink count, seed, size, source location, annotations, diff,
//! minimal counterexample values, sorted label distribution and coverage
//! totals, and is printed to stderr unless `Config::quiet` is set.
//!
//! # Features
//!
//! The `validity` feature is enabled by default and provides the
//! Validity-inspired [`validity`] module together with the derive macros
//! re-exported as [`Validate`], [`GenUnchecked`] and [`GenValid`]. The
//! historical `derive` feature is an alias for `validity`. Disabling default
//! features removes the derive crate dependency and the `validity` module.
//! The crate still has no required third-party dependencies.

#![forbid(unsafe_code)]

extern crate self as maxwell_prop;

pub mod failure;
mod gen_impl;
mod journal;
mod macros;
pub mod property;
pub mod range;
pub mod seed;
pub mod state_machine;
pub mod tree;
#[cfg(feature = "validity")]
pub mod validity;

/// The generator module. Named with a raw identifier because `gen` is a
/// reserved keyword in Rust 2024; use [`prop!`]/[`for_all!`] or import it as
/// `r#gen` (optionally renamed).
pub mod r#gen {
    pub use crate::gen_impl::*;
}

/// Convenience alias for [`r#gen`] for code that double-qualifies.
pub mod generators {
    pub use crate::r#gen::*;
}

pub use failure::{CoverageSummary, Diff, Failure, Location, Report};
pub use gen_impl::Gen;
pub use journal::{
    annotate, collect, cover, label, CoverRecord, Journal,
};
pub use property::{fail, for_all, property, Config, Property, Replay};
pub use range::{Range, RangeValue, Scaling};
pub use seed::Seed;
pub use state_machine::{state_machine, StateMachine};
pub use tree::Tree;
#[cfg(feature = "validity")]
pub use maxwell_prop_derive::{GenUnchecked, GenValid, Validate};
#[cfg(feature = "validity")]
pub use validity::{
    finite, gen_valid_from, gen_valid_only_produces_valid, inverse_functions, not_nan,
    preserves_validity, roundtrip, validity_property, FloatCheck, GenUnchecked, GenValid,
    Validate, Validation, Violation, MAX_TREE_NODES_CHECKED, MAX_VIOLATIONS,
};

/// The generation size, a non-negative integer. Sizes at or above 100 reach
/// the full bounds of a range.
pub type Size = usize;

/// Hidden implementation details used by the macros. Not a stable API.
#[doc(hidden)]
pub mod __private {
    pub use crate::failure::{Diff, Failure, Location};
    pub use crate::journal::{annotate, collect, cover, label};
    pub use crate::property::{fail, for_all, property, Config, Property, Replay};
    pub use crate::r#gen;
    pub use crate::range;
    pub use crate::{Gen, Range, Seed, Size, Tree};
}

#[doc(hidden)]
pub use maxwell_prop_macros::{__for_all_impl, __prop_impl};
