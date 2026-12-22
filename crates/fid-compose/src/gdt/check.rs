//! One check: the elements it names go into the store of its evaluator, and the evaluator runs.

use super::elements::{flat, Element, Points, Shape};
use super::state::State;
use super::{failed, refuse, text, text_of};
use fid_bus::error::BusError;
use fid_bus::handler::StateView;
use fid_canon::{to_canonical_bytes, CValue};
use fid_fit::contract::FittedFeature as F;
use fid_gdt::chars::dprof::{Branch, CharId};
use fid_gdt::chars::model::charac::AnalysisMode;
use fid_gdt::chars::model::enums::{AngleAnalysisMode, DistanceAnalysisMode};
use fid_gdt::chars::model::{Characteristic, CharacteristicKind, QifKind};
use fid_gdt::chars::record::{ResultRecord, ResultStore};
use fid_gdt::conform::{self, Extent, Face, Orientation, Reference, Tube, Who};
use fid_gdt::dim::{angle, linear, ptdev, radial, scalar};
use fid_gdt::drf::build::BuildInputs;
use fid_gdt::drf::datum::{DatumModel, FeatureType};
use fid_gdt::evidence::{self, enough, Evidence, Spread, SAME_PLACE};
use fid_gdt::{decide, form, loc, requirement};
use fid_geo_frame::xform::Rigid;
use fid_gps::dim::angle::ElementDirectionKind as Kind;
use fid_gps::dim::linear::LinearElement;
use fid_gps::dim::ptdev::{DevFeature, NominalPoint};
use fid_gps::dim::scalar::ScalarElement;
use fid_gps::form::round::level_section;
use fid_gps::form::KrnFitProvider;
use fid_gps::loc::payload::LocElement;
use fid_io_reg::Principal;
use fid_project::Uuid;
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};

/// The name of the frame that the coordinates of every element are in.
const WORLD: &str = "world";

/// A check on the state of the project.
pub(super) struct Check<'a> {
    pub view: &'a dyn StateView,
    pub state: &'a State,
    pub stage: Uuid,
    pub principal: Principal,
    pub command: &'a str,
}

/// What it gives.
pub(super) struct Done {
    pub result: CValue,
    /// The canonical bytes of the event record.
    pub event: Vec<u8>,
    /// What the result leaves open.
    pub evidence: Evidence,
    /// Makes the result record, once the journal entry of the event is known.
    pub record: Box<dyn Fn(Digest) -> Result<ResultRecord, BusError>>,
}

/// An evaluation of any of the evaluator modules as a [`Done`]. They have the same shape and no
/// type in common.
macro_rules! done {
    ($done:expr, $value:expr, $event:expr) => {{
        let done = $done.map_err(|e| refuse(e.code(), &e))?;
        let event = $event(&done).map_err(|e| refuse(e.code(), &e))?.ok_or_else(|| failed("event", "none"))?;
        Ok::<Done, BusError>(Done {
            result: $value(&done),
            event,
            evidence: Evidence::default(),
            record: Box::new(move |entry| done.record(entry).map_err(|e| refuse(e.code(), &e))),
        })
    }};
}

/// The kinds of characteristic that a check is for. A check on another would give a number that has
/// nothing to do with the tolerance. A check that is not named here is for none.
fn kinds(command: &str) -> &'static [QifKind] {
    use QifKind as Q;
    match command {
        form::EVAL_FLATNESS_COMMAND => &[Q::Flatness],
        form::EVAL_ROUNDNESS_COMMAND => &[Q::Circularity],
        form::EVAL_CYLINDRICITY_COMMAND => &[Q::Cylindricity],
        form::EVAL_STRAIGHTNESS_COMMAND => &[Q::Straightness],
        radial::EVAL_DIAMETER_COMMAND => &[Q::Diameter, Q::SphericalDiameter],
        radial::EVAL_RADIUS_COMMAND => &[Q::Radius, Q::SphericalRadius],
        angle::EVAL_ANGLE_COMMAND => &[Q::Angle, Q::AngleFrom, Q::AngleBetween],
        loc::EVAL_PARALLELISM_COMMAND => &[Q::Parallelism],
        loc::EVAL_PERPENDICULARITY_COMMAND => &[Q::Perpendicularity],
        loc::EVAL_ANGULARITY_COMMAND => &[Q::Angularity],
        loc::EVAL_POSITION_COMMAND => &[Q::Position],
        linear::EVAL_DISTANCE_COMMAND => &[
            Q::DistanceFrom,
            Q::DistanceBetween,
            Q::LinearCoordinate,
            Q::Length,
            Q::Width,
            Q::Height,
            Q::Depth,
            Q::Thickness,
        ],
        linear::EVAL_CALIPER_COMMAND => &[Q::Length, Q::Width, Q::Height, Q::Depth, Q::Thickness],
        ptdev::EVAL_DEVIATION_COMMAND => &[Q::DistanceFrom],
        scalar::EVAL_SCALAR_COMMAND => &[Q::Length, Q::Width],
        _ => &[],
    }
}

fn point_on_plane(p: &[f64; 3], c: &[f64; 3], n: &[f64; 3]) -> [f64; 3] {
    let d = (p[0] - c[0]) * n[0] + (p[1] - c[1]) * n[1] + (p[2] - c[2]) * n[2];
    [p[0] - d * n[0], p[1] - d * n[1], p[2] - d * n[2]]
}

