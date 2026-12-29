//! Properties: generation, assertions, shrinking, checking and reporting.
//!
//! A [`Property<T>`] is a continuation-passing property computation: a
//! generator can yield a `T` into a continuation, and the continued property
//! may fail with a structured [`Failure`]. Shrinks of a generated value
//! re-run the continuation, so dependent generation and assertions stay
//! coherent. [`Gen::for_all`] lifts a generator into a property and
//! [`Property::and_then`] chains properties; `gen.for_all()` plus
//! `.and_then(...)` is the macro-free API.
//!
//! [`Property::check`] runs the property with default [`Config`] and
//! [`Property::check_with`] accepts a custom configuration, including a
//! deterministic seed and [`Config::replay`] for a single exact case.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Debug;
use std::rc::Rc;
use std::time::{Duration, Instant};

use crate::failure::{CoverageSummary, Failure, Location, Report};
use crate::journal::{Journal, current_journal, with_journal};
use crate::tree::Tree;
use crate::{Gen, Seed, Size};

const DEFAULT_SEED_WORD: u64 = 0x4d41_5857_454c_4c34;

type Cont<T> = dyn Fn(Rc<T>, Size, Seed) -> Option<Tree<Outcome>>;
type RunFn<T> = dyn Fn(Size, Seed, Rc<Cont<T>>) -> Option<Tree<Outcome>>;

#[derive(Clone, Debug)]
pub(crate) struct Outcome {
    pub(crate) result: Result<(), Failure>,
    pub(crate) journal: Journal,
    /// Debug-rendered generated values along the path to this node, in
    /// generation order.
    pub(crate) trace: Vec<String>,
}

fn pass_outcome() -> Outcome {
    Outcome {
        result: Ok(()),
        journal: current_journal(),
        trace: Vec::new(),
    }
}

fn failure_outcome(mut failure: Failure) -> Outcome {
    let journal = current_journal();
    failure.extend_annotations(&journal.annotations);
    Outcome {
        result: Err(failure),
        journal,
        trace: Vec::new(),
    }
}

fn prepend_trace(tree: Tree<Outcome>, label: String) -> Tree<Outcome> {
    tree.map(move |outcome| {
        let mut outcome = outcome.clone();
        outcome.trace.insert(0, label.clone());
        outcome
    })
}

fn bind_generated<T: 'static>(
    tree: Tree<T>,
    cont: Rc<dyn Fn(Rc<T>) -> Option<Tree<Outcome>>>,
    base: Journal,
) -> Option<Tree<Outcome>> {
    let inner = cont(tree.root_rc())?;
    let root = inner.root().clone();
    let inner_for_children = inner;
    let cont_for_children = Rc::clone(&cont);
    let base_for_children = base;
    Some(Tree::from_root_and_lazy(Rc::new(root), move || {
        let mut children = Vec::new();
        for child in tree.children() {
            let child = child.clone();
            let cont = Rc::clone(&cont_for_children);
            let base = base_for_children.clone();
            let bound = with_journal(base.clone(), || bind_generated(child, cont, base.clone())).0;
            if let Some(bound) = bound {
                children.push(bound);
            }
        }
        for child in inner_for_children.children() {
            children.push(child.clone());
        }
        children
    }))
}

/// A property computation that may generate a value of type `T` and assert
/// facts about it.
pub struct Property<T> {
    run: Rc<RunFn<T>>,
    name: Option<Rc<str>>,
}

impl<T> Clone for Property<T> {
    fn clone(&self) -> Self {
        Property {
            run: Rc::clone(&self.run),
            name: self.name.clone(),
        }
    }
}

impl<T> Property<T> {
    pub(crate) fn run_raw(
        &self,
        size: Size,
        seed: Seed,
        continuation: Rc<Cont<T>>,
    ) -> Option<Tree<Outcome>> {
        (self.run)(size, seed, continuation)
    }

