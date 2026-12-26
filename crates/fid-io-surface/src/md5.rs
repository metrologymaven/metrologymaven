//! MD5 (RFC 1321), only to check the checksums ISO 25178-72 puts into its files. It detects
//! damage, not tampering; every identity in this workspace is SHA-256.

const SHIFTS: [[u32; 4]; 4] = [[7, 12, 17, 22], [5, 9, 14, 20], [4, 11, 16, 23], [6, 10, 15, 21]];

/// The sine table of RFC 1321, section 3.4: `floor(2^32 * abs(sin(i + 1)))`.
const TABLE: [u32; 64] = [
    0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501, 0x698098d8,
    0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193, 0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340,
    0x265e5a51, 0xe9b6c7aa, 0xd62f105d, 0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87,
    0x455a14ed, 0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c,
    0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05, 0xd9d4d039,
    0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92,
    0xffeff47d, 0x85845dd1, 0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb,
    0xeb86d391,
];

fn block(state: &mut [u32; 4], chunk: &[u8]) {
    let mut words = [0u32; 16];
    for (w, b) in words.iter_mut().zip(chunk.chunks_exact(4)) {
        *w = b.iter().rev().fold(0, |v, &x| (v << 8) | u32::from(x));
    }
    let [mut a, mut b, mut c, mut d] = *state;
    for (i, &k) in TABLE.iter().enumerate() {
        let (f, g) = match i / 16 {
            0 => ((b & c) | (!b & d), i),
            1 => ((d & b) | (!d & c), 5 * i + 1),
            2 => (b ^ c ^ d, 3 * i + 5),
            _ => (c ^ (b | !d), 7 * i),
        };
        let shift = SHIFTS.get(i / 16).and_then(|r| r.get(i % 4)).copied().unwrap_or(0);
        let word = words.get(g % 16).copied().unwrap_or(0);
        let sum = a.wrapping_add(f).wrapping_add(k).wrapping_add(word);
        (a, d, c, b) = (d, c, b, b.wrapping_add(sum.rotate_left(shift)));
    }
    for (s, v) in state.iter_mut().zip([a, b, c, d]) {
        *s = s.wrapping_add(v);
    }
}

pub(crate) fn md5(data: &[u8]) -> [u8; 16] {
    let mut state = [0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476];
    let whole = data.chunks_exact(64);
    let mut tail = whole.remainder().to_vec();
    whole.for_each(|c| block(&mut state, c));
    tail.push(0x80);
    while tail.len() % 64 != 56 {
        tail.push(0);
    }
    tail.extend((data.len() as u64).wrapping_mul(8).to_le_bytes());
    tail.chunks_exact(64).for_each(|c| block(&mut state, c));
    let mut out = [0; 16];
    for (o, b) in out.iter_mut().zip(state.iter().flat_map(|w| w.to_le_bytes())) {
        *o = b;
    }
    out
}

/// True when `hex` is the checksum of `data` in either letter case.
pub(crate) fn matches(data: &[u8], hex: &[u8]) -> bool {
    let want = md5(data).into_iter().flat_map(|b| [b >> 4, b & 15]).map(|n| b"0123456789abcdef".get(usize::from(n)));
    hex.len() == 32 && want.zip(hex).all(|(w, h)| w == Some(&h.to_ascii_lowercase()))
}

#[cfg(test)]
mod tests {
    use super::matches;

    /// The test suite of RFC 1321, appendix A.5.
    #[test]
    fn rfc_1321_suite() {
        let cases: [(&[u8], &[u8]); 5] = [
            (b"", b"d41d8cd98f00b204e9800998ecf8427e"),
            (b"abc", b"900150983cd24fb0d6963f7d28e17f72"),
            (b"message digest", b"F96B697D7CB7938D525A2F31AAF161D0"),
            (b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789", b"d174ab98d277d9f5a5611c2c9f419d9f"),
            (
                b"12345678901234567890123456789012345678901234567890123456789012345678901234567890",
                b"57edf4a22be3c955ac49da2e2107b67a",
            ),
        ];
        for (data, hex) in cases {
            assert!(matches(data, hex));
        }
        assert!(!matches(b"abd", b"900150983cd24fb0d6963f7d28e17f72"));
        assert!(!matches(b"abc", b"900150983cd24fb0d6963f7d28e17f7"));
    }
}
