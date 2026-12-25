//! Cases from a frozen release of reference data (`UNC.RDL.FREEZE.SET`): the release file, and next
//! to it `records/` and `inputs/`.
//!
//! Only what this module understands completely becomes a case. Everything else, such as a record of
//! another tier, weights or a file that is missing, is an error that names the data set: a release
//! of which the harness skips a part would look better tested than it is.

use std::collections::BTreeMap;
use std::path::Path;

use fid_rdl::{
    check_input, input_path, parse_points, record_path, RdlDataset, RdlRelease, RefOutput, Tier, Unit,
    MAX_POINTS_BYTES, MAX_RECORD_BYTES,
};

use crate::run::{read_bounded, ParamValue, ReferenceParam, Release, ReleaseCase, ValError};

/// The generator whose versions name the family of a case.
const GENERATOR: &str = "fid-rdl-gen";

/// The cases of the release file `bytes` with its records and inputs below `dir`.
pub fn load(bytes: &[u8], dir: &Path) -> Result<Release, ValError> {
    let release = RdlRelease::from_json(bytes).map_err(|e| ValError::ReleaseInvalid(e.to_string()))?;
    let mut cases = Vec::with_capacity(release.members().len());
    for (id, digest) in release.members() {
        let bad = |what: String| ValError::ReleaseInvalid(format!("{id}: {what}"));
        let bytes = read_bounded(&dir.join(record_path(digest)), MAX_RECORD_BYTES, bad)?;
        let record = release.open_record(id, &bytes).map_err(|e| ValError::ReleaseInvalid(e.to_string()))?;
        let [input] = record.inputs() else {
            return Err(bad(format!("{} inputs, not one list of points", record.inputs().len())));
        };
        if input.role != "points" || input.unit != Unit::M {
            return Err(bad(format!("the input is {} in {}, not points in m", input.role, input.unit.as_str())));
        }
        let bytes = read_bounded(&dir.join(input_path(&input.digest)), MAX_POINTS_BYTES, bad)?;
        check_input(input, &bytes).map_err(|e| bad(e.to_string()))?;
        let points = parse_points(&bytes).map_err(|e| bad(e.to_string()))?;

        let (set, set_version) = family(&record).ok_or_else(|| {
            bad(format!("not of a family of {GENERATOR}, and for other data there is no reference set yet"))
        })?;
        let aim = record.aim().split('.').collect::<Vec<_>>();
        let &["fit", primitive, case_type] = aim.as_slice() else {
            return Err(bad(format!("{} is no fit", record.aim())));
        };
        cases.push(ReleaseCase {
            case_id: id.to_string(),
            set,
            set_version,
            primitive: primitive.to_string(),
            case_type: case_type.to_string(),
            points,
            reference: reference(&record.reference().outputs).map_err(|what| bad(what.to_string()))?,
        });
    }
    Ok(Release { release_id: release.name().to_string(), suite_digest: *release.suite_digest(), cases })
}

/// Family and its version from the version of the generator, `<tool>+<family>.v<version>.p<bits>.d<digits>`.
/// A family is a reference set of its own, so it has its own criteria and is reported alone.
fn family(record: &RdlDataset) -> Option<(String, String)> {
    let generator = record.generator().filter(|g| record.tier() == Tier::G && g.id == GENERATOR)?;
    let (_, family) = generator.version.split_once('+')?;
    let number = |part: &str, letter: char| {
        let digits = part.strip_prefix(letter)?;
        (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())).then(|| digits.to_string())
    };
    let mut parts = family.rsplitn(4, '.');
    number(parts.next()?, 'd')?;
    number(parts.next()?, 'p')?;
    let version = number(parts.next()?, 'v')?;
    Some((parts.next()?.to_string(), version))
}

