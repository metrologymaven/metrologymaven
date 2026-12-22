//! Acceptance tests of `VIZ.VIEW.VISIB.MODEL` against `fixtures/viz/visib-cases`, whose expected
//! sets come from a separate Python evaluation.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use fid_canon::CValue as V;
use fid_view::state::{default_view_state, parse, parse_canonical, EntityId, ViewState, ViewStateError};
use fid_view::visib::model::*;
use std::time::Instant;

fn at<'a>(v: &'a V, key: &str) -> &'a V {
    let V::Obj(o) = v else { panic!("{v:?}") };
    &o[key]
}
fn list(v: &V) -> &[V] {
    let V::Arr(a) = v else { panic!("{v:?}") };
    a
}
fn text(v: &V) -> &str {
    let V::Str(s) = v else { panic!("{v:?}") };
    s
}
fn id(v: &V) -> EntityId {
    EntityId::parse(text(v)).unwrap()
}

struct Entity {
    id: EntityId,
    kind: String,
    name: String,
    status: String,
    tags: Vec<String>,
    bounds: [[f64; 3]; 2],
}
impl Entity {
    fn facts(&self) -> EntityFacts<'_> {
        EntityFacts {
            id: self.id,
            kind: &self.kind,
            status: &self.status,
            name: &self.name,
            tags: &self.tags,
            bounds: Some(self.bounds),
        }
    }
}

fn fixture() -> (Vec<Entity>, V) {
    let doc = fid_canon::parse(include_bytes!("../../../fixtures/viz/visib-cases/cases.json")).unwrap();
    let corner = |v: &V| {
        let n: Vec<f64> = list(v).iter().map(|v| if let V::Num(n) = v { *n } else { panic!("{v:?}") }).collect();
        [n[0], n[1], n[2]]
    };
    let entity = |v: &V| Entity {
        id: id(at(v, "id")),
        kind: text(at(v, "kind")).into(),
        name: text(at(v, "name")).into(),
        status: text(at(v, "status")).into(),
        tags: list(at(v, "tags")).iter().map(|t| text(t).to_string()).collect(),
        bounds: [corner(&list(at(v, "bounds"))[0]), corner(&list(at(v, "bounds"))[1])],
    };
    (list(at(&doc, "entities")).iter().map(entity).collect(), at(&doc, "cases").clone())
}

/// The view of a case, read from its JSON form.
fn view(case: &V) -> ViewState {
    let mut state = fid_canon::parse(&default_view_state(640, 480).to_canonical_bytes().unwrap()).unwrap();
    let V::Obj(o) = &mut state else { panic!() };
    for key in ["visibility", "filters", "layers"] {
        if key == "visibility" || !list(at(case, key)).is_empty() {
            o.insert(key.into(), at(case, key).clone());
        }
    }
    parse(&fid_canon::to_canonical_bytes(&state).unwrap()).unwrap()
}

#[test]
fn ac1_forty_cases_give_the_expected_sets() {
    let (mut entities, cases) = fixture();
    let cases = list(&cases);
    assert_eq!(cases.len(), 40);
    for case in cases {
        let kept: Vec<String> = entities.iter().map(|e| e.status.clone()).collect();
        for stale in list(at(case, "stale")) {
            entities.iter_mut().find(|e| e.id == id(stale)).unwrap().status = "stale".into();
        }
        let view = view(case);
        let expected: Vec<EntityId> = list(at(case, "visible")).iter().map(id).collect();
        let name = text(at(case, "name"));
        assert_eq!(visible_entities(&view, entities.iter().map(Entity::facts)), expected, "{name}");
        // The order of the document does not matter (REQ-005).
        assert_eq!(visible_entities(&view, entities.iter().rev().map(Entity::facts)), expected, "{name}");
        entities.iter_mut().zip(kept).for_each(|(e, s)| e.status = s);
    }
}

#[test]
fn ac2_an_explicit_rule_beats_a_layer_and_stale_is_its_own_status() {
    let (_, cases) = fixture();
    // The two sentences of AC-2 are cases of the fixture; this checks that they are what they say.
    let case = |name: &str| list(&cases).iter().find(|c| text(at(c, "name")) == name).unwrap().clone();
    let shown = case("shown over a hidden layer");
    let rule = &list(at(&shown, "visibility"))[0];
    assert!(list(at(&shown, "visible")).contains(at(rule, "entity")));
    let hidden = case("hide nonconforming, one of them stale");
    assert!(list(at(&hidden, "visible")).contains(&list(at(&hidden, "stale"))[0]));
    let stale = case("hide stale");
    assert!(!list(at(&stale, "visible")).contains(&list(at(&stale, "stale"))[0]));
}

