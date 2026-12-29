//! Generators with integrated shrinking.
//!
//! A [`Gen<T>`] is a cheap, cloneable generator function taking a [`Size`] and
//! a [`Seed`] and returning a lazy shrink [`Tree<T>`] (or `None` when a filter
//! discards the generated value). Generation itself imposes neither
//! `Clone` nor `Debug` on `T`; only combinators that must duplicate values
//! (tuples, collections, options) or property checking (counterexample
//! formatting) add those bounds where needed.
//!
//! Most constructors and helpers are available both as methods on [`Gen`] and
//! as free functions in this module so they can be imported as `gen::vec`,
//! `gen::i32`, and so on.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::hash::Hash;
use std::rc::Rc;

use crate::range::{interpolation_factor, Scaling};
use crate::tree::Tree;
use crate::{Range, Seed, Size};

/// A cloneable generator function producing a lazy shrink tree.
pub struct Gen<T> {
    run: Rc<dyn Fn(Size, Seed) -> Option<Tree<T>>>,
}

impl<T> Clone for Gen<T> {
    fn clone(&self) -> Self {
        Gen {
            run: Rc::clone(&self.run),
        }
    }
}

impl<T: 'static> Gen<T> {
    /// Builds a generator from a function receiving the size and a mutable
    /// seed and returning a shrink tree.
    pub fn from_fn<F>(f: F) -> Gen<T>
    where
        F: Fn(Size, &mut Seed) -> Tree<T> + 'static,
    {
        Gen::from_fn_opt(move |size, seed| Some(f(size, seed)))
    }

    /// Builds a generator that may discard a generation by returning `None`.
    pub fn from_fn_opt<F>(f: F) -> Gen<T>
    where
        F: Fn(Size, &mut Seed) -> Option<Tree<T>> + 'static,
    {
        Gen {
            run: Rc::new(move |size, mut seed| f(size, &mut seed)),
        }
    }

    /// A generator that always produces the same value, with no shrinking.
    pub fn constant(value: T) -> Gen<T>
    where
        T: 'static,
    {
        let tree = Tree::singleton(value);
        Gen {
            run: Rc::new(move |_, _| Some(tree.clone())),
        }
    }

    /// Builds a generator whose behaviour depends on the current size.
    pub fn sized<F>(f: F) -> Gen<T>
    where
        F: Fn(Size) -> Gen<T> + 'static,
    {
        Gen::from_fn_opt(move |size, seed| f(size).run_raw(size, *seed))
    }

    /// Runs this generator at a fixed size, ignoring the ambient size.
    pub fn resize(self, size: Size) -> Gen<T> {
        Gen::from_fn_opt(move |_, seed| self.run_raw(size, *seed))
    }

    /// Transforms the ambient size before running this generator.
    pub fn scale<F>(self, f: F) -> Gen<T>
    where
        F: Fn(Size) -> Size + 'static,
    {
        Gen::from_fn_opt(move |size, seed| self.run_raw(f(size), *seed))
    }

    /// Runs the generator, returning the root shrink tree or `None` on
    /// discard.
    pub fn generate(&self, size: Size, seed: Seed) -> Option<Tree<T>> {
        self.run_raw(size, seed)
    }

    /// Runs the generator and clones the root value out. This convenience
    /// method requires `T: Clone`; use [`Gen::generate`] to avoid that bound.
    pub fn sample(&self, size: Size, seed: Seed) -> Option<T>
    where
        T: Clone,
    {
        self.run_raw(size, seed)
            .map(|tree| T::clone(tree.root()))
    }

    pub(crate) fn run_raw(&self, size: Size, seed: Seed) -> Option<Tree<T>> {
        (self.run)(size, seed)
    }

    /// Maps every value in the shrink tree with `f`.
    pub fn map<U, F>(self, f: F) -> Gen<U>
    where
        F: Fn(&T) -> U + 'static,
        U: 'static,
    {
        let f: Rc<dyn Fn(&T) -> U> = Rc::new(f);
        Gen::from_fn_opt(move |size, seed| {
            let f = Rc::clone(&f);
            Some(self.run_raw(size, *seed)?.map(move |value| f(value)))
        })
    }

    /// Monadic bind: generates an outer value and uses it to choose a second
    /// generator. When an outer value shrinks, the continuation is re-run with
    /// the shrunk value; shrinking also explores the inner generator's tree.
    pub fn flat_map<U, F>(self, f: F) -> Gen<U>
    where
        F: Fn(&T) -> Gen<U> + 'static,
        T: 'static,
        U: 'static,
    {
        let f: Rc<dyn Fn(&T) -> Gen<U>> = Rc::new(f);
        Gen::from_fn_opt(move |size, seed| {
            let mut stream = *seed;
            let outer_seed = stream.split();
            let inner_seed = stream.split();
            let outer = self.run_raw(size, outer_seed)?;
            let f_for_bind = Rc::clone(&f);
            bind_gen_tree(
                outer,
                Rc::new(move |t: &T| f_for_bind(t).run_raw(size, inner_seed)),
            )
        })
    }

    /// Alias for [`Gen::flat_map`].
    pub fn and_then<U, F>(self, f: F) -> Gen<U>
    where
        F: Fn(&T) -> Gen<U> + 'static,
        T: 'static,
        U: 'static,
    {
        self.flat_map(f)
    }

    /// Alias for [`Gen::flat_map`].
    pub fn bind<U, F>(self, f: F) -> Gen<U>
    where
        F: Fn(&T) -> Gen<U> + 'static,
        T: 'static,
        U: 'static,
    {
        self.flat_map(f)
    }

    /// Keeps only values satisfying `predicate`, pruning failing shrink
    /// branches. Generation retries with fresh splits and eventually discards
    /// (`None`) if no value satisfies the predicate.
    pub fn filter<F>(self, predicate: F) -> Gen<T>
    where
        F: Fn(&T) -> bool + 'static,
        T: 'static,
    {
        let predicate: Rc<dyn Fn(&T) -> bool> = Rc::new(predicate);
        Gen::from_fn_opt(move |size, seed| {
            let mut stream = *seed;
            for _ in 0..100 {
                let trial = stream.split();
                if let Some(tree) = self.run_raw(size, trial) {
                    if predicate(tree.root()) {
                        let p = Rc::clone(&predicate);
                        return tree.filter(move |value| p(value));
                    }
                }
            }
            None
        })
    }

    /// Maps and filters in one pass, retrying when the root maps to `None` and
    /// pruning mapped shrink branches that return `None`.
    pub fn filter_map<U, F>(self, f: F) -> Gen<U>
    where
        F: Fn(&T) -> Option<U> + 'static,
        T: 'static,
        U: 'static,
    {
        let f: Rc<dyn Fn(&T) -> Option<U>> = Rc::new(f);
        Gen::from_fn_opt(move |size, seed| {
            let mut stream = *seed;
            for _ in 0..100 {
                let trial = stream.split();
                if let Some(tree) = self.run_raw(size, trial) {
                    if f(tree.root()).is_some() {
                        let f = Rc::clone(&f);
                        return tree.filter_map(move |value| f(value));
                    }
                }
            }
            None
        })
    }

    /// Drops all shrinking information, keeping only the generated value.
    pub fn prune(self) -> Gen<T> {
        Gen::from_fn_opt(move |size, seed| Some(self.run_raw(size, *seed)?.prune()))
    }

    /// Adds extra shrinks produced by `f` to every node of the shrink tree.
    ///
    /// Each value returned by `f(value)` becomes a child subtree that is
    /// itself expanded with `f`, so `f` should be well-founded (never yield
    /// the same value forever).
    pub fn shrink_with<F>(self, f: F) -> Gen<T>
    where
        F: Fn(&T) -> Vec<T> + 'static,
        T: 'static,
    {
        let f: Rc<dyn Fn(&T) -> Vec<T>> = Rc::new(f);
        Gen::from_fn_opt(move |size, seed| {
            Some(expand_shrinks(self.run_raw(size, *seed)?, Rc::clone(&f)))
        })
    }

    /// Uniformly chooses one of the given generators. An empty list discards.
    pub fn choice(choices: Vec<Gen<T>>) -> Gen<T>
    where
        T: 'static,
    {
        Gen::from_fn_opt(move |size, seed| {
            if choices.is_empty() {
                return None;
            }
            let mut stream = *seed;
            let index = (stream.next_u64() as usize) % choices.len();
            choices[index].run_raw(size, stream)
        })
    }

    /// Chooses one of the given generators proportionally to its weight.
    /// Zero-weight entries are ignored; a total weight of zero discards.
    pub fn frequency(weighted: Vec<(u32, Gen<T>)>) -> Gen<T>
    where
        T: 'static,
    {
        Gen::from_fn_opt(move |size, seed| {
            let total: u64 = weighted.iter().map(|(w, _)| *w as u64).sum();
            if total == 0 {
                return None;
            }
            let mut stream = *seed;
            let mut pick = stream.next_u64() % total;
            for (weight, generator) in &weighted {
                let weight = *weight as u64;
                if pick < weight {
                    return generator.run_raw(size, stream);
                }
                pick -= weight;
            }
            None
        })
    }

    /// Builds a recursive generator from a base case and a step function.
    ///
    /// At size 0 the base generator is used. Otherwise the step function
    /// receives a generator whose recursive uses run at half the size, which
    /// guarantees termination for well-founded steps.
    pub fn recursive<F>(base: Gen<T>, step: F) -> Gen<T>
    where
        F: Fn(Gen<T>) -> Gen<T> + 'static,
        T: 'static,
    {
        recursive(base, step)
    }
}

