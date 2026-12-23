//! The signs before a status, which the shell writes in brackets, drawn as such. The words after them
//! say the same, and the accessibility tree keeps them.
use super::canvas::{Canvas, Rect};
use fid_shell::Rgb8;

/// The sign that a text begins with.
pub(super) fn sign(text: &str) -> Option<&str> {
    const ALL: [&str; 9] = ["[ ]", "[x]", "[OK]", "[X]", "[!]", "[~]", "[?]", "[i]", "[-]"];
    ALL.into_iter().find(|s| text.strip_prefix(s).is_some_and(|rest| rest.is_empty() || rest.starts_with(' ')))
}

type Point = [f32; 2];

/// Lines from point to point in a square from 0 to 1.
const TICK: &[Point] = &[[0.12, 0.55], [0.4, 0.82], [0.9, 0.2]];
const CROSS: [&[Point]; 2] = [&[[0.15, 0.15], [0.85, 0.85]], &[[0.85, 0.15], [0.15, 0.85]]];
const TRIANGLE: &[Point] = &[[0.5, 0.08], [0.96, 0.9], [0.04, 0.9], [0.5, 0.08]];
const CALL: [&[Point]; 2] = [&[[0.5, 0.38], [0.5, 0.6]], &[[0.5, 0.76], [0.5, 0.77]]];
const HANDS: &[Point] = &[[0.5, 0.26], [0.5, 0.54], [0.68, 0.64]];
const INFO: [&[Point]; 2] = [&[[0.5, 0.46], [0.5, 0.74]], &[[0.5, 0.27], [0.5, 0.28]]];
const ASK: [&[Point]; 2] = [
    &[[0.36, 0.38], [0.41, 0.28], [0.5, 0.25], [0.6, 0.29], [0.63, 0.38], [0.59, 0.46], [0.5, 0.52], [0.5, 0.6]],
    &[[0.5, 0.75], [0.5, 0.76]],
];
const BAR: &[Point] = &[[0.15, 0.5], [0.85, 0.5]];

/// Draws a sign in a square.
pub(super) fn draw(canvas: &mut Canvas, sign: &str, square: Rect, colour: Rgb8, clip: Rect) {
    let ring: Vec<Point> = (0..=24)
        .map(|i| {
            let (y, x) = (i as f32 * std::f32::consts::TAU / 24.).sin_cos();
            [0.5 + 0.45 * x, 0.5 + 0.45 * y]
        })
        .collect();
    let ring = ring.as_slice();
    let lines: Vec<&[Point]> = match sign {
        "[ ]" => vec![ring],
        "[x]" | "[OK]" => vec![TICK],
        "[X]" => CROSS.to_vec(),
        "[!]" => vec![TRIANGLE, CALL[0], CALL[1]],
        "[~]" => vec![ring, HANDS],
        "[?]" => vec![ring, ASK[0], ASK[1]],
        "[i]" => vec![ring, INFO[0], INFO[1]],
        _ => vec![BAR],
    };
    let thick = square.w * if matches!(sign, "[x]" | "[OK]" | "[X]" | "[-]") { 0.16 } else { 0.1 };
    let at = |p: Point| [square.x + p[0] * square.w, square.y + p[1] * square.h];
    let lines: Vec<Vec<Point>> = lines.into_iter().map(|line| line.iter().map(|p| at(*p)).collect()).collect();
    canvas.lines(&lines, square.inset(-thick), thick.max(1.), colour, clip);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_sign_of_its_own_is_one() {
        for (text, is) in
            [("[x] Done", Some("[x]")), ("[OK]", Some("[OK]")), ("[x]y", None), ("a [x]", None), ("", None)]
        {
            assert_eq!(sign(text), is, "{text}");
        }
    }
}