impl Check<'_> {
    pub fn run(&self, params: &BTreeMap<String, CValue>) -> Result<Done, BusError> {
        self.right_kind(params)?;
        let mut params = params.clone();
        let stated = Stated::take(&mut params, self.command)?;
        stated.allowed(self.principal)?;
        let mut done = match self.command {
            linear::EVAL_DISTANCE_COMMAND | linear::EVAL_CALIPER_COMMAND => self.linear(&params, &stated),
            angle::EVAL_ANGLE_COMMAND => self.angle(&params),
            radial::EVAL_DIAMETER_COMMAND | radial::EVAL_RADIUS_COMMAND => self.radial(&mut params, &stated),
            ptdev::EVAL_DEVIATION_COMMAND => self.deviation(&params),
            scalar::EVAL_SCALAR_COMMAND => self.scalar(&params),
            _ if self.located() => self.located_check(&params, &stated),
            _ => self.form(&params, &stated),
        }?;
        // What the evaluator and the rule say about themselves goes with the result.
        for of in [Some(&done.result), member(&done.result, "form")] {
            if let Some(CValue::Arr(flags)) = of.and_then(|v| member(v, "flags")) {
                let code = |f: &CValue| match f {
                    CValue::Str(s) => Some(s.clone()),
                    CValue::Obj(o) => text_in(o, "code").or_else(|| text_in(o, "kind")).map(str::to_owned),
                    _ => None,
                };
                done.evidence.flags.extend(flags.iter().filter_map(code));
            }
        }
        let record = (done.record)(Digest::TOMBSTONE)?;
        let row = record.dmt_row().and_then(|k| self.state.rules.table().get(k.as_str()));
        done.evidence.limitations = row.map(|r| r.limitations().to_vec()).unwrap_or_default();
        if stated.one_setup {
            done.evidence.from_one_setup(if self.principal == Principal::Human { Who::Person } else { Who::Script });
        }
        if let Some(proof) = &mut done.evidence.proof {
            let who = match self.principal {
                Principal::Human => "a person",
                Principal::Agent => "an agent",
                Principal::Script => "a script",
            };
            if let Some(waves) = stated.waves {
                proof.note(format!(
                    "That the part has up to {waves} waves per turn was stated by {who}. Whether it has more is not checked."
                ));
            }
            if !stated.sizes.is_empty() {
                proof.note(format!(
                    "The sizes of the surfaces were stated by {who} with this check, so after the measurement."
                ));
            }
            if stated.separate {
                proof.note("A person declared that the feature and the datum are two faces.".to_owned());
            }
        }
        let char = self.characteristic(&params)?;
        if let CValue::Obj(o) = &mut done.result {
            o.extend(done.evidence.members(char).into_iter().map(|(k, v)| (k.to_owned(), v)));
        }
        Ok(done)
    }

    fn characteristic(&self, params: &BTreeMap<String, CValue>) -> Result<&Characteristic, BusError> {
        let id = named(params, "char").and_then(CharId::parse).ok_or_else(|| refuse("bad_params", "char"))?;
        let stored = self.state.gdt.get(Branch::for_principal(self.principal), &id);
        Ok(stored.ok_or_else(|| refuse("not_found", id.as_str()))?.characteristic())
    }

    fn right_kind(&self, params: &BTreeMap<String, CValue>) -> Result<(), BusError> {
        let char = self.characteristic(params)?;
        // One size of a feature does not stand for the other.
        let property = match named(params, "property") {
            Some("length") => Some(QifKind::Length),
            Some("width") => Some(QifKind::Width),
            _ => None,
        };
        match &char.parts().kind {
            CharacteristicKind::Qif(k)
                if kinds(self.command).contains(k)
                    && (self.command != scalar::EVAL_SCALAR_COMMAND || property == Some(*k)) =>
            {
                readable(char, self.command)
            }
            k => {
                let k = if let CharacteristicKind::Qif(k) = k { k.as_str() } else { "defined by the user" };
                Err(refuse(
                    "characteristic_kind_mismatch",
                    &format!("this call of {} is not a check of a characteristic of kind {k}", self.command),
                ))
            }
        }
    }

    /// Whether the check is one in the datum reference frame of its characteristic.
    fn located(&self) -> bool {
        loc::COMMANDS.contains(&self.command)
    }

    fn element(&self, id: &str) -> Result<Element, BusError> {
        Element::get(self.view, &self.stage, id)
    }

    /// The axes and the origin of the frame `id`: the world, or a datum reference frame of the plan
    /// that the characteristic `char` is in.
    fn frame(&self, char: Option<&str>, id: &str) -> Result<([[f64; 3]; 3], [f64; 3]), BusError> {
        if id == WORLD {
            return Ok(([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], [0.0; 3]));
        }
        let bytes = self.state.drfs.get(self.principal, id);
        let bytes = bytes
            .ok_or_else(|| refuse("frame_unknown", &format!("{id} is neither world nor a datum reference frame")))?;
        let char = char.and_then(CharId::parse);
        let plan = char.and_then(|c| self.state.gdt.get(Branch::for_principal(self.principal), &c)).map(|s| s.plan());
        let plans = self.state.drf_plans.get(id);
        if !plan.is_some_and(|p| plans.is_some_and(|of| of.contains(p.as_str()))) {
            return Err(refuse("frame_of_another_plan", &format!("{id} was built from the datums of another plan")));
        }
        let doc = super::parsed(bytes)?;
        let bad = || failed("drf", "a datum reference frame without its axes");
        let axes = member(&doc, "axes").ok_or_else(bad)?;
        let vector = |v: Option<&CValue>| v.and_then(exact3).ok_or_else(bad);
        Ok((
            [vector(member(axes, "x"))?, vector(member(axes, "y"))?, vector(member(axes, "z"))?],
            vector(member(&doc, "origin"))?,
        ))
    }

    fn linear(&self, params: &BTreeMap<String, CValue>, stated: &Stated) -> Result<Done, BusError> {
        let refused = |e: linear::EvalError| refuse(e.code(), &e);
        let mut store = linear::LinearStore::new();
        let mut names: BTreeSet<&str> = ["a", "b"].iter().filter_map(|k| named(params, k)).collect();
        if let Some(CValue::Arr(a)) = params.get("elements") {
            names.extend(a.iter().filter_map(|e| if let CValue::Str(s) = e { Some(s.as_str()) } else { None }));
        }
        let measurand = params.get("measurand");
        names.extend(measurand.and_then(|m| text_of(m, "plane")));
        different(params)?;
        let mut elements = BTreeMap::new();
        for id in names {
            let element = self.element(id)?;
            let shape = match &element.shape {
                Shape::Points(p) => match p.as_slice() {
                    [one] => LinearElement::Point { position: *one, raw_point: true },
                    _ => {
                        return Err(refuse(
                            "bad_element",
                            &format!("{id} has more than one point; fit a feature first"),
                        ))
                    }
                },
                Shape::Feature { feature, .. } => match feature {
                    F::Point { c } | F::Circle3 { c, .. } | F::Sphere { c, .. } => {
                        LinearElement::Point { position: *c, raw_point: false }
                    }
                    F::Line3 { p, d } | F::Cylinder { p, d, .. } => LinearElement::Line { point: *p, direction: *d },
                    F::Cone { apex, d, .. } => LinearElement::Line { point: *apex, direction: *d },
                    F::Plane { p, n } => LinearElement::Plane { centroid: *p, normal: *n },
                    _ => return Err(refuse("bad_element", &format!("a distance cannot be taken from {id}"))),
                },
            };
            store.insert_element(id, shape).map_err(refused)?;
            elements.insert(id, element);
        }
        let mut evidence = Evidence::default();
        if self.command == linear::EVAL_DISTANCE_COMMAND {
            self.distance_evidence(params, &elements, &mut evidence)?;
        } else {
            evidence.leaves_open("greatest_extent_only");
        }
        if let Some(id) = named(params, "points") {
            enough(&self.points(id)?, 2, Spread::Any).map_err(|e| refuse(e.code, &e))?;
        }
        if let Some(id) = measurand.and_then(|m| text_of(m, "frame")) {
            let ([x, y, z], _) = self.frame(named(params, "char"), id)?;
            store.insert_frame(id, x, y, z).map_err(refused)?;
        }
        if let Some(id) = named(params, "points") {
            store.insert_point_set(id, self.points(id)?).map_err(refused)?;
        }
        let (gdt, rules) = (&self.state.gdt, &self.state.rules);
        let inputs = linear::EvalInputs {
            spec: &gdt.specs,
            dprof: &gdt.dprof,
            table: Some(rules.table()),
            store: &store,
            register: rules.register(),
        };
        let done = linear::command::invoke_mcp(&self.taken(), &inputs, self.principal, &self.tool(), &raw(params)?);
        let mut done = done!(done, linear::Evaluated::to_value, |d: &linear::Evaluated| d
            .event()
            .map(|e| e.to_canonical_bytes())
            .transpose())?;
        let pair = pair(params);
        if let ([a, b], true) = (pair.as_slice(), self.command == linear::EVAL_DISTANCE_COMMAND) {
            let of = |id: &str| elements.get(id).filter(|e| matches!(e.feature(), Some(F::Plane { .. })))?.points();
            if let (Some(p), Some(q)) = (of(a), of(b)) {
                let opposite = matches!(
                    self.characteristic(params)?.parts().kind,
                    CharacteristicKind::Qif(QifKind::Thickness | QifKind::Width)
                );
                let face = |name, points, of| Face { name, points, extent: stated.of(of) };
                let (a, b) = (face("face a", p, "a"), face("face b", q, "b"));
                evidence.proof = Some(conform::between(&a, &b, opposite, value(&done)?));
            } else {
                evidence.leaves_open("points_are_no_faces");
            }
        }
        done.evidence = evidence;
        Ok(done)
    }

    /// Whether the distance is the one that the characteristic states, and what of the two elements
    /// it does not look at.
    fn distance_evidence(
        &self,
        params: &BTreeMap<String, CValue>,
        elements: &BTreeMap<&str, Element>,
        evidence: &mut Evidence,
    ) -> Result<(), BusError> {
        let measurand = params.get("measurand").and_then(|m| text_of(m, "kind")).unwrap_or_default();
        let nominal = self.characteristic(params)?.parts().nominal.as_ref();
        let stated = match nominal.and_then(|n| n.analysis_mode.as_ref()) {
            Some(AnalysisMode::Distance(m)) => Some(match m {
                DistanceAnalysisMode::OneDimensional => "component",
                DistanceAnalysisMode::TwoDimensional => "projected",
                DistanceAnalysisMode::ThreeDimensional => "3d",
            }),
            _ => None,
        };
        match stated {
            Some(s) if s != measurand => {
                let m = format!("the characteristic is a distance of kind {s}, and the measurand is {measurand}");
                return Err(refuse("measurand_mismatch", &m));
            }
            None if measurand != "3d" => evidence.leaves_open("measurand_not_stated"),
            _ => {}
        }
        for e in pair(params).iter().filter_map(|n| elements.get(n)) {
            match e.feature() {
                Some(F::Line3 { .. }) => evidence.leaves_open("line_ends_unknown"),
                Some(f) if evidence::has_axis(f) => evidence.leaves_open("least_squares_axis"),
                Some(F::Plane { .. }) if measurand != "3d" => evidence.leaves_open("extended_elements"),
                _ => {}
            }
        }
        Ok(())
    }

    fn angle(&self, params: &BTreeMap<String, CValue>) -> Result<Done, BusError> {
        let refused = |e: angle::EvalError| refuse(e.code(), &e);
        let mut elements = angle::AngleElements::new();
        let mut evidence = Evidence::default();
        different(params)?;
        let nominal = self.characteristic(params)?.parts().nominal.as_ref();
        let seen = named(params, "plane").is_some();
        match nominal.and_then(|n| n.analysis_mode.as_ref()) {
            Some(AnalysisMode::Angle(m)) if (*m == AngleAnalysisMode::TwoDimensional) != seen => {
                let m = "an angle in a plane needs `plane`, and one in space goes without it; the characteristic says which it is";
                return Err(refuse("measurand_mismatch", m));
            }
            Some(AnalysisMode::Angle(_)) => {}
            _ if seen => evidence.leaves_open("measurand_not_stated"),
            _ => {}
        }
        for id in ["a", "b", "plane"].iter().filter_map(|k| named(params, k)).collect::<BTreeSet<_>>() {
            // `b` can also be an axis of the frame, which the evaluator knows by its name.
            let Some(element) = Element::find(self.view, &self.stage, id)? else { continue };
            if element.feature().is_some_and(evidence::has_axis) {
                evidence.leaves_open("least_squares_axis");
            }
            let direction = match element.feature() {
                Some(F::Line3 { d, .. }) => Some((Kind::Line, d)),
                Some(F::Cylinder { d, .. }) => Some((Kind::Axis, d)),
                Some(F::Cone { d, .. }) => Some((Kind::ConeAxis, d)),
                Some(F::Plane { n, .. }) => Some((Kind::PlaneNormal, n)),
                _ => None,
            };
            match direction {
                Some((kind, d)) => elements.insert_directed(id, kind, *d),
                None => elements.insert_undirected(id),
            }
            .map_err(refused)?;
        }
        let (gdt, rules) = (&self.state.gdt, &self.state.rules);
        let inputs = angle::EvalInputs {
            spec: &gdt.specs,
            dprof: &gdt.dprof,
            table: Some(rules.table()),
            elements: &elements,
            register: rules.register(),
        };
        let done = angle::command::invoke_mcp(&self.taken(), &inputs, self.principal, &self.tool(), &raw(params)?);
        let mut done = done!(done, angle::Evaluated::to_value, |d: &angle::Evaluated| d
            .event()
            .map(|e| e.to_canonical_bytes())
            .transpose())?;
        done.evidence = evidence;
        Ok(done)
    }

    fn radial(&self, params: &mut BTreeMap<String, CValue>, stated: &Stated) -> Result<Done, BusError> {
        let refused = |e: radial::EvalError| refuse(e.code(), &e);
        let mut features = radial::RadialFeatures::new();
        let mut measured = Points::new();
        if let Some(id) = named(params, "feature").map(str::to_owned) {
            let element = self.element(&id)?;
            let points = element.points().ok_or_else(|| {
                refuse("feature_not_measured", &format!("{id} was built, not measured; there is nothing to evaluate"))
            })?;
            // A fitted feature has the fit it was made with. Points have the fit of the variant.
            let fit = match &element.shape {
                Shape::Feature { algorithm, .. } => algorithm.clone(),
                Shape::Points(_) => {
                    let variant = named(params, "variant").unwrap_or("ls_circle3");
                    format!("fit.{}.ls@1.0.0", variant.trim_start_matches("ls_"))
                }
            };
            let kind = fit.trim_start_matches("fit.").split('.').next().unwrap_or_default();
            let (least, spread) = match kind {
                "cylinder" => (6, Spread::Space),
                "sphere" => (5, Spread::Space),
                _ => (4, Spread::Plane),
            };
            let spherical = matches!(
                self.characteristic(params)?.parts().kind,
                CharacteristicKind::Qif(QifKind::SphericalDiameter | QifKind::SphericalRadius)
            );
            if spherical != (kind == "sphere") {
                let m = format!("the size of a {kind} is not that of this characteristic; a sphere goes with a spherical size and nothing else does");
                return Err(refuse("characteristic_kind_mismatch", &m));
            }
            enough(points, least, spread).map_err(|e| refuse(e.code, &e))?;
            if kind == "circle2" {
                in_plane(points)?;
            }
            measured = points.clone();
            features.insert(&id, &fit, flat(points)).map_err(refused)?;
            if !params.contains_key("variant") {
                params.insert("variant".to_owned(), text(&format!("ls_{kind}")));
            }
        }
        let (gdt, rules) = (&self.state.gdt, &self.state.rules);
        let inputs = radial::EvalInputs {
            spec: &gdt.specs,
            dprof: &gdt.dprof,
            table: Some(rules.table()),
            features: &features,
            register: rules.register(),
        };
        let done = radial::command::invoke_mcp(&self.taken(), &inputs, self.principal, &self.tool(), &raw(params)?);
        let mut evidence = Evidence::default();
        if let Ok(done) = &done {
            match (done.value().feature(), self.command) {
                (F::Cylinder { p, d, r }, radial::EVAL_DIAMETER_COMMAND) => {
                    evidence.proof = Some(conform::diameter(&measured, (*p, *d), stated.tube(), 2.0 * r));
                }
                (F::Circle2 { .. } | F::Circle3 { .. }, radial::EVAL_DIAMETER_COMMAND) => {
                    evidence.leaves_open("section_only");
                }
                _ => {}
            }
        }
        let mut done = done!(done, radial::Evaluated::to_cvalue, |d: &radial::Evaluated| d
            .event()
            .map(|e| e.canonical_bytes())
            .transpose())?;
        done.evidence = evidence;
        Ok(done)
    }

    fn deviation(&self, params: &BTreeMap<String, CValue>) -> Result<Done, BusError> {
        let refused = |e: ptdev::EvalError| refuse(e.code(), &e);
        let mut store = ptdev::PtDevStore::new();
        let mut evidence = Evidence::default();
        evidence.leaves_open("alignment_unknown");
        let nominal = decide::nominal(self.characteristic(params)?);
        if nominal.is_some_and(|(d, _)| d.coeff() != 0) {
            let m = "a deviation is compared with limits about 0, and the characteristic has another nominal; use check.eval_distance, or a characteristic with the nominal 0";
            return Err(refuse("nominal_not_zero", m));
        }
        if let (Some(points), Some(nominal)) = (
            named(params, "points").or_else(|| named(params, "feature")),
            named(params, "nominals").or_else(|| named(params, "nominal")),
        ) {
            let (points, nominal) = (self.element(points)?, self.element(nominal)?);
            if let (Some(a), Some(b)) = (points.points(), nominal.points()) {
                if evidence::same_measurement(a, b) {
                    let m = "the nominal was fitted to the points that are measured against it; give the feature as the drawing has it";
                    return Err(refuse("nominal_is_measured", m));
                }
            }
        }
        if let Some(id) = named(params, "frame") {
            let ([x, y, z], origin) = self.frame(named(params, "char"), id)?;
            // The axes are the columns of the rotation from the frame to the world.
            let r = [[x[0], y[0], z[0]], [x[1], y[1], z[1]], [x[2], y[2], z[2]]];
            let frame = Rigid::new(r, origin).map_err(|e| failed("drf", &format!("{e:?}")))?;
            store.insert_frame(id, frame).map_err(refused)?;
        }
        if let (Some(points), Some(nominal)) = (named(params, "points"), named(params, "nominals")) {
            let measured = self.points(points)?;
            // The nominal of a measured point is the point of the nominal plane nearest to it.
            let Some(F::Plane { p, n }) = self.element(nominal)?.feature().cloned() else {
                return Err(refuse(
                    "bad_nominals",
                    &format!("{nominal} is not a plane; nominals has to name the nominal plane"),
                ));
            };
            let nominals =
                measured.iter().map(|q| NominalPoint { point: point_on_plane(q, &p, &n), normal: n }).collect();
            store.insert_point_set(points, measured).map_err(refused)?;
            store.insert_nominal_set(nominal, nominals).map_err(refused)?;
        }
        for id in ["feature", "nominal"].iter().filter_map(|k| named(params, k)).collect::<BTreeSet<_>>() {
            let feature = match self.element(id)?.shape {
                Shape::Points(p) => match p.as_slice() {
                    [one] => DevFeature::Point { position: *one },
                    _ => {
                        return Err(refuse(
                            "bad_element",
                            &format!("{id} has more than one point; fit a feature first"),
                        ))
                    }
                },
                Shape::Feature { feature, .. } => match feature {
                    F::Point { c } => DevFeature::Point { position: c },
                    F::Circle3 { c, n, r } => DevFeature::Circle { center: c, normal: n, radius: r },
                    F::Sphere { c, r } => DevFeature::Sphere { center: c, radius: r },
                    F::Cylinder { p, d, r } => DevFeature::Cylinder { axis_point: p, axis_dir: d, radius: r },
                    F::Plane { p, n } => DevFeature::Plane { centroid: p, normal: n },
                    _ => return Err(refuse("bad_element", &format!("the deviation of {id} is not defined"))),
                },
            };
            store.insert_feature(id, feature).map_err(refused)?;
        }
        let (gdt, rules) = (&self.state.gdt, &self.state.rules);
        let inputs = ptdev::EvalInputs {
            spec: &gdt.specs,
            dprof: &gdt.dprof,
            table: Some(rules.table()),
            store: &store,
            register: rules.register(),
        };
        let done = ptdev::command::invoke_mcp(&self.taken(), &inputs, self.principal, &self.tool(), &raw(params)?);
        let mut done = done!(done, ptdev::Evaluated::to_value, |d: &ptdev::Evaluated| d
            .event()
            .map(|e| e.to_canonical_bytes())
            .transpose())?;
        done.evidence = evidence;
        Ok(done)
    }

    fn scalar(&self, params: &BTreeMap<String, CValue>) -> Result<Done, BusError> {
        let refused = |e: scalar::EvalError| refuse(e.code(), &e);
        let mut store = scalar::ScalarStore::new();
        if let Some(id) = named(params, "element") {
            let element = self.element(id)?;
            let Some(F::Slot { length, width, .. }) = element.feature() else {
                let m = "only a slot has its sizes in a project; an axis, a cylinder and a cone have no ends";
                return Err(refuse("bad_element", m));
            };
            let slot = ScalarElement::Slot { length: *length, width: *width };
            store.insert_element(id, slot, element.digest).map_err(refused)?;
        }
        let (gdt, rules) = (&self.state.gdt, &self.state.rules);
        let inputs = scalar::EvalInputs {
            spec: &gdt.specs,
            dprof: &gdt.dprof,
            table: Some(rules.table()),
            store: &store,
            register: rules.register(),
        };
        let done = scalar::command::invoke_mcp(&self.taken(), &inputs, self.principal, &self.tool(), &raw(params)?);
        let mut done = done!(done, scalar::Evaluated::to_value, |d: &scalar::Evaluated| d
            .event()
            .map(|e| e.to_canonical_bytes())
            .transpose())?;
        done.evidence.leaves_open("mean_size_only");
        Ok(done)
    }

    fn form(&self, params: &BTreeMap<String, CValue>, stated: &Stated) -> Result<Done, BusError> {
        let mut store = linear::LinearStore::new();
        let mut names: BTreeSet<&str> = named(params, "points").into_iter().collect();
        let sections: Vec<&str> = match params.get("sections") {
            Some(CValue::Arr(a)) => {
                a.iter().filter_map(|s| if let CValue::Str(s) = s { Some(s.as_str()) } else { None }).collect()
            }
            _ => Vec::new(),
        };
        names.extend(&sections);
        let mut evidence = Evidence::default();
        let mut cuts = Vec::with_capacity(sections.len());
        let (least, spread) = match self.command {
            form::EVAL_CYLINDRICITY_COMMAND => (6, Spread::Space),
            form::EVAL_STRAIGHTNESS_COMMAND => (3, Spread::Any),
            _ => (4, Spread::Plane),
        };
        for id in names {
            let mut points = self.points(id)?;
            enough(&points, least, spread).map_err(|e| refuse(e.code, &e))?;
            if let Some(i) = sections.iter().position(|s| *s == id) {
                cuts.push(points.clone());
                points = level_section(&points, i, &KrnFitProvider).map_err(|e| refuse(e.code(), &e))?;
            }
            store.insert_point_set(id, points).map_err(|e| refuse(e.code(), &e))?;
        }
        let (gdt, rules) = (&self.state.gdt, &self.state.rules);
        let inputs = form::EvalInputs {
            spec: &gdt.specs,
            dprof: &gdt.dprof,
            table: Some(rules.table()),
            store: &store,
            register: rules.register(),
            krn: &KrnFitProvider,
        };
        let done = form::command::invoke_mcp(&self.taken(), &inputs, self.principal, &self.tool(), &raw(params)?);
        let mut done = done!(done, form::Evaluated::to_value, |d: &form::Evaluated| d.event())?;
        let of = member(&done.result, "form");
        let flag = |k: &str| {
            let flags = of.and_then(|f| member(f, "flags"));
            matches!(flags, Some(CValue::Arr(a)) if a.contains(&text(k)))
        };
        // Whether the value is the proven smallest zone of the points.
        let least = of.and_then(|f| text_of(f, "association")) == Some("minimum_zone") && !flag("local_optimum_only");
        let value = value(&done)?;
        match (self.command, named(params, "points")) {
            (form::EVAL_FLATNESS_COMMAND, Some(id)) => {
                let face = Face { name: "the face", points: &self.points(id)?, extent: stated.of("points") };
                evidence.proof = Some(conform::flatness(&face, value, least));
            }
            (form::EVAL_CYLINDRICITY_COMMAND, Some(id)) => {
                let reference = of.and_then(|f| member(f, "reference"));
                let vector = |k: &str| reference.and_then(|r| member(r, k)).and_then(exact3);
                if let (Some(p), Some(d)) = (vector("p"), vector("d")) {
                    let by = match of.and_then(|f| text_of(f, "association")) {
                        _ if least => Reference::Least,
                        Some("least_squares") => Reference::LeastSquares,
                        _ => Reference::Unknown,
                    };
                    let points = self.points(id)?;
                    evidence.proof = Some(conform::cylindricity(&points, (p, d), stated.tube(), value, by));
                }
            }
            (form::EVAL_ROUNDNESS_COMMAND, None) => {
                evidence.proof = Some(conform::roundness(&cuts, stated.tube(), value, least));
            }
            _ => {}
        }
        done.evidence = evidence;
        Ok(done)
    }

    fn located_check(&self, params: &BTreeMap<String, CValue>, stated: &Stated) -> Result<Done, BusError> {
        let branch = Branch::for_principal(self.principal);
        let not_found = |id: &str| refuse("not_found", id);
        let id = named(params, "char").unwrap_or_default();
        let stored = CharId::parse(id).and_then(|c| self.state.gdt.get(branch, &c)).ok_or_else(|| not_found(id))?;
        let char = stored.characteristic();
        let size = match requirement::size_characteristic(char) {
            Some(c) => {
                let size = self.state.gdt.get(branch, &c).ok_or_else(|| not_found(c.as_str()))?;
                if size.plan() != stored.plan() {
                    let m = format!("the size characteristic {} is of another plan", c.as_str());
                    return Err(refuse("size_of_another_plan", &m));
                }
                let size = size.characteristic();
                if size.parts().kind != CharacteristicKind::Qif(QifKind::Diameter) {
                    let m = format!("the size at a material condition is a Diameter, and {} is not", c.as_str());
                    return Err(refuse("characteristic_kind_mismatch", &m));
                }
                readable(size, "")?;
                Some(size)
            }
            None => None,
        };
        let labels = requirement::datum_labels(char);
        let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
        let plan = stored.plan().as_str();
        let points = super::datum_points(self.view, &self.stage, self.state, self.principal, plan, &labels)?;
        let none = DatumModel::new(plan).map_err(|e| refuse(e.code(), &e))?;
        let mut store = linear::LinearStore::new();
        if let Some(id) = named(params, "points") {
            let measured = self.points(id)?;
            for datum in
                self.state.datums.get(plan).iter().flat_map(|m| {
                    labels.iter().filter_map(|l| m.datum(self.principal, l.split('(').next().unwrap_or(l)))
                })
            {
                let of_datum = self.points(datum.feature_ref().as_str())?;
                if evidence::same_measurement(&measured, &of_datum) {
                    let m = format!(
                        "{id} has the points that datum {} was made from; a feature is always in order with itself",
                        datum.label().as_str()
                    );
                    return Err(refuse("toleranced_feature_is_datum", &m));
                }
            }
            store.insert_point_set(id, measured).map_err(|e| refuse(e.code(), &e))?;
        }
        let (gdt, rules) = (&self.state.gdt, &self.state.rules);
        let frame = BuildInputs {
            spec: &gdt.specs,
            dprof: &gdt.dprof,
            table: Some(rules.table()),
            datums: self.state.datums.get(plan).unwrap_or(&none),
            points: &points,
            register: rules.register(),
        };
        let inputs = loc::EvalInputs { frame, characteristic: char, size, store: &store };
        let done = loc::invoke_mcp(&self.taken(), &inputs, self.principal, &self.tool(), &raw(params)?);
        let mut evidence = Evidence::default();
        let element = done.as_ref().ok().map(|d| (d.computed().payload.element, d.computed().payload.value_si));
        if let Some((LocElement::Surface, value)) = element {
            let angle = match self.command {
                loc::EVAL_PARALLELISM_COMMAND => Some(0.0),
                loc::EVAL_PERPENDICULARITY_COMMAND => Some(std::f64::consts::FRAC_PI_2),
                // That of the call has to be that of the drawing.
                loc::EVAL_ANGULARITY_COMMAND => decide::nominal(char)
                    .filter(|(_, unit)| *unit == "si:rad")
                    .and_then(|(d, _)| d.to_f64().ok())
                    .filter(|a| match params.get("basic_angle").and_then(|v| member(v, "deg")) {
                        Some(CValue::Num(deg)) => (deg.to_radians() - a).abs() < 1e-9,
                        _ => false,
                    }),
                _ => None,
            };
            let model = self.state.datums.get(plan);
            let datums: Vec<_> = labels.iter().filter_map(|l| model?.datum(self.principal, l)).collect();
            if let ([datum], [label], Some(angle), Some(id)) =
                (datums.as_slice(), labels.as_slice(), angle, named(params, "points"))
            {
                let (points, of_datum) = (self.points(id)?, self.points(datum.feature_ref().as_str())?);
                if datum.feature_type() == FeatureType::Plane {
                    let name = format!("datum {label}");
                    let face = Face { name: "the face", points: &points, extent: stated.of("points") };
                    let datum = Face { name: &name, points: &of_datum, extent: stated.of(label) };
                    let to = Orientation { angle, separate: stated.separate };
                    evidence.proof = Some(conform::orientation(&face, &datum, to, value));
                }
            } else {
                evidence.leaves_open(match angle {
                    None => "angle_not_in_characteristic",
                    Some(_) if labels.len() > 1 => "several_datums",
                    Some(_) => "no_proof_yet",
                });
            }
        }
        if element.is_some_and(|(e, _)| e == LocElement::Axis) {
            if !params.contains_key("ends") {
                evidence.leaves_open("axis_ends_unknown");
            }
            evidence.leaves_open("least_squares_axis");
        }
        let mut done = done!(done, loc::Evaluated::to_value, |d: &loc::Evaluated| d.event())?;
        done.evidence = evidence;
        Ok(done)
    }

    /// The measured points of `id`: a point set, or a fitted feature with its points.
    fn points(&self, id: &str) -> Result<Points, BusError> {
        let element = self.element(id)?;
        element.points().cloned().ok_or_else(|| refuse("feature_not_measured", &format!("{id} has no measured points")))
    }

    fn taken(&self) -> ResultStore {
        self.state.results.clone()
    }

    /// The name of the command as a tool: `check_eval_flatness`.
    fn tool(&self) -> String {
        self.command.split('@').next().unwrap_or_default().replace('.', "_")
    }
}

