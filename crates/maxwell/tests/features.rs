#![allow(clippy::result_large_err)]

use maxwell::test;

#[test]
fn reverse_twice_property() -> Result<(), maxwell::prop::Failure> {
    maxwell::prop::prop! {
        let xs = maxwell::prop::for_all!(gen::vec(
            range::linear(0usize, 32),
            gen::i32(range::linear(-50, 50)),
        ));
        let reversed: Vec<i32> = xs.iter().rev().copied().collect();
        let twice: Vec<i32> = reversed.iter().rev().copied().collect();
        maxwell::prop::assert_eq!(twice, *xs);
    }
    .named("reverse twice")
    .check_with(maxwell::prop::Config::new().with_quiet(true))
}

#[maxwell::test]
fn greeting_golden() -> Result<(), maxwell::golden::GoldenFailure> {
    maxwell::golden::assert_text("tests/golden/greeting.txt", "hello, maxwell\n")
}

mod stack {
    use maxwell::spec;
    use maxwell::spec::Spec;

    pub(super) struct Stack(pub Vec<i32>);

    fn new_stack() -> Stack {
        Stack(Vec::new())
    }

    fn after(stack: &mut Stack) {
        assert!(stack.0.len() <= 1, "fixture leaked between examples");
    }

    #[spec]
    fn behaviour() -> Spec {
        spec::group_with(new_stack, |stack| {
            stack.after_each(after);

            stack.it("starts empty", |stack| {
                assert!(stack.0.is_empty());
            });

            stack.describe("pushing and popping", |group| {
                group.it("pushes and pops", |stack| {
                    stack.0.push(7);
                    assert_eq!(stack.0.pop(), Some(7));
                });
            });

            stack
                .it("reports its length", |stack| {
                    stack.0.extend([1, 2, 3]);
                    assert_eq!(stack.0.len(), 3);
                })
                .ignore("length reporting is not implemented yet");
        })
    }
}

maxwell::main!();
