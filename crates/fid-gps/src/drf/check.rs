//! Which frame a result was evaluated in (spec node `GDT.DRF.CHECK.FIELDS`), pure.
//!
//! With every datum at RMB the only frame a drawing allows is the pose of the datum reference
//! frame itself, so the transform that was used is within the envelope exactly when it is that
//! pose, to 1e-9 m and 1e-9 rad [unverified: the two tolerances]. Any other envelope is left to a
//! [`MembershipTest`]; without one there is no answer rather than a claim. D0.

use crate::loc::payload::{dot, norm, sub, DrfView, LocError, V3};
use fid_canon::CValue;
use fid_num::f::atan2;
use std::fmt;

/// Largest distance between two poses that count as one.
pub const POSE_TOL_M: f64 = 1e-9;
/// Largest angle between two poses that count as one.
pub const POSE_TOL_RAD: f64 = 1e-9;

/// Why the fields could not be filled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckError {
    /// `membership_unavailable`: an envelope that is not one pose, and nothing that can test it.
    MembershipUnavailable,
    /// `nan_input`.
    NanInput,
}

impl CheckError {
    /// The stable code.
    pub const fn code(self) -> &'static str {
        match self {
            CheckError::MembershipUnavailable => "membership_unavailable",
            CheckError::NanInput => "nan_input",
        }
    }
}

impl fmt::Display for CheckError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for CheckError {}

impl From<LocError> for CheckError {
    fn from(_: LocError) -> CheckError {
        CheckError::NanInput
    }
}

/// Tests whether a transform is within an envelope that is more than one pose.
pub trait MembershipTest {
    /// Whether `used` is within the envelope with this reference.
    fn within(&self, used: &DrfView, envelope_ref: &str) -> Result<bool, CheckError>;
}

/// The frames that the datums allow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Envelope<'a> {
    /// The pose of the datum reference frame and no other (every datum at RMB).
    Pose,
    /// An envelope of its own, by reference.
    Mobile(&'a str),
}

/// What a result says about the datum reference frame that it was evaluated in.
#[derive(Debug, Clone, PartialEq)]
pub struct DatumMobility {
    /// The frame.
    pub drf_ref: String,
    /// The pose used.
    pub transform_used: DrfView,
    /// The envelope; with every datum at RMB the frame itself.
    pub envelope_ref: String,
    /// Whether the pose used is within it.
    pub within_envelope: bool,
    /// The simultaneous requirement it was evaluated with.
    pub group_id: Option<String>,
}

/// The frame of a result.
#[derive(Debug, Clone, PartialEq)]
pub enum Frame {
    /// The datum reference frame of the characteristic.
    Drf(DatumMobility),
    /// An alignment in its place.
    AlignmentSubstitute {
        /// The alignment.
        alignment_ref: String,
    },
}

/// Whether `used` is the pose `drf` (module docs).
pub fn rmb_within(used: &DrfView, drf: &DrfView) -> Result<bool, CheckError> {
    let distance = norm(sub(used.origin(), drf.origin()))?;
    // R = Aᵀ B for the axes A and B, so that R is 1 when they are the same.
    let (a, b) = (drf.axes(), used.axes());
    let r = |i: usize, j: usize| dot(a[i], b[j]);
    let sine = norm([r(2, 1) - r(1, 2), r(0, 2) - r(2, 0), r(1, 0) - r(0, 1)])?;
    let cosine = ((r(0, 0) + r(1, 1)) + r(2, 2)) - 1.0;
    let angle = atan2(sine, cosine).map_err(|_| CheckError::NanInput)?;
    Ok(distance <= POSE_TOL_M && angle <= POSE_TOL_RAD)
}

/// The fields of a result evaluated in the frame `drf` with the pose `used`.
pub fn datum_mobility(
    drf_ref: &str,
    drf: &DrfView,
    used: &DrfView,
    envelope: Envelope<'_>,
    test: Option<&dyn MembershipTest>,
    group_id: Option<&str>,
) -> Result<DatumMobility, CheckError> {
    let (envelope_ref, within_envelope) = match envelope {
        Envelope::Pose => (drf_ref, rmb_within(used, drf)?),
        Envelope::Mobile(r) => (r, test.ok_or(CheckError::MembershipUnavailable)?.within(used, r)?),
    };
    Ok(DatumMobility {
        drf_ref: drf_ref.to_owned(),
        transform_used: *used,
        envelope_ref: envelope_ref.to_owned(),
        within_envelope,
        group_id: group_id.map(str::to_owned),
    })
}

