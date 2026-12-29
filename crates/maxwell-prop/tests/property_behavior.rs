use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::rc::Rc;

use maxwell_prop::{Config, Failure, Property, Seed, Tree, r#gen, range};

fn quiet(tests: usize) -> Config {
    Config::new().with_quiet(true).with_tests(tests)
}

#[test]
fn property_shrinks_integer_failure_to_threshold() {
    let prop = maxwell_prop::prop! {
        let x = maxwell_prop::for_all!(gen::i32(range::linear(0, 100)));
        assert!(*x < 50);
    };
    let failure = prop
        .named("less than fifty")
        .check_with(quiet(100))
        .expect_err("property must fail");
    let counterexample = failure
        .counterexample()
        .expect("expected property test value");
    assert_eq!(counterexample, &["50".to_string()]);
    assert!(failure.shrinks().expect("expected property test value") > 0);
    assert!(failure.message().contains("< 50"));
    assert!(failure.location().is_some());
    let report = failure.report().expect("expected property test value");
    assert_eq!(report.test_name, "less than fifty");
    assert!(report.tests_run >= 1);
    assert_eq!(report.counterexample, counterexample);
}

#[test]
fn property_shrinks_negative_integer_towards_origin() {
    let prop = maxwell_prop::prop! {
        let x = maxwell_prop::for_all!(gen::i32(range::linear(-100, 100)));
        assert!(*x > -30);
    };
    let failure = prop.check_with(quiet(100)).expect_err("property must fail");
    assert_eq!(
        failure
            .counterexample()
            .expect("expected property test value"),
        &["-30".to_string()]
    );
}

#[test]
fn property_shrinks_unsigned_and_narrow_integers() {
    let prop = maxwell_prop::prop! {
        let x = maxwell_prop::for_all!(gen::usize(range::linear(0usize, 1000)));
        assert!(*x < 100);
    };
    let failure = prop
        .check_with(quiet(100))
        .expect_err("expected property test error");
    assert_eq!(
        failure
            .counterexample()
            .expect("expected property test value"),
        &["100".to_string()]
    );

    let prop = maxwell_prop::prop! {
        let x = maxwell_prop::for_all!(gen::u8(range::linear(0u8, 255u8)));
        assert!(*x < 20u8);
    };
    let failure = prop
        .check_with(quiet(100))
        .expect_err("expected property test error");
    assert_eq!(
        failure
            .counterexample()
            .expect("expected property test value"),
        &["20".to_string()]
    );
}

#[test]
fn property_shrinks_with_origin_not_zero() {
    let prop = maxwell_prop::prop! {
        let x = maxwell_prop::for_all!(gen::i32(range::linear(10, 100)));
        assert!(*x < 40);
    };
    let failure = prop
        .check_with(quiet(100))
        .expect_err("expected property test error");
    assert_eq!(
        failure
            .counterexample()
            .expect("expected property test value"),
        &["40".to_string()]
    );

    let prop = maxwell_prop::prop! {
        let x = maxwell_prop::for_all!(gen::i32(range::linear_from(50, 10, 100)));
        assert!(*x < 90);
    };
    let failure = prop
        .check_with(quiet(100))
        .expect_err("expected property test error");
    assert_eq!(
        failure
            .counterexample()
            .expect("expected property test value"),
        &["90".to_string()]
    );
}

#[test]
fn gen_flat_map_reruns_continuation_for_shrunk_outer_values() {
    let generator = r#gen::i32(range::linear(0, 100)).flat_map(|n| {
        let n = *n;
        r#gen::constant(n + 1)
    });
    let prop = generator
        .clone()
        .for_all()
        .and_then(|x: &i32| Property::assert(*x < 31, "x < 31"));
    let failure = prop
        .check_with(quiet(100))
        .expect_err("expected property test error");
    assert_eq!(
        failure
            .counterexample()
            .expect("expected property test value"),
        &["31".to_string()]
    );

    // The shrink tree itself carries children for shrunk outer values.
    let tree = generator
        .generate(100, Seed::from_word(1234))
        .expect("no discard");
    let root = *tree.root();
    assert!(!tree.children().is_empty());
    assert!(tree.children().iter().any(|child| *child.root() < root));
}

