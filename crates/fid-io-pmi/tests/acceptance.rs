//! Acceptance criteria of spec node IO.CAD.PMI.READ (AC-1 .. AC-5), the bounds, and
//! malformed inputs. Fixtures and expected graphs come from
//! `fixtures/io/cad/pmi/read/make_cases.py`, an independent stdlib Python generator and
//! oracle; none are produced by this crate. The malformed and bound cases are hand-labelled.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_io_pmi::{
    read_pmi, read_pmi_with, PmiBound, PmiClass, PmiError, PmiGraph, PmiItem, PmiKind, PmiOptions, PmiPlacement,
    PmiRelation, PmiValue, UnsupportedReason, ValueUnit, IDENT_COST, INDEX_COST, ITEM_COST, LINK_COST, PARAM_COST,
    VALUE_COST,
};
use fid_io_step::{parse, resolve_header, HeaderOptions, Ident, Param, StepLengthUnit, StepText};
use std::collections::BTreeMap;
use std::path::PathBuf;

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/cad/pmi/read")
}

fn read_bytes(bytes: &[u8], opts: &PmiOptions) -> Result<PmiGraph, PmiError> {
    let file = parse(bytes).unwrap();
    let header = resolve_header(&file, &HeaderOptions::default()).unwrap();
    read_pmi_with(&file, &header, opts)
}

fn read_fixture(name: &str) -> PmiGraph {
    read_text(&std::fs::read_to_string(dir().join(name)).unwrap()).unwrap()
}

fn read_text(text: &str) -> Result<PmiGraph, PmiError> {
    let file = parse(text.as_bytes()).unwrap();
    let header = resolve_header(&file, &HeaderOptions::default()).unwrap();
    read_pmi(&file, &header)
}

fn list(v: &[u64]) -> String {
    if v.is_empty() {
        "-".to_string()
    } else {
        v.iter().map(u64::to_string).collect::<Vec<_>>().join(",")
    }
}

fn opt<T: ToString>(v: &Option<T>) -> String {
    v.as_ref().map_or("-".to_string(), ToString::to_string)
}

fn value(v: &PmiValue) -> String {
    format!(
        "{}:{}:{}:{}:{}:{}",
        v.measure,
        v.measure_type.as_ref().map_or("-", Ident::as_str),
        v.lexeme.as_deref().unwrap_or("-"),
        opt(&v.unit_entity),
        opt(&v.unit_ctx),
        v.unit.as_str()
    )
}

fn line(i: &PmiItem) -> String {
    let values =
        if i.values.is_empty() { "-".to_string() } else { i.values.iter().map(value).collect::<Vec<_>>().join(";") };
    format!(
        "item {} class={} kind={} reason={} types={} links={} unresolved={} refs={} presented_by={} values={}{}",
        i.entity,
        i.class.as_str(),
        i.kind.as_str(),
        i.unsupported.map_or("-", UnsupportedReason::as_str),
        i.types.iter().map(Ident::as_str).collect::<Vec<_>>().join("+"),
        list(&i.links),
        list(&i.link_unresolved),
        list(&i.refs),
        list(&i.presented_by),
        values,
        datum(i)
    )
}

/// What only datums and their targets have: what establishes them, positions and other entries.
fn datum(i: &PmiItem) -> String {
    if !matches!(i.kind, PmiKind::Datum | PmiKind::DatumTarget | PmiKind::DatumFeature) || i.class != PmiClass::Semantic
    {
        return String::new();
    }
    let triple = |t: &[Box<str>; 3]| t.join("/");
    let side = |t: &Option<[Box<str>; 3]>| t.as_ref().map_or("-".into(), triple);
    let placement = |p: &PmiPlacement| {
        let sides = format!("{}:{}", side(&p.axis), side(&p.ref_direction));
        format!("{}:{}:{sides}:{}:{}", p.entity, triple(&p.location), opt(&p.unit_ctx), p.unit.as_str())
    };
    let placements: Vec<_> = i.placements.iter().map(placement).collect();
    let placements = if placements.is_empty() { "-".into() } else { placements.join(";") };
    let other: Vec<_> = i.notes.iter().filter(|n| n.measure.is_none()).map(|n| n.entity).collect();
    let said = |t: &Option<StepText>| t.as_ref().map(|t| t.to_untrusted().as_display().to_string());
    let relation = |r: &PmiRelation| {
        let texts: Vec<_> = [said(&r.name), said(&r.description)].into_iter().flatten().collect();
        let sign = if r.followed { '+' } else { '-' };
        format!("{}:{}>{}:{sign}{}", r.entity, r.relating, r.related, texts.join("/"))
    };
    let relations: Vec<_> = i.relations.iter().map(relation).collect();
    let relations = if relations.is_empty() { "-".into() } else { relations.join(";") };
    format!(" defined_by={} placements={placements} other={} relations={relations}", list(&i.defined_by), list(&other))
}

