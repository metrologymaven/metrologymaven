fn none_after(x: u32) {
    if let Some(next) = crate::next(x) {
        panic!("{next}");
    }
}

#[test]
fn the_largest_has_none_after_it() {
    none_after(u32::MAX);
}
