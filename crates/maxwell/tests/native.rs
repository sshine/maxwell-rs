use maxwell::prelude::*;
use maxwell::test;

#[test]
fn plain_test_works() {
    assert_eq!(2 + 2, 4);
}

#[maxwell::test]
fn explicit_test_works() -> Result<(), String> {
    Ok(())
}

#[maxwell::test]
#[ignore = "demonstration"]
fn ignored_test() {}

maxwell::main!();