/// `expected.txt` blocks: fixture name to its lines.
fn expected() -> BTreeMap<String, Vec<String>> {
    let text = std::fs::read_to_string(dir().join("expected.txt")).unwrap();
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut cur = None;
    for l in text.lines() {
        if l.starts_with('#') || l.is_empty() {
            continue;
        }
        if let Some(name) = l.strip_prefix("== ") {
            cur = Some(name.to_string());
            out.insert(name.to_string(), Vec::new());
        } else {
            out.get_mut(cur.as_ref().unwrap()).unwrap().push(l.to_string());
        }
    }
    out
}

fn scan_count(lines: &[String]) -> usize {
    lines.iter().find_map(|l| l.strip_prefix("scan ")).unwrap().parse().unwrap()
}

#[test]
fn every_fixture_matches_the_oracle() {
    let exp = expected();
    assert_eq!(exp.len(), 7);
    for (name, lines) in &exp {
        let g = read_fixture(name);
        let mut got: Vec<String> = g.items.values().map(line).collect();
        got.push(format!("count {}", g.items.len()));
        let want: Vec<String> = lines.iter().filter(|l| !l.starts_with("scan ")).cloned().collect();
        assert_eq!(got, want, "{name}");
    }
}

#[test]
fn ac1_flatness_semantic() {
    let g = read_fixture("flatness_semantic.stp");
    let tols: Vec<_> = g.items.values().filter(|i| i.kind == PmiKind::Tolerance).collect();
    assert_eq!(tols.len(), 1);
    let t = tols[0];
    assert_eq!(t.class, PmiClass::Semantic);
    assert_eq!(t.links, vec![30]);
    assert_eq!(t.values.len(), 1);
    assert_eq!(t.values[0].lexeme.as_deref(), Some("0.05"));
    assert_eq!(t.values[0].unit, ValueUnit::Length(StepLengthUnit::Mm));
    assert_eq!(t.values[0].unit_ctx, Some(14));
    assert_eq!(t.presented_by, vec![74]);
    let p = &g.items[&74];
    assert_eq!(p.kind, PmiKind::Presentation);
    assert_eq!(p.class, PmiClass::Semantic);
    assert_eq!(p.refs, vec![t.entity]);
    assert_eq!(g.count(PmiClass::GraphicOnly), 0);
}

/// Files that an independent program wrote (`fixtures/io/cad/pmi/occt`).
fn occt(name: &str) -> PmiGraph {
    read_fixture(&format!("../occt/{name}.stp"))
}

/// The runout zone and its angle, which this exporter writes beside every round zone.
fn has_runout(i: &PmiItem) -> bool {
    i.types.iter().any(|t| t.as_str().starts_with("RUNOUT_ZONE"))
}

#[test]
fn ac6_a_unit_that_only_the_value_names_and_the_zone() {
    let g = occt("position_mmc_abc");
    let t = g.items.values().find(|i| i.kind == PmiKind::Tolerance).unwrap();
    // The exporter says metre for a value it was given in millimetres (README there).
    assert_eq!((t.values[0].lexeme.as_deref(), t.values[0].unit_ctx), (Some("0.1"), None));
    assert_eq!(t.values[0].unit, ValueUnit::Length(StepLengthUnit::M));
    let zones: Vec<_> = g.items.values().filter(|i| i.kind == PmiKind::ToleranceZone && !has_runout(i)).collect();
    assert_eq!(zones.len(), 2);
    assert!(zones.iter().all(|z| z.class == PmiClass::Semantic));
    assert!(zones.iter().any(|z| z.refs.contains(&t.entity)));
}

