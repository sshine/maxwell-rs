//! Size-aware ranges for numeric and character generators.
//!
//! A [`Range<T>`] combines an explicit origin with lower and upper bounds and
//! a scaling strategy. The active bounds at a given [`Size`] grow from the
//! origin towards the configured bounds:
//!
//! * [`Range::constant`] always yields the single value.
//! * [`Range::linear`] grows the distance from the origin linearly with size.
//! * [`Range::exponential`] grows the distance exponentially with size.
//!
//! Sizes at or above 100 reach the full bounds; size 0 yields the origin.
//! Shrinking always moves values towards the origin, so generators built from
//! a range shrink to simple values regardless of the bounds.

use crate::Size;

/// How a range's active bounds grow with the size parameter.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Scaling {
    /// Always generate the origin.
    Constant,
    /// Linear interpolation from origin to bounds as size grows.
    Linear,
    /// Exponential interpolation from origin to bounds as size grows.
    Exponential,
}

/// A value that can be used as the origin of a [`Range`].
///
/// Implemented for primitive integers, floats and `char`.
pub trait RangeValue: Copy + PartialOrd + 'static {
    /// The natural zero/simple value used by [`Range::linear`] and
    /// [`Range::exponential`] when no explicit origin is given.
    fn zero() -> Self;
}

macro_rules! impl_zero {
    ($($t:ty),* $(,)?) => {
        $(impl RangeValue for $t {
            fn zero() -> Self { 0 as $t }
        })*
    };
}

impl_zero!(
    i8, i16, i32, i64, i128, isize, u8, u16, u32, u64, u128, usize
);

impl RangeValue for f32 {
    fn zero() -> Self {
        0.0
    }
}

impl RangeValue for f64 {
    fn zero() -> Self {
        0.0
    }
}

impl RangeValue for char {
    fn zero() -> Self {
        '\0'
    }
}

/// A size-aware generation range with an origin.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Range<T> {
    origin: T,
    min: T,
    max: T,
    scaling: Scaling,
}

impl<T: RangeValue> Range<T> {
    /// A range containing only `value`.
    pub fn constant(value: T) -> Range<T> {
        Range {
            origin: value,
            min: value,
            max: value,
            scaling: Scaling::Constant,
        }
    }

    /// A linear range over `lo..=hi`, using zero when it lies in the interval
    /// and otherwise the nearest bound as the origin.
    pub fn linear(lo: T, hi: T) -> Range<T> {
        let origin = clamp_zero(lo, hi);
        Range::linear_from(origin, lo, hi)
    }

    /// A linear range with an explicit origin. The origin is clamped to
    /// `lo..=hi` so it is always a valid generated value.
    pub fn linear_from(origin: T, lo: T, hi: T) -> Range<T> {
        Range::from_parts(origin, lo, hi, Scaling::Linear)
    }

    /// An exponential range over `lo..=hi`, choosing the origin like
    /// [`Range::linear`].
    pub fn exponential(lo: T, hi: T) -> Range<T> {
        let origin = clamp_zero(lo, hi);
        Range::exponential_from(origin, lo, hi)
    }

    /// An exponential range with an explicit origin, clamped to `lo..=hi`.
    pub fn exponential_from(origin: T, lo: T, hi: T) -> Range<T> {
        Range::from_parts(origin, lo, hi, Scaling::Exponential)
    }

    /// A range with explicit bounds, origin and scaling.
    pub fn from_parts(origin: T, lo: T, hi: T, scaling: Scaling) -> Range<T> {
        assert!(lo <= hi, "range lower bound must not exceed upper bound");
        let origin = clamp(origin, lo, hi);
        Range {
            origin,
            min: lo,
            max: hi,
            scaling,
        }
    }

    /// The origin that values shrink towards and size 0 generates.
    pub fn origin(&self) -> T {
        self.origin
    }

    /// The inclusive lower bound.
    pub fn min(&self) -> T {
        self.min
    }

    /// The inclusive upper bound.
    pub fn max(&self) -> T {
        self.max
    }

