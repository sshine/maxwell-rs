//! Validity-inspired structured validation and checked generation.
//!
//! This module is a Rust take on the Validity and genvalidity libraries:
//! validation returns an explanatory [`Validation`] with a path to every
//! violation, and generation separates *unchecked* from *valid* generators.
//!
//! # Unchecked versus valid generation
//!
//! [`GenUnchecked`] means "do not assume any *user-defined semantic*
//! invariant". It generates structurally from the type's fields and may
//! deliberately generate values that a manual [`Validate`] implementation
//! would reject. Software cannot construct an invalid value of a type whose
//! invariant is enforced by Rust itself: `NonZeroU32` cannot hold zero, and a
//! `char` is always a Unicode scalar value. Consequently `GenUnchecked` for
//! such types still only produces representable values; the distinction
//! becomes meaningful for user types and for fields whose `Validate` impl
//! rejects some values.
//!
//! [`GenValid`] produces only values whose [`Validate::validate`] succeeds.
//! Structural derivation composes the fields' valid generators and then
//! applies [`gen_valid_from`], which uses [`Gen::filter`] to reject invalid
//! roots (retrying with fresh seeds and eventually discarding to the property
//! runner's discard accounting) and [`Tree::filter`] to prune every invalid
//! shrink branch. Thus no invalid shrink candidate can escape, even when the
//! outer type has an invariant not visible in its fields.
//!
//! Sparse outer invariants can make rejection sampling slow or starve. For
//! those types implement [`GenValid::gen_valid`] manually with a direct
//! constructor, or use `#[gen_valid(from = path)]` on a derived type. The
//! helper [`gen_valid_from`] is available when a structural generator is
//! good enough and only the shrink tree needs filtering. To combine a sparse
//! outer invariant with derived structural generation, implement [`Validate`]
//! manually (instead of deriving it) and derive `GenValid`: the generated
//! filter then enforces the manual invariant on every root and shrink node.
//!
//! # Example
//!
//! ```
//! use maxwell_prop::validity::{gen_valid_from, Validation};
//! use maxwell_prop::{Gen, GenUnchecked, GenValid, Seed, Validate};
//!
//! #[derive(Debug, Clone, PartialEq)]
//! struct Even(i32);
//!
//! impl Validate for Even {
//!     fn validate(&self) -> Validation {
//!         if self.0 % 2 == 0 {
//!             Validation::valid()
//!         } else {
//!             Validation::invalid(format!("{} is not even", self.0))
//!         }
//!     }
//! }
//!
//! impl GenUnchecked for Even {
//!     fn gen_unchecked() -> Gen<Self> {
//!         <i32 as GenUnchecked>::gen_unchecked().map(|value| Even(*value))
//!     }
//! }
//!
//! impl GenValid for Even {
//!     fn gen_valid() -> Gen<Self> {
//!         gen_valid_from(<Self as GenUnchecked>::gen_unchecked())
//!     }
//! }
//!
//! #[derive(Debug, Clone, PartialEq, Validate, GenUnchecked, GenValid)]
//! struct Row {
//!     id: u32,
//!     values: Vec<Even>,
//! }
//!
//! let bad = Row { id: 1, values: vec![Even(2), Even(3)] };
//! let message = bad.validate().to_string();
//! assert!(message.contains("field `values`"));
//! assert!(message.contains("element at index 1"));
//! assert!(message.contains("3 is not even"));
//!
//! let sample = Row::gen_valid().sample(10, Seed::from_word(7)).expect("validity test value");
//! assert!(sample.validate().is_valid());
//! ```
//!
//! # Derive attributes
//!
//! * `#[validate(skip)]` on a field skips validating and reporting that field
//!   in `#[derive(Validate)]`. It does not skip generating the field.
//! * `#[validate(rename = "...")]` changes the field or variant name used in
//!   validation path labels.
//! * `#[gen_unchecked(weight = N)]` weights an enum variant's generator.
//!   Without weights, variants are chosen uniformly with [`Gen::choice`];
//!   with weights, [`Gen::frequency`] is used. `#[gen_valid(weight = N)]` is
//!   also accepted by `#[derive(GenValid)]`, falling back to the
//!   `gen_unchecked` weight.
//! * `#[gen_unchecked(from = path)]` and `#[gen_valid(from = path)]` replace
//!   structural generation with a call to a zero-argument function `path()`
//!   returning `Gen<Self>`.
//!
//! Derived generators require the field types to be `Clone` so unchanged
//! fields can be shared across shrink branches. Generic derives add bounds to
//! type parameters used by fields (`Validate`, `GenUnchecked`/`GenValid` and
//! `Clone`). Generated code resolves the property crate in the consuming
//! package: a direct `maxwell-prop` dependency (including a renamed one) is
//! preferred, and a crate that depends only on the `maxwell` facade gets
//! `::maxwell::prop`.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;
use std::hash::Hash;
use std::marker::PhantomData;
use std::num::{
    NonZeroI8, NonZeroI16, NonZeroI32, NonZeroI64, NonZeroI128, NonZeroIsize, NonZeroU8,
    NonZeroU16, NonZeroU32, NonZeroU64, NonZeroU128, NonZeroUsize,
};

use crate::failure::Failure;
use crate::property::Property;
use crate::{Gen, Range, Tree, r#gen};

/// Maximum number of violations retained in one [`Validation`] or collected
/// from one collection. Further violations are dropped to keep messages
/// bounded.
pub const MAX_VIOLATIONS: usize = 16;

/// Maximum number of shrink-tree nodes inspected by
/// [`gen_valid_only_produces_valid`] for each generated case.
pub const MAX_TREE_NODES_CHECKED: usize = 32;

/// A single validation failure with its path and explanation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Violation {
    /// Path segments leading to the failing value, outermost first. Each
    /// segment is already formatted, such as `field `name`` or
    /// `element at index 2`.
    pub path: Vec<String>,
    /// Description of the violated condition.
    pub message: String,
}

impl fmt::Display for Violation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.path.is_empty() {
            write!(f, "violated: {}", self.message)
        } else {
            write!(
                f,
                "{} -> violated: {}",
                self.path.join(" -> "),
                self.message
            )
        }
    }
}

/// The result of validating a value: either success or a bounded list of
/// explanatory violations with path context.
///
/// A `Validation` is a small value type that can be built with
/// [`Validation::valid`], [`Validation::invalid`], [`Validation::declare`],
/// [`Validation::all`], and the chaining methods [`Validation::and`] and
/// [`Validation::delve`]:
///
/// ```
/// use maxwell_prop::validity::Validation;
///
/// let validation = Validation::valid()
///     .and(Validation::declare("must be positive", 3 > 0))
///     .and(Validation::declare("must be even", 3 % 2 == 0));
/// assert!(!validation.is_valid());
/// assert!(validation.to_string().contains("must be even"));
/// ```
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Validation {
    violations: Vec<Violation>,
}