#[test]
fn gen_flat_map_preserves_inner_shrinks_and_outer_shrink_order() {
    // constant outer (no outer shrink) + inner integer shrinking.
    let generator = r#gen::constant(()).flat_map(|_| r#gen::i32(range::linear(0, 100)));
    let tree = generator
        .generate(100, Seed::from_word(42))
        .expect("expected property test value");
    let root = *tree.root();
    let children: Vec<_> = tree.children().iter().map(|c| *c.root()).collect();
    assert!(children.contains(&0));
    assert!(children.iter().all(|c| *c <= root));
}

#[test]
fn filter_keeps_predicate_on_roots_and_pruned_children() {
    let pred = |x: &i32| *x % 2 == 0;
    let generator = r#gen::i32(range::linear(-50, 50)).filter(pred);
    for word in 0..50u64 {
        let tree = generator
            .generate(100, Seed::from_word(word))
            .expect("even numbers exist");
        assert!(pred(tree.root()), "root {:?} failed predicate", tree.root());
        let mut stack = vec![tree];
        let mut visited = 0usize;
        while let Some(node) = stack.pop() {
            assert!(pred(node.root()));
            visited += 1;
            assert!(visited <= 500);
            if visited == 500 {
                break;
            }
            for child in node.children().iter().take(20) {
                stack.push(child.clone());
            }
        }
    }
}

#[test]
fn filter_discards_too_many_times() {
    let prop = maxwell_prop::prop! {
        let x = maxwell_prop::for_all!(
            gen::i32(range::constant(0)).filter(|x| *x > 0)
        );
        assert!(*x > 0);
    };
    let config = Config::new()
        .with_quiet(true)
        .with_tests(10)
        .with_max_discards(3);
    let failure = prop
        .check_with(config)
        .expect_err("expected property test error");
    assert!(failure.message().contains("discarded too many"));
    assert_eq!(
        failure
            .report()
            .expect("expected property test value")
            .discards,
        4
    );
}

#[test]
fn filter_map_prunes_generated_branches() {
    let generator =
        r#gen::i32(range::linear(-100, 100)).filter_map(|x| if *x >= 0 { Some(*x) } else { None });
    for word in 0..40u64 {
        let tree = generator
            .generate(70, Seed::from_word(word))
            .expect("expected property test value");
        let mut stack = vec![tree];
        let mut visited = 0usize;
        while let Some(node) = stack.pop() {
            assert!(*node.root() >= 0);
            visited += 1;
            assert!(visited <= 500);
            if visited == 500 {
                break;
            }
            for child in node.children().iter().take(20) {
                stack.push(child.clone());
            }
        }
    }
}

#[test]
fn prune_removes_all_shrinking() {
    let generator = r#gen::i32(range::linear(0, 100)).prune();
    let tree = generator
        .generate(100, Seed::from_word(7))
        .expect("expected property test value");
    assert!(tree.children().is_empty());
    assert!(*tree.root() >= 0 && *tree.root() <= 100);
}

#[test]
fn shrink_with_adds_extra_children_recursively() {
    let generator = r#gen::constant(10).shrink_with(|x| match *x {
        10 => vec![5],
        5 => vec![1],
        _ => Vec::new(),
    });
    let tree = generator
        .generate(0, Seed::from_word(1))
        .expect("expected property test value");
    assert_eq!(*tree.root(), 10);
    assert_eq!(tree.children().len(), 1);
    assert_eq!(*tree.children()[0].root(), 5);
    assert_eq!(*tree.children()[0].children()[0].root(), 1);
}

#[test]
fn assert_eq_captures_diff_annotations_and_location() {
    let prop = maxwell_prop::prop! {
        let x = maxwell_prop::for_all!(gen::i32(range::constant(7)));
        annotate!("x was {}", x);
        assert_eq!(*x, 8);
    };
    let failure = prop
        .check_with(quiet(1))
        .expect_err("expected property test error");
    assert_eq!(
        failure
            .counterexample()
            .expect("expected property test value"),
        &["7".to_string()]
    );
    let diff = failure.diff().expect("diff present");
    assert_eq!(diff.left, "7");
    assert_eq!(diff.right, "8");
    assert!(diff.left_expr.contains('x'));
    assert_eq!(failure.annotations(), &["x was 7".to_string()]);
    let loc = failure.location().expect("expected property test value");
    assert!(loc.file().ends_with("property_behavior.rs"));
    assert!(loc.line() > 0);
    assert!(failure.message().contains("assert_eq") || failure.message().contains("=="));
}