fn bind_gen_tree<T: 'static, U: 'static>(
    tree: Tree<T>,
    f: Rc<dyn Fn(&T) -> Option<Tree<U>>>,
) -> Option<Tree<U>> {
    let inner = f(tree.root())?;
    let root = inner.root_rc();
    let inner_for_children = inner;
    let f_for_children = Rc::clone(&f);
    Some(Tree::from_root_and_lazy(root, move || {
        let mut children: Vec<Tree<U>> = tree
            .children()
            .iter()
            .filter_map(|child| {
                bind_gen_tree(child.clone(), Rc::clone(&f_for_children))
            })
            .collect();
        children.extend(inner_for_children.children().iter().cloned());
        children
    }))
}

fn expand_shrinks<T: 'static>(tree: Tree<T>, f: Rc<dyn Fn(&T) -> Vec<T>>) -> Tree<T> {
    let extras = f(tree.root());
    let root = tree.root_rc();
    Tree::from_root_and_lazy(root, move || {
        let mut children: Vec<Tree<T>> = tree
            .children()
            .iter()
            .map(|child| expand_shrinks(child.clone(), Rc::clone(&f)))
            .collect();
        for value in extras {
            children.push(expand_value_shrinks(value, Rc::clone(&f)));
        }
        children
    })
}

