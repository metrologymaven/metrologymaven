//! The planes that are coded.

/// Y, Cb and Cr (BT.709, limited range, chroma at half size rounded up), one after the other. Integer
/// arithmetic, so the encoder's input and the reference of the check are the same planes.
pub fn yuv420(rgba: &[u8], width: usize, height: usize) -> Option<Vec<u8>> {
    if width == 0 || height == 0 || width.checked_mul(height)?.checked_mul(4)? != rgba.len() {
        return None;
    }
    let (cw, ch) = (width.div_ceil(2), height.div_ceil(2));
    let mut out = Vec::with_capacity(width * height + 2 * cw * ch);
    let pixel = |x: usize, y: usize| -> [i32; 3] {
        let at = 4 * (y.min(height - 1) * width + x.min(width - 1));
        [rgba[at], rgba[at + 1], rgba[at + 2]].map(i32::from)
    };
    for p in rgba.chunks_exact(4) {
        let [r, g, b] = [p[0], p[1], p[2]].map(i32::from);
        out.push((16 + ((11966 * r + 40254 * g + 4064 * b + 32768) >> 16)) as u8);
    }
    for (kr, kg, kb) in [(-6596, -22188, 28784), (28784, -26145, -2639)] {
        for j in 0..ch {
            for i in 0..cw {
                // An odd edge repeats its last row or column.
                let four = [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(dx, dy)| pixel(2 * i + dx, 2 * j + dy));
                let sum = |k: usize| four.iter().map(|p| p[k]).sum::<i32>();
                out.push((128 + ((kr * sum(0) + kg * sum(1) + kb * sum(2) + 131_072) >> 18)) as u8);
            }
        }
    }
    Some(out)
}