/// What the caller states about the surfaces, beside the parameters of the evaluator.
struct Stated {
    sizes: BTreeMap<String, Extent>,
    /// `None` when the call does not state them.
    waves: Option<usize>,
    separate: bool,
    one_setup: bool,
}

impl Stated {
    /// Takes it out of the parameters, which the evaluator does not know.
    fn take(params: &mut BTreeMap<String, CValue>, command: &str) -> Result<Stated, BusError> {
        let bad = |m: &str| refuse("bad_params", m);
        let id = command.split('@').next().unwrap_or_default();
        let known = conform::params(id);
        for k in [conform::SURFACES, conform::WAVES_PER_TURN, conform::SEPARATE_FACES, conform::ONE_SETUP] {
            if params.contains_key(k) && !known.iter().any(|(name, _)| *name == k) {
                return Err(bad(&format!("this check has no {k}")));
            }
        }
        let mut sizes = BTreeMap::new();
        let given = match params.remove(conform::SURFACES) {
            None => Vec::new(),
            Some(CValue::Arr(a)) => a,
            Some(_) => return Err(bad("surfaces must be a list")),
        };
        for one in &given {
            let of = text_of(one, "of").ok_or_else(|| bad("each of surfaces must say what it is `of`"))?;
            let mm = |k: &str| match member(one, k).map(|v| member(v, "mm")) {
                None => Ok(None),
                Some(Some(CValue::Num(x))) if x.is_finite() && *x > 0.0 && *x < 1e6 => Ok(Some(x * 1e-3)),
                Some(_) => Err(bad(&format!("the {k} of a surface must be a number greater than 0 under mm"))),
            };
            let empty = match member(one, "empty_fields") {
                None => 0,
                Some(CValue::Num(x)) if (0..=conform::MAX_EMPTY).any(|n| n as f64 == *x) => *x as usize,
                Some(_) => return Err(bad(&format!("empty_fields must be 0 to {}", conform::MAX_EMPTY))),
            };
            let tube = matches!(
                command,
                radial::EVAL_DIAMETER_COMMAND | form::EVAL_ROUNDNESS_COMMAND | form::EVAL_CYLINDRICITY_COMMAND
            );
            let extent = match (tube, mm("length")?, mm("width")?, mm("diameter")?) {
                (true, Some(length), None, None) => Extent::Tube { length },
                (true, ..) => return Err(bad("a cylinder has a length and nothing else")),
                (false, Some(length), Some(width), None) => Extent::Rect { length, width, empty },
                (false, None, None, Some(diameter)) => Extent::Disc { diameter, empty },
                _ => return Err(bad("a face has a length and a width, or a diameter")),
            };
            if sizes.insert(of.to_owned(), extent).is_some() {
                return Err(bad(&format!("the size of {of} is stated twice")));
            }
        }
        // A size for something that is not measured here would change nothing without a word.
        let mut expected: BTreeSet<&str> =
            ["a", "b", "points", "feature", "sections"].into_iter().filter(|k| params.contains_key(*k)).collect();
        if params.contains_key("elements") {
            expected.extend(["a", "b"]);
        }
        let label = |of: &str| {
            known.iter().any(|(k, _)| *k == conform::SEPARATE_FACES) && of.chars().all(|c| c.is_ascii_uppercase())
        };
        if let Some(of) = sizes.keys().find(|of| !expected.contains(of.as_str()) && !label(of)) {
            return Err(bad(&format!("there is no surface {of} in this check")));
        }
        let waves = match params.remove(conform::WAVES_PER_TURN) {
            None => None,
            Some(CValue::Num(x)) if (conform::MIN_WAVES..=conform::MAX_WAVES).any(|n| n as f64 == x) => {
                Some(x as usize)
            }
            Some(_) => {
                let (least, most) = (conform::MIN_WAVES, conform::MAX_WAVES);
                return Err(bad(&format!("waves_per_turn must be {least} to {most}: every part can be oval")));
            }
        };
        let mut yes = |k: &str| match params.remove(k) {
            None => Ok(false),
            Some(CValue::Bool(b)) => Ok(b),
            Some(_) => Err(bad(&format!("{k} must be true or false"))),
        };
        let (separate, one_setup) = (yes(conform::SEPARATE_FACES)?, yes(conform::ONE_SETUP)?);
        Ok(Stated { sizes, waves, separate, one_setup })
    }

