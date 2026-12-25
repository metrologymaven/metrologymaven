#![allow(clippy::panic)]

/// Adds one.
pub fn next(x: u32) -> Option<u32> {
    x.checked_add(1)
}
