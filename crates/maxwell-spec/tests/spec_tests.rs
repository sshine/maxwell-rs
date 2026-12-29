use std::cell::{Cell, RefCell};
use std::rc::Rc;

use maxwell_core::{Status, TestKind};
use maxwell_spec::{Spec, SpecFailure};

fn render_spec(spec: Spec<'_>) -> (Result<(), SpecFailure>, String) {
    let mut bytes = Vec::new();
    let result = spec.check_to(&mut bytes);
    (result, String::from_utf8(bytes).unwrap())
}

#[test]
fn nested_describe_it_output_and_failure_details() {
    let spec = Spec::describe("Stack", |s| {
        s.it("starts empty", || {
            let stack: Vec<i32> = Vec::new();
            assert!(stack.is_empty());
        });
        s.describe("pushing", |s| {
            s.it("pushes", || {
                let mut stack = Vec::new();
                stack.push(1);
                assert_eq!(stack, vec![1]);
            });
            s.it("rejects duplicates", || {
                assert_eq!(1, 2);
            });
        });
        s.pending("pops", || {});
    });

    let (result, output) = render_spec(spec);
    let failure = result.expect_err("the failing example must fail the spec");

    assert!(output.contains("Stack\n"), "{output}");
    assert!(output.contains("  ✓ starts empty\n"), "{output}");
    assert!(output.contains("  pushing\n"), "{output}");
    assert!(output.contains("    ✓ pushes\n"), "{output}");
    assert!(output.contains("    ✗ rejects duplicates\n"), "{output}");
    assert!(output.contains("  - pending: pops\n"), "{output}");
    assert!(
        output.contains("4 examples: 2 passed, 1 failed, 1 pending, 0 skipped"),
        "{output}"
    );
    assert!(output.contains("Failures:"), "{output}");
    assert!(
        output.contains("1) Stack > pushing > rejects duplicates"),
        "{output}"
    );
    assert!(output.contains("spec_tests.rs:"), "{output}");

    assert_eq!(
        failure.counts(),
        &maxwell_spec::SpecCounts {
            total: 4,
            passed: 2,
            failed: 1,
            pending: 1,
            skipped: 0,
        }
    );
    assert_eq!(failure.failures().len(), 1);
    let detail = &failure.failures()[0];
    assert_eq!(detail.name, "Stack > pushing > rejects duplicates");
    assert!(detail.message.contains("assertion"), "{}", detail.message);
    assert!(detail.file.ends_with("spec_tests.rs"), "{}", detail.file);
    assert!(detail.line > 0);

    let display = failure.to_string();
    assert!(display.contains("1 of 4 examples failed"), "{display}");
    assert!(
        display.contains("Stack > pushing > rejects duplicates"),
        "{display}"
    );
    let _: &dyn std::error::Error = &failure;
}

#[test]
fn empty_spec_is_an_error() {
    let (result, output) = render_spec(Spec::suite());
    let failure = result.expect_err("an empty spec must fail");
    assert!(failure.is_empty_spec());
    assert_eq!(failure.to_string(), "spec contains no examples");
    assert!(
        output.contains("0 examples: 0 passed, 0 failed, 0 pending, 0 skipped"),
        "{output}"
    );
}

#[test]
fn fixtures_are_fresh_per_example_and_teardown_runs_in_order_even_after_panic() {
    let events: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let next_id = Rc::new(Cell::new(0usize));

    struct Fixture {
        id: usize,
        events: Rc<RefCell<Vec<String>>>,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            self.events.borrow_mut().push(format!("drop {}", self.id));
        }
    }

    let next_for_before = next_id.clone();
    let events_for_before = events.clone();
    let spec = Spec::describe_with(
        "Fixture",
        move || {
            let id = next_for_before.get();
            next_for_before.set(id + 1);
            Fixture {
                id,
                events: events_for_before.clone(),
            }
        },
        |s| {
            let events_for_hook = events.clone();
            s.after_each(move |fixture| {
                fixture
                    .events
                    .borrow_mut()
                    .push(format!("after_each {}", fixture.id));
                events_for_hook
                    .borrow_mut()
                    .push(format!("hook saw {}", fixture.id));
            });
            s.it("first", |fixture| {
                fixture
                    .events
                    .borrow_mut()
                    .push(format!("body {}", fixture.id));
                assert_eq!(fixture.id, 0);
            });
            s.it("panics", |fixture| {
                fixture
                    .events
                    .borrow_mut()
                    .push(format!("body {}", fixture.id));
                assert!(false, "intentional fixture panic");
            });
            s.it("third", |fixture| {
                fixture
                    .events
                    .borrow_mut()
                    .push(format!("body {}", fixture.id));
                assert_eq!(fixture.id, 2);
            });
        },
    );

    let (result, output) = render_spec(spec);
    let failure = result.expect_err("the panicking example must fail");
    assert_eq!(failure.counts().failed, 1);
    assert_eq!(failure.counts().passed, 2);
    assert!(output.contains("✗ panics"), "{output}");

    assert_eq!(
        *events.borrow(),
        vec![
            "body 0",
            "after_each 0",
            "hook saw 0",
            "drop 0",
            "body 1",
            "after_each 1",
            "hook saw 1",
            "drop 1",
            "body 2",
            "after_each 2",
            "hook saw 2",
            "drop 2",
        ]
    );
}