    /// Nothing in the points shows any of these, so not everybody can state them.
    fn allowed(&self, by: Principal) -> Result<(), BusError> {
        if self.separate && by != Principal::Human {
            let m = "only a person can declare that the feature and the datum are two faces, because a face is always in order with itself";
            return Err(refuse("needs_person", m));
        }
        // A script says what whoever wrote it knows about the measurement, as it does for U.
        if self.one_setup && by == Principal::Agent {
            let m =
                "an agent cannot declare that all points are from one setup, because nothing in the points shows it";
            return Err(refuse("needs_person", m));
        }
        Ok(())
    }

    fn of(&self, surface: &str) -> Option<Extent> {
        self.sizes.get(surface).copied()
    }

    fn tube(&self) -> Tube {
        let length =
            self.sizes.values().find_map(|e| if let Extent::Tube { length } = e { Some(*length) } else { None });
        Tube { length, waves: self.waves.unwrap_or(conform::WAVES) }
    }
}

/// The two elements of a distance: `a` and `b`, or the two of `elements`.
fn pair(params: &BTreeMap<String, CValue>) -> Vec<&str> {
    let mut names: Vec<&str> = ["a", "b"].iter().filter_map(|k| named(params, k)).collect();
    if let Some(CValue::Arr(a)) = params.get("elements") {
        names.extend(a.iter().filter_map(|e| if let CValue::Str(s) = e { Some(s.as_str()) } else { None }));
    }
    names
}