impl Validation {
    /// A successful validation with no violations.
    pub fn valid() -> Validation {
        Validation {
            violations: Vec::new(),
        }
    }

    /// A failed validation with a single, unpathed violation.
    pub fn invalid(reason: impl Into<String>) -> Validation {
        Validation {
            violations: vec![Violation {
                path: Vec::new(),
                message: reason.into(),
            }],
        }
    }

    /// Valid when `condition` holds; otherwise invalid with `description`.
    pub fn declare(description: impl Into<String>, condition: bool) -> Validation {
        if condition {
            Validation::valid()
        } else {
            Validation::invalid(description)
        }
    }

    /// Combines two validations, retaining violations from both (up to
    /// [`MAX_VIOLATIONS`]).
    pub fn and(mut self, other: Validation) -> Validation {
        for violation in other.violations {
            if self.violations.len() >= MAX_VIOLATIONS {
                break;
            }
            self.violations.push(violation);
        }
        self
    }

    /// Validates `value` and prefixes every violation's path with `label`.
    ///
    /// ```
    /// use maxwell_prop::validity::{Validate, Validation};
    ///
    /// struct Item(i32);
    /// impl Validate for Item {
    ///     fn validate(&self) -> Validation {
    ///         Validation::declare("must be positive", self.0 > 0)
    ///     }
    /// }
    ///
    /// let validation = Validation::valid().delve("field `count`", &Item(-1));
    /// assert_eq!(validation.to_string(), "field `count` -> violated: must be positive");
    /// ```
    pub fn delve<V: Validate + ?Sized>(
        mut self,
        label: impl Into<String>,
        value: &V,
    ) -> Validation {
        let label = label.into();
        let nested = value.validate();
        for mut violation in nested.violations {
            if self.violations.len() >= MAX_VIOLATIONS {
                break;
            }
            violation.path.insert(0, label.clone());
            self.violations.push(violation);
        }
        self
    }

    /// Combines an iterator of validations, keeping at most
    /// [`MAX_VIOLATIONS`] violations.
    pub fn all<I>(validations: I) -> Validation
    where
        I: IntoIterator<Item = Validation>,
    {
        let mut result = Validation::valid();
        for validation in validations {
            if result.violations.len() >= MAX_VIOLATIONS {
                break;
            }
            result = result.and(validation);
        }
        result
    }

    /// The collected violations. Empty when valid.
    pub fn violations(&self) -> &[Violation] {
        &self.violations
    }

    /// Returns true when there are no violations.
    pub fn is_valid(&self) -> bool {
        self.violations.is_empty()
    }

    /// Returns `Ok(())` when valid and `Err(self)` otherwise.
    pub fn into_result(self) -> Result<(), Validation> {
        if self.is_valid() { Ok(()) } else { Err(self) }
    }
}

impl fmt::Display for Validation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.violations.is_empty() {
            return f.write_str("valid");
        }
        for (index, violation) in self.violations.iter().enumerate() {
            if index > 0 {
                f.write_str("; ")?;
            }
            write!(f, "{violation}")?;
        }
        Ok(())
    }
}

impl std::error::Error for Validation {}

/// A type whose values can be checked for semantic validity.
///
/// Validation is advisory and describes failures with paths and messages; it
/// does not make invalid Rust values constructible.
pub trait Validate {
    /// Checks this value and returns a structured validation result.
    fn validate(&self) -> Validation;
}

impl Validate for Validation {
    fn validate(&self) -> Validation {
        self.clone()
    }
}

/// A type-specific generator producing unconstrained values.
///
/// "Unchecked" means no *user-defined semantic* invariant is assumed; Rust's
/// own type invariants still hold (for example, `NonZeroU32` never generates
/// zero because zero cannot be represented).
pub trait GenUnchecked: Sized + 'static {
    /// Generates an unchecked value with an integrated shrink tree.
    fn gen_unchecked() -> Gen<Self>;
}

/// A type-specific generator producing only values that pass [`Validate`].
///
/// Every root and every shrink candidate reachable from [`GenValid::gen_valid`]
/// must be valid.
pub trait GenValid: Sized + 'static {
    /// Generates a valid value with a valid-only integrated shrink tree.
    fn gen_valid() -> Gen<Self>;
}

/// Filters an existing generator through [`Validate`], retrying roots and
/// pruning all invalid shrink branches.
///
/// This is the building block used by `#[derive(GenValid)]`. It uses
/// [`Gen::filter`], so a root rejected up to 100 times becomes a discard
/// (`None`) that the property runner accounts for.
pub fn gen_valid_from<T: Validate + 'static>(generator: Gen<T>) -> Gen<T> {
    generator.filter(|value| value.validate().is_valid())
}

// ---------------------------------------------------------------------------
// Standard library Validate implementations
// ---------------------------------------------------------------------------

impl<T: Validate + ?Sized> Validate for &T {
    fn validate(&self) -> Validation {
        (**self).validate()
    }
}

impl<T: Validate + ?Sized> Validate for &mut T {
    fn validate(&self) -> Validation {
        (**self).validate()
    }
}

impl<T: Validate + ?Sized> Validate for Box<T> {
    fn validate(&self) -> Validation {
        (**self).validate()
    }
}

impl<T: Validate + ?Sized> Validate for std::rc::Rc<T> {
    fn validate(&self) -> Validation {
        (**self).validate()
    }
}

impl<T: Validate + ?Sized> Validate for std::sync::Arc<T> {
    fn validate(&self) -> Validation {
        (**self).validate()
    }
}

impl<T: ?Sized> Validate for PhantomData<T> {
    fn validate(&self) -> Validation {
        Validation::valid()
    }
}

macro_rules! impl_validate_always_valid {
    ($($ty:ty),* $(,)?) => {
        $(
            impl Validate for $ty {
                fn validate(&self) -> Validation {
                    Validation::valid()
                }
            }
        )*
    };
}

impl_validate_always_valid!(
    (),
    bool,
    char,
    f32,
    f64,
    i8,
    i16,
    i32,
    i64,
    i128,
    isize,
    u8,
    u16,
    u32,
    u64,
    u128,
    usize,
    NonZeroI8,
    NonZeroI16,
    NonZeroI32,
    NonZeroI64,
    NonZeroI128,
    NonZeroIsize,
    NonZeroU8,
    NonZeroU16,
    NonZeroU32,
    NonZeroU64,
    NonZeroU128,
    NonZeroUsize,
);

