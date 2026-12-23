//! Grouping, splitting and merging clouds (spec node `SCAN.CLOUD.MGMT`).
use super::*;
use fid_scan_cloud::mgmt::{by_grid, by_scan, by_selection, merge, part, MgmtError};

pub const SPECS: &[Spec] = &[
    Spec {
        id: "cloud.group_clouds",
        title: "Group clouds under a name",
        fields: &[("clouds", "ids"), ("name", "string")],
    },
    Spec {
        id: "cloud.split_cloud",
        title: "Split a cloud by selection, scan or grid cell",
        fields: &[("cloud", "id"), ("by", "selection|scan|grid"), ("selection?", "id"), ("cell?", "number")],
    },
    Spec { id: "cloud.merge_clouds", title: "Merge clouds in the stated order", fields: &[("clouds", "ids")] },
];
/// Most clouds one split may make.
const MAX_PARTS: usize = 100_000;

impl From<MgmtError> for Error {
    fn from(e: MgmtError) -> Self {
        Error::new(e.code())
    }
}

/// The part of `cloud` at `rows`, with its partial normals.
pub(super) fn cut(cloud: &Cloud, rows: &[u64]) -> Result<Cloud> {
    let mut out = Cloud::new(part(&cloud.data, rows)?);
    if let Some(n) = &cloud.sparse {
        let vectors = rows.iter().map(|&i| n.vectors.get(i as usize).copied().ok_or_else(bad));
        out.sparse = Some(Normals::from_vectors(&out.data, vectors.collect::<Result<_>>()?)?.into());
    }
    Ok(out)
}

fn split(p: &Project, a: &Args) -> Result<Pending> {
    let handle = a.id("cloud")?;
    let cloud = p.cloud(handle)?;
    let by = a.string("by")?;
    if a.has("selection") != (by == "selection") || a.has("cell") != (by == "grid") {
        return Err(wrong("--by selection needs --selection, --by grid needs --cell, and neither goes with another"));
    }
    let mut inputs = vec![handle];
    let count = |rows: &[u64]| ("points", CValue::Num(rows.len() as f64));
    let mut parts: Vec<(Vec<u64>, CValue)> = Vec::new();
    match by {
        "selection" => {
            let stale = "scan.cloud.stale_selection";
            let mask = p.selection(a, "selection", handle, stale, Rows::Points)?.ok_or_else(bad)?;
            inputs.push(a.id("selection")?);
            for (rows, chosen) in by_selection(&cloud.data, mask)?.into_iter().zip([true, false]) {
                let row = obj([count(&rows), ("selected", CValue::Bool(chosen))]);
                parts.push((rows, row));
            }
        }
        "scan" => {
            for (id, rows) in by_scan(&cloud.data)? {
                let row = obj([count(&rows), ("scan_id", CValue::Num(f64::from(id)))]);
                parts.push((rows, row));
            }
        }
        _ => {
            for (cell, rows) in by_grid(&cloud.data, a.num("cell")?)? {
                let row = obj([count(&rows), ("cell", sect::numbers(&cell.map(f64::from)))]);
                parts.push((rows, row));
            }
        }
    }
    if parts.is_empty() || parts.len() > MAX_PARTS {
        return Err(wrong(format!("this makes {} clouds; 1 to {MAX_PARTS} are possible", parts.len())));
    }
    let outputs =
        parts.iter().map(|(rows, _)| Ok(Element::Cloud(Box::new(cut(cloud, rows)?)))).collect::<Result<_>>()?;
    let report = obj([("clouds", CValue::Arr(parts.into_iter().map(|p| p.1).collect()))]);
    Ok(Pending { inputs, outputs, report, effect: None })
}