fn expand_value_shrinks<T: 'static>(value: T, f: Rc<dyn Fn(&T) -> Vec<T>>) -> Tree<T> {
    let root = Rc::new(value);
    let root_for_children = Rc::clone(&root);
    Tree::from_root_and_lazy(root, move || {
        f(&root_for_children)
            .into_iter()
            .map(|value| expand_value_shrinks(value, Rc::clone(&f)))
            .collect()
    })
}

/// Builds a generator from a raw size/seed function. Alias for
/// [`Gen::from_fn`].
pub fn from_fn<T: 'static, F>(f: F) -> Gen<T>
where
    F: Fn(Size, &mut Seed) -> Tree<T> + 'static,
{
    Gen::from_fn(f)
}

/// Builds a generator from a raw size/seed function. Alias for
/// [`Gen::from_fn`].
pub fn generate<T: 'static, F>(f: F) -> Gen<T>
where
    F: Fn(Size, &mut Seed) -> Tree<T> + 'static,
{
    Gen::from_fn(f)
}

/// Builds a generator that may discard by returning `None`.
pub fn from_fn_opt<T: 'static, F>(f: F) -> Gen<T>
where
    F: Fn(Size, &mut Seed) -> Option<Tree<T>> + 'static,
{
    Gen::from_fn_opt(f)
}

