use maxwell_core::Status;
use maxwell_spec::{Spec, describe, describe_with, group, group_with};
use std::sync::Mutex;

fn render(spec: Spec) -> (String, Result<(), maxwell_spec::SpecFailure>) {
    let mut output = Vec::new();
    let result = spec.check_to(&mut output);
    (
        String::from_utf8(output).expect("expected spec test value"),
        result,
    )
}

#[test]
fn describe_and_it_are_ordinary_function_calls() {
    let spec = describe("Stack", |stack| {
        stack.it("starts empty", || {
            let stack: Vec<i32> = Vec::new();
            assert!(stack.is_empty());
        });

        stack.describe("pushing", |pushing| {
            pushing.it("increases the length", || {
                assert_eq!(vec![1].len(), 1);
            });
        });
    });
    let (output, result) = render(spec);
    assert!(result.is_ok(), "{output}");
    assert!(output.contains("Stack"));
    assert!(output.contains("  pushing"));
    assert!(output.contains("✓ starts empty"));
    assert!(output.contains("✓ increases the length"));
    assert!(output.contains("2 examples: 2 passed, 0 failed, 0 ignored"));
}

#[test]
fn fixture_is_fresh_per_example_and_teardown_runs_in_order() {
    static EVENTS: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
    EVENTS.lock().expect("expected spec test value").clear();

    struct Stack {
        values: Vec<i32>,
    }

    impl Stack {
        fn setup() -> Self {
            EVENTS
                .lock()
                .expect("expected spec test value")
                .push("setup");
            Self { values: Vec::new() }
        }
    }

    impl Drop for Stack {
        fn drop(&mut self) {
            EVENTS
                .lock()
                .expect("expected spec test value")
                .push("drop");
        }
    }

    fn after(stack: &mut Stack) {
        EVENTS
            .lock()
            .expect("expected spec test value")
            .push("after");
        assert!(
            stack.values.len() <= 1,
            "fixture was leaked between examples"
        );
    }

    let spec = describe_with("Stack", Stack::setup, |stack| {
        stack.after_each(after);
        stack.it("starts empty", |stack| {
            EVENTS
                .lock()
                .expect("expected spec test value")
                .push("first");
            assert!(stack.values.is_empty());
            stack.values.push(1);
        });
        stack.it("is fresh again", |stack| {
            EVENTS
                .lock()
                .expect("expected spec test value")
                .push("second");
            assert!(stack.values.is_empty());
        });
    });

    let (output, result) = render(spec);
    assert!(result.is_ok(), "{output}");
    assert_eq!(
        *EVENTS.lock().expect("expected spec test value"),
        vec![
            "setup", "first", "after", "drop", "setup", "second", "after", "drop"
        ]
    );
}

#[test]
fn nested_describe_shares_fixture_and_describe_with_replaces_it() {
    struct Counter(u32);

    fn new_counter() -> Counter {
        Counter(0)
    }

    fn new_string() -> String {
        String::from("independent")
    }

    let spec = describe_with("counter", new_counter, |counter| {
        counter.it("starts at zero", |counter| {
            assert_eq!(counter.0, 0);
            counter.0 += 1;
            assert_eq!(counter.0, 1);
        });

        counter.describe("nested", |nested| {
            nested.it("also starts at zero", |counter| {
                assert_eq!(counter.0, 0);
            });
            nested.describe_with("an independent fixture", new_string, |text| {
                text.it("uses its own type", |text| {
                    assert_eq!(text, "independent");
                });
            });
        });
    });

    let (output, result) = render(spec);
    assert!(result.is_ok(), "{output}");
    assert!(output.contains("nested"));
    assert!(output.contains("an independent fixture"));
    assert!(output.contains("3 examples: 3 passed, 0 failed, 0 ignored"));
}

