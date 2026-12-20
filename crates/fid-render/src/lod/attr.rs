//! CPU interpretation of *provided* display channels. This layer never
//! computes deviation bins, classifications, uncertainty or decisions.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Rgb,
    Intensity,
    Deviation,
    ScanPass,
    Timestamp,
    Uncertainty,
    Classification,
}
#[derive(Debug, Clone, Copy, Default)]
pub struct Attributes {
    pub rgb: Option<[f32; 3]>,
    pub bin: Option<u16>,
    pub class: Option<u8>,
    pub intensity: Option<f32>,
    pub scan_pass: Option<u16>,
    pub timestamp: Option<f32>,
    pub uncertainty: Option<f32>,
    pub excluded: bool,
    pub indeterminate: bool,
    pub hatch: bool,
}
impl Attributes {
    pub fn packed(self) -> u32 {
        u32::from(self.bin.unwrap_or(0))
            | (u32::from(self.excluded) << 16)
            | (u32::from(self.indeterminate) << 17)
            | (u32::from(self.hatch) << 18)
            | (u32::from(self.class.unwrap_or(0)) << 24)
    }
}
#[derive(Debug, Clone)]
pub enum Material {
    /// Optional linear auxiliary stream. Alpha is always one.
    Rgb(Vec<[f32; 4]>),
    /// sRGB texture only. Its index is the original packed field.
    Stepped(Vec<[u8; 4]>),
    /// Values are lossy display copies, never consulted to classify a point.
    Continuous { palette: Vec<[u8; 4]>, range: [f32; 2], values: Vec<f32> },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Diagnostic {
    ModeUnavailable(Mode),
}
#[derive(Debug, Clone, Copy)]
pub struct Style {
    pub size_px: f32,
    pub oriented: bool,
    pub hatch: bool,
    pub isolate: Option<u16>,
    pub excluded: [f32; 3],
    pub edl: bool,
}
impl Default for Style {
    fn default() -> Self {
        Self { size_px: 1., oriented: false, hatch: false, isolate: None, excluded: [0.25; 3], edl: false }
    }
}
fn colour(a: Attributes, mode: Mode) -> Option<[f32; 3]> {
    let ramp = |v: f32| {
        let t = v.clamp(0., 1.);
        [t, 0.25, 1. - t]
    };
    match mode {
        Mode::Rgb => a.rgb,
        Mode::Intensity => a.intensity.map(|v| [v.clamp(0., 1.); 3]),
        Mode::Timestamp => a.timestamp.map(ramp),
        Mode::Uncertainty => a.uncertainty.map(ramp),
        Mode::ScanPass => a.scan_pass.map(|v| ramp(f32::from(v % 16) / 15.)),
        Mode::Classification => a.class.map(|v| ramp(f32::from(v % 16) / 15.)),
        Mode::Deviation => None,
    }
}
pub fn material(points: &[Attributes], mode: Mode, lut: &[[u8; 4]]) -> (Material, Option<Diagnostic>) {
    if mode == Mode::Deviation
        && !lut.is_empty()
        && points.iter().all(|p| p.bin.is_some_and(|i| usize::from(i) < lut.len()))
    {
        return (Material::Stepped(lut.to_vec()), None);
    }
    let mut missing = false;
    let linear = points
        .iter()
        .map(|&a| {
            let [r, g, b] = colour(a, mode).unwrap_or_else(|| {
                missing = true;
                a.rgb.unwrap_or([0.4; 3])
            });
            [r, g, b, 1.]
        })
        .collect();
    (Material::Rgb(linear), missing.then_some(Diagnostic::ModeUnavailable(mode)))
}