/// Floating-point methods used by the optional float validation helpers.
pub trait FloatCheck: Copy {
    /// Returns true when the value is NaN.
    fn is_nan_value(self) -> bool;
    /// Returns true when the value is finite (not infinite or NaN).
    fn is_finite_value(self) -> bool;
}

impl FloatCheck for f32 {
    fn is_nan_value(self) -> bool {
        self.is_nan()
    }

    fn is_finite_value(self) -> bool {
        self.is_finite()
    }
}

impl FloatCheck for f64 {
    fn is_nan_value(self) -> bool {
        self.is_nan()
    }

    fn is_finite_value(self) -> bool {
        self.is_finite()
    }
}

/// Declares that a floating-point value is not NaN.
///
/// Plain `f32`/`f64` validation accepts every bit pattern, including NaN and
/// infinities, matching Rust's representable values. Use this helper (or
/// [`finite`]) in a manual [`Validate`] implementation to add stricter
/// restrictions.
pub fn not_nan<F: FloatCheck>(value: F) -> Validation {
    Validation::declare("value must not be NaN", !value.is_nan_value())
}

/// Declares that a floating-point value is finite.
pub fn finite<F: FloatCheck>(value: F) -> Validation {
    Validation::declare("value must be finite", value.is_finite_value())
}

impl Validate for str {
    fn validate(&self) -> Validation {
        Validation::valid()
    }
}

impl Validate for String {
    fn validate(&self) -> Validation {
        Validation::valid()
    }
}