    /// The scaling strategy.
    pub fn scaling(&self) -> Scaling {
        self.scaling
    }
}

fn clamp<T: PartialOrd>(value: T, lo: T, hi: T) -> T {
    if value < lo {
        lo
    } else if value > hi {
        hi
    } else {
        value
    }
}

fn clamp_zero<T: RangeValue>(lo: T, hi: T) -> T {
    assert!(lo <= hi, "range lower bound must not exceed upper bound");
    let zero = T::zero();
    clamp(zero, lo, hi)
}

/// A constant range containing only `value`.
pub fn constant<T: RangeValue>(value: T) -> Range<T> {
    Range::constant(value)
}

/// A linear range over `lo..=hi` using zero as origin where it lies inside
/// the interval, otherwise the nearest bound.
pub fn linear<T: RangeValue>(lo: T, hi: T) -> Range<T> {
    Range::linear(lo, hi)
}

/// A linear range with an explicit origin.
pub fn linear_from<T: RangeValue>(origin: T, lo: T, hi: T) -> Range<T> {
    Range::linear_from(origin, lo, hi)
}

/// An exponential range over `lo..=hi`.
pub fn exponential<T: RangeValue>(lo: T, hi: T) -> Range<T> {
    Range::exponential(lo, hi)
}

/// An exponential range with an explicit origin.
pub fn exponential_from<T: RangeValue>(origin: T, lo: T, hi: T) -> Range<T> {
    Range::exponential_from(origin, lo, hi)
}

/// Converts a size into a fraction in `[0, 1]`, saturating at 100.
pub(crate) fn size_fraction(size: Size) -> f64 {
    size.min(100) as f64 / 100.0
}

/// The interpolation factor for a range's scaling at a given size.
pub(crate) fn interpolation_factor(scaling: Scaling, size: Size) -> f64 {
    match scaling {
        Scaling::Constant => 0.0,
        Scaling::Linear => size_fraction(size),
        Scaling::Exponential => {
            let t = size_fraction(size);
            if t <= 0.0 {
                0.0
            } else {
                // Normalised so t = 1 maps to 1 and small t starts near 0.
                let denominator = 2.0_f64.powi(10) - 1.0;
                (2.0_f64.powf(10.0 * t) - 1.0) / denominator
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linear_uses_zero_when_in_bounds() {
        let r = Range::linear(-10i32, 20);
        assert_eq!(r.origin(), 0);
        assert_eq!(r.min(), -10);
        assert_eq!(r.max(), 20);
        assert_eq!(r.scaling(), Scaling::Linear);
    }

    #[test]
    fn linear_clamps_origin_to_interval() {
        assert_eq!(Range::linear(5u32, 10).origin(), 5);
        assert_eq!(Range::linear(-20i32, -5).origin(), -5);
        assert_eq!(Range::linear_from(100i32, 0, 10).origin(), 10);
        assert_eq!(Range::linear_from(-100i32, 0, 10).origin(), 0);
    }

    #[test]
    fn constant_has_single_point() {
        let r = Range::constant(7i64);
        assert_eq!((r.origin(), r.min(), r.max()), (7, 7, 7));
        assert_eq!(r.scaling(), Scaling::Constant);
    }

    #[test]
    fn exponential_scales_to_full_at_100() {
        assert_eq!(interpolation_factor(Scaling::Linear, 0), 0.0);
        assert_eq!(interpolation_factor(Scaling::Linear, 50), 0.5);
        assert_eq!(interpolation_factor(Scaling::Linear, 100), 1.0);
        assert_eq!(interpolation_factor(Scaling::Linear, 250), 1.0);
        assert_eq!(interpolation_factor(Scaling::Exponential, 0), 0.0);
        assert_eq!(interpolation_factor(Scaling::Exponential, 100), 1.0);
        assert!(interpolation_factor(Scaling::Exponential, 50) < 0.5);
        assert!(interpolation_factor(Scaling::Exponential, 50) > 0.0);
    }

    #[test]
    #[should_panic]
    fn rejects_inverted_bounds() {
        let _ = Range::linear(10i32, 0);
    }
}