#[test]
fn fail_macro_and_prop_assert_ne_capture_failure() {
    let prop = maxwell_prop::prop! {
        let x = maxwell_prop::for_all!(gen::i32(range::constant(3)));
        assert_ne!(*x, 3);
    };
    let failure = prop
        .check_with(quiet(1))
        .expect_err("expected property test error");
    assert!(failure.message().contains("!="));

    let prop = maxwell_prop::prop! {
        let x = maxwell_prop::for_all!(gen::i32(range::constant(3)));
        fail!("boom {}", x);
    };
    let failure = prop
        .check_with(quiet(1))
        .expect_err("expected property test error");
    assert_eq!(failure.message(), "boom 3");
    assert!(failure.location().is_some());
}

#[test]
fn label_distribution_and_coverage_pass() {
    let prop = maxwell_prop::prop! {
        let x = maxwell_prop::for_all!(gen::bool());
        label!("a bool");
        collect(*x);
        cover(100.0, "always", true);
        cover(100.0, "bools", *x || !*x);
        assert!(true);
    };
    prop.check_with(quiet(20))
        .expect("expected property test value");
}

#[test]
fn coverage_requirement_failure_reports_location_and_summary() {
    let prop = maxwell_prop::prop! {
        let x = maxwell_prop::for_all!(gen::bool());
        cover(75.0, "impossible", *x && !*x);
        assert!(true);
    };
    let failure = prop
        .check_with(quiet(10))
        .expect_err("expected property test error");
    assert!(failure.message().contains("coverage requirement not met"));
    let report = failure.report().expect("expected property test value");
    assert_eq!(report.tests_run, 10);
    let summary = &report.coverage["impossible"];
    assert_eq!(summary.required_percentage, 75.0);
    assert_eq!(summary.hits, 0);
    assert_eq!(summary.tests, 10);
    assert_eq!(summary.percentage(), 0.0);
    let loc = failure.location().expect("expected property test value");
    assert!(loc.file().ends_with("property_behavior.rs"));
}

#[test]
fn failure_report_includes_sorted_distribution() {
    let prop = maxwell_prop::prop! {
        let x = maxwell_prop::for_all!(gen::i32(range::constant(1)));
        label!("zeta");
        label!("alpha");
        assert_eq!(*x, 2);
    };
    let failure = prop
        .check_with(quiet(10))
        .expect_err("expected property test error");
    let report = failure.report().expect("expected property test value");
    let keys: Vec<_> = report.distribution.keys().cloned().collect();
    assert_eq!(keys, vec!["alpha".to_string(), "zeta".to_string()]);
    assert_eq!(report.distribution["alpha"], 1);
    assert_eq!(report.distribution["zeta"], 1);
    let report_text = format!("{failure}");
    assert!(report_text.contains("distribution:"));
    assert!(report_text.contains("alpha: 1"));
    assert!(report_text.contains("minimal counterexample:"));
    assert!(report_text.contains("replay: Config::replay"));
}

#[test]
fn check_runs_configured_number_of_tests() {
    let runs = Rc::new(Cell::new(0usize));
    let runs_for_closure = Rc::clone(&runs);
    let prop = r#gen::bool().for_all().and_then(move |_| {
        runs_for_closure.set(runs_for_closure.get() + 1);
        Property::pass()
    });
    prop.check_with(quiet(7))
        .expect("expected property test value");
    assert_eq!(runs.get(), 7);
}