fn validate_sequence<'a, T: Validate + 'a>(
    items: impl IntoIterator<Item = (usize, &'a T)>,
) -> Validation {
    let mut validation = Validation::valid();
    for (index, value) in items {
        if validation.violations.len() >= MAX_VIOLATIONS {
            break;
        }
        validation = validation.delve(format!("element at index {index}"), value);
    }
    validation
}

impl<T: Validate> Validate for [T] {
    fn validate(&self) -> Validation {
        validate_sequence(self.iter().enumerate())
    }
}

impl<T: Validate> Validate for Vec<T> {
    fn validate(&self) -> Validation {
        validate_sequence(self.iter().enumerate())
    }
}

impl<T: Validate, const N: usize> Validate for [T; N] {
    fn validate(&self) -> Validation {
        validate_sequence(self.iter().enumerate())
    }
}

impl<T: Validate> Validate for Option<T> {
    fn validate(&self) -> Validation {
        match self {
            None => Validation::valid(),
            Some(value) => Validation::valid().delve("value of `Some`", value),
        }
    }
}

impl<T: Validate, E: Validate> Validate for Result<T, E> {
    fn validate(&self) -> Validation {
        match self {
            Ok(value) => Validation::valid().delve("value of `Ok`", value),
            Err(error) => Validation::valid().delve("value of `Err`", error),
        }
    }
}

impl<T: Validate + Eq + Hash> Validate for HashSet<T> {
    fn validate(&self) -> Validation {
        validate_sequence(self.iter().enumerate())
    }
}

impl<T: Validate + Ord> Validate for BTreeSet<T> {
    fn validate(&self) -> Validation {
        validate_sequence(self.iter().enumerate())
    }
}

impl<K: Validate + Eq + Hash, V: Validate> Validate for HashMap<K, V> {
    fn validate(&self) -> Validation {
        let mut validation = Validation::valid();
        for (index, (key, value)) in self.iter().enumerate() {
            if validation.violations.len() >= MAX_VIOLATIONS {
                break;
            }
            let entry = Validation::valid()
                .delve(format!("key of entry at index {index}"), key)
                .and(Validation::valid().delve(format!("value of entry at index {index}"), value));
            validation = validation.and(entry);
        }
        validation
    }
}

impl<K: Validate + Ord, V: Validate> Validate for BTreeMap<K, V> {
    fn validate(&self) -> Validation {
        let mut validation = Validation::valid();
        for (index, (key, value)) in self.iter().enumerate() {
            if validation.violations.len() >= MAX_VIOLATIONS {
                break;
            }
            let entry = Validation::valid()
                .delve(format!("key of entry at index {index}"), key)
                .and(Validation::valid().delve(format!("value of entry at index {index}"), value));
            validation = validation.and(entry);
        }
        validation
    }
}

macro_rules! impl_validate_tuple {
    ($($index:tt : $name:ident),+ $(,)?) => {
        impl<$($name: Validate),+> Validate for ($($name,)+) {
            fn validate(&self) -> Validation {
                let mut validation = Validation::valid();
                $(
                    if validation.violations.len() < MAX_VIOLATIONS {
                        validation = validation.delve(
                            format!("element at index {}", $index),
                            &self.$index,
                        );
                    }
                )+
                validation
            }
        }
    };
}

impl_validate_tuple!(0: A);
impl_validate_tuple!(0: A, 1: B);
impl_validate_tuple!(0: A, 1: B, 2: C);
impl_validate_tuple!(0: A, 1: B, 2: C, 3: D);
impl_validate_tuple!(0: A, 1: B, 2: C, 3: D, 4: E);
impl_validate_tuple!(0: A, 1: B, 2: C, 3: D, 4: E, 5: F);
impl_validate_tuple!(0: A, 1: B, 2: C, 3: D, 4: E, 5: F, 6: G);
impl_validate_tuple!(0: A, 1: B, 2: C, 3: D, 4: E, 5: F, 6: G, 7: H);
impl_validate_tuple!(0: A, 1: B, 2: C, 3: D, 4: E, 5: F, 6: G, 7: H, 8: I);
impl_validate_tuple!(0: A, 1: B, 2: C, 3: D, 4: E, 5: F, 6: G, 7: H, 8: I, 9: J);
impl_validate_tuple!(0: A, 1: B, 2: C, 3: D, 4: E, 5: F, 6: G, 7: H, 8: I, 9: J, 10: K);
impl_validate_tuple!(
    0: A, 1: B, 2: C, 3: D, 4: E, 5: F, 6: G, 7: H, 8: I, 9: J, 10: K, 11: L
);

// ---------------------------------------------------------------------------
// Standard library GenUnchecked and GenValid implementations
// ---------------------------------------------------------------------------

macro_rules! impl_int_generators {
    ($($ty:ty),* $(,)?) => {
        $(
            impl GenUnchecked for $ty {
                fn gen_unchecked() -> Gen<Self> {
                    r#gen::int(Range::linear(<$ty>::MIN, <$ty>::MAX))
                }
            }

            impl GenValid for $ty {
                fn gen_valid() -> Gen<Self> {
                    <Self as GenUnchecked>::gen_unchecked()
                }
            }
        )*
    };
}

impl_int_generators!(i8, i16, i32, i64, isize, u8, u16, u32, u64, usize);

fn shrink_i128_children(value: i128) -> Vec<i128> {
    if value == 0 {
        return Vec::new();
    }
    let mut out = vec![0];
    let half = value / 2;
    if half != 0 && half != value && !out.contains(&half) {
        out.push(half);
    }
    let rest = value - half;
    if rest != value && rest != 0 && !out.contains(&rest) {
        out.push(rest);
    }
    out
}

fn i128_tree(value: i128) -> Tree<i128> {
    let children = shrink_i128_children(value);
    Tree::lazy(value, move || children.into_iter().map(i128_tree).collect())
}

impl GenUnchecked for i128 {
    fn gen_unchecked() -> Gen<Self> {
        Gen::from_fn(|_, seed| {
            let high = seed.next_u64() as u128;
            let low = seed.next_u64() as u128;
            let value = ((high << 64) | low) as i128;
            i128_tree(value)
        })
    }
}

impl GenValid for i128 {
    fn gen_valid() -> Gen<Self> {
        <Self as GenUnchecked>::gen_unchecked()
    }
}

fn shrink_u128_children(value: u128) -> Vec<u128> {
    if value == 0 {
        return Vec::new();
    }
    let mut out = vec![0];
    let half = value / 2;
    if half != 0 && half != value && !out.contains(&half) {
        out.push(half);
    }
    let rest = value - half;
    if rest != value && rest != 0 && !out.contains(&rest) {
        out.push(rest);
    }
    out
}

fn u128_tree(value: u128) -> Tree<u128> {
    let children = shrink_u128_children(value);
    Tree::lazy(value, move || children.into_iter().map(u128_tree).collect())
}

impl GenUnchecked for u128 {
    fn gen_unchecked() -> Gen<Self> {
        Gen::from_fn(|_, seed| {
            let high = seed.next_u64() as u128;
            let low = seed.next_u64() as u128;
            let value = (high << 64) | low;
            u128_tree(value)
        })
    }
}

impl GenValid for u128 {
    fn gen_valid() -> Gen<Self> {
        <Self as GenUnchecked>::gen_unchecked()
    }
}

impl GenUnchecked for () {
    fn gen_unchecked() -> Gen<Self> {
        Gen::constant(())
    }
}

impl GenValid for () {
    fn gen_valid() -> Gen<Self> {
        Gen::constant(())
    }
}

impl GenUnchecked for bool {
    fn gen_unchecked() -> Gen<Self> {
        r#gen::bool()
    }
}

impl GenValid for bool {
    fn gen_valid() -> Gen<Self> {
        <Self as GenUnchecked>::gen_unchecked()
    }
}

fn unchecked_char() -> Gen<char> {
    r#gen::char_range(Range::linear('\0', char::MAX))
}

impl GenUnchecked for char {
    fn gen_unchecked() -> Gen<Self> {
        unchecked_char()
    }
}

impl GenValid for char {
    fn gen_valid() -> Gen<Self> {
        <Self as GenUnchecked>::gen_unchecked()
    }
}

fn unchecked_f32() -> Gen<f32> {
    Gen::frequency(vec![
        (8, r#gen::f32(Range::linear(-f32::MAX, f32::MAX))),
        (1, Gen::constant(f32::NAN)),
        (1, Gen::constant(f32::INFINITY)),
        (1, Gen::constant(f32::NEG_INFINITY)),
    ])
}

fn unchecked_f64() -> Gen<f64> {
    Gen::frequency(vec![
        (8, r#gen::f64(Range::linear(-f64::MAX, f64::MAX))),
        (1, Gen::constant(f64::NAN)),
        (1, Gen::constant(f64::INFINITY)),
        (1, Gen::constant(f64::NEG_INFINITY)),
    ])
}

impl GenUnchecked for f32 {
    fn gen_unchecked() -> Gen<Self> {
        unchecked_f32()
    }
}

impl GenValid for f32 {
    fn gen_valid() -> Gen<Self> {
        <Self as GenUnchecked>::gen_unchecked()
    }
}

impl GenUnchecked for f64 {
    fn gen_unchecked() -> Gen<Self> {
        unchecked_f64()
    }
}

impl GenValid for f64 {
    fn gen_valid() -> Gen<Self> {
        <Self as GenUnchecked>::gen_unchecked()
    }
}

impl GenUnchecked for String {
    fn gen_unchecked() -> Gen<Self> {
        r#gen::string(Range::linear(0usize, 24), unchecked_char())
    }
}

impl GenValid for String {
    fn gen_valid() -> Gen<Self> {
        <Self as GenUnchecked>::gen_unchecked()
    }
}

impl<T> GenUnchecked for Vec<T>
where
    T: GenUnchecked + Clone,
{
    fn gen_unchecked() -> Gen<Self> {
        r#gen::vec(
            Range::linear(0usize, 24),
            <T as GenUnchecked>::gen_unchecked(),
        )
    }
}

impl<T> GenValid for Vec<T>
where
    T: GenValid + Clone,
{
    fn gen_valid() -> Gen<Self> {
        r#gen::vec(Range::linear(0usize, 24), <T as GenValid>::gen_valid())
    }
}

impl<T> GenUnchecked for Option<T>
where
    T: GenUnchecked + Clone,
{
    fn gen_unchecked() -> Gen<Self> {
        r#gen::option(<T as GenUnchecked>::gen_unchecked())
    }
}

impl<T> GenValid for Option<T>
where
    T: GenValid + Clone,
{
    fn gen_valid() -> Gen<Self> {
        r#gen::option(<T as GenValid>::gen_valid())
    }
}

impl<T, E> GenUnchecked for Result<T, E>
where
    T: GenUnchecked + Clone,
    E: GenUnchecked + Clone,
{
    fn gen_unchecked() -> Gen<Self> {
        r#gen::result(
            <T as GenUnchecked>::gen_unchecked(),
            <E as GenUnchecked>::gen_unchecked(),
        )
    }
}

impl<T, E> GenValid for Result<T, E>
where
    T: GenValid + Clone,
    E: GenValid + Clone,
{
    fn gen_valid() -> Gen<Self> {
        r#gen::result(<T as GenValid>::gen_valid(), <E as GenValid>::gen_valid())
    }
}

impl<T> GenUnchecked for Box<T>
where
    T: GenUnchecked + Clone,
{
    fn gen_unchecked() -> Gen<Self> {
        <T as GenUnchecked>::gen_unchecked()
            .map(|value| Box::new(::std::clone::Clone::clone(value)))
    }
}

impl<T> GenValid for Box<T>
where
    T: GenValid + Clone,
{
    fn gen_valid() -> Gen<Self> {
        <T as GenValid>::gen_valid().map(|value| Box::new(::std::clone::Clone::clone(value)))
    }
}

impl<T, const N: usize> GenUnchecked for [T; N]
where
    T: GenUnchecked + Clone,
{
    fn gen_unchecked() -> Gen<Self> {
        r#gen::vec(Range::constant(N), <T as GenUnchecked>::gen_unchecked())
            .filter_map(|values: &Vec<T>| -> Option<[T; N]> { values.to_vec().try_into().ok() })
    }
}

impl<T, const N: usize> GenValid for [T; N]
where
    T: GenValid + Clone,
{
    fn gen_valid() -> Gen<Self> {
        r#gen::vec(Range::constant(N), <T as GenValid>::gen_valid())
            .filter_map(|values: &Vec<T>| -> Option<[T; N]> { values.to_vec().try_into().ok() })
    }
}

macro_rules! impl_tuple_generators {
    ($gen_fn:ident, $($ty:ident),+) => {
        impl<$($ty),+> GenUnchecked for ($($ty,)+)
        where
            $($ty: GenUnchecked + Clone,)+
        {
            fn gen_unchecked() -> Gen<Self> {
                r#gen::$gen_fn($(<$ty as GenUnchecked>::gen_unchecked()),+)
            }
        }

        impl<$($ty),+> GenValid for ($($ty,)+)
        where
            $($ty: GenValid + Clone,)+
        {
            fn gen_valid() -> Gen<Self> {
                r#gen::$gen_fn($(<$ty as GenValid>::gen_valid()),+)
            }
        }
    };
}

impl_tuple_generators!(tuple2, A, B);
impl_tuple_generators!(tuple3, A, B, C);
impl_tuple_generators!(tuple4, A, B, C, D);

impl<T> GenUnchecked for HashSet<T>
where
    T: GenUnchecked + Clone + Eq + Hash,
{
    fn gen_unchecked() -> Gen<Self> {
        r#gen::hash_set(
            Range::linear(0usize, 16),
            <T as GenUnchecked>::gen_unchecked(),
        )
    }
}

