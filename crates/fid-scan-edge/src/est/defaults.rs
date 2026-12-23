//! Which edge method runs when none is named (spec node `SCAN.EDGE.EST.DEFS`, D-028 option D).
//!
//! In this order: the method the caller names, the one the defaults profile gives for the kind of the
//! actual under [`PROFILE_KEY`], the built-in table [`TABLE`]: `projected_silhouette` for a mesh and
//! `tangency_break` with 30 degrees and three samples for a cloud. The table is provisional: D-028 asks
//! for confirmation by users. The choice says where it came from, to be recorded with the result.
use super::silh::PROJECTED_SILHOUETTE;
use super::tang::{DEFAULT_PERSISTENCE, DEFAULT_THETA_RAD, PERSISTENCE, TANGENCY_BREAK, THETA_RAD};
use crate::extract::{method_determinism, ActualView, ExtractError};

/// The key of a defaults profile.
pub const PROFILE_KEY: &str = "scan.edge.extraction_method";
/// The version of the built-in table.
pub const TABLE: &str = "scan.edge.default_methods@1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActualKind {
    Mesh,
    Cloud,
}
impl From<&ActualView<'_>> for ActualKind {
    fn from(v: &ActualView<'_>) -> Self {
        match v {
            ActualView::Mesh(_) => Self::Mesh,
            ActualView::Cloud(_) => Self::Cloud,
        }
    }
}

/// A method ID with its named parameters, as [`crate::MethodParams`] takes them.
#[derive(Debug, Clone, PartialEq)]
pub struct MethodSpec {
    pub id: String,
    pub params: Vec<(String, f64)>,
}

/// What a defaults profile says under [`PROFILE_KEY`], read by the caller, whose layer knows profiles.
#[derive(Debug, Clone, PartialEq)]
pub struct ProfileMethods {
    /// The dialect, edition and version of the profile.
    pub reference: String,
    pub mesh: Option<MethodSpec>,
    pub cloud: Option<MethodSpec>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum MethodSource {
    Explicit,
    /// The reference of the profile.
    Profile(String),
    /// The version of the table.
    Builtin(&'static str),
}
impl MethodSource {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Explicit => "explicit",
            Self::Profile(_) => "profile",
            Self::Builtin(_) => "builtin",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MethodChoice {
    pub method: MethodSpec,
    pub source: MethodSource,
}

/// The method to run on an actual of `kind` (module documentation).
pub fn resolve_method(
    explicit: Option<MethodSpec>,
    kind: ActualKind,
    profile: Option<&ProfileMethods>,
) -> Result<MethodChoice, ExtractError> {
    if let Some(method) = explicit {
        return Ok(MethodChoice { method, source: MethodSource::Explicit });
    }
    if let Some(p) = profile {
        let named = match kind {
            ActualKind::Mesh => &p.mesh,
            ActualKind::Cloud => &p.cloud,
        };
        if let Some(method) = named {
            if method_determinism(&method.id).is_none() {
                return Err(ExtractError::UnknownMethod { requested: method.id.chars().take(64).collect() });
            }
            return Ok(MethodChoice { method: method.clone(), source: MethodSource::Profile(p.reference.clone()) });
        }
    }
    let method = match kind {
        ActualKind::Mesh => MethodSpec { id: PROJECTED_SILHOUETTE.to_string(), params: Vec::new() },
        ActualKind::Cloud => MethodSpec {
            id: TANGENCY_BREAK.to_string(),
            params: vec![
                (PERSISTENCE.to_string(), f64::from(DEFAULT_PERSISTENCE)),
                (THETA_RAD.to_string(), DEFAULT_THETA_RAD),
            ],
        },
    };
    Ok(MethodChoice { method, source: MethodSource::Builtin(TABLE) })
}
