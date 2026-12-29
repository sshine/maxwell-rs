//! Public macros for properties, assertions, annotations and coverage.
//!
//! All assertion macros expand to a `return` of a failed `Property<()>` (with
//! the caller's source location) or `Property::<()>::pass()`. They are
//! intended for use inside `prop! { ... }` or inside an `.and_then` closure
//! whose return type is `Property<()>`.

/// Implementation of `prop!`: sequential property do-notation.
///
/// Inside the block, `let pat = for_all!(generator);` binds the generated
/// value (by reference), ordinary statements run as written, and assertion
/// macros (`assert!`, `assert_eq!`, `prop_assert!`, `prop_assert_eq!`,
/// `fail!`, ...) return a structured property failure on mismatch. The block
/// evaluates to a `Property<()>` and can be checked with `.check()`.
///
/// Top-level sequential bindings are supported. For branching on a generated
/// value, use the explicit [`Property::and_then`](crate::Property::and_then)
/// API in an ordinary closure.
///
/// The `gen` and `range` modules are in scope automatically inside the block.
///
/// ```
/// use maxwell_prop::Config;
///
/// let prop = maxwell_prop::prop! {
///     let xs = maxwell_prop::for_all!(gen::vec(
///         range::linear(0usize, 50),
///         gen::i32(range::linear(-50, 50)),
///     ));
///     let mut reversed = xs.clone();
///     reversed.reverse();
///     let mut twice = reversed.clone();
///     twice.reverse();
///     assert_eq!(*xs, twice);
/// };
/// prop.named("reverse twice").check_with(Config::new().with_quiet(true)).expect("expected value");
/// ```
#[macro_export]
macro_rules! prop {
    ($($tokens:tt)*) => {{
        #[allow(unused_imports)]
        use $crate::__private::{self as __maxwell_prop, *};
        #[allow(unused_imports)]
        use $crate::{
            annotate, assert, assert_eq, assert_ne, assert_property, cover, fail, label,
            prop_assert, prop_assert_eq, prop_assert_ne, prop_fail,
        };
        $crate::__prop_impl! { $($tokens)* }
    }};
}

/// Lifts a generator expression into a property, or, inside `prop!`, marks a
/// sequential bind.
///
/// Outside `prop!` this expands to `(generator).for_all()`, a
/// `Property<T>` that generates a value and succeeds. Inside `prop!` a
/// statement of the form `let x = for_all!(generator);` binds the generated
/// value and re-runs the rest of the block when it shrinks.
///
/// The `gen` and `range` modules are in scope automatically in the
/// expression.
#[macro_export]
macro_rules! for_all {
    ($($tokens:tt)*) => {{
        #[allow(unused_imports)]
        use $crate::__private::{self as __maxwell_prop, *};
        $crate::__for_all_impl! { $($tokens)* }
    }};
}

/// Property assertion equivalent to `assert!`, returning a structured
/// property failure instead of panicking.
#[macro_export]
macro_rules! prop_assert {
    ($cond:expr $(,)?) => {{
        if !($cond) {
            return $crate::Property::<()>::failure(
                $crate::Failure::new(::core::concat!(
                    "assertion failed: ",
                    ::core::stringify!($cond)
                ))
                .with_location($crate::Location::new(
                    ::core::file!(),
                    ::core::line!(),
                    ::core::column!(),
                )),
            );
        }
        $crate::Property::<()>::pass()
    }};
    ($cond:expr, $($arg:tt)+) => {{
        if !($cond) {
            return $crate::Property::<()>::failure(
                $crate::Failure::new(::std::format!($($arg)+)).with_location(
                    $crate::Location::new(
                        ::core::file!(),
                        ::core::line!(),
                        ::core::column!(),
                    ),
                ),
            );
        }
        $crate::Property::<()>::pass()
    }};
}

/// Alias for [`prop_assert!`], matching the `assert_property!` spelling.
#[macro_export]
macro_rules! assert_property {
    ($($tokens:tt)+) => {
        $crate::prop_assert!($($tokens)+)
    };
}

/// Property assertion equivalent to `assert!`. Use as
/// `maxwell::prop::assert!(...)` or import it explicitly; it returns a
/// structured property failure rather than panicking.
#[macro_export]
macro_rules! assert {
    ($($tokens:tt)+) => {
        $crate::prop_assert!($($tokens)+)
    };
}

