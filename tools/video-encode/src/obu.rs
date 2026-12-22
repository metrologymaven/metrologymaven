//! The units that an AV1 stream consists of, as far as this tool has to tell them apart.

/// Kind of the first unit in `data`, the whole unit, and where its body begins in it. `None` when it
/// is written in another way than this tool writes units: with a size, and without extensions.
pub fn unit(data: &[u8]) -> Option<(u8, &[u8], usize)> {
    let (&head, rest) = data.split_first()?;
    // No extension byte, a size field, reserved and forbidden bits clear.
    if head & 0x87 != 0x02 {
        return None;
    }
    let (mut size, mut read) = (0usize, 0);
    for (i, b) in rest.iter().take(4).enumerate() {
        size |= usize::from(b & 0x7F) << (7 * i);
        read = i + 1;
        if b & 0x80 == 0 {
            break;
        }
    }
    let body = 1 + read;
    Some((head >> 3, data.get(..body + size)?, body))
}
