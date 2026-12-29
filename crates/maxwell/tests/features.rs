use maxwell::spec::spec;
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

spec! {
    describe "A vector stack" {
        it "starts empty" {
            let stack: Vec<i32> = Vec::new();
            assert!(stack.is_empty());
        }

        it "pushes and pops" {
            let mut stack = Vec::new();
            stack.push(7);
            assert_eq!(stack.pop(), Some(7));
        }

        pending "reports its length" {
            let stack = vec![1, 2, 3];
            assert_eq!(stack.len(), 3);
        }
    }
}

maxwell::main!();
