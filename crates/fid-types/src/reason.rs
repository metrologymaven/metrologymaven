//! What the reason codes of a measurement result mean, in plain words for a person.
//!
//! A result without a decision, and one without an evaluated uncertainty, carries a code that says
//! why. The codes are for programs. Every surface that a person reads (reports, forms, the app, the
//! command line) shows the sentence of this one table instead, so they all say the same.

/// Reason code and what it means, sorted by code. The codes are those of `fid_kdec`, `fid_kunc` and
/// `fid_gdt`; `fid-gdt` tests that each of theirs is here. The texts stand in parentheses after an
/// outcome and in cells of a CSV file, so they have no full stop and no comma.
pub const REASONS: &[(&str, &str)] = &[
    ("instrument_missing", "no measuring device was named for the uncertainty"),
    ("kernel_unreleased", "the uncertainty was calculated by a version that has not been released"),
    ("label_only", "taken over from another program and not decided here"),
    ("model_missing", "no measurement model was given for the uncertainty"),
    ("no_rule_bound", "no decision rule was set"),
    ("pdf_unavailable", "the decision rule needs a probability distribution that is not available"),
    ("rule_missing", "no decision rule was set"),
    ("sampled_only", "a scan samples a surface so the place is described and not decided"),
    ("u_missing", "no uncertainty was evaluated"),
    ("unc_no_decision", "the decision rule was not evaluated"),
];

/// What a person reads when a newer program wrote a code that this one does not know.
pub const UNKNOWN_REASON: &str = "the reason is not known to this version of the program";

/// The words for a reason code, if it has any.
pub fn reason_text(code: &str) -> Option<&'static str> {
    REASONS.iter().find(|(known, _)| *known == code).map(|(_, text)| *text)
}
