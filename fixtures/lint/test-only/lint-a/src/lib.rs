/// Adds one.
pub fn next(x: u32) -> Option<u32> {
    x.checked_add(1)
}

#[cfg(test)]
mod more;
#[cfg(test)]
mod tests {
    #[test]
    fn next_is_one_more() {
        assert_eq!(super::next(1).unwrap(), 2);
    }
}