    /// A property that always succeeds with `value`.
    pub fn success(value: T) -> Property<T>
    where
        T: 'static,
    {
        let value = Rc::new(value);
        Property {
            run: Rc::new(move |size, seed, k| k(Rc::clone(&value), size, seed)),
            name: None,
        }
    }

    /// A property that always fails with `failure`.
    pub fn failure(failure: Failure) -> Property<T>
    where
        T: 'static,
    {
        Property {
            run: Rc::new(move |_, _, _| Some(Tree::singleton(failure_outcome(failure.clone())))),
            name: None,
        }
    }

    /// Lifts a `Result<T, Failure>` into a property.
    pub fn from_result(result: Result<T, Failure>) -> Property<T>
    where
        T: 'static,
    {
        match result {
            Ok(value) => Property::success(value),
            Err(failure) => Property::failure(failure),
        }
    }

    /// Builds a property from a fallible generation function. On success the
    /// value is passed to the continuation; on failure the property fails
    /// without shrinking.
    pub fn from_fn<F>(f: F) -> Property<T>
    where
        F: Fn(Size, &mut Seed) -> Result<T, Failure> + 'static,
        T: 'static,
    {
        let f: Rc<dyn Fn(Size, &mut Seed) -> Result<T, Failure>> = Rc::new(f);
        Property {
            run: Rc::new(move |size, seed, k| {
                let mut stream = seed;
                match f(size, &mut stream) {
                    Ok(value) => k(Rc::new(value), size, stream),
                    Err(failure) => Some(Tree::singleton(failure_outcome(failure))),
                }
            }),
            name: None,
        }
    }

    /// Names this property for failure reports.
    pub fn named(mut self, name: impl Into<String>) -> Property<T> {
        self.name = Some(Rc::from(name.into()));
        self
    }

    /// The property's name, if one was assigned.
    pub fn property_name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    /// Monadic bind: feeds the value produced by this property to `f`, then
    /// continues with the resulting property.
    ///
    /// If this property is backed by a generator, shrunk values re-run `f`
    /// with a fresh deterministic seed.
    pub fn and_then<U, F>(self, f: F) -> Property<U>
    where
        F: Fn(&T) -> Property<U> + 'static,
        T: 'static,
        U: 'static,
    {
        self.and_then_rc(move |value: Rc<T>| f(&value))
    }

    /// Like [`Property::and_then`], but the continuation receives a shared
    /// handle to the generated value. This is what `prop!` uses for
    /// sequential binds so later closures can keep earlier values alive
    /// without requiring `T: Clone`.
    #[doc(hidden)]
    pub fn and_then_rc<U, F>(self, f: F) -> Property<U>
    where
        F: Fn(Rc<T>) -> Property<U> + 'static,
        T: 'static,
        U: 'static,
    {
        let f: Rc<dyn Fn(Rc<T>) -> Property<U>> = Rc::new(f);
        let name = self.name.clone();
        Property {
            name,
            run: Rc::new(move |size, seed, k| {
                let mut stream = seed;
                let self_seed = stream.split();
                let next_seed = stream.split();
                let f = Rc::clone(&f);
                let k = Rc::clone(&k);
                let cont: Rc<Cont<T>> = Rc::new(move |value: Rc<T>, _, _| {
                    let next = f(value);
                    next.run_raw(size, next_seed, Rc::clone(&k))
                });
                self.run_raw(size, self_seed, cont)
            }),
        }
    }

    /// Alias for [`Property::and_then`].
    pub fn bind<U, F>(self, f: F) -> Property<U>
    where
        F: Fn(&T) -> Property<U> + 'static,
        T: 'static,
        U: 'static,
    {
        self.and_then(f)
    }

    /// Alias for [`Property::and_then`].
    pub fn then<U, F>(self, f: F) -> Property<U>
    where
        F: Fn(&T) -> Property<U> + 'static,
        T: 'static,
        U: 'static,
    {
        self.and_then(f)
    }