/// Property assertion for equality with a structured diff.
#[macro_export]
macro_rules! prop_assert_eq {
    ($left:expr, $right:expr $(,)?) => {{
        let __maxwell_left = &$left;
        let __maxwell_right = &$right;
        if !(*__maxwell_left == *__maxwell_right) {
            return $crate::Property::<()>::failure(
                $crate::Failure::new(::core::concat!(
                    "assertion failed: ",
                    ::core::stringify!($left),
                    " == ",
                    ::core::stringify!($right)
                ))
                .with_location($crate::Location::new(
                    ::core::file!(),
                    ::core::line!(),
                    ::core::column!(),
                ))
                .with_diff($crate::Diff::new(
                    ::core::stringify!($left),
                    ::core::stringify!($right),
                    ::std::format!("{:?}", __maxwell_left),
                    ::std::format!("{:?}", __maxwell_right),
                )),
            );
        }
        $crate::Property::<()>::pass()
    }};
    ($left:expr, $right:expr, $($arg:tt)+) => {{
        let __maxwell_left = &$left;
        let __maxwell_right = &$right;
        if !(*__maxwell_left == *__maxwell_right) {
            return $crate::Property::<()>::failure(
                $crate::Failure::new(::std::format!($($arg)+))
                    .with_location($crate::Location::new(
                        ::core::file!(),
                        ::core::line!(),
                        ::core::column!(),
                    ))
                    .with_diff($crate::Diff::new(
                        ::core::stringify!($left),
                        ::core::stringify!($right),
                        ::std::format!("{:?}", __maxwell_left),
                        ::std::format!("{:?}", __maxwell_right),
                    )),
            );
        }
        $crate::Property::<()>::pass()
    }};
}

/// Equality assertion returning a structured property failure with a diff.
#[macro_export]
macro_rules! assert_eq {
    ($($tokens:tt)+) => {
        $crate::prop_assert_eq!($($tokens)+)
    };
}

/// Property assertion for inequality.
#[macro_export]
macro_rules! prop_assert_ne {
    ($left:expr, $right:expr $(,)?) => {{
        let __maxwell_left = &$left;
        let __maxwell_right = &$right;
        if *__maxwell_left != *__maxwell_right {
            // Passed.
        } else {
            return $crate::Property::<()>::failure(
                $crate::Failure::new(::core::concat!(
                    "assertion failed: ",
                    ::core::stringify!($left),
                    " != ",
                    ::core::stringify!($right)
                ))
                .with_location($crate::Location::new(
                    ::core::file!(),
                    ::core::line!(),
                    ::core::column!(),
                ))
                .with_diff($crate::Diff::new(
                    ::core::stringify!($left),
                    ::core::stringify!($right),
                    ::std::format!("{:?}", __maxwell_left),
                    ::std::format!("{:?}", __maxwell_right),
                )),
            );
        }
        $crate::Property::<()>::pass()
    }};
    ($left:expr, $right:expr, $($arg:tt)+) => {{
        let __maxwell_left = &$left;
        let __maxwell_right = &$right;
        if *__maxwell_left == *__maxwell_right {
            return $crate::Property::<()>::failure(
                $crate::Failure::new(::std::format!($($arg)+))
                    .with_location($crate::Location::new(
                        ::core::file!(),
                        ::core::line!(),
                        ::core::column!(),
                    ))
                    .with_diff($crate::Diff::new(
                        ::core::stringify!($left),
                        ::core::stringify!($right),
                        ::std::format!("{:?}", __maxwell_left),
                        ::std::format!("{:?}", __maxwell_right),
                    )),
            );
        }
        $crate::Property::<()>::pass()
    }};
}

/// Inequality assertion returning a structured property failure.
#[macro_export]
macro_rules! assert_ne {
    ($($tokens:tt)+) => {
        $crate::prop_assert_ne!($($tokens)+)
    };
}

/// Fails the current property with a formatted message and caller location.
#[macro_export]
macro_rules! fail {
    ($($arg:tt)*) => {{
        return $crate::Property::<()>::failure(
            $crate::Failure::new(::std::format!($($arg)*)).with_location(
                $crate::Location::new(
                    ::core::file!(),
                    ::core::line!(),
                    ::core::column!(),
                ),
            ),
        )
    }};
}

/// Alias for [`fail!`].
#[macro_export]
macro_rules! prop_fail {
    ($($arg:tt)*) => {
        $crate::fail!($($arg)*)
    };
}

/// Adds a formatted annotation to the current property evaluation.
#[macro_export]
macro_rules! annotate {
    ($($arg:tt)*) => {
        $crate::annotate(::std::format!($($arg)*))
    };
}

/// Adds a formatted distribution label to the current property evaluation.
#[macro_export]
macro_rules! label {
    ($($arg:tt)*) => {
        $crate::label(::std::format!($($arg)*))
    };
}

/// Records a coverage requirement, see [`cover`](crate::cover).
#[macro_export]
macro_rules! cover {
    ($percentage:expr, $label:expr, $condition:expr $(,)?) => {
        $crate::cover($percentage, $label, $condition)
    };
}
