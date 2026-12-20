//! MIG.PROJ.ALIGN. Known, rigid, data-to-reference transforms only. No fit.
//! The axes form states primary Z and secondary X in the parent frame.
//! The columns of the resulting rotation are X, Y, Z in that frame.
use super::{
    maprep::{Locator, MapItem, Reason},
    profile::{MappingProfile, RecordMapping},
    xid::{ExternalId, Kind, XidIndex},
};
use fid_align_solve::matrix::{solve_matrix, MatrixInput, MatrixOrder, MatrixSolution, TransformDirection};
use fid_canon::CValue;
use fid_geo_frame::{LengthUnit, Unit};
use fid_io_reg::{to_metres, UntrustedText};
use fid_num::red;
use fid_types::Digest;
use fid_uuid::Uuid;
use Reason::{MissingField, ValueOutOfRange as Range};

#[derive(Debug, Clone, PartialEq)]
pub struct ImportedAlignment {
    external_id: ExternalId,
    pub label: UntrustedText,
    transform: MatrixSolution,
    pub parent: Option<Uuid>,
}

impl ImportedAlignment {
    pub fn imported_known_transform(&self) -> bool {
        true
    }
    pub fn external_id(&self) -> &ExternalId {
        &self.external_id
    }
    pub fn transform(&self) -> &MatrixSolution {
        &self.transform
    }

    /// Implicit solver updates have no write access. Only a named,
    /// explicit replacement is allowed, and it must validate again.
    pub fn replace_explicit(&mut self, target: Uuid, entries: [f64; 16]) -> Result<(), &'static str> {
        if target != self.external_id.entity_id() {
            return Err("alignment_locked");
        }
        self.transform = validate(entries).map_err(|r| r.as_str())?;
        Ok(())
    }
}

fn validate(entries: [f64; 16]) -> Result<MatrixSolution, Reason> {
    solve_matrix(
        &MatrixInput::Matrix4 { entries, order: MatrixOrder::RowMajor, scale_declared: false },
        TransformDirection::DataToReference,
    )
    .map_err(|_| Range)
}

fn array<const N: usize>(field: Option<&CValue>) -> Result<[f64; N], Reason> {
    let CValue::Arr(a) = field.ok_or(MissingField)? else {
        return Err(Range);
    };
    if a.len() != N {
        return Err(Range);
    }
    let mut result = [0.0; N];
    for (v, dest) in a.iter().zip(&mut result) {
        let CValue::Num(n) = v else {
            return Err(Range);
        };
        if !n.is_finite() {
            return Err(Range);
        }
        *dest = *n;
    }
    Ok(result)
}

fn normalise(v: [f64; 3]) -> Result<[f64; 3], Reason> {
    let norm = red::norm2(&v).map_err(|_| Range)?;
    if norm <= 0.0 {
        return Err(Range);
    }
    Ok(v.map(|n| n / norm))
}

fn axes(primary: [f64; 3], secondary: [f64; 3]) -> Result<[f64; 9], Reason> {
    let z = normalise(primary)?;
    let t = normalise(secondary)?;
    let dot = red::dot(&z, &t).map_err(|_| Range)?;
    let x = normalise(std::array::from_fn(|i| t[i] - z[i] * dot))?;
    let y = [z[1] * x[2] - z[2] * x[1], z[2] * x[0] - z[0] * x[2], z[0] * x[1] - z[1] * x[0]];
    Ok([x[0], y[0], z[0], x[1], y[1], z[1], x[2], y[2], z[2]])
}

fn convert(m: &RecordMapping, record: &CValue, unit: LengthUnit) -> Result<(MatrixSolution, bool), Reason> {
    let field = |k: &str| m.select(record, k);
    let matrix = field("matrix").is_some();
    let rotation = field("rotation").is_some() || field("translation").is_some();
    let origin = field("origin").is_some() || field("primary").is_some() || field("secondary").is_some();
    if usize::from(matrix) + usize::from(rotation) + usize::from(origin) > 1 {
        return Err(Range);
    }
    let mut entries = if matrix {
        array::<16>(field("matrix"))?
    } else {
        let (r, t) = if origin {
            (axes(array(field("primary"))?, array(field("secondary"))?)?, array::<3>(field("origin"))?)
        } else {
            (array::<9>(field("rotation"))?, array::<3>(field("translation"))?)
        };
        [r[0], r[1], r[2], t[0], r[3], r[4], r[5], t[1], r[6], r[7], r[8], t[2], 0.0, 0.0, 0.0, 1.0]
    };
    for i in [3, 7, 11] {
        entries[i] = to_metres(entries[i], unit).map_err(|_| Range)?;
    }
    Ok((validate(entries)?, origin))
}

/// Resolve the parent only within this import's digest. The caller can
/// pre-index accepted parents to support forward references.
pub fn map(
    profile: &MappingProfile,
    record: &CValue,
    locator: Locator,
    source: Digest,
    caller_unit: Option<&str>,
    index: &mut XidIndex,
) -> Result<(Option<ImportedAlignment>, MapItem), &'static str> {
    let m = profile.record_types.get("alignment").ok_or(super::profile::INVALID)?;
    let mut item = MapItem::unmapped(locator, &m.construct_id);
    let build = || -> Result<_, Reason> {
        let id = m.string(record, "id").ok_or(MissingField)?;
        let xid = ExternalId::new(&profile.namespace, Kind::Alignment, id, source).map_err(|_| Reason::XidInvalid)?;
        let name = m.string(record, "name").filter(|n| !n.is_empty() && n.len() <= 1024).ok_or(MissingField)?;
        let label = UntrustedText::from_string(format!("incumbent:{}:{name}", profile.namespace));
        let Some(Unit::Length(unit)) =
            m.unit.resolve(m.string(record, "unit"), caller_unit).and_then(Unit::from_symbol)
        else {
            return Err(Reason::UnitUnknown);
        };
        let (transform, axes) = convert(m, record, unit)?;
        let given = m.string(record, "parent");
        let parent = given.and_then(|p| index.resolve(&profile.namespace, Kind::Alignment, p, source));
        if parent == Some(xid.entity_id()) {
            return Err(Range);
        }
        Ok((
            ImportedAlignment { external_id: xid, label, transform, parent },
            axes,
            given.is_some() && parent.is_none(),
        ))
    };
    match build() {
        Err(reason) => {
            item.record(None, Some(reason));
            Ok((None, item))
        }
        Ok((alignment, axes, missing)) => {
            let id = index.insert(alignment.external_id.clone());
            item.record(Some(id), missing.then_some(MissingField));
            if axes {
                item.detail = Some(UntrustedText::new(
                    "Origin plus axes converted by right-handed Gram-Schmidt completion (Z, X).",
                ));
            }
            Ok((Some(alignment), item))
        }
    }
}