#[test]
fn nested_fixture_group_shares_fixture_and_hooks() {
    let events: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));

    struct Fixture {
        id: usize,
        events: Rc<RefCell<Vec<String>>>,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            self.events.borrow_mut().push(format!("drop {}", self.id));
        }
    }

    let events_for_before = events.clone();
    let next = Rc::new(Cell::new(0usize));
    let next_for_before = next.clone();
    let events_for_hook = events.clone();
    let spec = Spec::describe_with(
        "Outer",
        move || {
            let id = next_for_before.get();
            next_for_before.set(id + 1);
            Fixture {
                id,
                events: events_for_before.clone(),
            }
        },
        |s| {
            s.after_each(move |fixture| {
                events_for_hook
                    .borrow_mut()
                    .push(format!("after {}", fixture.id));
            });
            s.describe("Inner", |s| {
                s.it("nested", |fixture| {
                    fixture
                        .events
                        .borrow_mut()
                        .push(format!("nested {}", fixture.id));
                });
            });
            s.it("outer", |fixture| {
                fixture
                    .events
                    .borrow_mut()
                    .push(format!("outer {}", fixture.id));
            });
        },
    );

    let (result, output) = render_spec(spec);
    result.unwrap();
    assert!(
        output.contains("Outer\n  Inner\n    ✓ nested\n  ✓ outer\n"),
        "{output}"
    );
    assert_eq!(
        *events.borrow(),
        vec![
            "nested 0", "after 0", "drop 0", "outer 1", "after 1", "drop 1"
        ]
    );
}

#[test]
fn nested_group_with_different_fixture_type() {
    struct Counter(usize);
    let spec = Spec::describe_with(
        "Outer",
        || Counter(0),
        |s| {
            s.it("outer increments", |counter| counter.0 += 1);
            s.describe_with(
                "Inner",
                || "inner fixture",
                |s| {
                    s.it("uses its own fixture", |value| {
                        assert_eq!(*value, "inner fixture");
                    });
                },
            );
        },
    );
    let (result, output) = render_spec(spec);
    result.unwrap();
    assert!(
        output.contains("Outer\n  ✓ outer increments\n  Inner\n    ✓ uses its own fixture\n"),
        "{output}"
    );
}