pub(super) fn run(p: &Project, id: &str, a: &Args) -> Result<Pending> {
    if id == "cloud.split_cloud" {
        return split(p, a);
    }
    let ids = a.ids("clouds")?;
    let mut unique = ids.clone();
    unique.sort_unstable();
    unique.dedup();
    if ids.is_empty() || unique.len() != ids.len() {
        return Err(wrong("--clouds needs at least one cloud, and each only once"));
    }
    let clouds = ids.iter().map(|&id| p.cloud(id)).collect::<Result<Vec<_>>>()?;
    if id == "cloud.group_clouds" {
        let member = |(id, c): (&Uuid, &&Cloud)| {
            obj([("digest", text(c.digest().as_str())), ("element", text(&id.to_string()))])
        };
        let members = ids.iter().zip(&clouds).map(member).collect();
        let value = obj([("members", CValue::Arr(members)), ("name", text(a.string("name")?))]);
        let outputs = vec![Record::element("cloud_group", ids[0], value.clone())?];
        return Ok(Pending { inputs: ids, outputs, report: value, effect: None });
    }
    let data: Vec<&PointCloud> = clouds.iter().map(|c| c.data.as_ref()).collect();
    let keys: Vec<[u8; 16]> = ids.iter().map(|id| *id.as_bytes()).collect();
    let merged = merge(&data, &keys)?;
    let scans: Vec<CValue> = by_scan(&merged)?
        .into_iter()
        .map(|(id, rows)| obj([("points", CValue::Num(rows.len() as f64)), ("scan_id", CValue::Num(f64::from(id)))]))
        .collect();
    // A channel survives only if every cloud has it.
    let channels = |c: &PointCloud| {
        let a = c.attributes();
        [
            ("colour", a.colour.is_some()),
            ("intensity", a.intensity.is_some()),
            ("quality", a.quality.is_some()),
            ("timestamp_ns", a.timestamp_ns.is_some()),
        ]
    };
    let normals = |c: &&&Cloud| c.sparse.is_some() || c.data.attributes().normal.is_some();
    let some_but_not_all = |n: usize| n > 0 && n < clouds.len();
    let mut dropped: Vec<&str> = (0..4)
        .filter_map(|k| {
            let has = data.iter().filter(|c| channels(c)[k].1).count();
            some_but_not_all(has).then(|| channels(data[0])[k].0)
        })
        .collect();
    if some_but_not_all(clouds.iter().filter(normals).count()) {
        dropped.push("normal");
    }
    // Points of two clouds with one scan ID can no longer be told apart.
    let mut seen = std::collections::BTreeSet::new();
    let mut shared = std::collections::BTreeSet::new();
    for c in &data {
        let own: std::collections::BTreeSet<u32> = c.attributes().scanner_id.iter().flatten().copied().collect();
        shared.extend(own.iter().copied().filter(|id| seen.contains(id)));
        seen.extend(own);
    }
    let report = obj([
        ("dropped_channels", CValue::Arr(dropped.into_iter().map(text).collect())),
        ("points", CValue::Num(merged.len() as f64)),
        ("registration_warnings", scans::registration_warnings(&clouds)),
        ("scans", CValue::Arr(scans)),
        ("shared_scan_ids", CValue::Arr(shared.into_iter().map(|id| CValue::Num(f64::from(id))).collect())),
    ]);
    let mut out = Cloud::new(merged);
    // Partial normals stay partial when every input has normals of one kind or the other.
    if clouds.iter().any(|c| c.sparse.is_some())
        && clouds.iter().all(|c| c.sparse.is_some() || c.data.attributes().normal.is_some())
    {
        let mut vectors = Vec::new();
        for c in &clouds {
            match &c.sparse {
                Some(n) => vectors.extend_from_slice(&n.vectors),
                None => vectors.extend((0..c.data.len()).map(|i| c.data.attributes().normal_at(i))),
            }
        }
        out.sparse = Some(Normals::from_vectors(&out.data, vectors)?.into());
    }
    // Registered scans of one group stay registered to each other.
    let markers = clouds.iter().map(|c| c.registration.as_ref().map(|r| &r.marker)).collect::<Option<Vec<_>>>();
    if let Some([first, rest @ ..]) = markers.as_deref() {
        if rest.iter().all(|m| m.group_id() == first.group_id() && m.report_digest() == first.report_digest()) {
            out.registration = Some(Registration {
                input_digest: fid_geo_types::digest_point_cloud(&out.data),
                source_digest: out.digest(),
                marker: (*first).clone(),
                fit: clouds.iter().find_map(|c| c.registration.as_ref()?.fit.clone()),
            });
        }
    }
    Ok(Pending { inputs: ids, outputs: vec![Element::Cloud(Box::new(out))], report, effect: None })
}
