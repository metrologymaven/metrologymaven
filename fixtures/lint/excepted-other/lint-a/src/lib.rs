/// The first byte of a slice that is not empty.
pub fn first(x: &[u8; 1]) -> u8 {
    // SAFETY: the array has one element.
    unsafe { *x.get_unchecked(0) }
}

/// Not written yet.
pub fn last(_: &[u8; 1]) -> u8 {
    todo!()
}