/// Refuses points for a circle in the plane XY that are not in one plane of that direction: seen from
/// above a tilted oval can be round.
fn in_plane(points: &Points) -> Result<(), BusError> {
    // What a lean of this height does to the size, in metres.
    const SEEN: f64 = 1e-7;
    let span = |k: usize| {
        let (l, h) = points.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), p| (l.min(p[k]), h.max(p[k])));
        h - l
    };
    let (up, wide) = (span(2), span(0).max(span(1)));
    if up > SAME_PLACE && up * up > 2.0 * wide * SEEN {
        let m = format!("the points are {:.3} mm apart along Z, so they are no circle in the plane XY; use ls_circle3, or fit a cylinder to three sections", up * 1e3);
        return Err(refuse("points_not_in_plane", &m));
    }
    Ok(())
}

/// The text at `k`.
fn text_in<'a>(o: &'a BTreeMap<String, CValue>, k: &str) -> Option<&'a str> {
    if let Some(CValue::Str(s)) = o.get(k) {
        Some(s)
    } else {
        None
    }
}

/// The value of a check in SI units.
fn value(done: &Done) -> Result<f64, BusError> {
    fid_gdt::value_of(&done.result).map(|(v, _)| v).ok_or_else(|| failed("result", "no value"))
}

/// Refuses an element against itself.
fn different(params: &BTreeMap<String, CValue>) -> Result<(), BusError> {
    match (named(params, "a"), named(params, "b")) {
        (Some(a), Some(b)) if a == b => Err(refuse("same_element", "`a` and `b` are the same element")),
        _ => Ok(()),
    }
}