    /// Maps the successful value of this property.
    pub fn map<U, F>(self, f: F) -> Property<U>
    where
        F: Fn(&T) -> U + 'static,
        T: 'static,
        U: 'static,
    {
        self.and_then(move |value| Property::success(f(value)))
    }
}

impl<T: Debug + 'static> Gen<T> {
    /// Turns this generator into a property that generates a value, renders
    /// it with `Debug` for the counterexample trace, and passes it to the
    /// continuation.
    ///
    /// This is the entry point for the macro-free API:
    ///
    /// ```
    /// use maxwell_prop::{r#gen, range, Property};
    ///
    /// fn reverse(xs: &[i32]) -> Vec<i32> {
    ///     xs.iter().rev().copied().collect()
    /// }
    ///
    /// let prop = r#gen::vec(range::linear(0usize, 50), r#gen::i32(range::linear(-100, 100)))
    ///     .for_all()
    ///     .and_then(|xs: &Vec<i32>| {
    ///         let twice = reverse(&reverse(xs));
    ///         Property::assert(twice == *xs, "reverse is an involution")
    ///     });
    /// prop.check().expect("expected value");
    /// ```
    pub fn for_all(self) -> Property<T> {
        let generator = self;
        Property {
            name: None,
            run: Rc::new(move |size, seed, k| {
                let base = current_journal();
                let mut stream = seed;
                let gen_seed = stream.split();
                let next_seed = stream.split();
                let tree = generator.run_raw(size, gen_seed)?;
                let k_for_cont = Rc::clone(&k);
                let cont: Rc<dyn Fn(Rc<T>) -> Option<Tree<Outcome>>> =
                    Rc::new(move |value: Rc<T>| {
                        let label = format!("{value:?}");
                        let inner = k_for_cont(value, size, next_seed)?;
                        Some(prepend_trace(inner, label))
                    });
                bind_generated(tree, cont, base)
            }),
        }
    }

    /// Alias for [`Gen::for_all`].
    pub fn property(self) -> Property<T> {
        self.for_all()
    }
}

/// Lifts a generator into a property. Equivalent to `gen.for_all()`.
pub fn for_all<T: Debug + 'static>(generator: Gen<T>) -> Property<T> {
    generator.for_all()
}

/// Names a property for failure reports.
pub fn property<T>(name: impl Into<String>, prop: Property<T>) -> Property<T> {
    prop.named(name)
}

/// Returns a failing unit property with `message` and the caller's location.
///
/// This is the expression form of failure for the macro-free API; inside
/// `prop!`, the `fail!` macro returns early with the same information.
#[track_caller]
pub fn fail(message: impl Into<String>) -> Property<()> {
    Property::failure(Failure::new(message).with_location(Location::caller()))
}

/// An exact single test case to replay, stored as the seed and size reported
/// on a failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Replay {
    /// The exact seed passed to the property.
    pub seed: Seed,
    /// The exact size passed to the property.
    pub size: Size,
}

/// Configuration for [`Property::check_with`].
#[derive(Clone, Debug)]
pub struct Config {
    /// Number of successful (non-discarded) tests to run.
    pub tests: usize,
    /// Maximum number of discarded generation attempts before giving up.
    pub max_discards: usize,
    /// Maximum number of shrink attempts.
    pub max_shrinks: usize,
    /// Time budget for shrinking a single failure.
    pub shrink_timeout: Duration,
    /// Largest size passed to the property (sizes grow linearly across tests).
    pub max_size: Size,
    /// Master seed for the test stream.
    pub seed: Seed,
    /// Suppress printing the report to stderr when a check fails.
    pub quiet: bool,
    /// Run exactly one case with this seed and size instead of the normal
    /// test loop.
    pub replay: Option<Replay>,
}