impl<T> GenValid for HashSet<T>
where
    T: GenValid + Clone + Eq + Hash,
{
    fn gen_valid() -> Gen<Self> {
        r#gen::hash_set(Range::linear(0usize, 16), <T as GenValid>::gen_valid())
    }
}

impl<T> GenUnchecked for BTreeSet<T>
where
    T: GenUnchecked + Clone + Ord,
{
    fn gen_unchecked() -> Gen<Self> {
        r#gen::btree_set(
            Range::linear(0usize, 16),
            <T as GenUnchecked>::gen_unchecked(),
        )
    }
}

impl<T> GenValid for BTreeSet<T>
where
    T: GenValid + Clone + Ord,
{
    fn gen_valid() -> Gen<Self> {
        r#gen::btree_set(Range::linear(0usize, 16), <T as GenValid>::gen_valid())
    }
}

impl<K, V> GenUnchecked for HashMap<K, V>
where
    K: GenUnchecked + Clone + Eq + Hash,
    V: GenUnchecked + Clone,
{
    fn gen_unchecked() -> Gen<Self> {
        r#gen::hash_map(
            Range::linear(0usize, 16),
            <K as GenUnchecked>::gen_unchecked(),
            <V as GenUnchecked>::gen_unchecked(),
        )
    }
}

impl<K, V> GenValid for HashMap<K, V>
where
    K: GenValid + Clone + Eq + Hash,
    V: GenValid + Clone,
{
    fn gen_valid() -> Gen<Self> {
        r#gen::hash_map(
            Range::linear(0usize, 16),
            <K as GenValid>::gen_valid(),
            <V as GenValid>::gen_valid(),
        )
    }
}

impl<K, V> GenUnchecked for BTreeMap<K, V>
where
    K: GenUnchecked + Clone + Ord,
    V: GenUnchecked + Clone,
{
    fn gen_unchecked() -> Gen<Self> {
        r#gen::btree_map(
            Range::linear(0usize, 16),
            <K as GenUnchecked>::gen_unchecked(),
            <V as GenUnchecked>::gen_unchecked(),
        )
    }
}

impl<K, V> GenValid for BTreeMap<K, V>
where
    K: GenValid + Clone + Ord,
    V: GenValid + Clone,
{
    fn gen_valid() -> Gen<Self> {
        r#gen::btree_map(
            Range::linear(0usize, 16),
            <K as GenValid>::gen_valid(),
            <V as GenValid>::gen_valid(),
        )
    }
}

impl<T: 'static> GenUnchecked for PhantomData<T> {
    fn gen_unchecked() -> Gen<Self> {
        Gen::constant(PhantomData)
    }
}

impl<T: 'static> GenValid for PhantomData<T> {
    fn gen_valid() -> Gen<Self> {
        Gen::constant(PhantomData)
    }
}

macro_rules! impl_nonzero_generators {
    ($($nonzero:ty => $primitive:ty),* $(,)?) => {
        $(
            impl GenUnchecked for $nonzero {
                fn gen_unchecked() -> Gen<Self> {
                    <$primitive as GenUnchecked>::gen_unchecked()
                        .filter_map(|value| <$nonzero>::new(*value))
                }
            }

            impl GenValid for $nonzero {
                fn gen_valid() -> Gen<Self> {
                    <Self as GenUnchecked>::gen_unchecked()
                }
            }
        )*
    };
}

impl_nonzero_generators!(
    NonZeroI8 => i8,
    NonZeroI16 => i16,
    NonZeroI32 => i32,
    NonZeroI64 => i64,
    NonZeroI128 => i128,
    NonZeroIsize => isize,
    NonZeroU8 => u8,
    NonZeroU16 => u16,
    NonZeroU32 => u32,
    NonZeroU64 => u64,
    NonZeroU128 => u128,
    NonZeroUsize => usize,
);

// ---------------------------------------------------------------------------
// Validity-based generic properties
// ---------------------------------------------------------------------------

/// Checks that `T::gen_valid()` produces valid roots and valid shrink-tree
/// nodes.
///
/// Each case forces up to [`MAX_TREE_NODES_CHECKED`] nodes of the generated
/// shrink tree and asserts that every one passes [`Validate`]. The property
/// fails rather than discarding when the generator itself discards.
#[allow(clippy::result_large_err)]
pub fn gen_valid_only_produces_valid<T>() -> Property<()>
where
    T: GenValid + Validate + 'static,
{
    Property::from_fn(|size, seed| {
        let tree = <T as GenValid>::gen_valid()
            .generate(size, *seed)
            .ok_or_else(|| Failure::new("gen_valid discarded every generation attempt"))?;
        let mut stack = vec![tree];
        let mut checked = 0usize;
        while let Some(node) = stack.pop() {
            let validation = node.root().validate();
            if !validation.is_valid() {
                return Err(Failure::new(format!(
                    "gen_valid produced an invalid value in the shrink tree: {validation}"
                )));
            }
            checked += 1;
            if checked >= MAX_TREE_NODES_CHECKED {
                break;
            }
            for child in node.children().iter().take(8) {
                stack.push(child.clone());
            }
        }
        Ok(())
    })
    .named("gen_valid_only_produces_valid")
}