/// Refuses a characteristic that asks for something the check `command` does not evaluate.
pub(super) fn readable(char: &Characteristic, command: &str) -> Result<(), BusError> {
    match requirement::unread(char, loc::COMMANDS.contains(&command)) {
        Some(what) => Err(refuse(
            "unsupported_requirement",
            &format!("the characteristic asks for {what}, which no check evaluates yet"),
        )),
        None => Ok(()),
    }
}

/// The text parameter `k`.
fn named<'a>(params: &'a BTreeMap<String, CValue>, k: &str) -> Option<&'a str> {
    match params.get(k) {
        Some(CValue::Str(s)) => Some(s),
        _ => None,
    }
}

fn member<'a>(v: &'a CValue, k: &str) -> Option<&'a CValue> {
    if let CValue::Obj(o) = v {
        o.get(k)
    } else {
        None
    }
}

/// Three numbers written as the digits of their bits.
fn exact3(v: &CValue) -> Option<[f64; 3]> {
    let CValue::Arr(a) = v else { return None };
    let bits = |v: &CValue| match v {
        CValue::Str(s) => u64::from_str_radix(s.strip_prefix("0x")?, 16).ok().map(f64::from_bits),
        _ => None,
    };
    match a.as_slice() {
        [x, y, z] => Some([bits(x)?, bits(y)?, bits(z)?]),
        _ => None,
    }
}