#[test]
fn ac7_words_qualifiers_and_names_of_a_dimension() {
    let text = |t: &fid_io_step::StepText| t.to_untrusted().as_display().to_string();
    let rep = |name: &str| {
        let g = occt(name);
        let i = g.items.values().find(|i| i.kind == PmiKind::DimensionRepresentation).unwrap().clone();
        let notes: Vec<_> = i.notes.iter().map(|n| (text(n.text.as_ref().unwrap()), n.measure.is_some())).collect();
        let names: Vec<_> = i.values.iter().map(|v| text(v.name.as_ref().unwrap())).collect();
        (notes, names)
    };
    let word = |w: &str, q: bool| (w.to_string(), q);
    assert_eq!(rep("dim_modifiers").0, [word("statistical", false), word("free state condition", false)]);
    assert_eq!(rep("dim_max").0, [word("maximum", true)]);
    assert_eq!(rep("limits"), (vec![], ["nominal value", "lower limit", "upper limit"].map(String::from).to_vec()));
}

/// The graph of `dim/<name>` with one text exchanged.
fn edited(name: &str, from: &str, to: &str) -> PmiGraph {
    let text = std::fs::read_to_string(dir().join("../dim").join(name)).unwrap();
    assert!(text.contains(from), "{from}");
    read_text(&text.replace(from, to)).unwrap()
}

#[test]
fn ac8_gaps_in_the_geometry() {
    const USAGE: &str = "#52=GEOMETRIC_ITEM_SPECIFIC_USAGE('','',#42,#20,#32);";
    let gaps = |to: &str| edited("dia_pm.stp", USAGE, to).items[&60].link_gaps.clone();
    assert_eq!(gaps(USAGE), []);
    assert_eq!(gaps(""), [42]);
    assert_eq!(gaps(&USAGE.replace("#32)", "())")), [42]);
    assert_eq!(gaps(&USAGE.replace("#32)", "(#32,#1))")), [1]);
    for geometry in [
        "FACE_SURFACE('',(),#4,.T.)",
        "EDGE_CURVE('',$,$,$,.T.)",
        "ORIENTED_EDGE('',*,*,$,.T.)",
        "TESSELLATED_FACE('')",
    ] {
        let g = edited("dia_pm.stp", "#32=ADVANCED_FACE('hole',(),#4,.T.);", &format!("#32={geometry};"));
        assert_eq!((g.items[&60].links.as_slice(), g.items[&60].link_gaps.len()), (&[32][..], 0), "{geometry}");
    }
    let ring = "#43=COMPOSITE_SHAPE_ASPECT('','',#21,.T.);\n#44=COMPOSITE_SHAPE_ASPECT('','',#21,.T.);\n\
                #45=SHAPE_ASPECT_RELATIONSHIP('','',#43,#44);\n#46=SHAPE_ASPECT_RELATIONSHIP('','',#44,#43);";
    let g = edited("dia_pm.stp", USAGE, ring);
    assert_eq!((g.items[&43].link_gaps.as_slice(), g.items[&44].link_gaps.as_slice()), (&[43][..], &[44][..]));
}

#[test]
fn ac9_qualifiers_of_every_value() {
    let tie = "#80=TYPE_QUALIFIER('maximum');\n#81=MEASURE_QUALIFICATION('n','d',#71,(#80,#99));\n#72=";
    let g = edited("dia_pm.stp", "#72=", tie);
    let notes: Vec<_> = g.items[&72].notes.iter().map(|n| (n.entity, n.measure)).collect();
    assert_eq!(notes, [(81, Some(71)), (80, Some(71))]);
    assert_eq!(g.items[&72].link_unresolved, [99]);
    // A list that is none is a fault of the file, not a value without a qualifier.
    let text = std::fs::read_to_string(dir().join("../dim/dia_pm.stp")).unwrap();
    for bad in ["MEASURE_QUALIFICATION('','',#71,#80)", "MEASURE_QUALIFICATION('','',#71,('x'))"] {
        let e = read_text(&text.replace("#72=", &format!("#81={bad};\n#72="))).unwrap_err();
        assert_eq!(e, PmiError::Malformed { entity: 81, reason: "value_qualifier" });
    }
}

#[test]
fn association_to_a_bare_shape_aspect_stays_graphic_only() {
    // A shape aspect is not a characteristic, so presenting it does not make the
    // presentation semantic.
    let g = read_fixture("aspect_association.stp");
    assert_eq!(g.items[&74].class, PmiClass::GraphicOnly);
    assert!(g.items[&74].refs.is_empty());
    assert!(g.items[&60].presented_by.is_empty());
    assert_eq!(g.items[&60].links, vec![30]);
}