#[test]
fn ignore_takes_a_reason_and_keeps_the_body_unexecuted() {
    static RUNS: Mutex<usize> = Mutex::new(0);
    *RUNS.lock().expect("expected spec test value") = 0;

    let make_spec = || {
        describe("feature", |feature| {
            feature
                .it("will be fixed later", || {
                    *RUNS.lock().expect("expected spec test value") += 1;
                })
                .ignore("bug #42: parser does not recover yet");
        })
        .with_module("crate::feature::tests")
    };

    let mut output = Vec::new();
    let result = make_spec().check_to(&mut output);
    assert!(result.is_ok());
    let output = String::from_utf8(output).expect("expected spec test value");
    assert_eq!(*RUNS.lock().expect("expected spec test value"), 0);
    assert!(output.contains("crate::feature::tests"));
    assert!(output.contains("ignored: bug #42: parser does not recover yet"));
    assert!(output.contains("1 examples: 0 passed, 0 failed, 1 ignored"));

    let spec = make_spec();
    let infos = spec.test_infos("fallback");
    assert_eq!(infos.len(), 1);
    assert_eq!(infos[0].kind, maxwell_core::TestKind::Spec);
    assert!(infos[0].ignored);
    assert_eq!(
        infos[0].ignore_reason.as_deref(),
        Some("bug #42: parser does not recover yet")
    );
    assert_eq!(infos[0].module, "crate::feature::tests");

    // A harness invocation for an ignored leaf reports Skipped without
    // running its body.
    let report = spec
        .run_harness(&infos[0].id, "fallback")
        .expect("expected spec test value");
    assert_eq!(report.status, Status::Skipped);
    assert_eq!(*RUNS.lock().expect("expected spec test value"), 0);
}

#[test]
fn panics_and_result_errors_are_reported_with_context() {
    let spec = describe("failures", |failures| {
        failures.it("panics", || -> () {
            panic!("deliberate panic");
        });
        failures.it("returns an error", || -> Result<(), String> {
            Err("deliberate error".to_string())
        });
    });

    let (output, result) = render(spec);
    assert!(result.is_err());
    let error = result.expect_err("expected spec test error");
    assert_eq!(error.counts().failed, 2);
    assert_eq!(error.failures().len(), 2);
    assert!(output.contains("✗ panics"));
    assert!(output.contains("✗ returns an error"));
    assert!(output.contains("deliberate panic"));
    assert!(output.contains("deliberate error"));
    assert!(error.failures()[0].name.contains("failures > panics"));
    assert!(!error.failures()[0].file.is_empty());
}

#[test]
fn should_panic_is_configured_on_the_returned_example() {
    let spec = describe("panics", |panics| {
        panics
            .it("panics as expected", || -> () {
                panic!("boom: expected detail")
            })
            .should_panic_with("expected detail");
        panics
            .it("panics with anything", || -> () { panic!("anything") })
            .should_panic();
    });
    let (output, result) = render(spec);
    assert!(result.is_ok(), "{output}");
    assert!(output.contains("2 examples: 2 passed"));
}

#[test]
fn harness_projection_lists_one_leaf_per_example_and_runs_by_id() {
    let make_spec = || {
        describe("Stack", |stack| {
            stack.it("starts empty", || {});
            stack.describe("pushing", |pushing| {
                pushing.it("pushes", || {});
            });
        })
        .with_module("demo::stack::tests")
    };
    let infos = make_spec().test_infos("ignored-fallback");
    assert_eq!(infos.len(), 2);
    let ids: Vec<&str> = infos.iter().map(|info| info.id.as_str()).collect();
    assert!(ids.contains(&"demo::stack::tests::Stack::starts empty"));
    assert!(ids.contains(&"demo::stack::tests::Stack::pushing::pushes"));
    assert_eq!(infos[0].kind, maxwell_core::TestKind::Spec);

    let report = make_spec()
        .run_harness("demo::stack::tests::Stack::pushing::pushes", "fallback")
        .expect("expected spec test value");
    assert_eq!(report.status, Status::Passed);
    assert_eq!(report.name, "Stack > pushing > pushes");
    assert!(
        make_spec()
            .run_harness("demo::stack::tests::missing", "fallback")
            .is_none()
    );
}

#[test]
fn group_helpers_make_an_unnamed_root_for_attribute_suites() {
    let spec = group(|root| {
        root.it("works", || {});
    });
    let (output, result) = render(spec);
    assert!(result.is_ok(), "{output}");

    fn fixture() -> u8 {
        7
    }
    let spec = group_with(fixture, |root| {
        root.it("has a fixture", |value| assert_eq!(*value, 7));
    });
    let (output, result) = render(spec);
    assert!(result.is_ok(), "{output}");
}

#[test]
fn empty_spec_is_an_error() {
    let (output, result) = render(Spec::suite());
    assert!(
        result
            .expect_err("expected spec test error")
            .is_empty_spec()
    );
    assert!(output.contains("0 examples"));
}
