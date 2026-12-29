//! Maxwell: a test framework and property-testing library in the Hedgehog
//! tradition, with its own process-per-test runner.
//!
//! ```ignore
//! use maxwell::prelude::*;
//!
//! #[test]
//! fn addition_works() {
//!     assert_eq!(2 + 2, 4);
//! }
//!
//! maxwell::main!();
//! ```

extern crate self as maxwell;

pub use maxwell_core::{
    ListResponse, RunReport, Status, TestInfo, TestKind, TestResult,
};
pub use maxwell_harness::harness_main;

#[cfg(feature = "macros")]
pub use maxwell_macros::test;

#[cfg(feature = "prop")]
pub use maxwell_prop as prop;
#[cfg(feature = "golden")]
pub use maxwell_golden as golden;
#[cfg(feature = "spec")]
pub use maxwell_spec as spec;

/// Names imported by most test modules.
///
/// A glob import cannot shadow a built-in attribute: Rust reports an
/// ambiguity between the glob and the built-in `#[test]`. To keep ordinary
/// `#[test]` spelling, import the attribute explicitly alongside the prelude:
/// `use maxwell::test;`.
pub mod prelude {
    pub use maxwell_core::{Status, TestInfo};
    #[cfg(feature = "prop")]
    pub use maxwell_prop::{prop, for_all};
}

/// Implementation details for generated test wrappers. Not a stable API.
#[doc(hidden)]
pub mod __private {
    pub use linkme;
    pub use maxwell_core::{RunReport, Status, TestInfo};
    pub use maxwell_harness::{
        REGISTRATIONS, Registration, IntoTestResult, into_test_result, pass, run_case,
        run_function,
    };
    #[cfg(feature = "tokio")]
    pub use crate::block_on_tokio;
}

#[cfg(feature = "tokio")]
#[doc(hidden)]
pub fn block_on_tokio<F: std::future::Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("failed to create tokio test runtime")
        .block_on(future)
}

#[cfg(feature = "tokio")]
#[doc(hidden)]
pub use block_on_tokio as __block_on_tokio;

#[cfg(feature = "macros")]
#[macro_export]
macro_rules! main {
    () => {
        #[unsafe(export_name = "__maxwell_harness_present")]
        static __MAXWELL_HARNESS_PRESENT: u8 = 0;

        fn main() {
            ::maxwell::harness_main();
        }
    };
}
