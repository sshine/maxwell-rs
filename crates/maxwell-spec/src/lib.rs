//! Hspec-inspired specifications for Maxwell.
//!
//! `maxwell-spec` provides a nested, declarative spec tree with per-group
//! fixtures, pending/focused examples, and an in-process Hspec-style runner.
//! When used through [`spec!`], every example is also a separate leaf in
//! Maxwell's native harness: listing produces one [`TestInfo`] per example and
//! running a single id executes only that example.
//!
//! # Declarative macro
//!
//! ```ignore
//! use maxwell::spec::spec;
//!
//! spec! {
//!     describe "Stack" {
//!         it "starts empty" {
//!             let stack: Vec<i32> = Vec::new();
//!             assert!(stack.is_empty());
//!         }
//!         it "pushes" {
//!             let mut stack = Vec::new();
//!             stack.push(1);
//!             assert_eq!(stack, vec![1]);
//!         }
//!         pending "pops" {
//!             // Type-checked, but never executed.
//!         }
//!     }
//! }
//!
//! maxwell::main!();
//! ```
//!
//! The macro expands to a native-harness [`Registration`] using `linkme`, so
//! each example is listed as `TestKind::Spec` with an id like
//! `my_crate::tests::Stack::pushes` and a display name `Stack > pushes`.
//! Listing never executes example bodies.
//!
//! # Builder API
//!
//! ```
//! use maxwell_spec::Spec;
//!
//! let spec = Spec::describe("Stack", |s| {
//!     s.it("starts empty", || {
//!         let stack: Vec<i32> = Vec::new();
//!         assert!(stack.is_empty());
//!     });
//!     s.it("pushes", || {
//!         let mut stack = Vec::new();
//!         stack.push(1);
//!         assert_eq!(stack, vec![1]);
//!     });
//! });
//! spec.check().unwrap();
//! ```
//!
//! ## Typed fixtures and teardown
//!
//! [`Spec::describe_with`] constructs a fresh fixture per example and passes it
//! to each body by mutable reference. Teardown happens through `Drop`; explicit
//! [`SpecWith::after_each`] hooks run after the body even if it panicked, in
//! registration order, and before the fixture is dropped.
//!
//! ```
//! use maxwell_spec::Spec;
//! use std::cell::RefCell;
//! use std::rc::Rc;
//!
//! let events = Rc::new(RefCell::new(Vec::new()));
//! let events_for_fixture = events.clone();
//!
//! struct Fixture {
//!     events: Rc<RefCell<Vec<&'static str>>>,
//! }
//!
//! impl Drop for Fixture {
//!     fn drop(&mut self) {
//!         self.events.borrow_mut().push("drop");
//!     }
//! }
//!
//! let spec = Spec::describe_with(
//!     "With fixture",
//!     move || Fixture { events: events_for_fixture.clone() },
//!     |s| {
//!         let events = events.clone();
//!         s.after_each(move |fixture| {
//!             fixture.events.borrow_mut().push("after_each");
//!         });
//!         s.it("uses the fixture", |fixture| {
//!             fixture.events.borrow_mut().push("body");
//!         });
//!     },
//! );
//! spec.check().unwrap();
//! assert_eq!(*events.borrow(), vec!["body", "after_each", "drop"]);
//! ```
//!
//! ## Pending, focus and panic capture
//!
//! - `pending` / `pending_with` / `xit` are listed as ignored and reported as
//!   pending (skipped), never failed.
//! - `fit` (or `focused` examples in a group) focuses an example. If any
//!   example in a spec tree is focused, all non-focused examples are listed as
//!   ignored/focused-out and reported as skipped both in-process and by the
//!   native harness.
//! - Panics in example bodies, fixtures, teardown hooks and `Drop` are caught
//!   and reported as failures with the example name and declaration location.
//!   There is no backtrace.
//! - Examples may return `()` or `Result<(), E>` where `E: Debug`.
//! - `it_should_panic` and `it_should_panic_with` mirror `#[should_panic]`.
//! - An empty spec (zero examples) is an error from [`Spec::check`].
//!
//! # Native harness wiring
//!
//! `spec!` only refers to `maxwell_spec`'s own `__private` re-exports, so
//! `maxwell-spec` does not depend on the `maxwell` facade. A facade can
//! re-export this crate (for example as `maxwell::spec`) and re-export the
//! `spec!` macro at the root if desired; `$crate` paths continue to work from
//! downstream crates.

mod failure;
mod run;
mod spec;

pub use failure::{SpecCounts, SpecFailure, SpecFailureDetail};
pub use spec::{IntoExampleResult, Spec, SpecBuilder, SpecWith};

