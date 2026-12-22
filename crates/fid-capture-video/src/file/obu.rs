//! The units that an AV1 stream consists of, as far as this tool has to tell them apart.

/// Kind of the first unit in `data`, the whole unit, and where its body begins in it. `None` when it
/// is written in another way than this tool writes units: with a size, and without extensions.
pub fn unit(data: &[u8]) -> Option<(u8, &[u8], usize)> {
    let (&head, rest) = data.split_first()?;
    // No extension byte, a size field, reserved and forbidden bits clear.
    if head & 0x87 != 0x02 {
        return None;
    }
    // The size, seven bits a byte, in as few bytes as it needs. A longer form, or one that goes on after
    // the fourth byte, would be read in another way by a player than here, and what is behind it too.
    let read = 1 + rest.iter().take(4).position(|b| b & 0x80 == 0)?;
    let bytes = rest.get(..read)?;
    if read > 1 && bytes.last() == Some(&0) {
        return None;
    }
    let size = bytes.iter().enumerate().fold(0, |size, (i, b)| size | usize::from(b & 0x7F) << (7 * i));
    let body = 1 + read;
    Some((head >> 3, data.get(..body + size)?, body))
}

/// Everything after the size of the pictures: no frame numbers, the coding tools that `rav1e` turns on,
/// 8 bits in 4:2:0, BT.709 primaries and matrix with the sRGB transfer in the limited range, no film
/// grain, and the end mark. Pictures below 32 pixels go without restoration filters.
const TAIL: &str = "0001000010000101011001000000010000110100000001000101";
const TAIL_SMALL: &str = "0001000010000101000001000000010000110100000001000101";

/// The sequence header that `rav1e` 0.8.1 writes for pictures of this size with the settings of
/// `tools/video-encode`, which has a test that it does.
pub fn sequence_header(width: u32, height: u32) -> Vec<u8> {
    let bits = |v: u32| (u32::BITS - v.leading_zeros()).max(1) as usize;
    let (w, h) = (width.saturating_sub(1), height.saturating_sub(1));
    let (wb, hb) = (bits(w), bits(h));
    let tail = if width >= 32 && height >= 32 { TAIL } else { TAIL_SMALL };
    // Main profile, one operating point, level 31 which stands for any.
    let mut text = format!("{:024}111110{:04b}{:04b}{w:0wb$b}{h:0hb$b}{tail}", 0, wb - 1, hb - 1);
    while text.len() % 8 != 0 {
        text.push('0');
    }
    let body = text.as_bytes().chunks(8).map(|c| c.iter().fold(0, |a, b| a << 1 | (b & 1)));
    let mut out = vec![0x0A, (text.len() / 8) as u8];
    out.extend(body);
    out
}

/// Reads bits from the first of a byte on. `None` at the end.
struct Bits<'a>(&'a [u8], usize);
impl Bits<'_> {
    fn read(&mut self, count: usize) -> Option<u32> {
        (0..count).try_fold(0, |all, _| {
            let bit = self.0.get(self.1 / 8)? >> (7 - self.1 % 8) & 1;
            self.1 += 1;
            Some(all << 1 | u32::from(bit))
        })
    }
}

/// Whether a frame header, under the sequence header of this module, says that the picture is shown in the
/// size in which it is coded: no size of its own, and no other one to be scaled to. The decoder of the
/// check pays no attention to the latter.
pub fn shown_as_coded(header: &[u8]) -> Option<bool> {
    const KEY: u32 = 0;
    const INTRA: u32 = 2;
    const SWITCH: u32 = 3;
    // As the sequence header has it: six bits of order, no screen content tools, no frame numbers.
    const ORDER: usize = 6;
    let mut bits = Bits(header, 0);
    if bits.read(1)? == 1 {
        return Some(true); // A picture that is already decoded.
    }
    let kind = bits.read(2)?;
    let shown = bits.read(1)? == 1;
    if !shown {
        bits.read(1)?; // Whether it can be shown later.
    }
    let whole = kind == SWITCH || (kind == KEY && shown);
    let resilient = whole || bits.read(1)? == 1;
    bits.read(1)?; // Whether the statistics are kept.
    let own_size = kind == SWITCH || bits.read(1)? == 1;
    bits.read(ORDER)?;
    let intra = matches!(kind, KEY | INTRA);
    if !intra && !resilient {
        bits.read(3)?; // The frame to take the statistics from.
    }
    let refreshed = if whole { 0xFF } else { bits.read(8)? };
    if (!intra || refreshed != 0xFF) && resilient {
        bits.read(8 * ORDER / 2)?;
        bits.read(8 * ORDER / 2)?;
    }
    if !intra {
        // The frames it refers to: two of them, or all seven.
        let short = bits.read(1)? == 1;
        bits.read(if short { 6 } else { 21 })?;
    }
    Some(!own_size && bits.read(1)? == 0)
}
