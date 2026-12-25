mod deep;

fn never() {
    unreachable!()
}

#[test]
fn never_is_not_called() {
    assert!(std::panic::catch_unwind(never).is_err());
}