/// A generator that always produces the same value.
pub fn constant<T: 'static>(value: T) -> Gen<T> {
    Gen::constant(value)
}

/// Builds a generator whose behaviour depends on the current size.
pub fn sized<T: 'static, F>(f: F) -> Gen<T>
where
    F: Fn(Size) -> Gen<T> + 'static,
{
    Gen::sized(f)
}

/// Runs `gen` at a fixed size.
pub fn resize<T: 'static>(size: Size, generator: Gen<T>) -> Gen<T> {
    generator.resize(size)
}

/// Transforms the ambient size before running `gen`.
pub fn scale<T: 'static, F>(generator: Gen<T>, f: F) -> Gen<T>
where
    F: Fn(Size) -> Size + 'static,
{
    generator.scale(f)
}

/// Uniformly chooses one of the given generators.
pub fn choice<T: 'static>(choices: Vec<Gen<T>>) -> Gen<T> {
    Gen::choice(choices)
}

/// Alias for [`choice`].
pub fn one_of<T: 'static>(choices: Vec<Gen<T>>) -> Gen<T> {
    Gen::choice(choices)
}

/// Chooses one of the given generators proportionally to its weight.
pub fn frequency<T: 'static>(weighted: Vec<(u32, Gen<T>)>) -> Gen<T> {
    Gen::frequency(weighted)
}

/// Alias for [`frequency`].
pub fn weighted_choice<T: 'static>(weighted: Vec<(u32, Gen<T>)>) -> Gen<T> {
    Gen::frequency(weighted)
}

/// Builds a recursive generator from a base case and a step function.
pub fn recursive<T, F>(base: Gen<T>, step: F) -> Gen<T>
where
    F: Fn(Gen<T>) -> Gen<T> + 'static,
    T: 'static,
{
    let base = Rc::new(base);
    let step: Rc<dyn Fn(Gen<T>) -> Gen<T>> = Rc::new(step);

    fn build<T: 'static>(
        base: &Rc<Gen<T>>,
        step: &Rc<dyn Fn(Gen<T>) -> Gen<T>>,
        size: Size,
    ) -> Gen<T> {
        if size == 0 {
            return (**base).clone();
        }
        let child_size = size / 2;
        let child_base = Rc::clone(base);
        let child_step = Rc::clone(step);
        let rec = Gen::from_fn_opt(move |_, seed| {
            build(&child_base, &child_step, child_size).run_raw(child_size, *seed)
        });
        step(rec)
    }

    Gen::sized(move |size| build(&base, &step, size))
}

// ---------------------------------------------------------------------------
// Integer generators
// ---------------------------------------------------------------------------

/// Integer types supported by [`int`].
pub trait Integral: crate::RangeValue + Copy + Ord + 'static {
    /// Converts to `i128` without loss.
    fn to_i128(self) -> i128;
    /// Converts from `i128`; the value is guaranteed to be in range.
    fn from_i128(value: i128) -> Self;
}

macro_rules! impl_integral {
    ($($t:ty),* $(,)?) => {
        $(impl Integral for $t {
            fn to_i128(self) -> i128 { self as i128 }
            fn from_i128(value: i128) -> Self { value as $t }
        })*
    };
}

impl_integral!(i8, i16, i32, i64, isize, u8, u16, u32, u64, usize);

fn active_int_bounds<T: Integral>(
    range: Range<T>,
    size: Size,
) -> (i128, i128, i128) {
    let origin = range.origin().to_i128();
    let min = range.min().to_i128();
    let max = range.max().to_i128();
    let factor = interpolation_factor(range.scaling(), size);
    if factor <= 0.0 || range.scaling() == Scaling::Constant {
        return (origin, origin, origin);
    }
    let lower = if min < origin {
        let distance = (origin - min) as f64;
        let scaled = (distance * factor).round() as i128;
        (origin - scaled).max(min)
    } else {
        origin
    };
    let upper = if max > origin {
        let distance = (max - origin) as f64;
        let scaled = (distance * factor).round() as i128;
        (origin + scaled).min(max)
    } else {
        origin
    };
    (origin, lower.min(origin), upper.max(origin))
}

