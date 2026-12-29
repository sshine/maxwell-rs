//! A tiny library whose unit tests use Maxwell's native harness instead of
//! libtest. `[lib] harness = false` plus a `#[cfg(test)]` entry point replaces
//! the generated libtest main while keeping `#[cfg(test)] mod tests` intact.

/// Reverse a slice.
pub fn reverse<T: Clone>(items: &[T]) -> Vec<T> {
    items.iter().rev().cloned().collect()
}

/// The sum of the first `n` odd numbers.
pub fn first_odd_sum(n: u32) -> u32 {
    n * n
}

#[cfg(test)]
mod tests {
    use super::*;
    use maxwell::test;

    #[test]
    fn reverse_of_empty_is_empty() {
        assert!(reverse::<u8>(&[]).is_empty());
    }

    #[test]
    fn first_odd_sum_matches_squares() -> Result<(), String> {
        for n in 0..20 {
            let sum: u32 = (0..n).map(|k| 2 * k + 1).sum();
            if sum != first_odd_sum(n) {
                return Err(format!("n={n}: odd sum {sum} != {}", first_odd_sum(n)));
            }
        }
        Ok(())
    }

    #[test]
    fn reverse_twice_is_identity() -> Result<(), maxwell::prop::Failure> {
        maxwell::prop::prop! {
            let xs = maxwell::prop::for_all!(gen::vec(
                range::linear(0usize, 30),
                gen::i8(range::linear(0, i8::MAX)),
            ));
            let twice = reverse(&reverse(&xs));
            maxwell::prop::assert_eq!(twice, *xs);
        }
        .named("reverse twice")
        .check_with(maxwell::prop::Config::new().with_quiet(true))
    }
}

#[cfg(test)]
maxwell::main!();