#[test]
fn deterministic_seed_and_replay_reproduce_failure() {
    let make_prop = || {
        maxwell_prop::prop! {
            let x = maxwell_prop::for_all!(gen::i32(range::linear(0, 1000)));
            assert!(*x < 100);
        }
    };
    let config = Config::new()
        .with_quiet(true)
        .with_tests(30)
        .with_seed(Seed::from_word(0xabcdef));
    let first = make_prop()
        .check_with(config.clone())
        .expect_err("expected property test error");
    let second = make_prop()
        .check_with(config)
        .expect_err("expected property test error");
    assert_eq!(first.seed(), second.seed());
    assert_eq!(first.size(), second.size());
    assert_eq!(first.counterexample(), second.counterexample());
    assert_eq!(first.shrinks(), second.shrinks());

    let seed = first.seed().expect("expected property test value");
    let size = first.size().expect("expected property test value");
    let replay = make_prop()
        .check_with(Config::replay(seed, size).with_quiet(true))
        .expect_err("expected property test error");
    assert_eq!(replay.seed(), Some(seed));
    assert_eq!(replay.size(), Some(size));
    assert_eq!(replay.counterexample(), first.counterexample());
    assert_eq!(
        replay
            .report()
            .expect("expected property test value")
            .tests_run,
        1
    );
}

#[test]
fn vector_shrinks_length_and_elements_to_minimal_zero_vector() {
    let prop = maxwell_prop::prop! {
        let xs = maxwell_prop::for_all!(gen::vec(
            range::linear(0usize, 10),
            gen::i32(range::linear(0, 100)),
        ));
        assert!(xs.len() < 3);
    };
    let failure = prop
        .check_with(quiet(100))
        .expect_err("expected property test error");
    assert_eq!(
        failure
            .counterexample()
            .expect("expected property test value"),
        &["[0, 0, 0]".to_string()]
    );
}

#[test]
fn sorted_vector_preserves_length_and_order() {
    let prop = maxwell_prop::prop! {
        let xs = maxwell_prop::for_all!(gen::vec(
            range::linear(0usize, 30),
            gen::i32(range::linear(-100, 100)),
        ));
        let mut sorted = xs.clone();
        sorted.sort();
        assert_eq!(sorted.len(), xs.len());
        assert!(sorted.windows(2).all(|w| w[0] <= w[1]));
    };
    prop.check_with(quiet(40))
        .expect("expected property test value");
}

#[test]
fn option_shrinks_some_to_smallest_inner_value() {
    let prop = maxwell_prop::prop! {
        let value = maxwell_prop::for_all!(gen::option(
            gen::i32(range::linear(0, 100))
        ));
        assert!(value.is_none());
    };
    let failure = prop
        .check_with(quiet(100))
        .expect_err("expected property test error");
    let trace = failure
        .counterexample()
        .expect("expected property test value");
    assert_eq!(trace.len(), 1);
    assert!(trace[0].starts_with("Some("), "trace: {trace:?}");
    // The inner integer shrinks to its origin unless None is minimal; None
    // passes this property, so Some(0) is the minimal failure.
    assert_eq!(trace[0], "Some(0)");
}

#[test]
fn tuple_string_and_collection_generators_work() {
    let prop = maxwell_prop::prop! {
        let (a, b, c) = maxwell_prop::for_all!(gen::tuple3(
            gen::i8(range::linear(-10, 10)),
            gen::bool(),
            gen::ascii_char(),
        ));
        assert!(*a >= -10 && *a <= 10);
        assert!(*c as u32 <= 127);
        let s = maxwell_prop::for_all!(gen::string(
            range::linear(0usize, 12),
            gen::printable_char(),
        ));
        assert!(s.chars().all(|ch| (' '..='~').contains(&ch)));
        let opt = maxwell_prop::for_all!(gen::option(gen::u16(range::linear(0, 100))));
        assert!(opt.is_none() || opt.expect("expected property test value") <= 100);
        let _ = (b,);
    };
    prop.check_with(quiet(30))
        .expect("expected property test value");

    let seed = Seed::from_word(99);
    let value = r#gen::tuple4(
        r#gen::u8(range::linear(0, 10)),
        r#gen::i16(range::linear(-5, 5)),
        r#gen::bool(),
        r#gen::f32(range::linear(-1.0, 1.0)),
    )
    .sample(50, seed)
    .expect("expected property test value");
    assert!(value.0 <= 10);
    assert!(value.1 >= -5);
    assert!(value.3.is_finite());

    let set: HashSet<i32> =
        r#gen::hash_set(range::linear(0usize, 5), r#gen::i32(range::linear(0, 100)))
            .sample(50, Seed::from_word(3))
            .expect("expected property test value");
    assert!(set.len() <= 5);
    let btree: BTreeSet<i32> =
        r#gen::btree_set(range::linear(0usize, 5), r#gen::i32(range::linear(0, 100)))
            .sample(50, Seed::from_word(3))
            .expect("expected property test value");
    assert!(btree.len() <= 5);
    let map: HashMap<i32, bool> = r#gen::hash_map(
        range::linear(0usize, 5),
        r#gen::i32(range::linear(0, 10)),
        r#gen::bool(),
    )
    .sample(50, Seed::from_word(3))
    .expect("expected property test value");
    assert!(map.len() <= 5);
    let btree_map: BTreeMap<i32, bool> = r#gen::btree_map(
        range::linear(0usize, 5),
        r#gen::i32(range::linear(0, 10)),
        r#gen::bool(),
    )
    .sample(50, Seed::from_word(3))
    .expect("expected property test value");
    assert!(btree_map.len() <= 5);
}

