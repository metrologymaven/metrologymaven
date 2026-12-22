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
use fid_gdt::dim::{angle, linear, ptdev, radial, scalar};
use fid_gdt::drf::build::BuildInputs;
use fid_gdt::drf::datum::DatumModel;
use fid_gdt::evidence::{self, enough, Evidence, Range, Spread};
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
        let mut done = match self.command {
            linear::EVAL_DISTANCE_COMMAND | linear::EVAL_CALIPER_COMMAND => self.linear(&params),
            angle::EVAL_ANGLE_COMMAND => self.angle(&params),
            radial::EVAL_DIAMETER_COMMAND | radial::EVAL_RADIUS_COMMAND => self.radial(&mut params),
            ptdev::EVAL_DEVIATION_COMMAND => self.deviation(&params),
            scalar::EVAL_SCALAR_COMMAND => self.scalar(&params),
            _ if self.located() => self.located_check(&params),
            _ => self.form(&params),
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
        let char = self.characteristic(&params)?;
        if let CValue::Obj(o) = &mut done.result {
            o.extend(done.evidence.members(char).map(|(k, v)| (k.to_owned(), v)));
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

    fn linear(&self, params: &BTreeMap<String, CValue>) -> Result<Done, BusError> {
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
        } else if let Some(id) = named(params, "points") {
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
        if self.command == linear::EVAL_CALIPER_COMMAND {
            // The greatest extent bounds the least from above and from nowhere else.
            let high = value(&done)?;
            evidence.range = Some(Range { low: f64::NEG_INFINITY, high, code: "least_size_unknown" });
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
        let mut names: Vec<&str> = ["a", "b"].iter().filter_map(|k| named(params, k)).collect();
        if let Some(CValue::Arr(a)) = params.get("elements") {
            names.extend(a.iter().filter_map(|e| if let CValue::Str(s) = e { Some(s.as_str()) } else { None }));
        }
        let pair: Vec<&Element> = names.iter().filter_map(|n| elements.get(n)).collect();
        for e in &pair {
            match e.feature() {
                Some(F::Line3 { .. }) => evidence.leaves_open("line_ends_unknown"),
                Some(f) if evidence::has_axis(f) => evidence.leaves_open("least_squares_axis"),
                Some(F::Plane { .. }) if measurand != "3d" => evidence.leaves_open("extended_elements"),
                _ => {}
            }
        }
        // Between two faces: every measured point of the one from the plane of the other.
        let mut range: Option<(f64, f64)> = None;
        if let [a, b] = pair.as_slice() {
            for (points, plane) in [(a, b), (b, a)] {
                let (Some(F::Plane { .. }), Some(F::Plane { p, n })) = (points.feature(), plane.feature()) else {
                    continue;
                };
                let of = points.points().and_then(|q| evidence::from_plane(q, *p, *n));
                if let Some((low, high)) = of {
                    range = Some(range.map_or((low, high), |(l, h)| (l.min(low), h.max(high))));
                }
            }
        }
        evidence.range = range.map(|(low, high)| Range { low, high, code: "size_varies" });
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
        evidence.angle(value(&done)?);
        done.evidence = evidence;
        Ok(done)
    }

    fn radial(&self, params: &mut BTreeMap<String, CValue>) -> Result<Done, BusError> {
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
            let times = if self.command == radial::EVAL_DIAMETER_COMMAND { 2.0 } else { 1.0 };
            match evidence::about(done.value().feature(), &measured) {
                Some(round) => {
                    // The least and the greatest circle about this centre through a point: what fits
                    // in the feature is no smaller than the one, and what goes around it no larger
                    // than the other.
                    let (low, high) = round.radii;
                    evidence.range = Some(Range { low: times * low, high: times * high, code: "size_varies" });
                    // A radius is often that of a fillet, which is a part of a circle.
                    if !round.all_round && self.command == radial::EVAL_DIAMETER_COMMAND {
                        evidence.leaves_open("part_of_circle_only");
                    }
                }
                None => evidence.leaves_open("points_not_checked"),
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
        let mut most = 0.0;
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
            match (points.feature(), nominal.feature(), points.points()) {
                // The place of a plane says nothing about how it leans; its points do.
                (Some(F::Plane { .. }), Some(F::Plane { p, n }), Some(q)) => {
                    most = evidence::from_plane(q, *p, *n).map_or(most, |(_, high)| high);
                }
                (Some(f), ..) if evidence::has_axis(f) => evidence.leaves_open("least_squares_axis"),
                (Some(F::Plane { .. } | F::Line3 { .. }), ..) => evidence.leaves_open("points_not_checked"),
                _ => {}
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
        let high = value(&done)?.abs().max(most);
        evidence.range = Some(Range { low: -high, high, code: "deviation_side_unknown" });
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

    fn form(&self, params: &BTreeMap<String, CValue>) -> Result<Done, BusError> {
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
        // How many points each line or section has that a rule cuts, only the evaluator knows.
        if self.command == form::EVAL_STRAIGHTNESS_COMMAND
            || (self.command == form::EVAL_ROUNDNESS_COMMAND && sections.is_empty())
        {
            evidence.leaves_open("points_not_checked");
        }
        let (least, spread) = match self.command {
            form::EVAL_CYLINDRICITY_COMMAND => (6, Spread::Space),
            form::EVAL_STRAIGHTNESS_COMMAND => (3, Spread::Any),
            _ => (4, Spread::Plane),
        };
        for id in names {
            let mut points = self.points(id)?;
            enough(&points, least, spread).map_err(|e| refuse(e.code, &e))?;
            if let Some(i) = sections.iter().position(|s| *s == id) {
                points = level_section(&points, i, &KrnFitProvider).map_err(|e| refuse(e.code(), &e))?;
                if !evidence::section_goes_round(&points) {
                    evidence.leaves_open("part_of_circle_only");
                }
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
        if self.command == form::EVAL_CYLINDRICITY_COMMAND {
            let reference = member(&done.result, "form").and_then(|f| member(f, "reference"));
            let vector = |k: &str| reference.and_then(|r| member(r, k)).and_then(exact3);
            let round = match (vector("p"), vector("d"), named(params, "points")) {
                (Some(p), Some(d), Some(id)) => evidence::about(&F::Cylinder { p, d, r: 0.0 }, &self.points(id)?),
                _ => None,
            };
            if !round.is_some_and(|r| r.all_round) {
                evidence.leaves_open("part_of_circle_only");
            }
        }
        done.evidence = evidence;
        Ok(done)
    }

    fn located_check(&self, params: &BTreeMap<String, CValue>) -> Result<Done, BusError> {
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
        if done.as_ref().is_ok_and(|d| d.computed().payload.element == LocElement::Axis) {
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
