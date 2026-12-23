//! A length that names its own unit is not converted a second time by the `unit` of the call.
#![allow(clippy::unwrap_used, clippy::panic)]
use fid_align::{rps_run::*, workspace::Workspace, PrincipalKind, WITH_UNIT};
use fid_canon::{parse, CValue as V};
use fid_dep::{EdgesSet, ElementState};
use fid_uuid::Uuid;

fn json(s: &str) -> V {
    parse(s.as_bytes()).unwrap()
}
fn with(call: &V, more: &[(&str, &str)]) -> V {
    let V::Obj(mut o) = call.clone() else { panic!() };
    for (k, v) in more {
        o.insert((*k).into(), json(v));
    }
    V::Obj(o)
}
fn key(i: usize) -> Uuid {
    Uuid::from_u128(0x52bdf615_0153_7098_9000_000000000000 + i as u128)
}
fn sources() -> Sources {
    let mut out = Sources::default();
    let digest = fid_types::Digest::from([7; 32]);
    for (i, (nominal, direction)) in HITS.into_iter().enumerate() {
        let measured = [0, 1, 2].map(|k| nominal[k] + 1e-4 * direction[k]);
        let hit = Hit { digest, measured, nominal, direction };
        out.hits.insert(key(i), hit);
    }
    out
}
/// The project knows the elements of [`HITS`].
fn known(w: &mut Workspace) {
    for i in 0..HITS.len() {
        w.edges.apply(&[EdgesSet::new(key(i), vec![]).unwrap()]).unwrap();
        w.states.insert(key(i), ElementState::Current);
    }
}
const HITS: [([f64; 3], [f64; 3]); 6] = [
    ([0.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
    ([0.1, 0.0, 0.0], [0.0, 0.0, 1.0]),
    ([0.0, 0.1, 0.0], [0.0, 0.0, 1.0]),
    ([0.0, 0.0, 0.02], [0.0, 1.0, 0.0]),
    ([0.1, 0.0, 0.02], [0.0, 1.0, 0.0]),
    ([0.0, 0.05, 0.02], [1.0, 0.0, 0.0]),
];

/// The commands with a `unit` are these, and every length beside it is tried: stated in millimetres with
/// `unit` in millimetres it is the same as in metres, and as a plain number in millimetres.
#[test]
fn a_length_with_a_unit_is_converted_once() {
    let mut defs = fid_align::command_defs().unwrap();
    defs.extend(fid_align::workspace::command_defs().unwrap());
    let mut found = Vec::new();
    for def in &defs {
        let V::Obj(schema) = &def.params_schema else { panic!() };
        let Some(V::Obj(properties)) = schema.get("properties") else { continue };
        if !properties.contains_key("unit") {
            continue;
        }
        let command = format!("{}@{}", def.id, def.major);
        let group = |r: std::ops::Range<usize>| {
            let rows = r.map(|i| format!(r#"{{"point":"{}"}}"#, key(i))).collect::<Vec<_>>();
            format!("[{}]", rows.join(","))
        };
        let row = |(i, (n, d)): (usize, ([f64; 3], [f64; 3]))| {
            let n = n.map(|x| x * 1e3);
            format!(
                r#"{{"name":"p{i}","nominal":{n:?},"vector":{d:?},"locked":true,"source":{{"Hit":{{"element":"{}"}}}}}}"#,
                key(i)
            )
        };
        let call = match command.as_str() {
            "align.create_frame@1" => json(r#"{"name":"f","mode":"nested"}"#),
            ITERATIVE => json(&format!(
                r#"{{"primary":{},"secondary":{},"tertiary":{}}}"#,
                group(0..3),
                group(3..5),
                group(5..6)
            )),
            VECTOR => {
                let rows = HITS.into_iter().enumerate().map(row).collect::<Vec<_>>().join(",");
                json(&format!(r#"{{"points":[{rows}]}}"#))
            }
            other => panic!("{other} has a `unit`: try its lengths here"),
        };
        let run = |more: &[(&str, &str)]| {
            let actor = Actor { principal: "qa-1", kind: PrincipalKind::Human, session: None };
            let mut w = Workspace::default();
            known(&mut w);
            let (before, call) = (w.clone(), with(&call, more));
            let id = key(200);
            let made = if command == "align.create_frame@1" {
                w.execute_by(&command, Some(id), &call, Some(&actor), &Default::default())
            } else {
                w.run_rps(&command, Some(id), &call, &sources(), actor.clone())
            };
            if made.is_ok() {
                let mut again = before;
                for event in w.journal() {
                    match command.as_str() {
                        "align.create_frame@1" => again.replay(event).map(|_| ()).unwrap(),
                        _ => again.replay_rps(event, &sources()).map(|_| ()).unwrap(),
                    }
                }
                assert_eq!(again.journal(), w.journal());
            }
            made
        };
        // What a run was made with, without how it was written.
        let used = |v: &V| {
            let V::Obj(o) = v else { panic!() };
            let si = |v: &V| if let V::Obj(o) = v { Some(o["si"].clone()) } else { None };
            match o.get("parameters") {
                Some(V::Obj(p)) => p.values().filter_map(si).collect::<Vec<_>>(),
                _ => vec![o["transform"].clone()],
            }
        };
        let mut lengths = 0;
        for (name, property) in properties {
            let V::Obj(property) = property else { panic!() };
            let list =
                matches!(property.get("items"), Some(V::Obj(i)) if i.contains_key("x-quantity") && name == "translate");
            if !list && property.get("x-quantity") != Some(&V::Str("length".into())) {
                continue;
            }
            lengths += 1;
            let value = |one: &str| if list { format!("[{one},{one},{one}]") } else { one.to_string() };
            let stated = |v: &str, u: &str| value(&format!(r#"{{"value":"{v}","unit":"{u}"}}"#));
            let mm = ("unit", r#""mm""#);
            // The points of a vector run are plain numbers in millimetres, so `unit` has something to be for.
            let metres = [(name.as_str(), &*stated("0.004", "m")), mm];
            let expected = used(&run(&metres[..if command == VECTOR { 2 } else { 1 }]).unwrap());
            for (what, more) in [
                ("with units", vec![(name.as_str(), stated("4", "mm"))]),
                ("with units and `unit`", vec![(name.as_str(), stated("4", "mm")), ("unit", mm.1.into())]),
                ("with another unit", vec![(name.as_str(), stated("4000", "um"))]),
                ("a number and `unit`", vec![(name.as_str(), value("4")), ("unit", mm.1.into())]),
            ] {
                let mut more = more;
                if command == VECTOR && more.len() == 1 {
                    more.push(("unit", mm.1.into()));
                }
                let more: Vec<_> = more.iter().map(|(k, v)| (*k, v.as_str())).collect();
                assert_eq!(used(&run(&more).unwrap()), expected, "{command} {name}: {what}");
            }
            if command != VECTOR {
                // No number is left for `unit`, and it says something else.
                let e = run(&[(name, &stated("4", "mm")), ("unit", r#""in""#)]).unwrap_err();
                assert_eq!(e.code, "unit_conflict", "{command} {name}");
            }
            // An angle is no length.
            assert!(run(&[(name, &stated("4", "deg"))]).is_err());
        }
        if command == VECTOR {
            // The nominals of the points: plain with `unit`, and each with its own.
            let rows = |entry: &dyn Fn(f64) -> String| {
                let row = |(i, (n, d)): (usize, ([f64; 3], [f64; 3]))| {
                    let n = n.map(|x| entry(x * 1e3)).join(",");
                    format!(
                        r#"{{"name":"p{i}","nominal":[{n}],"vector":{d:?},"locked":true,"source":{{"Hit":{{"element":"{}"}}}}}}"#,
                        key(i)
                    )
                };
                format!("[{}]", HITS.into_iter().enumerate().map(row).collect::<Vec<_>>().join(","))
            };
            // Without how they were written, which stays with the result.
            let same = |v: V| {
                let V::Obj(o) = v else { panic!() };
                ["transform", "deviations", "history"].map(|k| o[k].clone())
            };
            let plain = same(run(&[("unit", r#""mm""#)]).unwrap());
            let mm = rows(&|x| format!(r#"{{"value":"{x}","unit":"mm"}}"#));
            let um = rows(&|x| format!(r#"{{"value":"{}","unit":"um"}}"#, x * 1e3));
            for own in [mm, um] {
                assert_eq!(same(run(&[("points", &own)]).unwrap()), plain, "{own}");
            }
        }
        assert!(lengths > 0, "{command}");
        found.push(command);
    }
    found.sort();
    assert_eq!(found, WITH_UNIT);
}

/// Plain numbers are metres. Millimetres that nobody named as such made a fit that settled 80 m off; now the distances
/// between the nominal points are held against those between the measured ones.
#[test]
fn nominal_points_in_another_unit_are_refused() {
    let actor = Actor { principal: "user:a", kind: PrincipalKind::Human, session: None };
    let run = |command: &str, factor: f64, more: &str| {
        let row = |i: usize| {
            let n = HITS[i].0.map(|x| x * factor);
            let v = HITS[i].1;
            if command == ITERATIVE {
                return format!(r#"{{"point":"{}","nominal":{n:?},"direction":{v:?}}}"#, key(i));
            }
            let source = format!(r#"{{"Hit":{{"element":"{}"}}}}"#, key(i));
            format!(r#"{{"name":"p{i}","nominal":{n:?},"vector":{v:?},"locked":true,"source":{source}}}"#)
        };
        let rows = |of: std::ops::Range<usize>| of.map(row).collect::<Vec<_>>().join(",");
        let points = if command == ITERATIVE {
            format!(r#""primary":[{}],"secondary":[{}],"tertiary":[{}]"#, rows(0..3), rows(3..5), rows(5..6))
        } else {
            format!(r#""points":[{}]"#, rows(0..6))
        };
        let mut w = Workspace::default();
        known(&mut w);
        w.run_rps(command, Some(key(200)), &json(&format!("{{{points}{more}}}")), &sources(), actor.clone())
    };
    for command in [ITERATIVE, VECTOR] {
        run(command, 1.0, "").unwrap();
        run(command, 1000.0, r#","unit":"mm""#).unwrap();
        for (factor, more, other) in [(1000.0, "", "mm"), (1.0, r#","unit":"mm""#, "m"), (1.0 / 0.0254, "", "mm")] {
            let e = run(command, factor, more).unwrap_err();
            assert_eq!(e.code, "unit_mismatch", "{command} {factor} {more}");
            assert!(format!("{e:?}").contains(&format!("`--unit {other}`")), "{e:?}");
        }
        let e = run(command, 1.0, r#","search_length":"70mm""#).unwrap_err();
        assert!(e.code == "invalid_params" && format!("{e:?}").contains("--unit mm"), "{e:?}");
    }
}

/// An older version kept the sign of a typed zero in the result and not in the parameters, so that it could not
/// read its own entry again, and no alignment of the project after it.
#[test]
fn an_entry_with_the_sign_of_a_zero_can_be_read() {
    let zeros = |zero: f64, r: [f64; 3]| V::Arr(r.map(|x| V::Num(if x == 0.0 { zero } else { x })).to_vec());
    let signed = r#""si_hex":"8000000000000000","text":"-0""#;
    // The record of a length as the older version made it.
    let older = |w: &Workspace| {
        let entry = String::from_utf8(w.journal().last().unwrap().clone()).unwrap();
        entry.replace(r#""si_hex":"0000000000000000","text":"-0""#, signed)
    };
    let frame = |member: &str, value: V| {
        let V::Obj(mut o) = json(r#"{"mode":"nested","name":"f"}"#) else { panic!() };
        o.insert(member.into(), value);
        V::Obj(o)
    };
    let rows = |zero| V::Arr([[0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]].map(|r| zeros(zero, r)).to_vec());
    for (call, sign) in [
        (frame("rotation", rows(-0.0)), "0x8000000000000000"),
        (frame("translate", zeros(-0.0, [0.0, 0.0, 1.0])), signed),
    ] {
        let mut made = Workspace::default();
        made.execute("align.create_frame@1", Some(key(1)), &call).unwrap();
        let entry = older(&made);
        assert!(entry.contains(sign), "this test needs such an entry: {entry}");
        Workspace::default().replay(entry.as_bytes()).unwrap();
        // Any other difference is still one.
        for (from, to) in [
            ("0x3ff0000000000000", "0x3ff0000000000001"),
            ("0x3ff0000000000000", "0x0000000000000000"),
            ("0x8000000000000000", "0x8000000000000001"),
            ("8000000000000000\",\"text\":\"-0", "8000000000000000\",\"text\":\"0.0"),
            ("8000000000000000\",\"text\":\"-0\",\"unit\":\"m", "8000000000000000\",\"text\":\"-0\",\"unit\":\"mm"),
        ] {
            let other = entry.replace(from, to);
            assert!(other == entry || Workspace::default().replay(other.as_bytes()).is_err(), "{from} {to}");
        }
    }
    for command in [VECTOR, ITERATIVE] {
        let row = |(i, (n, d)): (usize, ([f64; 3], [f64; 3]))| {
            let hit = format!(r#"{{"Hit":{{"element":"{}"}}}}"#, key(i));
            let (row, direction) = match command {
                VECTOR => (format!(r#"{{"name":"p{i}","locked":true,"source":{hit}}}"#), "vector"),
                _ => (format!(r#"{{"point":"{}"}}"#, key(i)), "direction"),
            };
            let V::Obj(mut o) = json(&row) else { panic!() };
            o.insert("nominal".into(), zeros(-0.0, n));
            o.insert(direction.into(), zeros(-0.0, d));
            V::Obj(o)
        };
        let rows: Vec<V> = HITS.into_iter().enumerate().map(row).collect();
        let part = |name: &str, r: std::ops::Range<usize>| (name.to_string(), V::Arr(rows[r].to_vec()));
        let call = V::Obj(match command {
            VECTOR => [part("points", 0..6)].into(),
            _ => [part("primary", 0..3), part("secondary", 3..5), part("tertiary", 5..6)].into(),
        });
        let mut made = Workspace::default();
        for i in 0..HITS.len() {
            made.edges.apply(&[EdgesSet::new(key(i), vec![]).unwrap()]).unwrap();
            made.states.insert(key(i), ElementState::Current);
        }
        let mut again = made.clone();
        let actor = Actor { principal: "qa-1", kind: PrincipalKind::Human, session: None };
        made.run_rps(command, Some(key(200)), &call, &sources(), actor).unwrap();
        let entry = older(&made);
        assert!(entry.contains(signed), "this test needs such an entry: {entry}");
        let other = entry.replace("0x3ff0000000000000", "0x3ff0000000000001");
        assert!(other != entry && again.replay_rps(other.as_bytes(), &sources()).is_err());
        again.replay_rps(entry.as_bytes(), &sources()).unwrap();
    }
}

/// `-0` as a text means the place 0 as well, however it is spelled. The parameters keep what was written, and an
/// entry of an older version, which kept the sign in the result, can be read.
#[test]
fn a_zero_as_a_text_has_no_sign_either() {
    for text in ["-0", "-0.0", "-0.00", "-0e0", "-.0"] {
        let mut made = Workspace::default();
        let call = format!(
            r#"{{"mode":"nested","name":"f","translate":[{{"unit":"mm","value":"{text}"}},{{"unit":"mm","value":"1"}},0]}}"#
        );
        if made.execute("align.create_frame@1", Some(key(1)), &json(&call)).is_err() {
            assert!(["-0e0", "-.0"].contains(&text), "{text}");
            continue;
        }
        let entry = String::from_utf8(made.journal().last().unwrap().clone()).unwrap();
        assert!(!entry.contains("8000000000000000"), "{entry}");
        assert!(entry.contains(&format!(r#"{{"unit":"mm","value":"{text}"}}"#)), "{entry}");
        let record = |si: &str| format!(r#""si_hex":"{si}","text":"{text}""#);
        let place = |si: &str| format!(r#""{si}","0x3f50624dd2f1a9fc""#);
        let older = entry
            .replace(&record("0000000000000000"), &record("8000000000000000"))
            .replace(&place("0x0000000000000000"), &place("0x8000000000000000"));
        assert_eq!(older.matches("8000000000000000").count(), 2, "{older}");
        Workspace::default().replay(older.as_bytes()).unwrap();
        // The text of the record is still that of the parameters.
        let other = older.replace(&record("8000000000000000"), r#""si_hex":"8000000000000000","text":"-0.000""#);
        assert!(Workspace::default().replay(other.as_bytes()).is_err(), "{text}");
    }
}