#[test]
fn floats_avoid_nan_and_shrink_finitely() {
    for &size in &[0usize, 10, 50, 100] {
        for word in 0..30u64 {
            let tree = r#gen::f64(range::linear(-10.0, 10.0))
                .generate(size, Seed::from_word(word))
                .expect("expected property test value");
            let root = *tree.root();
            assert!(root.is_finite());
            assert!((-10.0..=10.0).contains(&root));
            if size == 0 {
                assert_eq!(root, 0.0);
            }
            // Children are finite and bounded too.
            for child in tree.children() {
                let value = *child.root();
                assert!(value.is_finite());
                assert!((-10.0..=10.0).contains(&value));
            }
            assert!(tree.children().len() <= 65);
        }
    }

    let failure = maxwell_prop::prop! {
        let x = maxwell_prop::for_all!(gen::f64(range::linear(0.0, 10.0)));
        assert!(x.is_finite() && *x < 1.0);
    }
    .check_with(quiet(100))
    .expect_err("expected property test error");
    let trace = failure
        .counterexample()
        .expect("expected property test value");
    let value: f64 = trace[0].parse().expect("expected property test value");
    assert!(value.is_finite());
    assert!(value >= 1.0);
    assert!(failure.shrinks().expect("expected property test value") > 0);

    let f32_tree = r#gen::f32(range::linear(-1.0, 1.0))
        .generate(100, Seed::from_word(5))
        .expect("expected property test value");
    assert!(f32_tree.root().is_finite());
}

#[test]
fn range_generation_is_size_aware_and_biased() {
    let g = r#gen::i32(range::linear(0, 100));
    for word in 0..20u64 {
        assert_eq!(g.sample(0, Seed::from_word(word)), Some(0));
    }
    let mut saw_zero = false;
    let mut saw_hundred = false;
    let mut saw_middle = false;
    for word in 0..300u64 {
        let value = g
            .sample(100, Seed::from_word(word))
            .expect("expected property test value");
        assert!((0..=100).contains(&value));
        if value == 0 {
            saw_zero = true;
        }
        if value == 100 {
            saw_hundred = true;
        }
        if value > 10 && value < 90 {
            saw_middle = true;
        }
    }
    assert!(saw_zero && saw_hundred && saw_middle);

    // At size 50 the active upper bound is about 50.
    let mut max_at_50 = 0;
    for word in 0..200u64 {
        max_at_50 = max_at_50.max(
            g.sample(50, Seed::from_word(word))
                .expect("expected property test value"),
        );
    }
    assert!(max_at_50 <= 51);
    assert!(max_at_50 > 0);

    let exp = r#gen::i32(range::exponential(0, 1_000_000));
    let at_small = (0..100u64)
        .map(|word| {
            exp.sample(20, Seed::from_word(word))
                .expect("expected property test value")
        })
        .max()
        .expect("expected property test value");
    let at_full = (0..100u64)
        .map(|word| {
            exp.sample(100, Seed::from_word(word))
                .expect("expected property test value")
        })
        .max()
        .expect("expected property test value");
    assert!(at_small < at_full / 10);
}

