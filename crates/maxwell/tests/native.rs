use maxwell::test;

#[test]
fn plain_test_works() {
    let left = 2;
    let right = 3;
    assert_eq!(left + right, 5);
}

#[maxwell::test]
fn explicit_test_works() -> Result<(), String> {
    Ok(())
}

#[maxwell::test]
#[ignore = "demonstration"]
fn ignored_test() {}

#[cfg(feature = "tokio")]
#[maxwell::test(tokio)]
async fn async_test_works() {
    tokio::time::sleep(std::time::Duration::from_millis(1)).await;
}

maxwell::main!();
