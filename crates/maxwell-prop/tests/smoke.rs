use maxwell_prop::{Config, Property, r#gen, range};

fn reverse(xs: &[i32]) -> Vec<i32> {
    xs.iter().rev().copied().collect()
}

#[test]
fn macro_desired_experience() {
    let prop = maxwell_prop::prop! {
        let xs = maxwell_prop::for_all!(gen::vec(
            range::linear(0usize, 50),
            gen::i32(range::linear(-100, 100)),
        ));
        maxwell_prop::assert_eq!(reverse(&reverse(xs)), *xs);
    };
    prop.named("reverse twice")
        .check_with(Config::new().with_quiet(true))
        .expect("expected property test value");
}

#[test]
fn bare_prop_assertions() {
    let prop = maxwell_prop::prop! {
        let x = maxwell_prop::for_all!(gen::i32(range::linear(-10, 10)));
        assert!(*x >= -10);
        assert!(*x <= 10);
        prop_assert!(x.to_string().parse::<i32>().is_ok());
    };
    prop.check_with(Config::new().with_quiet(true).with_tests(20))
        .expect("expected property test value");
}

#[test]
fn explicit_combinators() {
    let prop = r#gen::i32(range::linear(-50, 50))
        .for_all()
        .and_then(|x: &i32| {
            let neg = -x;
            Property::assert(*x + neg == 0, "x + -x == 0")
        });
    prop.check_with(Config::new().with_quiet(true).with_tests(20))
        .expect("expected property test value");
}

#[test]
fn for_all_macro_standalone() {
    let prop = maxwell_prop::for_all!(gen::bool())
        .and_then(|b: &bool| Property::assert(*b || !*b, "b or not b"));
    prop.check_with(Config::new().with_quiet(true).with_tests(10))
        .expect("expected property test value");
}