/// The runner communicates `--seed` to test processes through this variable.
/// An invalid value is ignored so a malformed environment cannot make a
/// property test silently use an unintended seed.
fn default_seed() -> Seed {
    let word = std::env::var(maxwell_core::env::SEED)
        .ok()
        .and_then(|text| {
            let text = text.trim();
            match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
                Some(hex) => u64::from_str_radix(hex, 16).ok(),
                None => text.parse::<u64>().ok(),
            }
        })
        .unwrap_or(DEFAULT_SEED_WORD);
    Seed::from_word(word)
}

impl Default for Config {
    fn default() -> Self {
        Config {
            tests: 100,
            max_discards: 100,
            max_shrinks: 1000,
            shrink_timeout: Duration::from_secs(5),
            max_size: 100,
            seed: default_seed(),
            quiet: false,
            replay: None,
        }
    }
}

impl Config {
    /// The default configuration.
    pub fn new() -> Config {
        Config::default()
    }

    /// Sets the master seed and clears any replay.
    pub fn with_seed(mut self, seed: Seed) -> Config {
        self.seed = seed;
        self.replay = None;
        self
    }

    /// Sets the number of tests to run.
    pub fn with_tests(mut self, tests: usize) -> Config {
        self.tests = tests;
        self
    }

    /// Sets the discard limit.
    pub fn with_max_discards(mut self, max_discards: usize) -> Config {
        self.max_discards = max_discards;
        self
    }

    /// Sets the shrink attempt limit.
    pub fn with_max_shrinks(mut self, max_shrinks: usize) -> Config {
        self.max_shrinks = max_shrinks;
        self
    }

    /// Sets the shrink timeout.
    pub fn with_shrink_timeout(mut self, timeout: Duration) -> Config {
        self.shrink_timeout = timeout;
        self
    }

    /// Sets the maximum size.
    pub fn with_max_size(mut self, max_size: Size) -> Config {
        self.max_size = max_size;
        self
    }

    /// Suppresses or enables the printed failure report.
    pub fn with_quiet(mut self, quiet: bool) -> Config {
        self.quiet = quiet;
        self
    }

    /// Replays a single exact seed and size, typically from a previous
    /// failure's report.
    pub fn replay(seed: Seed, size: Size) -> Config {
        Config {
            replay: Some(Replay { seed, size }),
            ..Config::default()
        }
    }

    /// Sets an exact replay case on this configuration.
    pub fn with_replay(mut self, seed: Seed, size: Size) -> Config {
        self.replay = Some(Replay { seed, size });
        self
    }
}

#[derive(Clone)]
struct CoverageState {
    required: f64,
    hits: usize,
    location: Location,
}

fn record_outcome(
    outcome: &Outcome,
    distribution: &mut BTreeMap<String, usize>,
    coverage: &mut BTreeMap<String, CoverageState>,
) {
    let unique_labels: BTreeSet<&String> = outcome.journal.labels.iter().collect();
    for label in unique_labels {
        *distribution.entry(label.clone()).or_insert(0) += 1;
    }

    let mut per_test: BTreeMap<&str, (f64, bool, Location)> = BTreeMap::new();
    for record in &outcome.journal.covers {
        let required = if record.percentage.is_finite() {
            record.percentage.clamp(0.0, 100.0)
        } else {
            100.0
        };
        per_test
            .entry(record.label.as_str())
            .and_modify(|(pct, hit, loc)| {
                if required > *pct {
                    *pct = required;
                    *loc = record.location;
                }
                *hit = *hit || record.hit;
            })
            .or_insert((required, record.hit, record.location));
    }
    for (label, (required, hit, location)) in per_test {
        let state = coverage.entry(label.to_string()).or_insert(CoverageState {
            required,
            hits: 0,
            location,
        });
        if required > state.required {
            state.required = required;
            state.location = location;
        }
        if hit {
            state.hits += 1;
        }
    }
}