#[test]
fn ac2_graphic_only() {
    let g = read_fixture("graphic_only.stp");
    assert_eq!(g.count(PmiClass::GraphicOnly), 1);
    assert_eq!(g.count(PmiClass::Semantic), 0);
    assert_eq!(g.count(PmiClass::Unsupported), 0);
    let p = g.with_class(PmiClass::GraphicOnly).next().unwrap();
    // REQ-002: no characteristic data.
    assert!(p.values.is_empty() && p.links.is_empty() && p.refs.is_empty());
}

#[test]
fn ac3_unknown_complex() {
    let g = read_fixture("unknown_complex.stp");
    let u: Vec<_> = g.with_class(PmiClass::Unsupported).collect();
    assert_eq!(u.len(), 1);
    let names: Vec<&str> = u[0].types.iter().map(Ident::as_str).collect();
    assert_eq!(
        names,
        [
            "GEOMETRIC_TOLERANCE",
            "GEOMETRIC_TOLERANCE_WITH_MODIFIERS",
            "GEOMETRIC_TOLERANCE_WITH_NO_SUCH_LEAF",
            "STRAIGHTNESS_TOLERANCE"
        ]
    );
    assert_eq!(u[0].unsupported, Some(UnsupportedReason::TypeNotSupported));
    assert!(u[0].values.is_empty());
}

#[test]
fn ac4_dangling_aspect() {
    let g = read_fixture("dangling_aspect.stp");
    let t = &g.items[&63];
    assert_eq!(t.class, PmiClass::Semantic);
    assert_eq!(t.link_unresolved, vec![999]);
    assert!(t.links.is_empty());
}

#[test]
fn ac5_completeness_against_independent_scan() {
    for (name, lines) in &expected() {
        let g = read_fixture(name);
        assert_eq!(g.items.len(), scan_count(lines), "{name}");
    }
}

#[test]
fn deterministic() {
    for name in expected().keys() {
        assert_eq!(read_fixture(name), read_fixture(name));
    }
}

const HEAD: &str = "ISO-10303-21;\nHEADER;\nFILE_DESCRIPTION((''),'2;1');\nFILE_NAME('t','',(''),(''),'','','');\n\
FILE_SCHEMA(('AP242_MANAGED_MODEL_BASED_3D_ENGINEERING_MIM_LF'));\nENDSEC;\nDATA;\n\
#10=(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.));\n\
#14=(GEOMETRIC_REPRESENTATION_CONTEXT(3)GLOBAL_UNIT_ASSIGNED_CONTEXT((#10))REPRESENTATION_CONTEXT('c','s'));\n\
#20=SHAPE_REPRESENTATION('s',(),#14);\n";

fn file(body: &str) -> Vec<u8> {
    format!("{HEAD}{body}ENDSEC;\nEND-ISO-10303-21;\n").into_bytes()
}

fn malformed(body: &str) -> (u64, &'static str) {
    match read_bytes(&file(body), &PmiOptions::default()) {
        Err(PmiError::Malformed { entity, reason }) => (entity, reason),
        other => panic!("{other:?}"),
    }
}

