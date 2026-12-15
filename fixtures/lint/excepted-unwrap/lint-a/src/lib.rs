/// The first byte.
pub fn first(x: &[u8]) -> u8 {
    *x.first().unwrap()
}
