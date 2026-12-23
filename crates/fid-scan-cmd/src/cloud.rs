use super::*;
use fid_geo_index::{Neighbour, PointIndex};
use fid_geo_ooc::{ChunkCache, ChunkManifest, ChunkStore, ChunkedIndex, Provenance};
use fid_scan_cloud::{
    process::{
        self,
        normals::{self, Orientation},
        subsample::{subsample, Method, Target},
        Filter, Neighbourhood, Queries,
    },
    reg::global,
    Bitmask, ScanInput,
};
use fid_scan_mesh::ShapeChange;

pub const SPECS: &[Spec] = &[
    Spec {
        id: "cloud.register_global",
        title: "Register all scans by simultaneous point-to-plane ICP",
        fields: &[
            ("scans", "ids"),
            ("gauge?", "fixed_scan|group_frame"),
            ("fixed_scan?", "integer"),
            ("overlap_distance?", "number"),
            ("min_overlap?", "number"),
            ("max_samples_per_edge?", "integer"),
            ("max_corr_distance?", "number"),
            ("max_iterations?", "integer"),
            ("accept_not_converged?", "boolean"),
        ],
    },
    Spec {
        id: "cloud.remove_outliers",
        title: "Remove statistical or radius outliers",
        fields: &[
            ("cloud", "id"),
            ("selection?", "id"),
            ("method", "statistical|radius"),
            ("k?", "integer"),
            ("multiplier?", "number"),
            ("radius?", "number"),
            ("min_count?", "integer"),
        ],
    },
    Spec {
        id: "cloud.subsample_grid",
        title: "Keep one representative per spatial cell",
        fields: &[("cloud", "id"), ("selection?", "id"), ("spacing", "number")],
    },
    Spec {
        id: "cloud.subsample_count",
        title: "Select a spatially distributed point count",
        fields: &[("cloud", "id"), ("selection?", "id"), ("target", "integer")],
    },
    Spec {
        id: "cloud.subsample_random",
        title: "Sample points by seeded counter keys",
        fields: &[
            ("cloud", "id"),
            ("selection?", "id"),
            ("seed", "integer"),
            ("target?", "integer"),
            ("fraction?", "number"),
        ],
    },
    Spec {
        id: "cloud.subsample_curvature",
        title: "Sample by local surface variation",
        fields: &[
            ("cloud", "id"),
            ("selection?", "id"),
            ("min_spacing", "number"),
            ("max_spacing", "number"),
            ("k?", "integer"),
        ],
    },
    Spec {
        id: "cloud.estimate_normals",
        title: "Estimate local normals with a validity mask",
        fields: &[
            ("cloud", "id"),
            ("selection?", "id"),
            ("k?", "integer"),
            ("radius?", "number"),
            ("rank_threshold?", "number"),
        ],
    },
    Spec {
        id: "cloud.orient_normals",
        title: "Orient valid normals by sensor or neighbourhood tree",
        fields: &[
            ("cloud", "id"),
            ("mode?", "sensor_origin|propagate"),
            ("origin?", "numbers"),
            ("outward?", "boolean"),
            ("axis?", "x|y|z"),
            ("k?", "integer"),
            ("nominal?", "id"),
            ("alignment?", "alignment|active"),
        ],
    },
];
/// Queries that fail once the command is to stop.
pub(super) struct Asking<'a>(pub &'a dyn Queries, pub &'a Cancel);
impl Asking<'_> {
    fn poll(&self) -> process::Result<()> {
        if self.1.is_cancelled() {
            return Err(process::Error::Cancelled);
        }
        Ok(())
    }
}
impl Queries for Asking<'_> {
    fn knn(&self, q: [f64; 3], k: usize) -> process::Result<Vec<Neighbour>> {
        self.poll()?;
        self.0.knn(q, k)
    }
    fn radius(&self, q: [f64; 3], r: f64) -> process::Result<Vec<Neighbour>> {
        self.poll()?;
        self.0.radius(q, r)
    }
}
impl From<process::Error> for Error {
    fn from(e: process::Error) -> Self {
        Self::new(e.code())
    }
}
pub(super) struct Index<'a, S: ChunkStore>(
    pub(super) ChunkedIndex<'a, S>,
    pub(super) &'a S,
    pub(super) &'a ChunkCache,
    pub(super) Option<&'a Normals>,
);
impl<S: ChunkStore> Queries for Index<'_, S> {
    fn knn(&self, p: [f64; 3], k: usize) -> process::Result<Vec<Neighbour>> {
        self.0.knn(p, k).map_err(|_| process::Error::Query)
    }
    fn radius(&self, p: [f64; 3], r: f64) -> process::Result<Vec<Neighbour>> {
        self.0.radius(p, r).map_err(|_| process::Error::Query)
    }
}
impl Project {
    /// Run the same MCP request with a verified chunk index for this input version.
    pub fn invoke_chunked<S: ChunkStore>(
        &mut self,
        tool: &str,
        raw: &[u8],
        m: &ChunkManifest,
        store: &S,
        cache: &ChunkCache,
    ) -> Result<CValue> {
        let spec = specs().find(|s| s.id.replace('.', "_") == tool).ok_or_else(bad)?;
        let params = fid_canon::parse_with_limits(raw, 65536, 6).map_err(|_| bad())?;
        let a = Args::new(spec, &params)?;
        let cmp = spec.id.starts_with("compare.");
        let cloud = self.cloud(a.id(if cmp && !a.has("cloud") { "actual" } else { "cloud" })?)?;
        if fid_geo_types::digest_point_cloud(&cloud.data) != m.original_digest {
            return Err(Error::new("integrity_failed"));
        }
        if cmp {
            use fid_geo_ooc::{ChunkStream, StreamConfig, StreamOrder};
            let mut src = ChunkStream::new(
                m,
                store,
                cache,
                None,
                StreamConfig::new(StreamOrder::Original),
                Provenance::Untrusted,
            )
            .map_err(|e| Error::new(e.code()))?;
            let pending = self.compute(spec, &a, Some(&mut src))?;
            return self.publish(spec, params, pending);
        }
        if spec.id != poly::SPEC.id && !SPECS.iter().any(|s| s.id == spec.id) {
            let pending = self.compute(spec, &a, None)?;
            return self.publish(spec, params, pending);
        }
        let mut index = ChunkedIndex::new(m, store, cache, Default::default(), Provenance::Untrusted)
            .map_err(|e| Error::new(e.code()))?;
        index.verify().map_err(|e| Error::new(e.code()))?;
        let index = Index(index, store, cache, cloud.sparse.as_deref());
        let pending = if spec.id == poly::SPEC.id {
            poly::run(self, &a, Some((&index, &index)))?
        } else {
            run(self, spec.id, &a, Some(&index))?
        };
        self.publish(spec, params, pending)
    }
}

