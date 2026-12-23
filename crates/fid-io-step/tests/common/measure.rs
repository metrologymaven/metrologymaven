//! Area and volume of a body for comparison with another program: the product's own integral
//! ([`fid_geo_cad::measures`]), which names the faces it cannot measure.

#![allow(dead_code, clippy::unwrap_used)]

use fid_geo_cad::Body;

#[derive(Debug, Clone, Default)]
pub struct Measures {
    pub area: f64,
    pub volume: f64,
    /// Faces that are not in the sums, with the reason.
    pub undecided: Vec<(String, &'static str)>,
}

pub fn measure(body: &Body) -> Measures {
    let m = fid_geo_cad::measures(body).unwrap();
    let undecided = m.undecided.iter().map(|(f, why)| (f.to_string(), *why)).collect();
    Measures { area: m.area_m2, volume: m.volume_m3, undecided }
}