#[test]
fn malformed_references_fail_closed() {
    // Tolerance without its toleranced aspect.
    assert_eq!(malformed("#1=FLATNESS_TOLERANCE('f','',$);\n"), (1, "tolerance_target"));
    // Target is not a reference.
    assert_eq!(malformed("#1=FLATNESS_TOLERANCE('f','',$,5);\n"), (1, "tolerance_target"));
    // Complex tolerance without the root part.
    assert_eq!(
        malformed("#1=(FLATNESS_TOLERANCE()GEOMETRIC_TOLERANCE_WITH_MODIFIERS(()));\n"),
        (1, "tolerance_target")
    );
    // Usage whose identified item is not a reference.
    assert_eq!(
        malformed("#2=SHAPE_ASPECT('a','',$,.T.);\n#3=GEOMETRIC_ITEM_SPECIFIC_USAGE('','',#2,#20,'x');\n"),
        (3, "usage_item")
    );
    assert_eq!(
        malformed("#2=SHAPE_ASPECT('a','',$,.T.);\n#3=GEOMETRIC_ITEM_SPECIFIC_USAGE('','',#2,#20,(#20,1));\n"),
        (3, "usage_item")
    );
    assert_eq!(malformed("#3=GEOMETRIC_ITEM_SPECIFIC_USAGE('','',$,#20,#20);\n"), (3, "usage_definition"));
    // Relationship whose related side is unset.
    assert_eq!(malformed("#3=SHAPE_ASPECT_RELATIONSHIP('','',#20,$);\n"), (3, "relationship_related"));
    // Measure without a unit reference.
    assert_eq!(
        malformed(
            "#2=SHAPE_ASPECT('a','',$,.T.);\n#4=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(1.),$);\n\
             #5=FLATNESS_TOLERANCE('f','',#4,#2);\n"
        ),
        (4, "measure_unit")
    );
    // Dimension representation whose items are not a list.
    assert_eq!(
        malformed(
            "#2=SHAPE_ASPECT('a','',$,.T.);\n#6=DIMENSIONAL_SIZE(#2,'d');\n#7=SHAPE_DIMENSION_REPRESENTATION('',#2,#14);\n\
             #8=DIMENSIONAL_CHARACTERISTIC_REPRESENTATION(#6,#7);\n"
        ),
        (7, "representation_items")
    );
    // Linked callout whose contents are not a list.
    assert_eq!(
        malformed(
            "#2=SHAPE_ASPECT('a','',$,.T.);\n#9=DRAUGHTING_CALLOUT('c',#20);\n\
             #5=FLATNESS_TOLERANCE('f','',$,#2);\n#11=DRAUGHTING_MODEL_ITEM_ASSOCIATION('','',#5,#20,#9);\n"
        ),
        (9, "callout_contents")
    );
}

#[test]
fn bounds_are_enforced() {
    let body = "#2=SHAPE_ASPECT('a','',$,.T.);\n#3=SHAPE_ASPECT('b','',$,.T.);\n";
    let one = PmiOptions { max_items: 1, ..PmiOptions::default() };
    assert_eq!(read_bytes(&file(body), &one), Err(PmiError::LimitExceeded { bound: PmiBound::Items, value: 1 }));
    let two = PmiOptions { max_items: 2, ..PmiOptions::default() };
    assert_eq!(read_bytes(&file(body), &two).unwrap().items.len(), 2);
    let alloc = PmiOptions { max_alloc_bytes: 600, ..PmiOptions::default() };
    assert_eq!(read_bytes(&file(body), &alloc), Err(PmiError::LimitExceeded { bound: PmiBound::Alloc, value: 600 }));
    let work = PmiOptions { max_work: 5, ..PmiOptions::default() };
    assert_eq!(read_bytes(&file(body), &work), Err(PmiError::LimitExceeded { bound: PmiBound::Work, value: 5 }));
}

#[test]
fn self_referencing_composites_terminate() {
    // A composite aspect that is its own member, and a relationship cycle.
    let body = "#30=ADVANCED_FACE('f',(),$,.T.);\n#2=COMPOSITE_SHAPE_ASPECT('a','',$,.T.);\n\
                #3=SHAPE_ASPECT_RELATIONSHIP('','',#2,#2);\n#4=COMPOSITE_SHAPE_ASPECT('b','',$,.T.);\n\
                #5=SHAPE_ASPECT_RELATIONSHIP('','',#2,#4);\n#6=SHAPE_ASPECT_RELATIONSHIP('','',#4,#2);\n\
                #7=GEOMETRIC_ITEM_SPECIFIC_USAGE('','',#4,#20,#30);\n";
    let g = read_bytes(&file(body), &PmiOptions::default()).unwrap();
    assert_eq!(g.items[&2].links, vec![30]);
    assert_eq!(g.items[&4].links, vec![30]);
}

#[test]
fn nominal_costs_cover_the_real_sizes() {
    let u = |n: usize| u64::try_from(n).unwrap();
    // An item sits in a BTreeMap entry with its key.
    assert!(ITEM_COST >= u(std::mem::size_of::<PmiItem>() + std::mem::size_of::<u64>()));
    // Raw parameters and values sit in growing Vecs (up to twice the length).
    assert!(PARAM_COST >= u(2 * std::mem::size_of::<Param>()));
    assert!(VALUE_COST >= u(2 * std::mem::size_of::<PmiValue>()));
    assert!(IDENT_COST >= u(2 * std::mem::size_of::<Ident>()));
    assert!(LINK_COST >= u(2 * std::mem::size_of::<u64>()));
    // An index entry: key, a Vec header or a second key, and node share.
    assert!(INDEX_COST >= u(std::mem::size_of::<u64>() + std::mem::size_of::<Vec<u64>>()));
}