fn register(p: &Project, a: &Args) -> Result<Pending> {
    let ids = a.ids("scans")?;
    let mut opts = global::Params::default();
    opts.gauge = if a.string("gauge") == Ok("group_frame") {
        if a.has("fixed_scan") {
            return Err(wrong("--fixed-scan does not go with --gauge group_frame"));
        }
        global::Gauge::GroupFrame
    } else {
        global::Gauge::Fixed(a.size("fixed_scan").unwrap_or(0))
    };
    opts.overlap_distance = a.num("overlap_distance").unwrap_or(opts.overlap_distance);
    opts.max_corr_distance = a.num("max_corr_distance").unwrap_or(opts.max_corr_distance);
    opts.min_overlap = a.num("min_overlap").unwrap_or(opts.min_overlap);
    opts.max_samples_per_edge = a.int("max_samples_per_edge").unwrap_or(opts.max_samples_per_edge);
    opts.stop.max_iterations = a.int("max_iterations").unwrap_or(opts.stop.max_iterations);
    opts.accept_not_converged = a.flag("accept_not_converged");
    let clouds = ids.iter().map(|id| p.cloud(*id)).collect::<Result<Vec<_>>>()?;
    let masks = clouds
        .iter()
        .map(|c| match &c.sparse {
            Some(n) => Ok(n.valid.clone()),
            None => Bitmask::filled(c.data.len(), true).map_err(|e| Error::new(e.code())),
        })
        .collect::<Result<Vec<_>>>()?;
    let scans = clouds.iter().zip(&masks).map(|(c, valid)| ScanInput { cloud: &c.data, valid }).collect::<Vec<_>>();
    let channels = clouds.iter().map(|c| c.sparse.as_deref()).collect::<Vec<_>>();
    let result = global::register_partial(&scans, &channels, &opts, &|| p.cancel.is_cancelled())
        .map_err(|e| Error::with(e.code(), format!("{e:?}")))?;
    let report = fid_canon::parse_with_limits(result.report.canonical_json(), 64 << 20, 16).map_err(|_| bad())?;
    let mut outputs = Vec::with_capacity(clouds.len());
    for (source, version) in clouds.iter().zip(result.versions) {
        outputs.push(registered(source, version, None)?);
    }
    Ok(Pending {
        inputs: ids,
        outputs,
        report: obj([
            ("group_id", text(&result.report.group_id_string())),
            ("fit", fit(&result.report)),
            ("registration", report),
            ("gauge", text(a.string("gauge").unwrap_or("fixed_scan"))),
        ]),
        effect: None,
    })
}
/// How well the scans fit, for people. The registration itself has its numbers as bit patterns, so that
/// its digest does not depend on how a number is written.
pub(super) fn fit(r: &fid_scan_cloud::RegistrationReport) -> CValue {
    let index = |i: u32| CValue::Num(f64::from(i));
    let scans = r.scans().iter().map(|s| {
        obj([
            ("scan", index(s.scan())),
            ("origin_moved", CValue::Num(s.translation_m())),
            ("turned", CValue::Num(s.rotation_rad())),
        ])
    });
    let pairs = r.pairs().iter().map(|p| {
        let left = p.residuals();
        obj([
            ("scan", index(p.a())),
            ("against", index(p.b())),
            ("overlap", CValue::Num(p.overlap())),
            ("rms", CValue::Num(left.rms_m)),
            ("max", CValue::Num(left.max_m)),
        ])
    });
    obj([
        ("rms", CValue::Num(r.global_rms_m())),
        ("status", text(r.status().as_str())),
        ("scans", CValue::Arr(scans.collect())),
        ("pairs", CValue::Arr(pairs.collect())),
    ])
}
/// Most points of a patch that vote.
const VOTERS: usize = 2000;
/// How near the nominal a voter lies, in spacings of the points, how well its normal agrees with that of the
/// nominal or the opposite one, and how many it takes [unverified: choices of this program].
const VOTER_NEAR: f64 = 3.;
const VOTER_ALONG: f64 = 0.7;
const VOTERS_LEAST: usize = 8;
/// The share against the guessed side from which a patch is turned, and up to which it stays.
const TURN: f64 = 0.8;
const STAY: f64 = 0.2;

