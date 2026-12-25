//! The text filters of PDF streams and the PNG predictors of `FlateDecode`.

use super::model::AutoTextError;

fn malformed(detail: &str) -> AutoTextError {
    AutoTextError::PdfMalformed { at: 0, detail: detail.to_string() }
}

/// `ASCII85Decode`, with at most `most` bytes as its result.
pub(super) fn ascii85(data: &[u8], most: usize) -> Result<Vec<u8>, AutoTextError> {
    let data = data.strip_prefix(b"<~").unwrap_or(data);
    let mut out = Vec::with_capacity((data.len() / 5 * 4).min(most));
    let mut group: Vec<u8> = Vec::with_capacity(5);
    let word = |group: &[u8]| {
        // A short last group is filled up with the highest digit.
        let digits = group.iter().chain(std::iter::repeat(&84)).take(5);
        digits.fold(0u64, |v, &d| v * 85 + u64::from(d)).to_be_bytes()
    };
    for &b in data {
        if out.len() > most {
            return Err(AutoTextError::LimitExceeded {
                limit: "stream_bytes",
                detail: format!("ASCII85 stream exceeds {most} bytes"),
            });
        }
        match b {
            b'~' => break,
            b'z' if group.is_empty() => out.extend([0; 4]),
            b'!'..=b'u' => {
                group.push(b - b'!');
                if group.len() == 5 {
                    let word = word(&group);
                    if word[..4] != [0; 4] {
                        return Err(malformed("ASCII85 group above 2^32"));
                    }
                    out.extend(&word[4..]);
                    group.clear();
                }
            }
            _ if b.is_ascii_whitespace() || b == 0 => {}
            _ => return Err(malformed("not an ASCII85 character")),
        }
    }
    if group.len() > 1 {
        out.extend(&word(&group)[4..3 + group.len()]);
    }
    Ok(out)
}

/// `ASCIIHexDecode`.
pub(super) fn ascii_hex(data: &[u8]) -> Vec<u8> {
    let digits: Vec<u32> =
        data.iter().take_while(|&&b| b != b'>').filter_map(|&b| char::from(b).to_digit(16)).collect();
    digits.chunks(2).map(|d| (d[0] * 16 + d.get(1).copied().unwrap_or(0)) as u8).collect()
}

/// The parameters of a PNG predictor.
pub(super) struct Predictor {
    pub colors: usize,
    pub bits: usize,
    pub columns: usize,
}

/// Undoes the PNG filters, one for each row.
pub(super) fn undo_predictor(data: &[u8], p: &Predictor) -> Result<Vec<u8>, AutoTextError> {
    let row_bits = p.colors.checked_mul(p.bits).and_then(|b| b.checked_mul(p.columns));
    let width = row_bits.filter(|b| (1..=1 << 27).contains(b)).ok_or_else(|| malformed("predictor sizes"))?.div_ceil(8);
    let pixel = (p.colors * p.bits).div_ceil(8);
    let mut out: Vec<u8> = Vec::with_capacity(data.len());
    let mut above = vec![0u8; width];
    for line in data.chunks(width + 1) {
        let Some((&filter, line)) = line.split_first() else { break };
        let mut row = vec![0u8; width];
        for (i, &x) in line.iter().enumerate() {
            let left = if i >= pixel { row[i - pixel] } else { 0 };
            let up = above[i];
            let corner = if i >= pixel { above[i - pixel] } else { 0 };
            let guess = match filter {
                0 => 0,
                1 => left,
                2 => up,
                3 => ((u16::from(left) + u16::from(up)) / 2) as u8,
                4 => paeth(left, up, corner),
                _ => return Err(malformed("unknown PNG filter")),
            };
            row[i] = x.wrapping_add(guess);
        }
        out.extend(&row[..line.len()]);
        above = row;
    }
    Ok(out)
}

fn paeth(left: u8, up: u8, corner: u8) -> u8 {
    let guess = i16::from(left) + i16::from(up) - i16::from(corner);
    let off = |v: u8| (guess - i16::from(v)).abs();
    if off(left) <= off(up) && off(left) <= off(corner) {
        left
    } else if off(up) <= off(corner) {
        up
    } else {
        corner
    }
}
