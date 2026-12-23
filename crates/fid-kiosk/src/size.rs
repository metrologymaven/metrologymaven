//! Physical sizes (REQ-VIZ.KIOSK.STEPS.LOCK-003, -004, REQ-VIZ.KIOSK.STATUS-001).

/// Smallest side of a control, in millimetres.
pub const TARGET_MM: f64 = 15.0;
/// Smallest height of the cycle's status glyph, in millimetres.
pub const STATUS_MM: f64 = 20.0;
/// Densities taken for a real display, in pixels per millimetre: about 25 to 1 270 dpi.
const PLAUSIBLE: std::ops::RangeInclusive<f64> = 1.0..=50.0;

/// Pixels per millimetre of the station's display.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Density {
    px_per_mm: f64,
    /// Taken from the station's setting because the display reports none. The admin status shows a
    /// warning then.
    pub from_station: bool,
}

/// Neither the display nor the station's setting gives a usable density. No size is guessed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnknownDensity;

impl std::fmt::Display for UnknownDensity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("unknown_dpi: set the display density of this station")
    }
}

impl std::error::Error for UnknownDensity {}

impl Density {
    /// The density the display reports, else the station's own setting.
    pub fn new(reported: Option<f64>, station: Option<f64>) -> Result<Density, UnknownDensity> {
        let usable = |d: Option<f64>| d.filter(|d| PLAUSIBLE.contains(d));
        match (usable(reported), usable(station)) {
            (Some(px_per_mm), _) => Ok(Density { px_per_mm, from_station: false }),
            (None, Some(px_per_mm)) => Ok(Density { px_per_mm, from_station: true }),
            (None, None) => Err(UnknownDensity),
        }
    }

    /// The fewest whole pixels that are at least `mm`.
    pub fn px(&self, mm: f64) -> u32 {
        // At most 50 px/mm times a size of a few hundred millimetres, far below u32::MAX.
        (mm * self.px_per_mm).ceil().clamp(0.0, f64::from(u32::MAX)) as u32
    }

    /// The controls of a layout smaller than [`TARGET_MM`] in either direction, by place.
    pub fn too_small(&self, controls: &[(u32, u32)]) -> Vec<usize> {
        let least = self.px(TARGET_MM);
        let small = |(_, (w, h)): &(usize, &(u32, u32))| *w < least || *h < least;
        controls.iter().enumerate().filter(small).map(|(i, _)| i).collect()
    }
}