#[test]
fn choice_and_frequency_select_among_generators() {
    let choices = r#gen::choice(vec![
        r#gen::constant(1),
        r#gen::constant(2),
        r#gen::constant(3),
    ]);
    let mut seen = BTreeSet::new();
    for word in 0..100u64 {
        seen.insert(
            choices
                .sample(0, Seed::from_word(word))
                .expect("expected property test value"),
        );
    }
    assert_eq!(seen.into_iter().collect::<Vec<_>>(), vec![1, 2, 3]);

    let weighted = r#gen::frequency(vec![(0, r#gen::constant(1)), (1, r#gen::constant(2))]);
    for word in 0..50u64 {
        assert_eq!(weighted.sample(0, Seed::from_word(word)), Some(2));
    }

    let empty: maxwell_prop::Gen<i32> = r#gen::choice(Vec::new());
    assert!(empty.generate(0, Seed::from_word(0)).is_none());
}

#[test]
fn recursive_generator_terminates_and_generates() {
    let rec = r#gen::recursive(r#gen::constant(0), |smaller| {
        r#gen::choice(vec![r#gen::constant(1), smaller.map(|x: &i32| *x + 1)])
    });
    let mut saw_nonzero = false;
    for word in 0..30u64 {
        let value = rec
            .sample(20, Seed::from_word(word))
            .expect("expected property test value");
        assert!((0..=10).contains(&value));
        if value > 0 {
            saw_nonzero = true;
        }
    }
    assert!(saw_nonzero);
    assert_eq!(rec.sample(0, Seed::from_word(1)), Some(0));
}

#[test]
fn sized_resize_and_scale_affect_generation() {
    let base = r#gen::i32(range::linear(0, 100));
    assert_eq!(
        base.clone().resize(0).sample(100, Seed::from_word(9)),
        Some(0)
    );
    let scaled = base
        .clone()
        .scale(|size| size / 2)
        .sample(100, Seed::from_word(9));
    let unscaled = base.sample(50, Seed::from_word(9));
    assert_eq!(scaled, unscaled);

    let sized = r#gen::sized(|size| {
        if size == 0 {
            r#gen::constant(0)
        } else {
            r#gen::constant(1)
        }
    });
    assert_eq!(sized.sample(0, Seed::from_word(1)), Some(0));
    assert_eq!(sized.sample(1, Seed::from_word(1)), Some(1));
}

#[test]
fn tree_render_shows_shrinks_for_tests() {
    let prop = maxwell_prop::prop! {
        let x = maxwell_prop::for_all!(gen::i32(range::linear(0, 20)));
        assert!(*x < 5);
    };
    let failure = prop
        .check_with(quiet(100))
        .expect_err("expected property test error");
    assert_eq!(
        failure
            .counterexample()
            .expect("expected property test value"),
        &["5".to_string()]
    );
    let tree: Tree<i32> = Tree::new(5, vec![Tree::singleton(0)]);
    let rendered = tree.render();
    assert!(rendered.contains('5'));
    assert!(rendered.contains("[0] 0"));
}

#[test]
fn failure_is_display_debug_and_error() {
    fn assert_error<E: std::error::Error + std::fmt::Display + std::fmt::Debug>() {}
    assert_error::<Failure>();
    let failure = Failure::new("simple");
    let text = format!("{failure}");
    assert!(text.contains("simple"));
    let debug = format!("{failure:?}");
    assert!(debug.contains("simple"));
    let _: Box<dyn std::error::Error> = Box::new(failure);
}

#[test]
fn property_from_result_and_map_combinators() {
    let prop = Property::from_result(Ok::<i32, Failure>(4))
        .map(|x| x * 2)
        .and_then(|x: &i32| Property::assert(*x == 8, "mapped value"));
    prop.check_with(quiet(1))
        .expect("expected property test value");

    let prop = r#gen::i32(range::linear(0, 100))
        .for_all()
        .map(|x: &i32| *x * 2)
        .and_then(|x: &i32| Property::assert(*x % 2 == 0, "even after map"));
    prop.check_with(quiet(20))
        .expect("expected property test value");
}