fn random_i128_in(seed: &mut Seed, lo: i128, hi: i128) -> i128 {
    if lo >= hi {
        return lo;
    }
    let span = (hi as i128 - lo as i128 + 1) as u128;
    let bits = ((seed.next_u64() as u128) << 64) | (seed.next_u64() as u128);
    lo + (bits % span) as i128
}

fn shrink_towards_i128(value: i128, origin: i128) -> Vec<i128> {
    if value == origin {
        return Vec::new();
    }
    let diff = value - origin;
    let mut out = vec![origin];
    let abs = diff.unsigned_abs();
    let mut divisor: u128 = 2;
    while divisor <= abs {
        let step = diff / divisor as i128;
        let candidate = value - step;
        if candidate != value && candidate != origin && !out.contains(&candidate) {
            out.push(candidate);
        }
        divisor = match divisor.checked_mul(2) {
            Some(next) => next,
            None => break,
        };
    }
    out
}

fn int_tree<T: Integral>(value: T, origin: i128) -> Tree<T> {
    let current = value.to_i128();
    let children = shrink_towards_i128(current, origin);
    Tree::lazy(value, move || {
        children
            .into_iter()
            .map(|child| int_tree(T::from_i128(child), origin))
            .collect()
    })
}

/// A size-aware integer generator shrinking towards the range's origin.
///
/// Generation is biased towards the origin and the active lower/upper bounds;
/// the remainder is uniform within the active bounds.
pub fn int<T: Integral>(range: Range<T>) -> Gen<T> {
    Gen::from_fn(move |size, seed| {
        let (origin, lower, upper) = active_int_bounds(range, size);
        let value = match seed.next_u64() % 16 {
            0 => origin,
            1 => lower,
            2 => upper,
            _ => random_i128_in(seed, lower, upper),
        };
        int_tree(T::from_i128(value), origin)
    })
}

/// Generator for `i8` values in `range`.
pub fn i8(range: Range<i8>) -> Gen<i8> {
    int(range)
}
/// Generator for `i16` values in `range`.
pub fn i16(range: Range<i16>) -> Gen<i16> {
    int(range)
}
/// Generator for `i32` values in `range`.
pub fn i32(range: Range<i32>) -> Gen<i32> {
    int(range)
}
/// Generator for `i64` values in `range`.
pub fn i64(range: Range<i64>) -> Gen<i64> {
    int(range)
}
/// Generator for `isize` values in `range`.
pub fn isize(range: Range<isize>) -> Gen<isize> {
    int(range)
}
/// Generator for `u8` values in `range`.
pub fn u8(range: Range<u8>) -> Gen<u8> {
    int(range)
}
/// Generator for `u16` values in `range`.
pub fn u16(range: Range<u16>) -> Gen<u16> {
    int(range)
}
/// Generator for `u32` values in `range`.
pub fn u32(range: Range<u32>) -> Gen<u32> {
    int(range)
}
/// Generator for `u64` values in `range`.
pub fn u64(range: Range<u64>) -> Gen<u64> {
    int(range)
}
/// Generator for `usize` values in `range`.
pub fn usize(range: Range<usize>) -> Gen<usize> {
    int(range)
}

// ---------------------------------------------------------------------------
// Float generators
// ---------------------------------------------------------------------------

/// Float types supported by [`float`].
pub trait Float: crate::RangeValue + Copy + PartialOrd + 'static {
    fn to_f64(self) -> f64;
    fn from_f64(value: f64) -> Self;
    fn is_finite_value(self) -> bool;
}

impl Float for f32 {
    fn to_f64(self) -> f64 {
        self as f64
    }
    fn from_f64(value: f64) -> Self {
        value as f32
    }
    fn is_finite_value(self) -> bool {
        self.is_finite()
    }
}

impl Float for f64 {
    fn to_f64(self) -> f64 {
        self
    }
    fn from_f64(value: f64) -> Self {
        value
    }
    fn is_finite_value(self) -> bool {
        self.is_finite()
    }
}

