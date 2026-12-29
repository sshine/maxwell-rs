use std::sync::atomic::{AtomicUsize, Ordering};

use maxwell_core::{Status, TestKind};

#[unsafe(export_name = "__maxwell_harness_present")]
static __MAXWELL_HARNESS_PRESENT: u8 = 0;

static STACK_RUNS: AtomicUsize = AtomicUsize::new(0);
static PENDING_RUNS: AtomicUsize = AtomicUsize::new(0);
static FOCUS_RUNS: AtomicUsize = AtomicUsize::new(0);
static FOCUS_SKIPPED_RUNS: AtomicUsize = AtomicUsize::new(0);

maxwell_spec::spec! {
    describe "Stack" {
        it "starts empty" {
            STACK_RUNS.fetch_add(1, Ordering::SeqCst);
            let stack: Vec<i32> = Vec::new();
            assert!(stack.is_empty());
        }
        describe "pushing" {
            it "pushes" {
                STACK_RUNS.fetch_add(1, Ordering::SeqCst);
                let mut stack = Vec::new();
                stack.push(1);
                assert_eq!(stack, vec![1]);
            }
        }
        it "returns a result" {
            let outcome: Result<(), String> = Ok(());
            outcome
        }
        it "fails" {
            assert!(false, "macro boom");
        }
        pending "pops" {
            PENDING_RUNS.fetch_add(1, Ordering::SeqCst);
        }
        pending "later" "not implemented yet" {
            PENDING_RUNS.fetch_add(1, Ordering::SeqCst);
        }
        xit "old" {
            PENDING_RUNS.fetch_add(1, Ordering::SeqCst);
        }
        pending "no body";
    }
}

maxwell_spec::spec! {
    describe "Focus" {
        it "normal" {
            FOCUS_SKIPPED_RUNS.fetch_add(1, Ordering::SeqCst);
        }
        fit "focused" {
            FOCUS_RUNS.fetch_add(1, Ordering::SeqCst);
        }
    }
}

#[test]
fn spec_macro_registers_one_leaf_per_example() {
    let module = module_path!();
    let tests = maxwell_harness::all_tests().expect("listing must succeed");

    assert_eq!(
        STACK_RUNS.load(Ordering::SeqCst),
        0,
        "listing must not run bodies"
    );
    assert_eq!(PENDING_RUNS.load(Ordering::SeqCst), 0);
    assert_eq!(FOCUS_RUNS.load(Ordering::SeqCst), 0);
    assert_eq!(FOCUS_SKIPPED_RUNS.load(Ordering::SeqCst), 0);

    let stack_tests: Vec<_> = tests
        .iter()
        .filter(|info| info.module == module && info.name.starts_with("Stack"))
        .collect();
    assert_eq!(stack_tests.len(), 8, "{stack_tests:#?}");
    assert!(stack_tests.iter().all(|info| info.kind == TestKind::Spec));

    let starts_empty = stack_tests
        .iter()
        .find(|info| info.name == "Stack > starts empty")
        .unwrap();
    assert_eq!(starts_empty.id, format!("{module}::Stack::starts empty"));
    assert!(!starts_empty.ignored);
    assert!(
        starts_empty.file.ends_with("harness.rs"),
        "{}",
        starts_empty.file
    );
    assert!(starts_empty.line > 0);

    let pushes = stack_tests
        .iter()
        .find(|info| info.name == "Stack > pushing > pushes")
        .unwrap();
    assert_eq!(pushes.id, format!("{module}::Stack::pushing::pushes"));

    let pops = stack_tests
        .iter()
        .find(|info| info.name == "Stack > pops")
        .unwrap();
    assert!(pops.ignored);
    assert_eq!(pops.ignore_reason.as_deref(), Some("pending"));

    let later = stack_tests
        .iter()
        .find(|info| info.name == "Stack > later")
        .unwrap();
    assert!(later.ignored);
    assert_eq!(later.ignore_reason.as_deref(), Some("not implemented yet"));

    let old = stack_tests
        .iter()
        .find(|info| info.name == "Stack > old")
        .unwrap();
    assert!(old.ignored);
    assert_eq!(old.ignore_reason.as_deref(), Some("xit"));

    let no_body = stack_tests
        .iter()
        .find(|info| info.name == "Stack > no body")
        .unwrap();
    assert!(no_body.ignored);
    assert_eq!(no_body.ignore_reason.as_deref(), Some("pending"));

    let normal = tests
        .iter()
        .find(|info| info.module == module && info.name == "Focus > normal")
        .unwrap();
    assert!(normal.ignored);
    assert_eq!(
        normal.ignore_reason.as_deref(),
        Some("focused out (another example is focused)")
    );
    let focused = tests
        .iter()
        .find(|info| info.module == module && info.name == "Focus > focused")
        .unwrap();
    assert!(!focused.ignored);

    // Run only the pushed example by id.
    let report = maxwell_harness::run_test(&pushes.id).expect("run by id");
    assert_eq!(report.status, Status::Passed);
    assert_eq!(report.name, "Stack > pushing > pushes");
    assert_eq!(STACK_RUNS.load(Ordering::SeqCst), 1);

    // Pending leaves are listed but skipped, and their bodies never run.
    let report = maxwell_harness::run_test(&pops.id).expect("run pending by id");
    assert_eq!(report.status, Status::Skipped);
    assert!(report.message.contains("pending"), "{}", report.message);
    assert_eq!(PENDING_RUNS.load(Ordering::SeqCst), 0);

    // A result-returning example passes.
    let report = maxwell_harness::run_test(&format!("{module}::Stack::returns a result"))
        .expect("run result example");
    assert_eq!(report.status, Status::Passed);

    // A failing example reports its own failure, name and location.
    let report =
        maxwell_harness::run_test(&format!("{module}::Stack::fails")).expect("run failing example");
    assert_eq!(report.status, Status::Failed);
    assert_eq!(report.name, "Stack > fails");
    assert!(
        report.message.contains("Stack > fails"),
        "{}",
        report.message
    );
    assert!(
        report.message.contains("panicked: macro boom"),
        "{}",
        report.message
    );
    assert!(report.message.contains("harness.rs:"), "{}", report.message);

    // Focused-out leaves are skipped at leaf run time and not executed.
    let report = maxwell_harness::run_test(&normal.id).expect("run focused-out example");
    assert_eq!(report.status, Status::Skipped);
    assert!(report.message.contains("focused out"), "{}", report.message);
    assert_eq!(FOCUS_SKIPPED_RUNS.load(Ordering::SeqCst), 0);

    let report = maxwell_harness::run_test(&focused.id).expect("run focused example");
    assert_eq!(report.status, Status::Passed);
    assert_eq!(FOCUS_RUNS.load(Ordering::SeqCst), 1);

    // Unknown ids are rejected by the harness.
    assert!(maxwell_harness::run_test("does-not-exist").is_err());
}