#[test]
fn ac3_long_patterns_are_refused_and_matching_never_goes_back() {
    let long = "a".repeat(300);
    assert_eq!(Glob::new(&long), Err(QueryError::PatternTooLong { chars: 300 }));
    assert_eq!(EntityQuery::parse(&format!("name = {long}")).unwrap_err().code(), "PatternTooLong");
    assert!(Glob::new(&"é".repeat(256)).unwrap().matches(&"é".repeat(256)));
    assert!(!Glob::new(&"é".repeat(256)).unwrap().matches(&"é".repeat(255)));
    let name = "a".repeat(10_000);
    let best = |pattern: &str| {
        let glob = Glob::new(pattern).unwrap();
        (0..5)
            .map(|_| {
                let start = Instant::now();
                assert!(!glob.matches(&name));
                start.elapsed()
            })
            .min()
            .unwrap()
    };
    let hard = best("a*a*a*a*a*b");
    println!("a*a*a*a*a*b over 10^4 characters: {hard:?}");
    // The budget is for the shipped, optimised build.
    if !cfg!(debug_assertions) {
        assert!(hard.as_micros() < 1000, "{hard:?}");
    }
    // Linear: a pattern with 127 stars costs about what one with a single star does.
    let many = best(&("a*".repeat(127) + "b"));
    assert!(many < 8 * best("a*b"), "{many:?}");
}

#[test]
fn globs_match_whole_names() {
    for (pattern, name, hit) in [
        ("", "", true),
        ("", "a", false),
        ("*", "", true),
        ("a", "ab", false),
        ("a*c", "abbbc", true),
        ("a*c", "abbbcd", false),
        ("*b*", "abc", true),
        ("??", "é漢", true),
        ("??", "é", false),
        ("**a**", "xa", true),
        ("a?c*", "abcabc", true),
        ("[a]", "a", false),
    ] {
        assert_eq!(Glob::new(pattern).unwrap().matches(name), hit, "{pattern} on {name}");
    }
}

#[test]
fn ac4_the_stored_view_holds_queries_in_one_form_and_no_render_ids() {
    let (_, cases) = fixture();
    let mut filters = 0;
    for case in list(&cases) {
        let view = view(case);
        let bytes = view.to_canonical_bytes().unwrap();
        assert_eq!(parse_canonical(&bytes).unwrap(), view);
        let doc = String::from_utf8(bytes).unwrap();
        assert!(!doc.contains("render"), "{doc}");
        for (stored, filter) in list(at(case, "filters")).iter().zip(&view.filters) {
            filters += 1;
            let text = filter.query.text();
            assert_eq!(EntityQuery::parse(&text).unwrap(), filter.query);
            assert_eq!(EntityQuery::parse(self::text(at(stored, "query"))).unwrap().text(), text);
        }
    }
    assert!(filters > 30);
    let same = |a: &str, b: &str| {
        assert_eq!(EntityQuery::parse(a).unwrap().text(), EntityQuery::parse(b).unwrap().text());
    };
    same("type=mesh,part and status = stale", "status = \"stale\" and type = part, mesh, part");
    same("within = -0 0 0 1 1 1.0", "within = 0 0 0 1 1 1");
    same("name = a**b", "name = a*b");
}

#[test]
fn a_view_without_filters_keeps_the_bytes_it_had() {
    let bytes = default_view_state(8, 8).to_canonical_bytes().unwrap();
    let doc = String::from_utf8(bytes).unwrap();
    assert!(!doc.contains("filters") && !doc.contains("layers"));
}

#[test]
fn bad_queries_and_views_are_refused() {
    for text in [
        "",
        "mesh",
        "type",
        "type =",
        "type = a,",
        "type = , a",
        "type = a b",
        "colour = red",
        "status = good",
        "id = 7",
        "within = 0 0 0 1 1",
        "within = 0 0 0 1 1 x",
        "within = 1 0 0 0 1 1",
        "within = 0 0 0 1 1 NaN",
        "type = a and",
        "type = a and type = b",
        "name = \"a",
        "name = \"a\\n\"",
        "type = a or tag = b",
    ] {
        assert_eq!(EntityQuery::parse(text).unwrap_err().code(), "QueryInvalid", "{text}");
    }
    let filter = |id, query| ExplorerFilter { id, query, action: FilterAction::Hide };
    let mesh = || EntityQuery::parse("type = mesh").unwrap();
    let mut view = default_view_state(8, 8);
    view.filters = vec![filter(1, mesh()), filter(1, mesh())];
    assert_eq!(view.validate(), Err(ViewStateError::DuplicateKey { field: "filters[1].id".into() }));
    view.filters = vec![filter(1, EntityQuery::of_ids([]))];
    assert_eq!(view.validate().unwrap_err().code(), "malformed");
    view.filters = (0..65).map(|i| filter(i, mesh())).collect();
    assert_eq!(view.validate().unwrap_err().code(), "limit_exceeded");
}

#[test]
fn a_hundred_thousand_entities_and_twenty_filters() {
    let names: Vec<String> = (0..100_000).map(|i| format!("Bore {i}")).collect();
    let facts = |i: usize| EntityFacts {
        id: EntityId::from_bytes((i as u128 + 1).to_be_bytes()),
        kind: "feature.bore",
        status: "CONFORMS",
        name: &names[i],
        tags: &[],
        bounds: None,
    };
    let mut view = default_view_state(8, 8);
    for i in 0..20 {
        let query = EntityQuery::parse(&format!("name = *{i}7")).unwrap();
        view.filters.push(ExplorerFilter { id: i, query, action: FilterAction::Hide });
    }
    let start = Instant::now();
    let seen = visible_entities(&view, (0..names.len()).map(facts));
    println!("10^5 entities, 20 name filters: {:?}", start.elapsed());
    // 07, 17, .. 97 as the last two digits, and 107 .. 197 lie within those.
    assert_eq!(seen.len(), 90_000 + 1);
}