#[test]
fn ten_thousand_items_smoke() {
    // Performance budget 10^4 PMI items < 1 s is [unverified until measured]; this only
    // checks that a file of that size reads within the default bounds.
    let mut body = String::new();
    body.push_str("#30=ADVANCED_FACE('f',(),$,.T.);\n#40=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(0.1),#10);\n");
    for k in 0..5000u64 {
        let a = 1000 + 3 * k;
        body.push_str(&format!(
            "#{a}=SHAPE_ASPECT('a','',$,.T.);\n#{}=GEOMETRIC_ITEM_SPECIFIC_USAGE('','',#{a},#20,#30);\n\
             #{}=POSITION_TOLERANCE('p','',#40,#{a});\n",
            a + 1,
            a + 2
        ));
    }
    let start = std::time::Instant::now();
    let g = read_bytes(&file(&body), &PmiOptions::default()).unwrap();
    eprintln!("10^4 items read in {:?}", start.elapsed());
    assert_eq!(g.items.len(), 10_000);
    assert!(g.items.values().all(|i| i.links == [30]));
}

#[test]
fn ac10_a_position_with_an_undefined_part_and_bounds_of_target_shapes() {
    let text = std::fs::read_to_string(dir().join("datum_targets.stp")).unwrap();
    let g = read_text(&text.replace("#82,#83,$", "#82,#999,$")).unwrap();
    assert_eq!((g.items[&70].link_unresolved.as_slice(), g.items[&70].placements.len()), (&[999][..], 0));
    // A shape that many relationships name again and again is charged each time.
    let many: String = (1000..3000).map(|n| format!("#{n}=SHAPE_DEFINITION_REPRESENTATION(#87,#86);\n")).collect();
    let text = text.replacen("#1=", &(many + "#1="), 1);
    let opts = PmiOptions { max_alloc_bytes: 400_000, ..PmiOptions::default() };
    let e = read_bytes(text.as_bytes(), &opts).unwrap_err();
    assert_eq!(e, PmiError::LimitExceeded { bound: PmiBound::Alloc, value: 400_000 });
}

#[test]
fn ac11_radii_of_cylinders_and_spheres() {
    let text = std::fs::read_to_string(dir().join("../dim/dia_pm.stp")).unwrap();
    let sphere = "#8=SPHERICAL_SURFACE('',#2,2.5E0);\n#31=ADVANCED_FACE('right',(),#8,.T.);";
    let g = read_text(&text.replace("#31=ADVANCED_FACE('right',(),#7,.T.);", sphere)).unwrap();
    let radii: Vec<_> = g.radii.iter().map(|(f, r)| (*f, &*r.lexeme, r.unit.as_str())).collect();
    assert_eq!(radii, [(31, "2.5E0", "mm"), (32, "10.", "mm")]);
    let g = read_text(&text).unwrap();
    let planes: Vec<_> = g.planes.iter().map(|(f, p)| (*f, p.point, p.normal, p.unit.as_str())).collect();
    let up = [0.0, 0.0, 1.0];
    assert_eq!(planes, [(30, [0.0; 3], up, "mm"), (31, [0.0, 0.0, 50.0], up, "mm")]);
    // A direction of any length, and one without a length.
    let tilted = text.replace(
        "#6=AXIS2_PLACEMENT_3D('',#5,$,$)",
        "#8=DIRECTION('',(0.,-3.,4.));\n#6=AXIS2_PLACEMENT_3D('',#5,#8,$)",
    );
    assert_eq!(read_text(&tilted).unwrap().planes[&31].normal, [0.0, -0.6, 0.8]);
    assert!(!read_text(&tilted.replace("-3.,4.", "0.,0.")).unwrap().planes.contains_key(&31));
}

#[test]
fn ac12_what_no_item_uses_is_listed_once() {
    let dir = dir().join("..");
    let graph = |text: &str| read_text(text).unwrap();
    let mut files = 0;
    for part in ["read", "dim", "dat", "tol", "occt"] {
        for e in std::fs::read_dir(dir.join(part)).unwrap() {
            let path = e.unwrap().path();
            if path.extension().is_some_and(|e| e == "stp") {
                files += 1;
                assert_eq!(graph(&std::fs::read_to_string(&path).unwrap()).loose, [], "{}", path.display());
            }
        }
    }
    assert!(files > 20, "{files}");
    let more = "#80=TYPE_QUALIFIER('maximum');\n#81=MEASURE_QUALIFICATION('','',#62,(#80));\n#82=TYPE_QUALIFIER('minimum');\n#73=";
    let text = std::fs::read_to_string(dir.join("dim/dia_pm.stp")).unwrap().replace("#73=", more);
    let loose: Vec<_> = graph(&text).loose.iter().map(|l| (l.entity, l.what.as_str(), l.of)).collect();
    assert_eq!(loose, [(81, "qualification", Some(62)), (82, "qualifier", None)]);
}

