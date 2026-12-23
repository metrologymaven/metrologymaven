//! The borrowed point view (REQ-KRN.LSQ.TRAIT-002).

use fid_num::red;

use super::error::FitError;

/// Largest number of points a [`PointsView`] may hold, so every pass over it is bounded.
pub const MAX_POINTS: usize = 1 << 24;

/// Largest accepted `| ||n|| - 1 |` of a normal, with `||n||` from `red::norm2`.
pub const UNIT_NORMAL_TOL: f64 = 1e-6;

/// A borrowed, validated view over contiguous `f64` xyz triples in SI metres, with optional
/// unit normals in the same layout. The fields are private so every value went through
/// [`PointsView::new`]. It also carries the question whether the caller still wants the fit
/// ([`PointsView::asking`]), which is no part of the points: two views of the same points are equal.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PointsView<'a> {
    xyz: &'a [f64],
    normals: Option<&'a [f64]>,
    stop: Stop<'a>,
}

/// The question of [`PointsView::asking`], for the parts of a fit that do not have the view.
#[derive(Clone, Copy)]
pub(crate) struct Stop<'a>(Option<&'a (dyn Fn() -> bool + Sync)>);

impl Stop<'_> {
    #[cfg(test)]
    pub const NEVER: Stop<'static> = Stop(None);

    /// Whether the caller no longer wants the fit.
    pub fn asked(&self) -> bool {
        self.0.is_some_and(|cancelled| cancelled())
    }

    /// [`FitError::Cancelled`] then.
    pub fn go_on(&self) -> Result<(), FitError> {
        if self.asked() {
            Err(FitError::Cancelled)
        } else {
            Ok(())
        }
    }
}

impl PartialEq for Stop<'_> {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl core::fmt::Debug for Stop<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(if self.0.is_some() { "asked" } else { "never" })
    }
}

impl<'a> PointsView<'a> {
    /// Validates and wraps the buffers. Check order (each scan in ascending element order):
    ///
    /// 1. `xyz.len()` not a multiple of 3: [`FitError::BadLength`];
    /// 2. more than [`MAX_POINTS`] points: [`FitError::TooLarge`];
    /// 3. `normals.len() != xyz.len()`: [`FitError::LengthMismatch`];
    /// 4. the first coordinate that is NaN or infinite ([`FitError::NonFinite`]) or a non-zero
    ///    subnormal ([`FitError::Subnormal`]), reported with its point index;
    /// 5. the first normal with a NaN or infinite component ([`FitError::NonFiniteNormal`]),
    ///    then (in a second pass) the first normal whose `red::norm2` differs from 1 by more
    ///    than [`UNIT_NORMAL_TOL`] ([`FitError::NonUnitNormal`]).
    ///
    /// An empty view is valid; fits on it fail with [`FitError::TooFewPoints`].
    pub fn new(xyz: &'a [f64], normals: Option<&'a [f64]>) -> Result<Self, FitError> {
        if xyz.len() % 3 != 0 {
            return Err(FitError::BadLength { len: xyz.len() });
        }
        let n = xyz.len() / 3;
        if n > MAX_POINTS {
            return Err(FitError::TooLarge { n, max: MAX_POINTS });
        }
        if let Some(nm) = normals {
            if nm.len() != xyz.len() {
                return Err(FitError::LengthMismatch { points: xyz.len(), normals: nm.len() });
            }
        }
        for (i, &x) in xyz.iter().enumerate() {
            if !x.is_finite() {
                return Err(FitError::NonFinite { index: i / 3 });
            }
            if x.is_subnormal() {
                return Err(FitError::Subnormal { index: i / 3 });
            }
        }
        if let Some(nm) = normals {
            for (i, x) in nm.iter().enumerate() {
                if !x.is_finite() {
                    return Err(FitError::NonFiniteNormal { index: i / 3 });
                }
            }
            for (i, c) in nm.chunks_exact(3).enumerate() {
                let len = red::norm2(c).map_err(|_| FitError::NonUnitNormal { index: i })?;
                let dev = len - 1.0;
                if dev.abs() > UNIT_NORMAL_TOL {
                    return Err(FitError::NonUnitNormal { index: i });
                }
            }
        }
        Ok(PointsView { xyz, normals, stop: Stop(None) })
    }

    /// The same points, for a fit that ends with [`FitError::Cancelled`] soon after `cancelled` says yes. It
    /// has to go on saying so. The fits that search ask between the parts of their work, about once a second or more
    /// often for 200,000 points; the others are quick and do not ask.
    pub fn asking(self, cancelled: &'a (dyn Fn() -> bool + Sync)) -> PointsView<'a> {
        PointsView { stop: Stop(Some(cancelled)), ..self }
    }

    /// [`FitError::Cancelled`] once the caller of the fit no longer wants it.
    pub fn go_on(&self) -> Result<(), FitError> {
        self.stop.go_on()
    }

    pub(crate) fn stop(&self) -> Stop<'a> {
        self.stop
    }

    /// The same points with the question of another view: for points that a fit made from those of its caller.
    pub(crate) fn asking_as(self, of: &PointsView<'a>) -> PointsView<'a> {
        PointsView { stop: of.stop, ..self }
    }

    /// Number of points.
    pub fn len(&self) -> usize {
        self.xyz.len() / 3
    }

    /// Whether the view holds no point.
    pub fn is_empty(&self) -> bool {
        self.xyz.is_empty()
    }

    /// The coordinate buffer (`3 * len()` values, point `i` at `3i .. 3i + 3`).
    pub fn xyz(&self) -> &'a [f64] {
        self.xyz
    }

    /// The normal buffer, if any (same layout as [`PointsView::xyz`]).
    pub fn normals(&self) -> Option<&'a [f64]> {
        self.normals
    }

    /// Point `i`, or `None` when out of range.
    pub fn point(&self, i: usize) -> Option<[f64; 3]> {
        triple(self.xyz, i)
    }

    /// The normal of point `i`, or `None` when out of range or when the view has no normals.
    pub fn normal(&self, i: usize) -> Option<[f64; 3]> {
        self.normals.and_then(|nm| triple(nm, i))
    }
}

fn triple(buf: &[f64], i: usize) -> Option<[f64; 3]> {
    let s = buf.get(i.checked_mul(3)?..i.checked_mul(3)?.checked_add(3)?)?;
    Some([s[0], s[1], s[2]])
}
