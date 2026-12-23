//! Results of scan commands as bytes, which a host keeps in the project when a command makes them, so that nothing has
//! to be computed again to read them. A comparison of a large scan takes a minute, and every later command on it
//! needed it once more; and a later version of a method would give other numbers than those that were read and
//! reported.
//!
//! The host records the digest of these bytes in the journal, which covers what the digest of an element does not:
//! what was done to the shape of a mesh, how a registration placed a cloud, the whole answer. [`Project::adopt`] makes
//! the elements again and refuses them unless their digests, calculated anew, are the recorded ones too.
//!
//! Kept are deviation and thickness fields, meshes, clouds, selections and the small records such as extremes,
//! labels and the results of comparison points. Sections and slices are not: they are computed again.
use super::*;
use fid_geo_dist::Unanswered;
use fid_geo_types::{ElementKind, FrameRef, PointCloud};
use fid_scan_cloud::{process::normals::Normals, RegisteredMarker};
use fid_scan_cmp::{DevStatus, DeviationField, FieldProvenance, Method};
use fid_scan_mesh::{op::bytes::*, MeshOpOutput};
use fid_scan_thk::{Definition, ThicknessField, ThicknessProvenance};

/// The first bytes of a kept result; another layout gets another name.
const LAYOUT: &[u8] = b"fid.scan.kept@1\n";
/// The names that a thickness field records as constants.
const NAMES: [&str; 10] = [
    "max_thickness_m",
    "epsilon_m",
    "tolerance_m",
    "max_angle_rad",
    "corridor_m",
    "source",
    "nominal",
    "selection",
    "opposite_faces",
    "alignment",
];
fn name(s: &str) -> Option<&'static str> {
    NAMES.into_iter().find(|n| *n == s)
}
fn number(x: f64) -> CValue {
    // The bits, because a decimal number could lose something.
    text(&format!("{:016x}", x.to_bits()))
}
fn digest_text(d: &Digest) -> CValue {
    text(d.as_str())
}

/// Reads the members of a header.
struct Head<'a>(&'a BTreeMap<String, CValue>);
impl Head<'_> {
    fn text(&self, k: &str) -> Option<&str> {
        if let Some(CValue::Str(s)) = self.0.get(k) {
            Some(s)
        } else {
            None
        }
    }
    fn number(&self, k: &str) -> Option<f64> {
        u64::from_str_radix(self.text(k)?, 16).ok().map(f64::from_bits)
    }
    fn digest(&self, k: &str) -> Option<Digest> {
        Digest::parse(self.text(k)?).ok()
    }
    fn some_digest(&self, k: &str) -> Option<Option<Digest>> {
        match self.0.get(k)? {
            CValue::Null => Some(None),
            _ => self.digest(k).map(Some),
        }
    }
    fn rows(&self, k: &str) -> Option<&[CValue]> {
        if let Some(CValue::Arr(rows)) = self.0.get(k) {
            Some(rows)
        } else {
            None
        }
    }
}
fn strings<const N: usize>(row: &CValue) -> Option<[&str; N]> {
    let CValue::Arr(row) = row else { return None };
    let all: Option<Vec<&str>> =
        row.iter().map(|v| if let CValue::Str(s) = v { Some(s.as_str()) } else { None }).collect();
    all?.try_into().ok()
}

fn put_flags(out: &mut Vec<u8>, flags: &[bool]) {
    put_number(out, flags.len() as u64);
    out.extend(flags.iter().map(|f| u8::from(*f)));
}
fn read_flags(r: &mut Reader<'_>) -> Option<Vec<bool>> {
    r.bytes()?
        .iter()
        .map(|b| match b {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        })
        .collect()
}
fn flag(r: &mut Reader<'_>) -> Option<bool> {
    match r.take(1)? {
        [0] => Some(false),
        [1] => Some(true),
        _ => None,
    }
}
/// The statuses and values of a field, one of each for every point.
fn put_columns(out: &mut Vec<u8>, status: &[DevStatus], values: &[f64]) {
    put_number(out, status.len() as u64);
    out.extend(status.iter().map(|s| s.byte()));
    out.extend(values.iter().flat_map(|v| v.to_bits().to_le_bytes()));
}
fn read_columns<'a>(r: &mut Reader<'a>) -> Option<(&'a [u8], Vec<f64>)> {
    let status = r.bytes()?;
    let (values, _) = r.take(status.len().checked_mul(8)?)?.as_chunks::<8>();
    Some((status, values.iter().map(|v| f64::from_bits(u64::from_le_bytes(*v))).collect()))
}