/// Lets the nominal choose the side of whole patches whose side was guessed. Single points are never turned, and
/// a patch that is not near the nominal, as a table is, stays as it was guessed. The sides stay guessed.
fn vote(p: &Project, a: &Args, c: &PointCloud, guessed: Normals, patches: &[Option<u32>]) -> Result<(Normals, CValue)> {
    let place = match a.alignment()?.map(|id| p.elements.get(&id)) {
        None => fid_geo_frame::Rigid::IDENTITY,
        Some(Some(Element::Alignment { from, pose, .. })) if *from == c.frame() => *pose,
        Some(_) => return Err(Error::new("geo.frame.mismatch")),
    };
    let nominal = a.id("nominal")?;
    if a.alignment()?.is_none() && p.frame_of(nominal)? != c.frame() {
        return Err(Error::new("geo.frame.mismatch"));
    }
    let place = fid_geo_frame::Transform::Rigid(place);
    let mut members: BTreeMap<u32, Vec<usize>> = BTreeMap::new();
    for (i, patch) in patches.iter().enumerate() {
        if let Some(patch) = patch {
            members.entry(*patch).or_default().push(i);
        }
    }
    let index = PointIndex::build(c.buffer(), 1).map_err(|e| Error::new(e.code()))?;
    let mut apart = Vec::new();
    for i in (0..c.len()).step_by(usize::try_from(c.len()).unwrap_or(usize::MAX).div_ceil(200).max(1)) {
        let near = index.knn(c.point(i).ok_or_else(bad)?, 2).map_err(|e| Error::new(e.code()))?;
        apart.extend(near.iter().find(|h| h.index != i).map(|h| h.dist2));
    }
    apart.sort_by(f64::total_cmp);
    let spacing = fid_num::f::sqrt(apart.get(apart.len() / 2).copied().unwrap_or(0.)).map_err(|_| bad())?;
    let reach = VOTER_NEAR * spacing;
    let mut vectors = guessed.vectors;
    let [mut turned, mut unsure, mut away] = [0u64; 3];
    if reach > 0. {
        compare::run_target(p, nominal, None, false, compare::MIN_NORMALS, |surface| {
            for rows in members.values() {
                if p.cancel.is_cancelled() {
                    return Err(Error::new("scan.cloud.cancelled"));
                }
                let (mut with, mut against) = (0usize, 0usize);
                for &i in rows.iter().step_by(rows.len().div_ceil(VOTERS)) {
                    let (Some(at), Some(Some(n))) = (c.point(i as u64), vectors.get(i)) else { continue };
                    let at = place.apply_point(&at).map_err(|_| bad())?;
                    let n = place.apply_dir(n).map_err(|_| bad())?;
                    let near = fid_scan_cmp::dev::place::nearest(at, surface, reach);
                    let near = near.map_err(|e| Error::with(e.code(), e.to_string()))?;
                    let Some(m) = near.and_then(|f| f.normal) else { continue };
                    let along = n[0] * m[0] + n[1] * m[1] + n[2] * m[2];
                    with += usize::from(along >= VOTER_ALONG);
                    against += usize::from(along <= 0. - VOTER_ALONG);
                }
                let share = against as f64 / (with + against).max(1) as f64;
                if with + against < VOTERS_LEAST {
                    away += 1;
                } else if share >= TURN {
                    turned += 1;
                    for &i in rows {
                        if let Some(Some(n)) = vectors.get_mut(i) {
                            *n = n.map(|x| 0. - x);
                        }
                    }
                } else if share > STAY {
                    unsure += 1;
                }
            }
            Ok(())
        })?;
    }
    let (flipped, components) = (guessed.flipped, guessed.components);
    let normals = Normals { flipped, components, ..Normals::from_vectors(c, vectors)? };
    let words = "the nominal chose the side of these patches; the sides stay guessed";
    let report = obj([
        ("turned", count(turned)),
        ("side_not_known", count(unsure)),
        ("not_near_the_nominal", count(away)),
        ("note", text(words)),
    ]);
    Ok((normals, report))
}
/// The new version of `source` with its partial normals turned along.
pub(super) fn registered(
    source: &Cloud,
    version: fid_scan_cloud::NewCloudVersion,
    fit: Option<PairFit>,
) -> Result<Element> {
    let (data, input_digest, marker) = version.into_parts();
    let mut cloud = Cloud::new(data);
    if let Some(n) = &source.sparse {
        let transform = fid_geo_frame::Transform::Rigid(marker.pose());
        let transformed = n
            .vectors
            .iter()
            .map(|v| v.as_ref().map(|n| transform.apply_dir(n).map_err(|_| bad())).transpose())
            .collect::<Result<Vec<_>>>()?;
        cloud.sparse = Some(Normals::from_vectors(&cloud.data, transformed)?.into());
    }
    cloud.registration = Some(Registration { input_digest, source_digest: source.digest(), marker, fit });
    Ok(Element::Cloud(Box::new(cloud)))
}
fn count(v: u64) -> CValue {
    CValue::Num(v as f64)
}
/// The largest distance of a point of `all` that is not among the ascending indices `kept` from the
/// nearest one of `left`, the kept points.
fn removed_distance(p: &Project, all: &PointCloud, kept: &[u64], left: &PointCloud) -> Result<f64> {
    if left.is_empty() || left.len() == all.len() {
        return Ok(0.);
    }
    let index = PointIndex::build(left.buffer(), 1).map_err(|e| Error::new(e.code()))?;
    let mut most = 0.;
    let mut kept = kept.iter().copied().peekable();
    for i in 0..all.len() {
        if kept.next_if_eq(&i).is_some() {
            continue;
        }
        if i.is_multiple_of(4096) && p.cancel.is_cancelled() {
            return Err(Error::new("scan.cloud.cancelled"));
        }
        let q = all.point(i).ok_or_else(bad)?;
        for near in index.knn(q, 1).map_err(|e| Error::new(e.code()))? {
            most = if near.dist2 > most { near.dist2 } else { most };
        }
    }
    fid_num::f::sqrt(most).map_err(|_| bad())
}
pub(super) fn run(p: &Project, id: &str, a: &Args, q: Option<&dyn Queries>) -> Result<Pending> {
    if id == "cloud.register_global" {
        return register(p, a);
    }
    let handle = a.id("cloud")?;
    let cloud = p.cloud(handle)?;
    let c = &cloud.data;
    let mask = p.selection(a, "selection", handle, "scan.cloud.stale_selection", Rows::Points)?;
    let index;
    let q = if let Some(q) = q {
        q
    } else {
        index = PointIndex::build(c.buffer(), 1).map_err(|e| Error::new(e.code()))?;
        &index
    };
    let q: &dyn Queries = &Asking(q, &p.cancel);
    let mut inputs = a.inputs(handle)?;
    if matches!(id, "cloud.estimate_normals" | "cloud.orient_normals") {
        let mut voted = None;
        let n = if id == "cloud.estimate_normals" {
            let hood = match (a.has("k"), a.has("radius")) {
                (true, false) => Neighbourhood::K(a.size("k")?),
                (false, true) => Neighbourhood::Radius(a.num("radius")?),
                _ => return Err(wrong("give either --k or --radius")),
            };
            normals::estimate_into(c, q, hood, a.num("rank_threshold").unwrap_or(1e-6), mask, cloud.sparse.as_deref())?
        } else {
            let mode = if a.string("mode") == Ok("propagate") {
                Orientation::Propagate {
                    axis: match a.string("axis").unwrap_or("z") {
                        "x" => 0,
                        "y" => 1,
                        _ => 2,
                    },
                    k: a.size("k").unwrap_or(12),
                }
            } else {
                Orientation::Sensor {
                    origin: if a.has("origin") {
                        Some(a.numbers("origin")?.try_into().map_err(|_| wrong("--origin needs three numbers"))?)
                    } else {
                        None
                    },
                    outward: a.flag("outward"),
                }
            };
            let raw;
            let original = if let Some(n) = cloud.sparse.as_deref() {
                n
            } else {
                raw = Normals::from_cloud(c)?;
                &raw
            };
            if a.has("nominal") {
                if !matches!(mode, Orientation::Propagate { .. }) {
                    return Err(wrong("--nominal goes with --mode propagate only; a scanner position needs none"));
                }
                let (guessed, patches) = normals::orient_patches(c, q, original, mode)?;
                inputs.push(a.id("nominal")?);
                inputs.extend(a.alignment()?);
                let (n, vote) = vote(p, a, c, guessed, &patches)?;
                voted = Some(vote);
                n
            } else if a.has("alignment") {
                return Err(wrong("--alignment goes with --nominal only"));
            } else {
                normals::orient(c, q, original, mode)?
            }
        };
        let mut report = obj([
            ("valid", count(n.valid_count)),
            ("invalid", count(n.invalid_count)),
            ("flipped", count(n.flipped)),
            ("components", count(n.components)),
        ]);
        if let (Some(vote), CValue::Obj(o)) = (voted, &mut report) {
            o.insert("nominal_vote".into(), vote);
        }
        let out = if n.invalid_count == 0 {
            Cloud::new(n.dense(c)?)
        } else {
            Cloud { data: c.clone(), sparse: Some(n.into()), registration: None }
        };
        return Ok(Pending { inputs, outputs: vec![Element::Cloud(Box::new(out))], report, effect: None });
    }
    let filtered = if id == "cloud.remove_outliers" {
        let f = match a.string("method")? {
            "statistical" if !a.has("radius") && !a.has("min_count") => {
                Filter::Statistical { k: a.size("k")?, multiplier: a.num("multiplier")? }
            }
            "radius" if !a.has("k") && !a.has("multiplier") => {
                Filter::Radius { radius: a.num("radius")?, min_count: a.size("min_count")? }
            }
            _ => {
                return Err(wrong(
                    "--method statistical goes with --k and --multiplier, radius with --radius and --min-count",
                ))
            }
        };
        process::remove_outliers(c, q, f, mask)?
    } else {
        let method = match id {
            "cloud.subsample_grid" => Method::Grid { spacing: a.num("spacing")? },
            "cloud.subsample_count" => Method::Count { target: a.int("target")? },
            "cloud.subsample_random" => Method::Random {
                seed: a.int("seed")?,
                target: match (a.has("target"), a.has("fraction")) {
                    (true, false) => Target::Count(a.int("target")?),
                    (false, true) => Target::Fraction(a.num("fraction")?),
                    _ => return Err(wrong("give either --target or --fraction")),
                },
            },
            "cloud.subsample_curvature" => Method::Curvature {
                min_spacing: a.num("min_spacing")?,
                max_spacing: a.num("max_spacing")?,
                k: a.size("k").unwrap_or(16),
            },
            _ => return Err(bad()),
        };
        subsample(c, q, method, mask)?
    };
    let report = obj([
        ("input_points", count(filtered.input_points)),
        ("output_points", count(filtered.output_points)),
        ("removed", count(filtered.removed)),
    ]);
    let mut out = Cloud::new(filtered.cloud);
    let effect = Some(Effect {
        change: ShapeChange { removed_points: filtered.removed, ..Default::default() },
        removed_distance: removed_distance(p, c, &filtered.indices, &out.data)?,
        shifts: [].into(),
    });
    if let Some(n) = &cloud.sparse {
        let vectors = filtered
            .indices
            .iter()
            .map(|&i| n.vectors.get(i as usize).copied().ok_or_else(bad))
            .collect::<Result<Vec<_>>>()?;
        out.sparse = Some(Normals::from_vectors(&out.data, vectors)?.into());
    }
    Ok(Pending { inputs, outputs: vec![Element::Cloud(Box::new(out))], report, effect })
}