/// A spec-style alias for [`gen_valid_only_produces_valid`].
///
/// Call `.check()` or `.check_with(Config::...)` on the returned property
/// inside a test to validate `T`'s generator.
pub fn validity_property<T>() -> Property<()>
where
    T: GenValid + Validate + 'static,
{
    gen_valid_only_produces_valid::<T>().named("validity")
}

/// Checks that encoding a valid `A` and decoding the result returns the
/// original value.
///
/// Generated values come from `A::gen_valid()`, so a failure shrinks through
/// `A`'s valid shrink tree. The property also checks that the generated `A`
/// is valid, guarding against a broken `GenValid` implementation.
pub fn roundtrip<A, B>(
    encode: impl Fn(&A) -> B + 'static,
    decode: impl Fn(&B) -> A + 'static,
) -> Property<()>
where
    A: GenValid + Validate + PartialEq + fmt::Debug + 'static,
    B: 'static,
{
    <A as GenValid>::gen_valid()
        .for_all()
        .and_then(move |value: &A| {
            let validation = value.validate();
            if !validation.is_valid() {
                return Property::failure(Failure::new(format!(
                    "gen_valid produced an invalid value {value:?}: {validation}"
                )));
            }
            let encoded = encode(value);
            let decoded = decode(&encoded);
            Property::assert(decoded == *value, format!("roundtrip failed for {value:?}"))
        })
        .named("roundtrip")
}

/// Alias for [`roundtrip`] phrased as two inverse functions: `g(f(a)) == a`
/// for every valid `a`.
pub fn inverse_functions<A, B>(
    f: impl Fn(&A) -> B + 'static,
    g: impl Fn(&B) -> A + 'static,
) -> Property<()>
where
    A: GenValid + Validate + PartialEq + fmt::Debug + 'static,
    B: 'static,
{
    roundtrip(f, g).named("inverse_functions")
}

