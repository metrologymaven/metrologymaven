//! What the reason codes of a measurement result mean, in plain words for a person.
//!
//! A result without a decision, and one without an evaluated uncertainty, carries a code that says
//! why. The codes are for programs. Every surface that a person reads (reports, forms, the app, the
//! command line) shows the sentence of this one table instead, so they all say the same.

/// Reason code and what it means, sorted by code. The codes are those of `fid_kdec`, `fid_kunc` and
/// `fid_gdt`; `fid-gdt` tests that each of theirs is here. The texts stand in parentheses after an
/// outcome and in cells of a CSV file, so they have no full stop and no comma.
pub const REASONS: &[(&str, &str)] = &[
    ("decision_not_released", "decisions on scans are not released yet"),
    ("doubtful_registration", "it is in doubt or not known how well the scans are placed to each other"),
    ("exclusion_not_accepted", "an agent or a script left measured points out and no person has accepted that"),
    ("instrument_missing", "no measuring device was named for the uncertainty"),
    ("kernel_unreleased", "the uncertainty was calculated by a version that has not been released"),
    ("label_only", "taken over from another program and not decided here"),
    ("model_missing", "no measurement model was given for the uncertainty"),
    ("no_rule_bound", "no decision rule was set"),
    ("pdf_unavailable", "the decision rule needs a probability distribution that is not available"),
    ("points_not_checked", "an earlier step removed measured data that this kind of value is not checked against"),
    ("points_outside_tolerance", "the value is within the tolerance but measured points in line with it are not"),
    ("points_swapped", "a measured point is missing on this face and another face has one too many"),
    ("rule_missing", "no decision rule was set"),
    ("sampled_only", "a scan samples a surface so the place is described and not decided"),
    (
        "shape_changed",
        "an earlier step such as smoothing or meshing changed the shape of the scan too much for this tolerance",
    ),
    ("side_not_measured", "another face is near and the program only guessed which side the measured points are on"),
    ("too_few_points_left", "so many measured points were left out that the rest proves nothing"),
    ("u_missing", "no uncertainty was evaluated"),
    ("unc_no_decision", "the decision rule was not evaluated"),
];

/// What a person reads when a newer program wrote a code that this one does not know.
pub const UNKNOWN_REASON: &str = "the reason is not known to this version of the program";

/// The words for a reason code, if it has any.
pub fn reason_text(code: &str) -> Option<&'static str> {
    REASONS.iter().find(|(known, _)| *known == code).map(|(_, text)| *text)
}