fn shrink_towards_f64(value: f64, origin: f64) -> Vec<f64> {
    if value == origin || !value.is_finite() || !origin.is_finite() {
        return Vec::new();
    }
    let diff = value - origin;
    let mut out = vec![origin];
    let mut divisor = 2.0_f64;
    for _ in 0..64 {
        let step = diff / divisor;
        let candidate = value - step;
        if !candidate.is_finite() {
            break;
        }
        if candidate == value || candidate == origin {
            break;
        }
        if !out.contains(&candidate) {
            out.push(candidate);
        }
        divisor *= 2.0;
        if !divisor.is_finite() || divisor > 1.0e300 {
            break;
        }
    }
    out
}

fn float_tree<T: Float>(value: T, origin: f64) -> Tree<T> {
    let current = value.to_f64();
    let children = shrink_towards_f64(current, origin);
    Tree::lazy(value, move || {
        children
            .into_iter()
            .map(|child| float_tree(T::from_f64(child), origin))
            .collect()
    })
}

/// A size-aware float generator shrinking finitely towards the origin.
///
/// Bounds must be finite and ordered; non-finite bounds panic when the
/// generator is built. Generated values are always finite and never NaN.
pub fn float<T: Float>(range: Range<T>) -> Gen<T> {
    assert!(
        range.min().is_finite_value() && range.max().is_finite_value(),
        "float range bounds must be finite"
    );
    let origin = range.origin().to_f64();
    let min = range.min().to_f64();
    let max = range.max().to_f64();
    Gen::from_fn(move |size, seed| {
        let factor = interpolation_factor(range.scaling(), size);
        let (lower, upper) = if factor <= 0.0 || range.scaling() == Scaling::Constant {
            (origin, origin)
        } else if range.scaling() == Scaling::Constant {
            (origin, origin)
        } else {
            let lower = (origin - (origin - min) * factor).max(min);
            let upper = (origin + (max - origin) * factor).min(max);
            (lower.min(origin), upper.max(origin))
        };
        let mut draw = || -> f64 {
            let unit =
                (seed.next_u64() >> 11) as f64 * (1.0 / ((1u64 << 53) as f64));
            let value = match seed.next_u64() % 16 {
                0 => origin,
                1 => lower,
                2 => upper,
                _ => lower + unit * (upper - lower),
            };
            if value.is_finite() {
                value.clamp(min, max)
            } else {
                origin
            }
        };
        let value = draw();
        let mut result = T::from_f64(value);
        // Guard against rounding outside the requested interval on cast.
        let min_t = T::from_f64(min);
        let max_t = T::from_f64(max);
        if result < min_t {
            result = min_t;
        } else if result > max_t {
            result = max_t;
        }
        if !result.is_finite_value() {
            result = T::from_f64(origin);
        }
        float_tree(result, origin)
    })
}

/// Generator for finite `f32` values in `range`.
pub fn f32(range: Range<f32>) -> Gen<f32> {
    float(range)
}

/// Generator for finite `f64` values in `range`.
pub fn f64(range: Range<f64>) -> Gen<f64> {
    float(range)
}

// ---------------------------------------------------------------------------
// Boolean, character, string and collection generators
// ---------------------------------------------------------------------------

/// Generator for booleans. `true` shrinks to `false`.
pub fn bool() -> Gen<bool> {
    Gen::from_fn(|_, seed| {
        let value = seed.next_u64() & 1 == 1;
        Tree::lazy(value, move || {
            if value {
                vec![Tree::singleton(false)]
            } else {
                Vec::new()
            }
        })
    })
}

/// Generator for a `char` in the given character range. Surrogates are
/// filtered out automatically.
pub fn char_range(range: Range<char>) -> Gen<char> {
    let int_range = Range::from_parts(
        range.origin() as u32,
        range.min() as u32,
        range.max() as u32,
        range.scaling(),
    );
    int(int_range).filter_map(|value| char::from_u32(*value))
}

/// Generator for printable ASCII characters (`' '..='~'`), shrinking towards
/// `' '`.
pub fn printable_char() -> Gen<char> {
    char_range(Range::linear(' ', '~'))
}

