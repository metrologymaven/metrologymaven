//! One mesh from several registered scans (spec node `SCAN.POLY.MULTI.CMD`).
use super::*;
use fid_geo_index::{Neighbour, PointIndex};
use fid_scan_cloud::mgmt::by_scan;
use fid_scan_poly::multi::reduce::{reduce, Rule, SensedScan};
use fid_scan_poly::{detect_overlap, PolyError, ScanPoint, ScanView};

pub const SPEC: Spec = Spec {
    id: "mesh.polygonize_scans",
    title: "Polygonize registered scans into one mesh",
    fields: &[
        ("scans?", "ids"),
        ("cloud?", "id"),
        ("rule?", "incidence_angle|sensor_distance|local_noise"),
        ("overlap_distance", "number"),
        ("resolution", "number"),
        ("max_gap", "number"),
        ("smoothing?", "boolean"),
        ("sharp_edges?", "boolean"),
        ("max_invalid_normal_fraction?", "number"),
        ("max_deviation?", "number"),
        ("memory_budget_bytes?", "integer"),
    ],
};

/// The overlap view of a cloud with dense or partial normals.
struct View<'a>(&'a Cloud, PointIndex<'a>, &'a Cancel);
impl ScanView for View<'_> {
    fn frame(&self) -> fid_geo_types::FrameRef {
        self.0.data.frame()
    }
    fn point_count(&self) -> u64 {
        self.0.data.len()
    }
    fn point(&self, i: u64) -> std::result::Result<ScanPoint, PolyError> {
        if i.is_multiple_of(1024) && self.2.is_cancelled() {
            return Err(PolyError::Cancelled);
        }
        let position = self.0.data.point(i).ok_or(PolyError::Inconsistent)?;
        let normal = match &self.0.sparse {
            Some(n) => *n.vectors.get(i as usize).ok_or(PolyError::Inconsistent)?,
            None => self.0.data.attributes().normal_at(i),
        };
        Ok(ScanPoint { position, normal })
    }
    fn radius(&self, x: [f64; 3], r: f64) -> std::result::Result<Vec<Neighbour>, PolyError> {
        Ok(self.1.radius(x, r)?)
    }
}

/// A scan's sensor origin: its only one, or that of the one scan ID all its points have.
fn origin(c: &PointCloud) -> Option<[f64; 3]> {
    let a = c.attributes();
    let only = a.scanner_id.as_ref().and_then(|ids| ids.first().filter(|f| ids.iter().all(|i| i == *f)));
    match (a.scan_origins.as_slice(), only) {
        ([(id, o)], only) if only.is_none_or(|k| k == id) => Some(*o),
        (all, Some(k)) => all.iter().find(|(id, _)| id == k).map(|(_, o)| *o),
        _ => None,
    }
}

pub(super) fn run(p: &Project, a: &Args) -> Result<Pending> {
    let rule = Rule::named(a.string("rule").ok())?;
    if a.has("scans") == a.has("cloud") {
        return Err(Error::with("scan.poly.invalid_parameter", "give either --scans or --cloud".into()));
    }
    let inputs = if a.has("cloud") { vec![a.id("cloud")?] } else { a.ids("scans")? };
    let mut unique = inputs.clone();
    unique.sort_unstable();
    unique.dedup();
    if unique.len() != inputs.len() || (a.has("scans") && inputs.len() < 2) {
        return Err(Error::with(
            "scan.poly.invalid_parameter",
            "--scans needs two scans or more, and each only once".into(),
        ));
    }
    let clouds = inputs.iter().map(|&id| p.cloud(id)).collect::<Result<Vec<_>>>()?;
    let first = clouds.first().ok_or_else(bad)?;
    if clouds.iter().any(|c| c.data.frame() != first.data.frame()) {
        return Err(Error::new("geo.frame.mismatch"));
    }
    let group = |c: &Cloud| c.registration.as_ref().map(|r| r.marker.group_id());
    if group(first).is_none() || clouds.iter().any(|c| group(c) != group(first)) {
        return Err(Error::new("scan.poly.not_registered"));
    }
    // The scans of a merged cloud, in the order they were merged.
    let mut parts = Vec::new();
    if a.has("cloud") {
        let mut scans = by_scan(&first.data)?;
        scans.sort_by_key(|(_, rows)| rows.first().copied());
        for (_, rows) in &scans {
            parts.push(group::cut(first, rows)?);
        }
    }
    let scans: Vec<&Cloud> = if parts.is_empty() { clouds.clone() } else { parts.iter().collect() };
    if scans.len() < 2 {
        return Err(Error::with("scan.poly.invalid_parameter", "the cloud has fewer than two scans in it".into()));
    }
    let views = scans
        .iter()
        .map(|c| Ok(View(c, PointIndex::build(c.data.buffer(), 1).map_err(|e| Error::new(e.code()))?, &p.cancel)))
        .collect::<Result<Vec<_>>>()?;
    let sensed: Vec<SensedScan> =
        views.iter().zip(&scans).map(|(view, c)| SensedScan { view, origin: origin(&c.data) }).collect();
    let refs: Vec<&dyn ScanView> = views.iter().map(|v| v as &dyn ScanView).collect();
    let overlap = detect_overlap(&refs, a.num("overlap_distance")?)?;
    let reduced = reduce(&sensed, &overlap, rule)?;

    // The kept points of every scan, one scan after another.
    let (mut points, mut normals) = (Vec::new(), Vec::new());
    for (view, kept) in views.iter().zip(&reduced.kept) {
        for &i in kept {
            let q = view.point(i)?;
            points.push(q.position);
            normals.push(q.normal);
        }
    }
    let data = PointCloud::from_points(first.data.frame(), &points).map_err(|_| bad())?;
    let normals = Normals::from_vectors(&data, normals)?;
    let mut kept = Cloud::new(data);
    kept.sparse = Some(normals.into());
    if p.cancel.is_cancelled() {
        return Err(PolyError::Cancelled.into());
    }
    let mut made = poly::reconstruct(p, &kept, a, None)?;
    let CValue::Obj(report) = &mut made.report else { return Err(bad()) };
    // That digest is of the reduced cloud, which is no element; the journal names the inputs.
    report.remove("input_digest");
    let count = |v: u64| CValue::Num(v as f64);
    let rows = reduced.contributions.iter().map(|c| obj([("kept", count(c.kept)), ("discarded", count(c.discarded))]));
    let more = [
        ("contributions", CValue::Arr(rows.collect())),
        ("grid_origin", sect::numbers(&reduced.grid_origin)),
        ("registration_warnings", registration_warnings(&clouds)),
        ("input_digests", CValue::Arr(clouds.iter().map(|c| text(c.digest().as_str())).collect())),
        ("overlap_distance", CValue::Num(reduced.d)),
        ("rule", text(rule.as_str())),
        ("unscored_cells", count(reduced.unscored_cells)),
    ];
    report.extend(more.map(|(k, v)| (k.to_string(), v)));
    poly::finish(p, inputs, &clouds, made)
}

/// What the registration of the scans warned about, each once.
pub(super) fn registration_warnings(clouds: &[&Cloud]) -> CValue {
    let fits: Vec<PairFit> =
        clouds.iter().filter_map(|c| c.registration.as_ref()).flat_map(Registration::fits).collect();
    let said = trace::warnings(fits.iter());
    CValue::Arr(said.into_iter().map(text).collect())
}