fn summarize_coverage(
    coverage: &BTreeMap<String, CoverageState>,
    tests_run: usize,
) -> BTreeMap<String, CoverageSummary> {
    coverage
        .iter()
        .map(|(label, state)| {
            (
                label.clone(),
                CoverageSummary {
                    required_percentage: state.required,
                    hits: state.hits,
                    tests: tests_run,
                },
            )
        })
        .collect()
}

fn size_for_attempt(attempt: usize, tests: usize, max_size: Size) -> Size {
    if max_size == 0 {
        return 0;
    }
    if tests <= 1 {
        return 0;
    }
    let numerator = attempt as u128 * max_size as u128;
    let denominator = (tests - 1) as u128;
    (numerator / denominator).min(max_size as u128) as Size
}

fn run_root<T>(property: &Property<T>, size: Size, seed: Seed) -> Option<Tree<Outcome>> {
    let final_continuation: Rc<Cont<T>> =
        Rc::new(|_value: Rc<T>, _, _| Some(Tree::singleton(pass_outcome())));
    let (result, _journal) = with_journal(Journal::default(), || {
        property.run_raw(size, seed, final_continuation)
    });
    result
}

fn shrink_failure(mut tree: Tree<Outcome>, config: &Config) -> (Failure, usize, Vec<String>) {
    let started = Instant::now();
    let mut shrinks = 0usize;
    let root = tree.root();
    let mut current_failure = root
        .result
        .clone()
        .err()
        .unwrap_or_else(|| Failure::new("internal error: shrinking a passing case"));
    let mut current_trace = root.trace.clone();

    'greedy: loop {
        if shrinks >= config.max_shrinks || started.elapsed() > config.shrink_timeout {
            break;
        }
        let children = tree.children().to_vec();
        let mut found = false;
        for child in children {
            if shrinks >= config.max_shrinks || started.elapsed() > config.shrink_timeout {
                break 'greedy;
            }
            shrinks += 1;
            let outcome = child.root();
            if let Err(failure) = &outcome.result {
                current_failure = failure.clone();
                current_trace = outcome.trace.clone();
                tree = child;
                found = true;
                break;
            }
        }
        if !found {
            break;
        }
    }
    (current_failure, shrinks, current_trace)
}

impl<T> Property<T> {
    /// Checks the property with the default configuration.
    pub fn check(&self) -> Result<(), Failure> {
        self.check_with(Config::default())
    }