/// Generator for printable characters. Alias for [`printable_char`].
pub fn char() -> Gen<char> {
    printable_char()
}

/// Generator for ASCII characters (`'\u{0}'..='\u{7F}'`), shrinking towards
/// NUL.
pub fn ascii_char() -> Gen<char> {
    char_range(Range::linear('\0', '\u{7f}'))
}

/// Builds a vector shrink tree from a length tree and element trees.
///
/// Shrinking explores shorter lengths first, then shrinks individual elements
/// while keeping the length. Elements are cloned from their tree roots so
/// that unrelated branches can share unchanged elements; this is why `T`
/// requires `Clone` for collection generators.
pub(crate) fn vec_tree_from_parts<T: Clone + 'static>(
    length_tree: Tree<usize>,
    elems: Vec<Tree<T>>,
) -> Tree<Vec<T>> {
    let length = *length_tree.root();
    let elems: Vec<Tree<T>> = elems.into_iter().take(length).collect();
    let root: Vec<T> = elems.iter().map(|tree| tree.root().clone()).collect();
    Tree::lazy(root, move || {
        let mut children = Vec::new();
        for length_child in length_tree.children() {
            children.push(vec_tree_from_parts(length_child.clone(), elems.clone()));
        }
        for index in 0..elems.len() {
            for elem_child in elems[index].children() {
                let mut new_elems = elems.clone();
                new_elems[index] = elem_child.clone();
                children.push(vec_tree_from_parts(length_tree.clone(), new_elems));
            }
        }
        children
    })
}

/// Generator for vectors. The length is drawn from `range` and shrinks
/// towards its origin; elements are generated with `elem` and shrink
/// individually.
pub fn vec<T: Clone + 'static>(
    range: Range<usize>,
    elem: Gen<T>,
) -> Gen<Vec<T>> {
    Gen::from_fn_opt(move |size, seed| {
        let mut stream = *seed;
        let length_seed = stream.split();
        let elements_seed = stream.split();
        let length_tree = usize(range).run_raw(size, length_seed)?;
        let length = *length_tree.root();
        let mut element_stream = elements_seed;
        let mut elems = Vec::with_capacity(length);
        for _ in 0..length {
            let elem_seed = element_stream.split();
            elems.push(elem.run_raw(size, elem_seed)?);
        }
        Some(vec_tree_from_parts(length_tree, elems))
    })
}

/// Generator for strings. The length is drawn from `range` and characters
/// are generated with `char_gen`.
pub fn string(range: Range<usize>, char_gen: Gen<char>) -> Gen<String> {
    vec(range, char_gen).map(|chars| chars.iter().copied().collect())
}

/// Generator for printable ASCII strings.
pub fn printable_string(range: Range<usize>) -> Gen<String> {
    string(range, printable_char())
}

/// Generator for ASCII strings.
pub fn ascii_string(range: Range<usize>) -> Gen<String> {
    string(range, ascii_char())
}

/// Generator for optional values. `None` is chosen sometimes; `Some(value)`
/// shrinks to `None` and to shrunk inner values.
pub fn option<T: Clone + 'static>(elem: Gen<T>) -> Gen<Option<T>> {
    Gen::from_fn_opt(move |size, seed| {
        let mut stream = *seed;
        let choice_seed = stream.split();
        let elem_seed = stream.split();
        let mut choice_stream = choice_seed;
        let present = choice_stream.next_u64() % 4 != 0;
        if !present {
            return Some(Tree::singleton(None));
        }
        let tree = elem.run_raw(size, elem_seed)?;
        let mapped = tree.map(|value| Some(value.clone()));
        Some(mapped.prepend_children(vec![Tree::singleton(None)]))
    })
}

