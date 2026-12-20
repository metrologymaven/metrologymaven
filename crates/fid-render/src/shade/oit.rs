//! Linear-light compositing choices for presentation only.
use crate::frame::tier::CapabilityTier;
pub const PICK_THRESHOLD: f32 = 0.1;
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Quality {
    #[default]
    Interactive,
    KBuffer(u8),
    Weighted,
    Stochastic,
    Report(u8),
}
impl Quality {
    pub const REPORT: Self = Self::Report(8);
    pub fn select(self, tier: CapabilityTier, pixels: u64, max_bytes: u64) -> Option<Self> {
        let q = match self {
            Self::Interactive if tier == CapabilityTier::T0 => Self::KBuffer(8),
            Self::Interactive => Self::Weighted,
            Self::KBuffer(n) if !(4..=8).contains(&n) => return None,
            Self::Report(n) if !(1..=64).contains(&n) => return None,
            q => q,
        };
        if let Self::KBuffer(n) = q {
            if pixels.saturating_mul(4 + 16 * u64::from(n)) > max_bytes {
                return Some(Self::Weighted);
            }
        }
        Some(q)
    }
}