    /// Checks the property with a custom configuration.
    ///
    /// Runs up to `config.tests` successful tests (or one exact replay case),
    /// records labels and coverage, and on failure greedily shrinks through
    /// the outcome tree within the configured shrink limits. A rich report is
    /// printed to stderr unless `config.quiet` is set, and is attached to the
    /// returned [`Failure`].
    pub fn check_with(&self, config: Config) -> Result<(), Failure> {
        let name = self
            .name
            .as_deref()
            .unwrap_or("<anonymous property>")
            .to_string();
        let mut distribution: BTreeMap<String, usize> = BTreeMap::new();
        let mut coverage: BTreeMap<String, CoverageState> = BTreeMap::new();
        let mut tests_run = 0usize;
        let mut discards = 0usize;
        let mut last_seed = config.seed;
        let mut last_size = 0usize;

        if let Some(replay) = config.replay {
            let maybe_tree = run_root(self, replay.size, replay.seed);
            last_seed = replay.seed;
            last_size = replay.size;
            let Some(tree) = maybe_tree else {
                let message = "the replay case was discarded by a generator filter".to_string();
                let report = Report {
                    test_name: name,
                    tests_run: 0,
                    discards: 1,
                    shrinks: 0,
                    seed: replay.seed,
                    size: replay.size,
                    counterexample: Vec::new(),
                    distribution,
                    coverage: BTreeMap::new(),
                };
                let failure = Failure::new(message).with_report(report);
                if !config.quiet {
                    eprintln!("{failure}");
                }
                return Err(failure);
            };
            tests_run = 1;
            let root = tree.root().clone();
            record_outcome(&root, &mut distribution, &mut coverage);
            if root.result.is_err() {
                let (failure, shrinks, trace) = shrink_failure(tree, &config);
                let report = Report {
                    test_name: name,
                    tests_run,
                    discards,
                    shrinks,
                    seed: replay.seed,
                    size: replay.size,
                    counterexample: trace,
                    distribution,
                    coverage: summarize_coverage(&coverage, tests_run),
                };
                let failure = failure.with_report(report);
                if !config.quiet {
                    eprintln!("{failure}");
                }
                return Err(failure);
            }
        } else {
            let mut seed_stream = config.seed;
            let mut attempts = 0usize;
            while tests_run < config.tests {
                let size = size_for_attempt(attempts, config.tests, config.max_size);
                let test_seed = seed_stream.split();
                attempts += 1;
                last_seed = test_seed;
                last_size = size;
                let maybe_tree = run_root(self, size, test_seed);
                let Some(tree) = maybe_tree else {
                    discards += 1;
                    if discards > config.max_discards {
                        let message = format!(
                            "discarded too many generated cases: {} discards (limit {})",
                            discards, config.max_discards
                        );
                        let report = Report {
                            test_name: name,
                            tests_run,
                            discards,
                            shrinks: 0,
                            seed: test_seed,
                            size,
                            counterexample: Vec::new(),
                            distribution,
                            coverage: summarize_coverage(&coverage, tests_run),
                        };
                        let failure = Failure::new(message).with_report(report);
                        if !config.quiet {
                            eprintln!("{failure}");
                        }
                        return Err(failure);
                    }
                    continue;
                };
                let root = tree.root().clone();
                record_outcome(&root, &mut distribution, &mut coverage);
                tests_run += 1;
                if root.result.is_err() {
                    let (failure, shrinks, trace) = shrink_failure(tree.clone(), &config);
                    let report = Report {
                        test_name: name,
                        tests_run,
                        discards,
                        shrinks,
                        seed: test_seed,
                        size,
                        counterexample: trace,
                        distribution,
                        coverage: summarize_coverage(&coverage, tests_run),
                    };
                    let failure = failure.with_report(report);
                    if !config.quiet {
                        eprintln!("{failure}");
                    }
                    return Err(failure);
                }
            }
        }

        let coverage_summary = summarize_coverage(&coverage, tests_run);
        for (label, summary) in &coverage_summary {
            if summary.percentage() + 1.0e-9 < summary.required_percentage {
                let location = coverage
                    .get(label)
                    .map(|state| state.location)
                    .unwrap_or_else(Location::caller);
                let message = format!(
                    "coverage requirement not met for '{label}': required {:.1}%, got {:.1}% ({}/{})",
                    summary.required_percentage,
                    summary.percentage(),
                    summary.hits,
                    summary.tests
                );
                let report = Report {
                    test_name: name,
                    tests_run,
                    discards,
                    shrinks: 0,
                    seed: last_seed,
                    size: last_size,
                    counterexample: Vec::new(),
                    distribution,
                    coverage: coverage_summary,
                };
                let failure = Failure::new(message)
                    .with_location(location)
                    .with_report(report);
                if !config.quiet {
                    eprintln!("{failure}");
                }
                return Err(failure);
            }
        }
        Ok(())
    }
}

impl Property<()> {
    /// A property that always succeeds with `()`.
    pub fn pass() -> Property<()> {
        Property::success(())
    }

    /// A unit property asserting `condition`, capturing the caller's source
    /// location and `message` on failure.
    #[track_caller]
    pub fn assert(condition: bool, message: impl Into<String>) -> Property<()> {
        if condition {
            Property::pass()
        } else {
            Property::failure(Failure::new(message).with_location(Location::caller()))
        }
    }
}