#[test]
fn ac13_texts_members_and_other_forms_of_a_face() {
    let text = std::fs::read_to_string(dir().join("../dim/dia_pm.stp")).unwrap();
    let more = "#45=COMPOSITE_GROUP_SHAPE_ASPECT('','',#21,.T.);\n#46=SHAPE_ASPECT_RELATIONSHIP('','',#45,#41);\n\
                #47=SHAPE_ASPECT_RELATIONSHIP('','',#45,#40);\n#90=PROPERTY_DEFINITION('semantic text','',#45);\n\
                #91=PROPERTY_DEFINITION_REPRESENTATION(#90,#92);\n#92=REPRESENTATION('',(#93,#94),#12);\n\
                #93=DESCRIPTIVE_REPRESENTATION_ITEM('','one');\n#94=DESCRIPTIVE_REPRESENTATION_ITEM('','two');\n\
                #95=PROPERTY_DEFINITION('volume','',#45);\n#60=";
    let g = read_text(&text.replace("#60=", more)).unwrap();
    assert_eq!(g.items[&45].members, [40, 41]);
    let texts: Vec<_> = g.texts[&45].iter().map(|t| (t.entity, t.texts.len())).collect();
    assert_eq!((texts, g.texts.len()), (vec![(90, 2)], 1));
    let turned = text.replace("#42,#20,#32)", "#42,#20,#33)").replace("#40=", "#33=ORIENTED_FACE('',*,#32,.F.);\n#40=");
    assert_eq!(&*read_text(&turned).unwrap().radii[&33].lexeme, "10.");
}

#[test]
fn ac14_texts_of_callouts() {
    let text = std::fs::read_to_string(dir().join("../dim/dia_pm.stp")).unwrap();
    let made = |shows: &[u64], name: &str, item: &str| {
        let links: String =
            shows.iter().map(|n| format!("#16{n}=DRAUGHTING_MODEL_ITEM_ASSOCIATION('','',#{n},$,#159);\n")).collect();
        let more = format!(
            "#90=PROPERTY_DEFINITION('{name}','',#158);\n#91=PROPERTY_DEFINITION_REPRESENTATION(#90,#92);\n\
             #92=REPRESENTATION('',(#93,#94),#12);\n#93=DESCRIPTIVE_REPRESENTATION_ITEM('{item}','TXT\\\\wBOTH');\n\
             #94=DESCRIPTIVE_REPRESENTATION_ITEM('font','other');\n\
             #158=CHARACTERIZED_ITEM_WITHIN_REPRESENTATION('','',#159,$);\n#159=DRAUGHTING_CALLOUT('',());\n{links}#60="
        );
        read_text(&text.replacen("#60=", &more, 1)).unwrap()
    };
    let names = [
        ("pmi validation property", "equivalent unicode string"),
        ("PMI Validation Property ", " Equivalent Unicode String"),
    ];
    for (name, item) in names {
        let g = made(&[60, 42], name, item);
        assert_eq!(g.callouts.len(), 1);
        let c = &g.callouts[0];
        assert_eq!(
            (c.entity, c.on, c.about.as_slice(), c.what),
            (90, 158, &[42, 60][..], fid_io_pmi::CalloutKind::Text)
        );
        assert!(g.texts.is_empty());
        let g = made(&[42], name, item);
        assert_eq!((g.callouts[0].about.as_slice(), g.texts[&42].len(), g.texts[&42][0].entity), (&[42][..], 1, 90));
    }
    assert!(made(&[60], "pmi validation", "equivalent unicode string").callouts.is_empty());
    assert!(made(&[60], "pmi validation property", "unicode").callouts.is_empty());
    let semantic = text.replacen("#60=", "#90=PROPERTY_DEFINITION(' Semantic Text ','',#42);\n#60=", 1);
    assert_eq!(read_text(&semantic).unwrap().texts[&42].len(), 1);
}