fn raw(params: &BTreeMap<String, CValue>) -> Result<Vec<u8>, BusError> {
    to_canonical_bytes(&CValue::Obj(params.clone())).map_err(|e| failed("params", &e))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// On the bus an agent does not get this far, because it has no branch to write on yet.
    #[test]
    fn who_can_state_what_the_points_do_not_show() {
        for (stated, allowed) in [
            (None, [true, true, true]),
            (Some(conform::ONE_SETUP), [true, true, false]),
            (Some(conform::SEPARATE_FACES), [true, false, false]),
        ] {
            let mut params: BTreeMap<String, CValue> =
                stated.map(|k| (k.to_owned(), CValue::Bool(true))).into_iter().collect();
            let taken = Stated::take(&mut params, loc::EVAL_PARALLELISM_COMMAND).unwrap();
            assert!(params.is_empty());
            for (by, yes) in [Principal::Human, Principal::Script, Principal::Agent].into_iter().zip(allowed) {
                let said = taken.allowed(by);
                assert_eq!(said.is_ok(), yes, "{stated:?} {by:?}");
                if !yes {
                    assert!(format!("{:?}", said.unwrap_err()).contains("needs_person"), "{stated:?} {by:?}");
                }
            }
        }
    }

    /// Every part can be oval.
    #[test]
    fn fewer_than_two_waves_cannot_be_stated() {
        let take = |n: f64| {
            let mut params = BTreeMap::from([(conform::WAVES_PER_TURN.to_owned(), CValue::Num(n))]);
            Stated::take(&mut params, form::EVAL_ROUNDNESS_COMMAND).map(|s| s.waves)
        };
        assert!([0.0, 1.0, 2.5, 16.0].into_iter().all(|n| take(n).is_err()));
        assert_eq!((take(2.0).unwrap(), take(15.0).unwrap()), (Some(2), Some(15)));
    }
}