/// Generator for results. `Err` shrinks to `Ok` when the success generator
/// can produce a value.
pub fn result<T: Clone + 'static, E: Clone + 'static>(
    ok: Gen<T>,
    err: Gen<E>,
) -> Gen<Result<T, E>> {
    Gen::from_fn_opt(move |size, seed| {
        let mut stream = *seed;
        let choice_seed = stream.split();
        let ok_seed = stream.split();
        let err_seed = stream.split();
        let mut choice_stream = choice_seed;
        let choose_ok = choice_stream.next_u64() & 1 == 0;
        if choose_ok {
            let tree = ok.run_raw(size, ok_seed)?;
            Some(tree.map(|value| Ok(value.clone())))
        } else {
            let tree = err.run_raw(size, err_seed)?;
            let mapped = tree.map(|value| Err(value.clone()));
            match ok.run_raw(size, ok_seed) {
                Some(ok_tree) => Some(mapped.prepend_children(vec![
                    ok_tree.map(|value| Ok(value.clone())),
                ])),
                None => Some(mapped),
            }
        }
    })
}

fn pair_tree<A: Clone + 'static, B: Clone + 'static>(
    first: Tree<A>,
    second: Tree<B>,
) -> Tree<(A, B)> {
    let root = (first.root().clone(), second.root().clone());
    Tree::lazy(root, move || {
        let mut children = Vec::new();
        for child in first.children() {
            children.push(pair_tree(child.clone(), second.clone()));
        }
        for child in second.children() {
            children.push(pair_tree(first.clone(), child.clone()));
        }
        children
    })
}

/// Generator for 2-tuples, shrinking each component independently.
pub fn tuple2<A: Clone + 'static, B: Clone + 'static>(
    first: Gen<A>,
    second: Gen<B>,
) -> Gen<(A, B)> {
    Gen::from_fn_opt(move |size, seed| {
        let mut stream = *seed;
        let first_seed = stream.split();
        let second_seed = stream.split();
        let first_tree = first.run_raw(size, first_seed)?;
        let second_tree = second.run_raw(size, second_seed)?;
        Some(pair_tree(first_tree, second_tree))
    })
}

/// Generator for 3-tuples, shrinking each component independently.
pub fn tuple3<A: Clone + 'static, B: Clone + 'static, C: Clone + 'static>(
    first: Gen<A>,
    second: Gen<B>,
    third: Gen<C>,
) -> Gen<(A, B, C)> {
    tuple2(tuple2(first, second), third)
        .map(|((a, b), c)| (a.clone(), b.clone(), c.clone()))
}

/// Generator for 4-tuples, shrinking each component independently.
pub fn tuple4<
    A: Clone + 'static,
    B: Clone + 'static,
    C: Clone + 'static,
    D: Clone + 'static,
>(
    first: Gen<A>,
    second: Gen<B>,
    third: Gen<C>,
    fourth: Gen<D>,
) -> Gen<(A, B, C, D)> {
    tuple2(tuple2(first, second), tuple2(third, fourth))
        .map(|((a, b), (c, d))| (a.clone(), b.clone(), c.clone(), d.clone()))
}

/// Generator for `HashSet` values.
pub fn hash_set<T: Clone + Eq + Hash + 'static>(
    range: Range<usize>,
    elem: Gen<T>,
) -> Gen<HashSet<T>> {
    vec(range, elem).map(|values| values.iter().cloned().collect())
}

/// Generator for `BTreeSet` values.
pub fn btree_set<T: Clone + Ord + 'static>(
    range: Range<usize>,
    elem: Gen<T>,
) -> Gen<BTreeSet<T>> {
    vec(range, elem).map(|values| values.iter().cloned().collect())
}

/// Generator for `HashMap` values.
pub fn hash_map<K, V>(
    range: Range<usize>,
    key: Gen<K>,
    value: Gen<V>,
) -> Gen<HashMap<K, V>>
where
    K: Clone + Eq + Hash + 'static,
    V: Clone + 'static,
{
    vec(range, tuple2(key, value))
        .map(|entries| entries.iter().cloned().collect())
}

/// Generator for `BTreeMap` values.
pub fn btree_map<K, V>(
    range: Range<usize>,
    key: Gen<K>,
    value: Gen<V>,
) -> Gen<BTreeMap<K, V>>
where
    K: Clone + Ord + 'static,
    V: Clone + 'static,
{
    vec(range, tuple2(key, value))
        .map(|entries| entries.iter().cloned().collect())
}