#[test]
fn result_examples_and_panic_capture() {
    let spec = Spec::describe("Outcomes", |s| {
        s.it("returns ok", || -> Result<(), &'static str> { Ok(()) });
        s.it("returns err", || -> Result<(), String> {
            Err("nope".to_string())
        });
        s.it("panics", || {
            assert!(false, "kaboom");
        });
        s.it_should_panic("expected panic", || {
            panic!("expected boom");
        });
        s.it_should_panic_with("expected substring", "boom", || {
            panic!("kaboom boom");
        });
        s.it_should_panic("does not panic", || {});
        s.it_should_panic_with("wrong panic", "needle", || {
            panic!("haystack");
        });
    });

    let infos = spec.test_infos("outcomes");
    let expected_panic = infos
        .iter()
        .find(|info| info.name == "Outcomes > expected panic")
        .unwrap();
    assert!(expected_panic.should_panic);
    assert!(!expected_panic.ignored);

    let (result, output) = render_spec(spec);
    let failure = result.expect_err("some examples fail");
    assert_eq!(failure.counts().total, 7);
    assert_eq!(failure.counts().passed, 3);
    assert_eq!(failure.counts().failed, 4);

    let failures = failure.failures();
    let by_name = |name: &str| {
        failures
            .iter()
            .find(|failure| failure.name == format!("Outcomes > {name}"))
            .unwrap_or_else(|| panic!("missing failure {name}: {failures:?}"))
    };

    assert!(by_name("returns err").message.contains("nope"));
    let panicked = by_name("panics");
    assert!(
        panicked.message.contains("panicked: kaboom"),
        "{}",
        panicked.message
    );
    assert!(
        !panicked.message.contains("backtrace"),
        "{}",
        panicked.message
    );
    assert!(
        by_name("does not panic")
            .message
            .contains("expected example to panic")
    );
    assert!(
        by_name("wrong panic")
            .message
            .contains("does not contain expected panic")
    );
    assert!(
        output.contains("7 examples: 3 passed, 4 failed, 0 pending, 0 skipped"),
        "{output}"
    );
}

#[test]
fn pending_xit_and_focus_semantics_in_process() {
    let ran: Rc<RefCell<Vec<&'static str>>> = Rc::new(RefCell::new(Vec::new()));
    let spec = Spec::describe("Focus", |s| {
        let ran_clone = ran.clone();
        s.it("not focused", move || {
            ran_clone.borrow_mut().push("not focused");
        });
        let ran_clone = ran.clone();
        s.fit("focused", move || {
            ran_clone.borrow_mut().push("focused");
        });
        let ran_clone = ran.clone();
        s.pending("pending body", move || {
            ran_clone.borrow_mut().push("pending");
        });
        let ran_clone = ran.clone();
        s.pending_with("pending with reason", "not implemented", move || {
            ran_clone.borrow_mut().push("pending with reason");
        });
        let ran_clone = ran.clone();
        s.xit("xit body", move || {
            ran_clone.borrow_mut().push("xit");
        });
    });

    let (result, output) = render_spec(spec);
    result.expect("pending and focused-out examples do not fail the spec");
    assert_eq!(*ran.borrow(), vec!["focused"]);
    assert!(output.contains("  ✓ focused\n"), "{output}");
    assert!(
        output.contains("  - skipped: not focused (focused out)\n"),
        "{output}"
    );
    assert!(output.contains("  - pending: pending body\n"), "{output}");
    assert!(
        output.contains("  - pending: pending with reason (not implemented)\n"),
        "{output}"
    );
    assert!(output.contains("  - pending: xit body (xit)\n"), "{output}");
    assert!(
        output.contains("5 examples: 1 passed, 0 failed, 3 pending, 1 skipped"),
        "{output}"
    );
}

#[test]
fn listing_and_native_projection_do_not_execute_bodies() {
    let runs = Rc::new(Cell::new(0usize));
    let runs_for_spec = runs.clone();
    let spec = Spec::describe("Stack", |s| {
        let runs = runs_for_spec.clone();
        s.it("pushes", move || {
            runs.set(runs.get() + 1);
        });
        s.describe("nested", |s| {
            let runs = runs_for_spec.clone();
            s.pending("pops", move || {
                runs.set(runs.get() + 100);
            });
        });
    });

    let infos = spec.test_infos("my_mod");
    assert_eq!(runs.get(), 0, "listing must not execute example bodies");
    assert_eq!(infos.len(), 2);

    let pushes = infos
        .iter()
        .find(|info| info.name == "Stack > pushes")
        .unwrap();
    assert_eq!(pushes.id, "my_mod::Stack::pushes");
    assert_eq!(pushes.name, "Stack > pushes");
    assert_eq!(pushes.module, "my_mod");
    assert_eq!(pushes.kind, TestKind::Spec);
    assert!(!pushes.ignored);
    assert!(pushes.file.ends_with("spec_tests.rs"));
    assert!(pushes.line > 0);

    let pops = infos
        .iter()
        .find(|info| info.name == "Stack > nested > pops")
        .unwrap();
    assert_eq!(pops.id, "my_mod::Stack::nested::pops");
    assert!(pops.ignored);
    assert_eq!(pops.ignore_reason.as_deref(), Some("pending"));

    // Run only the pending leaf: it must remain skipped and not execute.
    let pending_report = spec
        .run_harness("my_mod::Stack::nested::pops", "my_mod")
        .unwrap();
    assert_eq!(pending_report.status, Status::Skipped);
    assert!(pending_report.message.contains("pending"));
    assert_eq!(runs.get(), 0);

    // Rebuild and run the normal leaf.
    let runs_for_spec = runs.clone();
    let spec = Spec::describe("Stack", |s| {
        let runs = runs_for_spec.clone();
        s.it("pushes", move || {
            runs.set(runs.get() + 1);
        });
        let runs = runs_for_spec.clone();
        s.pending("pops", move || {
            runs.set(runs.get() + 100);
        });
    });
    let report = spec.run_harness("my_mod::Stack::pushes", "my_mod").unwrap();
    assert_eq!(report.status, Status::Passed);
    assert_eq!(report.name, "Stack > pushes");
    assert_eq!(runs.get(), 1);
    assert!(spec_missing_id_returns_none());
}

fn spec_missing_id_returns_none() -> bool {
    let spec = Spec::describe("Emptyish", |s| {
        s.it("one", || {});
    });
    spec.run_harness("my_mod::Nope::missing", "my_mod")
        .is_none()
}

#[test]
fn focus_is_visible_in_listing_and_leaf_runs() {
    let builds = || {
        Spec::describe("Focus", |s| {
            s.it("normal", || {});
            s.fit("focused", || {});
            s.pending("pending", || {});
        })
    };

    let infos = builds().test_infos("m");
    let normal = infos
        .iter()
        .find(|info| info.name == "Focus > normal")
        .unwrap();
    assert!(normal.ignored);
    assert_eq!(
        normal.ignore_reason.as_deref(),
        Some("focused out (another example is focused)")
    );
    let focused = infos
        .iter()
        .find(|info| info.name == "Focus > focused")
        .unwrap();
    assert!(!focused.ignored);
    let pending = infos
        .iter()
        .find(|info| info.name == "Focus > pending")
        .unwrap();
    assert!(pending.ignored);
    assert_eq!(pending.ignore_reason.as_deref(), Some("pending"));

    let report = builds().run_harness("m::Focus::normal", "m").unwrap();
    assert_eq!(report.status, Status::Skipped);
    assert!(report.message.contains("focused out"));

    let report = builds().run_harness("m::Focus::focused", "m").unwrap();
    assert_eq!(report.status, Status::Passed);

    let report = builds().run_harness("m::Focus::pending", "m").unwrap();
    assert_eq!(report.status, Status::Skipped);
    assert!(report.message.contains("pending"));
}

#[test]
fn harness_failure_message_contains_example_name_and_location() {
    let spec = Spec::describe("Harness", |s| {
        s.it("fails", || {
            assert!(false, "harness boom");
        });
    });
    let infos = spec.test_infos("m");
    assert!(infos[0].should_panic == false);
    let report = spec.run_harness(&infos[0].id, "m").unwrap();
    assert_eq!(report.status, Status::Failed);
    assert_eq!(report.name, "Harness > fails");
    assert!(
        report.message.contains("Harness > fails"),
        "{}",
        report.message
    );
    assert!(report.message.contains("panic"), "{}", report.message);
    assert!(
        report.message.contains("panicked: harness boom"),
        "{}",
        report.message
    );
    assert!(
        report.message.contains("spec_tests.rs:"),
        "{}",
        report.message
    );
}

#[test]
fn stack_and_counter_example_spec() {
    #[derive(Default)]
    struct Stack {
        items: Vec<i32>,
    }

    impl Stack {
        fn push(&mut self, value: i32) {
            self.items.push(value);
        }
        fn pop(&mut self) -> Option<i32> {
            self.items.pop()
        }
        fn len(&self) -> usize {
            self.items.len()
        }
    }

    let spec = Spec::describe_with("Stack", Stack::default, |s| {
        s.it("starts empty", |stack| {
            assert_eq!(stack.len(), 0);
        });
        s.it("pushes", |stack| {
            stack.push(1);
            stack.push(2);
            assert_eq!(stack.items, vec![1, 2]);
        });
        s.it("pops last value", |stack| {
            stack.push(7);
            assert_eq!(stack.pop(), Some(7));
            assert_eq!(stack.len(), 0);
        });
        s.it("does not leak between examples", |stack| {
            assert_eq!(stack.len(), 0);
        });
        s.it("returns a Result", |stack| -> Result<(), String> {
            stack.push(3);
            if stack.pop() == Some(3) {
                Ok(())
            } else {
                Err("push/pop did not round-trip".to_string())
            }
        });
    });

    let (result, output) = render_spec(spec);
    result.unwrap();
    assert!(
        output.contains("5 examples: 5 passed, 0 failed, 0 pending, 0 skipped"),
        "{output}"
    );
}