fn put_field(out: &mut Vec<u8>, f: &DeviationField) -> CValue {
    put_columns(out, f.statuses(), f.values());
    put_number(out, f.not_judged().len() as u64);
    for (i, why) in f.not_judged() {
        put_number(out, *i);
        put_bytes(out, why.code().as_bytes());
    }
    put_number(out, f.at_loose_edges().len() as u64);
    for (i, off) in f.at_loose_edges() {
        put_number(out, *i);
        put_real(out, *off);
    }
    let p = f.provenance();
    // The rule stands only in the written provenance.
    let rule = ["winding_normal", "reference_normal"].into_iter().find(|rule| {
        let written = format!(r#""sign_rule":"{rule}""#);
        f.provenance_json().windows(written.len()).any(|w| w == written.as_bytes())
    });
    let some = |d: &Option<Digest>| d.as_ref().map_or(CValue::Null, digest_text);
    obj([
        ("kind", text("deviation")),
        ("rule", rule.map_or(CValue::Null, text)),
        ("method", text(p.method.as_str())),
        ("max_distance", number(p.max_distance_m)),
        ("max_angle", number(p.max_angle_rad)),
        ("alignment_id", text(&p.alignment_id)),
        ("alignment_digest", digest_text(&p.alignment_digest)),
        ("actual_digest", digest_text(&p.actual_digest)),
        ("nominal_digest", digest_text(&p.nominal_digest)),
        ("nominal_kind", text(p.nominal_kind.as_str())),
        ("actual_selection", some(&p.actual_selection)),
        ("nominal_selection", some(&p.nominal_selection)),
        ("algorithm", text(&p.algorithm_id.to_string())),
        ("kernel_version", text(&p.kernel_version)),
    ])
}
fn read_field(h: &Head<'_>, r: &mut Reader<'_>, recorded: Digest) -> Option<DeviationField> {
    let provenance = FieldProvenance {
        method: Method::ALL.into_iter().find(|m| Some(m.as_str()) == h.text("method"))?,
        max_distance_m: h.number("max_distance")?,
        max_angle_rad: h.number("max_angle")?,
        alignment_id: h.text("alignment_id")?.to_owned(),
        alignment_digest: h.digest("alignment_digest")?,
        actual_digest: h.digest("actual_digest")?,
        nominal_digest: h.digest("nominal_digest")?,
        nominal_kind: ElementKind::ALL.into_iter().find(|k| Some(k.as_str()) == h.text("nominal_kind"))?,
        actual_selection: h.some_digest("actual_selection")?,
        nominal_selection: h.some_digest("nominal_selection")?,
        algorithm_id: fid_kci::AlgorithmId::parse(h.text("algorithm")?).ok()?,
        kernel_version: h.text("kernel_version")?.to_owned(),
    };
    let (status, values) = read_columns(r)?;
    let mut lost = Vec::new();
    for _ in 0..r.number()? {
        let (i, code) = (r.number()?, r.bytes()?);
        let all = [Unanswered::Search, Unanswered::Narrow, Unanswered::EdgeOffFace];
        lost.push((i, all.into_iter().find(|w| w.code().as_bytes() == code)?));
    }
    let mut loose = Vec::new();
    for _ in 0..r.number()? {
        loose.push((r.number()?, r.real()?));
    }
    DeviationField::recorded(provenance, h.text("rule"), (status, values), (lost, loose), recorded)
}

fn thickness_head(f: &ThicknessField) -> Option<CValue> {
    let p = f.provenance();
    let known = p.params.iter().map(|(k, _)| k).chain(p.sources.iter().map(|(role, ..)| role));
    if known.into_iter().any(|k| name(k).is_none()) {
        return None;
    }
    let row = |all: &[&str]| CValue::Arr(all.iter().map(|s| text(s)).collect());
    Some(obj([
        ("kind", text("thickness")),
        ("definition", text(p.definition.id())),
        ("params", CValue::Arr(p.params.iter().map(|(k, v)| row(&[k, v])).collect())),
        ("sources", CValue::Arr(p.sources.iter().map(|(role, id, d)| row(&[role, id, d.as_str()])).collect())),
        ("alignment", p.alignment.as_ref().map_or(CValue::Null, |(id, d)| row(&[id, d.as_str()]))),
    ]))
}
fn read_thickness(h: &Head<'_>, r: &mut Reader<'_>, recorded: Digest) -> Option<ThicknessField> {
    let params = h.rows("params")?.iter().map(|r| {
        let [k, v] = strings(r)?;
        Some((name(k)?, v.to_owned()))
    });
    let sources = h.rows("sources")?.iter().map(|r| {
        let [role, id, d] = strings(r)?;
        Some((name(role)?, id.to_owned(), Digest::parse(d).ok()?))
    });
    let alignment = match h.0.get("alignment")? {
        CValue::Null => None,
        row => {
            let [id, d] = strings(row)?;
            Some((id.to_owned(), Digest::parse(d).ok()?))
        }
    };
    let all = [Definition::Ray, Definition::Sphere, Definition::Material];
    let provenance = ThicknessProvenance {
        definition: all.into_iter().find(|d| Some(d.id()) == h.text("definition"))?,
        params: params.collect::<Option<_>>()?,
        sources: sources.collect::<Option<_>>()?,
        alignment,
    };
    let (status, values) = read_columns(r)?;
    ThicknessField::recorded(provenance, status, values, read_flags(r)?, recorded)
}

fn put_registration(out: &mut Vec<u8>, g: &Registration) {
    out.extend(g.input_digest.0);
    out.extend(g.source_digest.to_bytes());
    put_bytes(out, &g.marker.to_bytes());
    out.push(u8::from(g.fit.is_some()));
    if let Some(f) = &g.fit {
        put_number(out, f.warnings.len() as u64);
        f.warnings.iter().for_each(|w| put_bytes(out, w.as_bytes()));
        for x in [f.condition_number, f.pose_uncertainty_at_least] {
            out.push(u8::from(x.is_some()));
            put_real(out, x.unwrap_or(0.));
        }
        out.push(u8::from(f.weakness.is_some()));
        put_bytes(out, f.weakness.as_deref().unwrap_or_default().as_bytes());
    }
}
fn read_registration(r: &mut Reader<'_>) -> Option<Registration> {
    let input_digest = fid_geo_types::digest::ElementDigest(r.take(32)?.try_into().ok()?);
    let source_digest = r.digest()?;
    let marker = RegisteredMarker::of_bytes(r.bytes()?)?;
    let fit = if flag(r)? {
        let mut warnings = Vec::new();
        for _ in 0..r.number()? {
            warnings.push(std::str::from_utf8(r.bytes()?).ok()?.to_owned());
        }
        let mut some = || -> Option<Option<f64>> {
            let told = flag(r)?;
            r.real().map(|x| told.then_some(x))
        };
        let (condition_number, pose_uncertainty_at_least) = (some()?, some()?);
        let told = flag(r)?;
        let words = std::str::from_utf8(r.bytes()?).ok()?;
        let weakness = told.then(|| words.to_owned());
        Some(PairFit { warnings, condition_number, pose_uncertainty_at_least, weakness })
    } else {
        None
    };
    Some(Registration { input_digest, source_digest, marker, fit })
}

fn put_cloud(out: &mut Vec<u8>, c: &Cloud) {
    out.extend(c.data.frame().to_bytes());
    put_points(out, c.data.buffer(), c.data.attributes());
    out.push(u8::from(c.sparse.is_some()));
    if let Some(n) = &c.sparse {
        out.extend(n.input_digest.to_bytes());
        put_number(out, n.flipped);
        put_number(out, n.components);
        for v in &n.vectors {
            out.push(u8::from(v.is_some()));
            v.iter().flatten().for_each(|x| put_real(out, *x));
        }
    }
    out.push(u8::from(c.registration.is_some()));
    c.registration.iter().for_each(|g| put_registration(out, g));
}
fn read_cloud(r: &mut Reader<'_>) -> Option<Cloud> {
    let frame = FrameRef::from_bytes(r.take(16)?.try_into().ok()?);
    let (points, more) = read_points(r)?;
    let mut cloud = Cloud::new(PointCloud::new(frame, points, more).ok()?);
    if flag(r)? {
        let (input_digest, flipped, components) = (r.digest()?, r.number()?, r.number()?);
        let mut vectors = Vec::new();
        for _ in 0..cloud.data.len() {
            vectors.push(if flag(r)? { Some([r.real()?, r.real()?, r.real()?]) } else { None });
        }
        let normals = Normals::from_vectors(&cloud.data, vectors).ok()?;
        cloud.sparse = Some(Normals { input_digest, flipped, components, ..normals }.into());
    }
    cloud.registration = if flag(r)? { Some(read_registration(r)?) } else { None };
    Some(cloud)
}

/// The kinds of records that commands make.
const RECORDS: [&str; 7] =
    ["cloud_group", "extremes", "edge_comparison", "thickness_stats", "label", "slice_fit", point::POINT_RESULT];

/// Writes the data of an element; its description, or `None` for one of a kind that is not kept.
fn put(out: &mut Vec<u8>, element: &Element) -> Option<CValue> {
    let kind = |k: &str| obj([("kind", text(k))]);
    let owned = |mut head: CValue, by: &Uuid| {
        if let CValue::Obj(o) = &mut head {
            o.insert("of".into(), text(&by.to_string()));
        }
        head
    };
    Some(match element {
        Element::Field { actual, field } => owned(put_field(out, field), actual),
        Element::Thickness { source, field } => {
            put_columns(out, field.statuses(), field.values());
            put_flags(out, field.edge_limited());
            owned(thickness_head(field)?, source)
        }
        Element::DerivedMesh(m) => {
            out.extend(m.to_bytes()?);
            obj([("kind", text("derived_mesh")), ("state", digest_text(&m.state_digest()))])
        }
        Element::Mesh(m) => {
            put_mesh(out, m);
            kind("mesh")
        }
        Element::Cloud(c) => {
            put_cloud(out, c);
            kind("cloud")
        }
        Element::Region(g) => {
            put_flags(out, &g.triangles);
            put_flags(out, &g.vertices);
            owned(obj([("kind", text("region")), ("digest", digest_text(&g.digest))]), &g.target)
        }
        Element::Record(v) => {
            RECORDS.into_iter().find(|k| *k == v.kind)?;
            put_bytes(out, &to_canonical_bytes(&v.value).ok()?);
            owned(obj([("kind", text("record")), ("record", text(v.kind))]), &v.source)
        }
        _ => return None,
    })
}
fn read(h: &Head<'_>, r: &mut Reader<'_>, recorded: Digest) -> Option<Element> {
    let of = || Uuid::parse(h.text("of")?).ok();
    let element = match h.text("kind")? {
        "deviation" => Element::Field { actual: of()?, field: Box::new(read_field(h, r, recorded)?) },
        "thickness" => Element::Thickness { source: of()?, field: Box::new(read_thickness(h, r, recorded)?) },
        "derived_mesh" => Element::DerivedMesh(Box::new(MeshOpOutput::read_back(r, h.digest("state")?)?)),
        "mesh" => Element::Mesh(Box::new(read_mesh(r)?)),
        "cloud" => Element::Cloud(Box::new(read_cloud(r)?)),
        "region" => {
            let (triangles, vertices) = (read_flags(r)?, read_flags(r)?);
            Element::Region(Box::new(Region { target: of()?, digest: h.digest("digest")?, triangles, vertices }))
        }
        "record" => {
            let kind = RECORDS.into_iter().find(|k| Some(*k) == h.text("record"))?;
            let value = r.bytes()?;
            Record::element(kind, of()?, fid_canon::parse_with_limits(value, value.len(), 32).ok()?).ok()?
        }
        _ => return None,
    };
    (element.digest() == recorded).then_some(element)
}

/// What a kept result was made from: every element with the digest that it had then. `None` for other bytes.
pub fn kept_inputs(bytes: &[u8]) -> Option<Vec<(Uuid, String)>> {
    let head = Reader(bytes.strip_prefix(LAYOUT)?).bytes()?;
    let CValue::Obj(head) = fid_canon::parse_with_limits(head, head.len(), 40).ok()? else { return None };
    let Some(CValue::Arr(rows)) = head.get("inputs") else { return Some(Vec::new()) };
    rows.iter().map(|row| strings(row).and_then(|[id, d]| Some((Uuid::parse(id).ok()?, d.to_owned())))).collect()
}

impl Project {
    /// The `made` elements with `result`, the answer that they came with, as bytes to keep. `None` when one of them is
    /// of a kind that is not kept.
    pub fn keep(&self, result: &CValue, made: &[Uuid]) -> Option<Vec<u8>> {
        let mut data = Vec::new();
        let mut heads = Vec::new();
        for id in made {
            let mut head = put(&mut data, self.elements.get(id)?)?;
            let effect = self.effects.get(id);
            if let CValue::Obj(o) = &mut head {
                o.insert("changed".into(), CValue::Bool(effect.is_some()));
            }
            if let Some(e) = effect {
                put_change(&mut data, &e.change);
                put_real(&mut data, e.removed_distance);
                put_shifts(&mut data, &e.shifts);
            }
            heads.push(head);
        }
        if heads.is_empty() {
            return None;
        }
        // The comparison points have a journal of their own.
        let entry = self.journal.last().filter(|e| hash(result).is_ok_and(|h| h == e.result_digest));
        let row = |(id, d): &(Uuid, Digest)| CValue::Arr(vec![text(&id.to_string()), digest_text(d)]);
        let inputs = entry.map_or(CValue::Null, |e| CValue::Arr(e.inputs.iter().map(row).collect()));
        let head = obj([("elements", CValue::Arr(heads)), ("inputs", inputs), ("result", result.clone())]);
        let mut out = LAYOUT.to_vec();
        put_bytes(&mut out, &to_canonical_bytes(&head).ok()?);
        out.append(&mut data);
        Some(out)
    }

    /// Takes over what [`Project::keep`] gave for `command` with these parameters, as if it had just been computed:
    /// its answer. `made` are the elements as the journal recorded them. `None`, and nothing is changed, when the
    /// bytes do not give exactly these.
    pub fn adopt(&mut self, command: &str, params: &CValue, made: &[(Uuid, Digest)], bytes: &[u8]) -> Option<CValue> {
        let mut r = Reader(bytes.strip_prefix(LAYOUT)?);
        let head = r.bytes()?;
        let CValue::Obj(head) = fid_canon::parse_with_limits(head, head.len(), 40).ok()? else { return None };
        let whole = Head(&head);
        let heads = whole.rows("elements")?;
        if heads.len() != made.len() {
            return None;
        }
        let mut read_back = Vec::new();
        for (head, (id, recorded)) in heads.iter().zip(made) {
            let CValue::Obj(head) = head else { return None };
            let element = read(&Head(head), &mut r, *recorded)?;
            let effect = if head.get("changed")? == &CValue::Bool(true) {
                let (change, removed_distance) = (read_change(&mut r)?, r.real()?);
                Some(Effect { change, removed_distance, shifts: read_shifts(&mut r)?.into() })
            } else {
                None
            };
            read_back.push((*id, element, effect));
        }
        let result = head.get("result")?.clone();
        if !r.0.is_empty() {
            return None;
        }
        if let Some(CValue::Arr(rows)) = head.get("inputs") {
            let input = |row: &CValue| {
                let [id, d] = strings(row)?;
                Some((Uuid::parse(id).ok()?, Digest::parse(d).ok()?))
            };
            self.journal.push(JournalEntry {
                command: CommandId::parse(command).ok()?,
                params: params.clone(),
                inputs: rows.iter().map(input).collect::<Option<_>>()?,
                outputs: made.to_vec(),
                result_digest: hash(&result).ok()?,
            });
        }
        for (id, element, effect) in read_back {
            self.elements.insert(id, element);
            self.effects.remove(&id);
            self.effects.extend(effect.map(|e| (id, e)));
        }
        Some(result)
    }
}