/// The reference by name: `dir_x`, `dir_y` and `dir_z` become the vector `dir`. Its uncertainty is
/// the root of the sum of squares of the three.
fn reference(outputs: &[RefOutput]) -> Result<BTreeMap<String, ReferenceParam>, &'static str> {
    for o in outputs {
        // The bits are what is compared, the decimal is what people read.
        let rounded = o.value_dec.as_ref().map(|d| d.parse().map(f64::to_bits));
        if rounded.is_some_and(|bits| bits != Ok(o.value_hex.bits())) {
            return Err("value_hex is not the rounded value_dec");
        }
    }
    let of: BTreeMap<&str, (f64, f64)> =
        outputs.iter().map(|o| (o.name.as_str(), (o.value_hex.value(), o.test_uncertainty_hex.value()))).collect();
    let mut out = BTreeMap::new();
    for (name, (value, uncertainty)) in &of {
        let axis = ["_x", "_y", "_z"].into_iter().find_map(|end| name.strip_suffix(end));
        let Some(base) = axis else {
            let value = ParamValue::Scalar(*value);
            if out.insert(name.to_string(), ReferenceParam { value, uncertainty: *uncertainty }).is_some() {
                return Err("a vector and a number have the same name");
            }
            continue;
        };
        let part = |end: &str| of.get(format!("{base}{end}").as_str());
        let (Some(x), Some(y), Some(z)) = (part("_x"), part("_y"), part("_z")) else {
            return Err("a vector of the reference is not complete");
        };
        if name.ends_with("_x") {
            let sum = x.1 * x.1 + y.1 * y.1 + z.1 * z.1;
            let uncertainty = fid_num::f::sqrt(sum).map_err(|_| "the uncertainty of a vector is not finite")?;
            if !uncertainty.is_finite() {
                return Err("the uncertainty of a vector is not finite");
            }
            let value = ParamValue::Vec3([x.0, y.0, z.0]);
            if out.insert(base.to_string(), ReferenceParam { value, uncertainty }).is_some() {
                return Err("a vector and a number have the same name");
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]
    use super::*;

    /// A record of the fixture candidate with one text in it replaced.
    fn record(from: &str, to: &str) -> RdlDataset {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/rdl/gen/make/release/records");
        let texts = std::fs::read_dir(dir).unwrap().map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap());
        let text = texts.into_iter().find(|t| t.contains("+ls.cylinder.partial.v1.p256.d55")).unwrap();
        assert!(text.contains(from), "{from}");
        RdlDataset::from_json(text.replace(from, to).as_bytes()).unwrap()
    }

    #[test]
    fn the_family_is_in_the_version_of_the_generator() {
        let of = |version: &str| family(&record("0.0.1+ls.cylinder.partial.v1.p256.d55", version));
        let named = |set: &str, version: &str| Some((set.to_string(), version.to_string()));
        assert_eq!(of("0.0.1+ls.cylinder.partial.v1.p256.d55"), named("ls.cylinder.partial", "1"));
        assert_eq!(of("1.2.3+ls.line.v12.p512.d60"), named("ls.line", "12"));
        for other in
            ["0.0.1", "0.0.1+ls.line", "0.0.1+v1.p256.d55", "0.0.1+ls.line.v1.p256", "0.0.1+ls.line.v.p256.d55"]
        {
            assert_eq!(of(other), None, "{other}");
        }
        for other in ["0.0.1+ls.line.1.p256.d55", "0.0.1+ls.line.vx.p256.d55", "0.0.1+ls.line.v1.d55.p256"] {
            assert_eq!(of(other), None, "{other}");
        }
        assert_eq!(family(&record("\"id\":\"fid-rdl-gen\"", "\"id\":\"another-generator\"")), None);
    }

    #[test]
    fn vectors_of_the_reference() {
        let outputs = record("seed1", "seed1").reference().outputs.clone();
        let with = |names: &[&str]| {
            let named = names.iter().zip(&outputs).map(|(name, o)| RefOutput { name: name.to_string(), ..o.clone() });
            reference(&named.collect::<Vec<_>>())
        };
        assert_eq!(with(&["c_z", "c_x", "r", "c_y"]).unwrap().keys().collect::<Vec<_>>(), ["c", "r"]);
        let mut other = outputs.clone();
        other[0].value_dec = Some("0.125".to_string());
        assert_eq!(reference(&other).unwrap_err(), "value_hex is not the rounded value_dec");
        assert!(with(&["c_x", "c_y"]).unwrap_err().contains("not complete"));
        assert!(with(&["c_y", "c_z", "r"]).unwrap_err().contains("not complete"));
        assert!(with(&["c_x", "c_y", "c_z", "c"]).unwrap_err().contains("same name"));
    }
}