/// Implementation details used by [`spec!`]. Not a stable API.
#[doc(hidden)]
pub mod __private {
    pub use crate::Spec;
    pub use linkme;
    pub use linkme::distributed_slice;
    pub use maxwell_core::{RunReport, TestInfo};
    pub use maxwell_harness::{REGISTRATIONS, Registration};
}

/// Declare a Maxwell specification in a module.
///
/// Supported declarations inside a `spec! { ... }` block:
///
/// - `describe "name" { ... }` for nested groups
/// - `it "name" { ... }` for examples
/// - `fit "name" { ... }` for focused examples
/// - `pending "name" { ... }`, `pending "name" "reason" { ... }` and
///   `pending "name";` for pending examples
/// - `xit "name" { ... }` for pending examples
///
/// The macro must be invoked at module scope. It expands to a linker-collected
/// [`maxwell_harness::Registration`] whose listing returns one
/// [`maxwell_core::TestInfo`] per example and whose run function executes only
/// the requested example. Example bodies are never run while listing.
#[macro_export]
macro_rules! spec {
    ($($declarations:tt)*) => {
        const _: () = {
            fn __maxwell_spec_build() -> $crate::Spec<'static> {
                let mut __maxwell_spec_root: $crate::SpecBuilder<'static> =
                    $crate::Spec::builder();
                $crate::__maxwell_spec_decls!(__maxwell_spec_root; $($declarations)*);
                __maxwell_spec_root.into_spec()
            }

            fn __maxwell_spec_list() -> ::std::vec::Vec<$crate::__private::TestInfo> {
                __maxwell_spec_build().test_infos(::core::module_path!())
            }

            fn __maxwell_spec_run(
                id: &str,
            ) -> ::core::option::Option<$crate::__private::RunReport> {
                __maxwell_spec_build().run_harness(id, ::core::module_path!())
            }

            #[$crate::__private::distributed_slice($crate::__private::REGISTRATIONS)]
            #[linkme(crate = $crate::__private::linkme)]
            static __MAXWELL_SPEC_REGISTRATION: $crate::__private::Registration =
                $crate::__private::Registration {
                    list: __maxwell_spec_list,
                    run: __maxwell_spec_run,
                    harness_guard: {
                        unsafe extern "Rust" {
                            static __maxwell_harness_present: u8;
                        }
                        // SAFETY: the symbol is emitted by `maxwell::main!()`.
                        // Referencing it makes a missing harness a link error.
                        static HARNESS_GUARD: &'static u8 =
                            unsafe { &__maxwell_harness_present };
                        HARNESS_GUARD
                    },
                };
        };
    };
}

/// Implementation details for [`spec!`]. Not a stable API.
#[doc(hidden)]
#[macro_export]
macro_rules! __maxwell_spec_decls {
    ($s:ident;) => {};

    ($s:ident; describe $name:literal { $($inner:tt)* } $($rest:tt)*) => {
        $s.describe($name, |__maxwell_spec_inner| {
            $crate::__maxwell_spec_decls!(__maxwell_spec_inner; $($inner)*);
        });
        $crate::__maxwell_spec_decls!($s; $($rest)*);
    };

    ($s:ident; it $name:literal $body:block $($rest:tt)*) => {
        $s.it($name, || $body);
        $crate::__maxwell_spec_decls!($s; $($rest)*);
    };

    ($s:ident; fit $name:literal $body:block $($rest:tt)*) => {
        $s.fit($name, || $body);
        $crate::__maxwell_spec_decls!($s; $($rest)*);
    };

    ($s:ident; pending $name:literal $reason:literal $body:block $($rest:tt)*) => {
        $s.pending_with($name, $reason, || $body);
        $crate::__maxwell_spec_decls!($s; $($rest)*);
    };

    ($s:ident; pending $name:literal $body:block $($rest:tt)*) => {
        $s.pending($name, || $body);
        $crate::__maxwell_spec_decls!($s; $($rest)*);
    };

    ($s:ident; pending $name:literal; $($rest:tt)*) => {
        $s.pending_with($name, "pending", || ());
        $crate::__maxwell_spec_decls!($s; $($rest)*);
    };

    ($s:ident; xit $name:literal $body:block $($rest:tt)*) => {
        $s.xit($name, || $body);
        $crate::__maxwell_spec_decls!($s; $($rest)*);
    };

    ($s:ident; $($bad:tt)+) => {
        ::core::compile_error!(::core::concat!(
            "unrecognised spec declaration: ",
            ::core::stringify!($($bad)+)
        ));
    };
}
