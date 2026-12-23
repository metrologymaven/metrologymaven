//! How dark a colour of a key may become in the realistic look where the sky is hidden, as in a hole (D-135).
//! Without it a coloured hole looks closed. The shares were found by `fid-design/tests/hollows.rs`, which also
//! checks them: a darkened colour is never further from its own than half the step to any other colour of its
//! palette, with full colour vision and without one kind of it.

/// The colours of the stepped palettes and the least share of their light that is left. A colour that is not here
/// is not darkened.
pub const HOLLOWS: &[([u8; 3], f32)] = &[
    ([0x01, 0x46, 0x8c], 0.49),
    ([0x2a, 0x76, 0xc3], 0.75),
    ([0x67, 0xa3, 0xe0], 0.76),
    ([0xae, 0xce, 0xf1], 0.76),
    ([0xf5, 0xf5, 0xf5], 0.75),
    ([0xed, 0xca, 0xa3], 0.76),
    ([0xe1, 0x99, 0x56], 0.77),
    ([0xc9, 0x69, 0x0c], 0.77),
    ([0x87, 0x3d, 0x02], 0.48),
    ([0x18, 0x32, 0x8a], 0.58),
    ([0x27, 0x57, 0xb6], 0.69),
    ([0x43, 0x81, 0xd2], 0.79),
    ([0x70, 0xaa, 0xe0], 0.79),
    ([0xb0, 0xd3, 0xeb], 0.75),
    ([0xeb, 0xd2, 0xaa], 0.79),
    ([0xe3, 0xa3, 0x6b], 0.80),
    ([0xd3, 0x71, 0x31], 0.79),
    ([0xb7, 0x45, 0x06], 0.75),
    ([0x87, 0x27, 0x01], 0.62),
];

/// Said in the key, of the colours of a comparison.
pub const WORDS: &str = "Colours not lit, darker in hollows";