impl Frame {
    /// The members that a result gets: `frame`, and `datum_mobility` or `alignment_ref`.
    pub fn members(&self) -> Vec<(&'static str, CValue)> {
        let text = |s: &str| CValue::Str(s.to_owned());
        let hex = |v: V3| CValue::Arr(v.map(|x| text(&format!("0x{:016x}", (x + 0.0).to_bits()))).to_vec());
        match self {
            Frame::AlignmentSubstitute { alignment_ref } => {
                vec![("frame", text("alignment-substitute")), ("alignment_ref", text(alignment_ref))]
            }
            Frame::Drf(m) => {
                let [x, y, z] = m.transform_used.axes();
                let pose = [("origin", hex(m.transform_used.origin())), ("x", hex(x)), ("y", hex(y)), ("z", hex(z))];
                let of = |items: Vec<(&str, CValue)>| {
                    CValue::Obj(items.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
                };
                let mut fields = vec![
                    ("drf_ref", text(&m.drf_ref)),
                    ("envelope_ref", text(&m.envelope_ref)),
                    ("transform_used", of(pose.to_vec())),
                    ("within_envelope", CValue::Bool(m.within_envelope)),
                ];
                fields.extend(m.group_id.as_deref().map(|g| ("group_id", text(g))));
                vec![("frame", text("drf")), ("datum_mobility", of(fields))]
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::drf::build::DofSet;

    const ID: [V3; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

    fn at(origin: V3, axes: [V3; 3]) -> DrfView {
        DrfView::new(origin, axes, DofSet::EMPTY).unwrap()
    }

    /// The axes turned about `z` by a small angle, whose sine is the angle to 1e-27.
    fn turned(a: f64) -> [V3; 3] {
        [[1.0, a, 0.0], [-a, 1.0, 0.0], [0.0, 0.0, 1.0]]
    }

    /// AC-1 and AC-2 of `GDT.DRF.CHECK.FIELDS`, and the same for the angle.
    #[test]
    fn one_pose_is_the_envelope_at_rmb() {
        let origin = [0.1, -0.2, 0.3];
        let drf = at(origin, ID);
        let run = |used: DrfView| datum_mobility("sha256:d", &drf, &used, Envelope::Pose, None, None).unwrap();
        let same = run(drf);
        assert!(same.within_envelope);
        assert_eq!((same.envelope_ref.as_str(), same.drf_ref.as_str()), ("sha256:d", "sha256:d"));
        for (d, within) in [(2e-9, false), (0.5e-9, true)] {
            assert_eq!(run(at([origin[0], origin[1] + d, origin[2]], ID)).within_envelope, within, "{d}");
            assert_eq!(run(at(origin, turned(d))).within_envelope, within, "{d}");
        }
        // Half a turn has the sine 0 and is not the same pose.
        assert!(!run(at(origin, [[-1.0, 0.0, 0.0], [0.0, -1.0, 0.0], ID[2]])).within_envelope);
    }

    /// AC-3 and AC-4.
    #[test]
    fn a_result_says_which_frame_and_claims_nothing_it_cannot_test() {
        let keys = |f: &Frame| f.members().into_iter().map(|(k, _)| k).collect::<Vec<_>>();
        let alignment = Frame::AlignmentSubstitute { alignment_ref: "ALN-1".to_owned() };
        assert_eq!(keys(&alignment), ["frame", "alignment_ref"]);
        assert_eq!(alignment.members()[0].1, CValue::Str("alignment-substitute".to_owned()));
        let drf = at([0.0; 3], ID);
        let mobile = |t| datum_mobility("d", &drf, &drf, Envelope::Mobile("e"), t, Some("g"));
        assert_eq!(mobile(None).unwrap_err().code(), "membership_unavailable");
        struct Yes;
        impl MembershipTest for Yes {
            fn within(&self, _: &DrfView, envelope_ref: &str) -> Result<bool, CheckError> {
                Ok(envelope_ref == "e")
            }
        }
        let m = mobile(Some(&Yes)).unwrap();
        assert!(m.within_envelope && m.group_id.as_deref() == Some("g"));
        assert_eq!(keys(&Frame::Drf(m)), ["frame", "datum_mobility"]);
    }
}
