// Deliberately import neither `gen` nor `range`: the property macros bring
// them into scope and rewrite the Rust 2024 keyword `gen` for `prop!`.
use maxwell_prop::Config;

fn quiet(tests: usize) -> Config {
    Config::new().with_quiet(true).with_tests(tests)
}

#[test]
fn desired_macro_syntax_without_extra_imports() {
    let prop = maxwell_prop::prop! {
        let xs = maxwell_prop::for_all!(gen::vec(
            range::linear(0usize, 50),
            gen::i32(range::linear(-100, 100)),
        ));
        let mut reversed = xs.clone();
        reversed.reverse();
        let mut twice = reversed.clone();
        twice.reverse();
        maxwell_prop::assert_eq!(twice, *xs);
    };
    prop.named("reverse twice")
        .check_with(quiet(30))
        .expect("expected property test value");
}

#[test]
fn for_all_macro_works_standalone_without_imports() {
    let prop = maxwell_prop::for_all!(gen::i32(range::linear(-10, 10))).and_then(|x: &i32| {
        maxwell_prop::assert_property!(*x >= -10 && *x <= 10);
        maxwell_prop::prop_assert!(*x <= 10);
        maxwell_prop::prop_assert_ne!(*x, 99);
        maxwell_prop::Property::pass()
    });
    prop.check_with(quiet(20))
        .expect("expected property test value");
}

#[test]
fn multiple_sequential_binds_shrink_outer_and_inner() {
    let prop = maxwell_prop::prop! {
        let a = maxwell_prop::for_all!(gen::i32(range::linear(0, 100)));
        let b = maxwell_prop::for_all!(gen::i32(range::linear(0, 100)));
        let sum = *a + *b;
        assert!(sum < 20);
    };
    let failure = prop
        .check_with(quiet(100))
        .expect_err("expected property test error");
    let trace = failure
        .counterexample()
        .expect("expected property test value");
    assert_eq!(trace.len(), 2);
    let a: i32 = trace[0].parse().expect("expected property test value");
    let b: i32 = trace[1].parse().expect("expected property test value");
    assert_eq!(a + b, 20);
    assert!(a >= 0 && b >= 0);
}

#[test]
fn dependent_multi_bind_uses_shrunk_outer_value() {
    let prop = maxwell_prop::prop! {
        let len = maxwell_prop::for_all!(gen::usize(range::linear(0usize, 10)));
        let items = maxwell_prop::for_all!(gen::vec(
            range::linear(0usize, *len),
            gen::bool(),
        ));
        assert!(items.len() <= *len);
    };
    prop.check_with(quiet(30))
        .expect("expected property test value");
}

#[test]
fn ordinary_rust_statements_are_allowed() {
    let prop = maxwell_prop::prop! {
        let xs = maxwell_prop::for_all!(gen::vec(
            range::linear(0usize, 10),
            gen::i32(range::linear(0, 20)),
        ));
        let mut total = 0i32;
        for value in xs.iter() {
            total += *value;
        }
        let doubled = total * 2;
        assert_eq!(doubled, total + total);
        if total >= 0 {
            annotate!("total = {}", total);
            assert!(xs.iter().all(|value| *value >= 0));
        } else {
            fail!("unreachable negative total");
        };
    };
    prop.check_with(quiet(30))
        .expect("expected property test value");
}

#[test]
fn macro_free_api_with_failure_function() {
    let prop = maxwell_prop::r#gen::i32(maxwell_prop::range::constant(1))
        .for_all()
        .and_then(|x: &i32| {
            if *x == 1 {
                maxwell_prop::fail("deliberate failure")
            } else {
                maxwell_prop::Property::pass()
            }
        });
    let failure = prop
        .check_with(quiet(1))
        .expect_err("expected property test error");
    assert_eq!(failure.message(), "deliberate failure");
    assert!(failure.location().is_some());
}

#[test]
fn named_property_helper() {
    use maxwell_prop::{Property, property};
    let prop = maxwell_prop::prop! {
        let x = maxwell_prop::for_all!(gen::bool());
        assert!(*x || !*x);
    };
    let named = property("named via helper", prop);
    let counter = maxwell_prop::r#gen::i32(maxwell_prop::range::constant(1))
        .for_all()
        .and_then(|x: &i32| Property::assert(*x == 2, "x must be 2"));
    let failure = property("explicit name", counter)
        .check_with(quiet(1))
        .expect_err("expected property test error");
    assert_eq!(
        failure
            .report()
            .expect("expected property test value")
            .test_name,
        "explicit name"
    );
    named
        .check_with(quiet(5))
        .expect("expected property test value");
}