/// Checks that a function maps every valid `A` to a valid `B`.
///
/// Generated values come from `A::gen_valid()`, so a failure shrinks through
/// `A`'s valid shrink tree while re-running `f` and validating its output.
pub fn preserves_validity<A, B>(f: impl Fn(&A) -> B + 'static) -> Property<()>
where
    A: GenValid + Validate + fmt::Debug + 'static,
    B: Validate + 'static,
{
    <A as GenValid>::gen_valid()
        .for_all()
        .and_then(move |value: &A| {
            let validation = value.validate();
            if !validation.is_valid() {
                return Property::failure(Failure::new(format!(
                    "gen_valid produced an invalid value {value:?}: {validation}"
                )));
            }
            let output = f(value);
            let output_validation = output.validate();
            Property::assert(
                output_validation.is_valid(),
                format!("f({value:?}) is invalid: {output_validation}"),
            )
        })
        .named("preserves_validity")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Config;
    use crate::Seed;

    #[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
    struct Even(i32);

    impl Validate for Even {
        fn validate(&self) -> Validation {
            Validation::declare(format!("{} is not even", self.0), self.0 % 2 == 0)
        }
    }

    impl GenUnchecked for Even {
        fn gen_unchecked() -> Gen<Self> {
            <i32 as GenUnchecked>::gen_unchecked().map(|value| Even(*value))
        }
    }

    impl GenValid for Even {
        fn gen_valid() -> Gen<Self> {
            gen_valid_from(<Self as GenUnchecked>::gen_unchecked())
        }
    }

    #[derive(
        Debug,
        Clone,
        PartialEq,
        ::maxwell_prop::Validate,
        ::maxwell_prop::GenUnchecked,
        ::maxwell_prop::GenValid,
    )]
    struct Wrapper {
        items: Vec<Even>,
        maybe: Option<Even>,
    }

    #[derive(
        Debug,
        Clone,
        PartialEq,
        ::maxwell_prop::Validate,
        ::maxwell_prop::GenUnchecked,
        ::maxwell_prop::GenValid,
    )]
    enum Shape {
        Unit,
        Round { radius: Even },
        Pair(Even, i32),
    }

    #[derive(
        Debug,
        Clone,
        PartialEq,
        ::maxwell_prop::Validate,
        ::maxwell_prop::GenUnchecked,
        ::maxwell_prop::GenValid,
    )]
    struct GenericPair<A> {
        first: A,
        second: A,
    }

    #[derive(
        Debug,
        Clone,
        PartialEq,
        ::maxwell_prop::Validate,
        ::maxwell_prop::GenUnchecked,
        ::maxwell_prop::GenValid,
    )]
    struct Marker;

    #[derive(
        Debug,
        Clone,
        PartialEq,
        ::maxwell_prop::Validate,
        ::maxwell_prop::GenUnchecked,
        ::maxwell_prop::GenValid,
    )]
    struct Renamed {
        #[validate(rename = "primary value")]
        x: Even,
        #[validate(skip)]
        hidden: Even,
    }

    #[derive(
        Debug,
        Clone,
        PartialEq,
        ::maxwell_prop::Validate,
        ::maxwell_prop::GenUnchecked,
        ::maxwell_prop::GenValid,
    )]
    enum Weighted {
        Common,
        #[gen_unchecked(weight = 3)]
        Rare(Even),
        #[validate(rename = "renamed variant")]
        #[gen_valid(weight = 2)]
        Named {
            value: Even,
        },
    }

    #[derive(
        Debug,
        Clone,
        PartialEq,
        ::maxwell_prop::Validate,
        ::maxwell_prop::GenUnchecked,
        ::maxwell_prop::GenValid,
    )]
    #[gen_valid(from = hooked_gen)]
    struct Hooked(Even);

    fn hooked_gen() -> Gen<Hooked> {
        Gen::constant(Hooked(Even(0)))
    }

    #[derive(Debug, Clone, PartialEq)]
    struct Positive(i32);

    impl Validate for Positive {
        fn validate(&self) -> Validation {
            Validation::declare(format!("{} is not positive", self.0), self.0 > 0)
        }
    }

    #[derive(Debug, Clone, PartialEq)]
    struct Sorted(Vec<i32>);

    impl Validate for Sorted {
        fn validate(&self) -> Validation {
            for pair in self.0.windows(2) {
                if pair[0] > pair[1] {
                    return Validation::invalid(format!("{} > {}", pair[0], pair[1]));
                }
            }
            Validation::valid()
        }
    }

    impl GenUnchecked for Sorted {
        fn gen_unchecked() -> Gen<Self> {
            <Vec<i32> as GenUnchecked>::gen_unchecked().map(|values| Sorted(values.clone()))
        }
    }

    impl GenValid for Sorted {
        fn gen_valid() -> Gen<Self> {
            <Vec<i32> as GenUnchecked>::gen_unchecked().map(|values| {
                let mut values = values.clone();
                values.sort();
                Sorted(values)
            })
        }
    }

    #[derive(Debug, Clone)]
    struct Never;

    impl Validate for Never {
        fn validate(&self) -> Validation {
            Validation::invalid("never valid")
        }
    }

    impl GenUnchecked for Never {
        fn gen_unchecked() -> Gen<Self> {
            Gen::constant(Never)
        }
    }

    impl GenValid for Never {
        fn gen_valid() -> Gen<Self> {
            gen_valid_from(<Self as GenUnchecked>::gen_unchecked())
        }
    }

    fn assert_tree_valid<T: Validate + 'static>(tree: &Tree<T>, limit: usize) {
        let mut stack = vec![tree.clone()];
        let mut count = 0usize;
        while let Some(node) = stack.pop() {
            assert!(
                node.root().validate().is_valid(),
                "invalid shrink node: {}",
                node.root().validate()
            );
            count += 1;
            if count >= limit {
                break;
            }
            for child in node.children() {
                stack.push(child.clone());
            }
        }
    }

    #[test]
    fn validation_reports_nested_paths() {
        let value = Wrapper {
            items: vec![Even(2), Even(4), Even(5)],
            maybe: None,
        };
        let validation = value.validate();
        assert!(!validation.is_valid());
        let message = validation.to_string();
        assert!(message.contains("field `items`"), "{message}");
        assert!(message.contains("element at index 2"), "{message}");
        assert!(message.contains("5 is not even"), "{message}");
        assert!(validation.into_result().is_err());
    }

    #[test]
    fn validation_constructors_and_bounds() {
        assert!(Validation::valid().is_valid());
        assert!(Validation::valid().into_result().is_ok());
        assert_eq!(Validation::invalid("bad").to_string(), "violated: bad");
        assert!(Validation::declare("ok", true).is_valid());
        assert!(!Validation::declare("bad", false).is_valid());
        let combined = Validation::valid()
            .and(Validation::invalid("one"))
            .and(Validation::invalid("two"));
        assert_eq!(combined.violations().len(), 2);
        assert_eq!(combined.to_string(), "violated: one; violated: two");

        let many =
            Validation::all((0..100).map(|index| Validation::invalid(format!("bad {index}"))));
        assert_eq!(many.violations().len(), MAX_VIOLATIONS);

        let middle = Validation::valid().delve("middle", &Validation::invalid("inner"));
        let outer = Validation::valid().delve("outer", &middle);
        assert_eq!(outer.to_string(), "outer -> middle -> violated: inner");
    }

    #[test]
    fn derives_named_tuple_enum_generic_and_unit() {
        let bad_named = Wrapper {
            items: vec![Even(2), Even(3)],
            maybe: Some(Even(7)),
        };
        let message = bad_named.validate().to_string();
        assert!(
            message.contains("field `items` -> element at index 1"),
            "{message}"
        );
        assert!(
            message.contains("field `maybe` -> value of `Some`"),
            "{message}"
        );

        let bad_round = Shape::Round { radius: Even(9) };
        let message = bad_round.validate().to_string();
        assert!(message.contains("variant `Round`"), "{message}");
        assert!(message.contains("field `radius`"), "{message}");
        assert!(message.contains("9 is not even"), "{message}");

        let bad_pair = Shape::Pair(Even(1), 10);
        let message = bad_pair.validate().to_string();
        assert!(message.contains("variant `Pair`"), "{message}");
        assert!(message.contains("field at index 0"), "{message}");
        assert!(Shape::Unit.validate().is_valid());
        assert!(Marker.validate().is_valid());

        let good = GenericPair {
            first: Even(2),
            second: Even(4),
        };
        assert!(good.validate().is_valid());

        let renamed = Renamed {
            x: Even(1),
            hidden: Even(3),
        };
        let message = renamed.validate().to_string();
        assert!(message.contains("field `primary value`"), "{message}");
        assert!(!message.contains("hidden"), "{message}");
        assert!(
            Renamed {
                x: Even(2),
                hidden: Even(3),
            }
            .validate()
            .is_valid()
        );

        let sample = GenericPair::<Even>::gen_valid()
            .sample(10, Seed::from_word(11))
            .expect("validity test value");
        assert!(sample.validate().is_valid());
        let _ = Shape::gen_unchecked().sample(10, Seed::from_word(12));

        let renamed_variant = Weighted::Named { value: Even(5) };
        let message = renamed_variant.validate().to_string();
        assert!(message.contains("renamed variant"), "{message}");
        assert!(message.contains("field `value`"), "{message}");
        assert!(Weighted::Common.validate().is_valid());
        for word in 0..16u64 {
            let value = Weighted::gen_valid()
                .sample(20, Seed::from_word(word))
                .expect("validity test value");
            assert!(value.validate().is_valid());
            let _ = Weighted::gen_unchecked()
                .sample(20, Seed::from_word(word ^ 0xabc))
                .expect("validity test value");
        }

        let hooked = Hooked::gen_valid()
            .sample(30, Seed::from_word(99))
            .expect("validity test value");
        assert_eq!(hooked, Hooked(Even(0)));
    }

    #[test]
    fn std_validation_impls() {
        let bad_even = Even(3);
        assert!(!bad_even.validate().is_valid());
        assert!(!vec![Even(2), Even(3)].validate().is_valid());
        let slice: &[Even] = &[Even(2), Even(3)];
        assert!(!slice.validate().is_valid());
        assert!(![Even(2), Even(3)].validate().is_valid());
        assert!(
            (Even(3), Even(4))
                .validate()
                .to_string()
                .contains("element at index 0")
        );
        assert!(!Box::new(Even(3)).validate().is_valid());
        assert!(!Some(Even(3)).validate().is_valid());
        assert!(None::<Even>.validate().is_valid());
        assert!(!Ok::<Even, ()>(Even(3)).validate().is_valid());
        assert!(!Err::<Even, _>(Even(3)).validate().is_valid());
        assert!("text".validate().is_valid());
        assert!(String::from("text").validate().is_valid());

        let mut set = HashSet::new();
        set.insert(Even(3));
        assert!(!set.validate().is_valid());
        let mut btree_set = BTreeSet::new();
        btree_set.insert(Even(3));
        assert!(!btree_set.validate().is_valid());

        let mut map = HashMap::new();
        map.insert(1, Even(3));
        assert!(!map.validate().is_valid());
        let mut btree_map = BTreeMap::new();
        btree_map.insert(1, Even(3));
        assert!(!btree_map.validate().is_valid());

        assert!(f32::NAN.validate().is_valid());
        assert!(f64::NAN.validate().is_valid());
        assert!(not_nan(f32::NAN).into_result().is_err());
        assert!(not_nan(1.5f64).is_valid());
        assert!(finite(f64::INFINITY).into_result().is_err());
        assert!(finite(1.5f64).is_valid());
        assert!(
            NonZeroU32::new(1)
                .expect("validity test value")
                .validate()
                .is_valid()
        );
        for word in 0..8u64 {
            let f = <f32 as GenUnchecked>::gen_unchecked()
                .sample(20, Seed::from_word(word))
                .expect("validity test value");
            assert!(f.validate().is_valid());
            let d = <f64 as GenUnchecked>::gen_unchecked()
                .sample(20, Seed::from_word(word ^ 7))
                .expect("validity test value");
            assert!(d.validate().is_valid());
        }
    }

    #[test]
    fn unchecked_and_valid_generation_and_shrinks() {
        for word in 0..8u64 {
            for size in [0usize, 5, 40] {
                let mut stream = Seed::from_word(word);
                let seed = stream.split();
                let tree = <Even as GenValid>::gen_valid()
                    .generate(size, seed)
                    .expect("Even generator should not discard");
                assert!(tree.root().validate().is_valid());
                assert_tree_valid(&tree, 64);

                let mut stream = Seed::from_word(word ^ 0x55);
                let seed = stream.split();
                let wrapper_tree = <Wrapper as GenValid>::gen_valid()
                    .generate(size, seed)
                    .expect("Wrapper generator should not discard");
                assert_tree_valid(&wrapper_tree, 32);
            }
        }
    }

    #[test]
    fn outer_invariant_direct_constructor_is_valid() {
        for word in 0..4u64 {
            for size in [0usize, 20, 100] {
                let mut stream = Seed::from_word(word);
                let seed = stream.split();
                let tree = <Sorted as GenValid>::gen_valid()
                    .generate(size, seed)
                    .expect("validity test value");
                assert_tree_valid(&tree, 64);
                for window in tree.root().0.windows(2) {
                    assert!(window[0] <= window[1]);
                }
            }
        }
        validity_property::<Sorted>()
            .check_with(Config::new().with_tests(10).with_quiet(true))
            .expect("validity test value");
    }

    #[test]
    fn derived_generation_satisfies_validity_law() {
        gen_valid_only_produces_valid::<Wrapper>()
            .check_with(Config::new().with_tests(25).with_quiet(true))
            .expect("validity test value");
        gen_valid_only_produces_valid::<Shape>()
            .check_with(Config::new().with_tests(25).with_quiet(true))
            .expect("validity test value");
        gen_valid_only_produces_valid::<Renamed>()
            .check_with(Config::new().with_tests(25).with_quiet(true))
            .expect("validity test value");
        validity_property::<Even>()
            .check_with(Config::new().with_tests(10).with_quiet(true))
            .expect("validity test value");
    }

    #[test]
    fn validity_law_detects_broken_generator() {
        struct Bogus;

        impl Validate for Bogus {
            fn validate(&self) -> Validation {
                Validation::invalid("bogus is invalid")
            }
        }

        impl GenValid for Bogus {
            fn gen_valid() -> Gen<Self> {
                Gen::constant(Bogus)
            }
        }

        let failure = validity_property::<Bogus>()
            .check_with(Config::new().with_tests(1).with_quiet(true))
            .expect_err("Bogus is invalid");
        assert!(
            failure.message().contains("bogus is invalid"),
            "{}",
            failure.message()
        );
    }

    #[test]
    fn starvation_becomes_discard_failure() {
        let prop = <Never as GenValid>::gen_valid()
            .for_all()
            .and_then(|_| Property::pass())
            .named("never valid");
        let failure = prop
            .check_with(
                Config::new()
                    .with_tests(1)
                    .with_max_discards(2)
                    .with_quiet(true),
            )
            .expect_err("empty valid generator should exhaust discards");
        assert!(
            failure
                .message()
                .contains("discarded too many generated cases"),
            "{}",
            failure.message()
        );
    }

    #[test]
    fn roundtrip_and_preserves_validity_succeed() {
        roundtrip::<Even, i32>(|value| value.0, |value| Even(*value))
            .check_with(Config::new().with_tests(25).with_quiet(true))
            .expect("validity test value");
        inverse_functions::<Even, i32>(|value| value.0, |value| Even(*value))
            .check_with(Config::new().with_tests(25).with_quiet(true))
            .expect("validity test value");
        preserves_validity::<Even, Even>(|value| Even(value.0 + 2))
            .check_with(Config::new().with_tests(25).with_quiet(true))
            .expect("validity test value");
        preserves_validity::<Even, i32>(|value| value.0)
            .check_with(Config::new().with_tests(25).with_quiet(true))
            .expect("validity test value");
    }

    #[test]
    fn failing_roundtrip_shrinks_to_minimal_counterexample() {
        // Pass at 0 and fail at every nonzero even value, so the first
        // size-0 case passes and a later failing case can shrink.
        let failure = roundtrip::<Even, i32>(
            |value| if value.0 == 0 { 0 } else { value.0 + 1 },
            |value| Even(*value),
        )
        .check_with(Config::new().with_tests(25).with_quiet(true))
        .expect_err("nonzero values do not roundtrip");
        let counterexample = failure.counterexample().expect("report");
        let minimal = counterexample.last().expect("generated value").clone();
        assert!(minimal.starts_with("Even("), "{counterexample:?}");
        assert_ne!(minimal, "Even(0)", "{counterexample:?}");
        assert!(failure.shrinks().unwrap_or(0) > 0);
    }

    #[test]
    fn failing_preserves_validity_shrinks_and_explains() {
        let failure = preserves_validity::<Even, Positive>(|value| Positive(value.0))
            .check_with(Config::new().with_tests(60).with_quiet(true))
            .expect_err("Even(0) is not positive");
        assert!(
            failure.message().contains("is invalid"),
            "{}",
            failure.message()
        );
        assert!(
            failure.message().contains("is not positive"),
            "{}",
            failure.message()
        );
        let counterexample = failure.counterexample().expect("report");
        assert!(
            counterexample
                .iter()
                .any(|value| value.starts_with("Even(")),
            "{counterexample:?}"
        );
    }
}
