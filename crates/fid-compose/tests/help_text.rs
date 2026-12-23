//! `fid <domain> <command> --help` says everything that the registry says of the parameters.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_bus::error::BusError;
use fid_bus::unit::Normalised;
use fid_bus::validate::{Compiled, Hooks, RefLookup};
use fid_canon::CValue;
use fid_cli::args::{Args, HandleReader};
use fid_cli::dispatch::ArgParser;
use fid_compose::{workspace_params, workspace_tree, workspace_tree_for};

fn words(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
fn the_help_has_every_description_and_choice_of_the_registry() {
    let catalogue = fid_registry_build::workspace_catalogue().unwrap();
    let manifest = fid_registry_build::build_workspace(&catalogue).unwrap();
    let CValue::Obj(m) = fid_canon::parse(&manifest.bytes).unwrap() else { panic!() };
    let CValue::Arr(commands) = &m["commands"] else { panic!() };
    let tree = workspace_tree().unwrap();
    let (mut texts, mut examples) = (0, 0);
    for c in commands {
        let CValue::Obj(c) = c else { panic!() };
        let (CValue::Str(id), CValue::Num(major), CValue::Obj(schema)) = (&c["id"], &c["major"], &c["params_schema"])
        else {
            panic!()
        };
        let Some(cmd) = tree.domains.values().flatten().find(|t| t.command_id == *id) else { continue };
        let major = cmd.majors.iter().find(|m| f64::from(m.major) == *major).unwrap();
        let help = tree.render_command_help(cmd, major, Some(&c["params_schema"]));
        let flat = words(&help);
        let Some(CValue::Obj(properties)) = schema.get("properties") else { continue };
        for (name, p) in properties {
            let CValue::Obj(p) = p else { panic!() };
            if let Some(CValue::Str(text)) = p.get("description") {
                assert!(flat.contains(&words(text)), "{id}: {name}\n{help}");
                texts += 1;
            }
            if let Some(CValue::Arr(choices)) = p.get("enum") {
                for choice in choices {
                    let CValue::Str(choice) = choice else { continue };
                    assert!(flat.contains(choice.as_str()), "{id}: {name}: {choice}\n{help}");
                }
            }
        }
        // An example in the registry is a call that can be typed.
        if let Some(CValue::Arr(all)) = schema.get("examples") {
            for e in all {
                let CValue::Obj(e) = e else { panic!("{id}: an example is not an object") };
                assert!(e.keys().all(|k| properties.contains_key(k)), "{id}: the example has unknown parameters");
                if let Some(CValue::Arr(required)) = schema.get("required") {
                    assert!(required.iter().all(|r| matches!(r, CValue::Str(r) if e.contains_key(r))), "{id}: example");
                }
            }
            assert_eq!(help.matches("Example:").count(), all.len(), "{id}: an example is not in the help");
            examples += all.len();
        }
    }
    assert!(texts > 600, "{texts}");
    println!("{texts} descriptions, {examples} examples");
}

/// A person types the example of a help page as it stands there, and every value of it is read.
#[test]
fn every_example_can_be_typed() {
    let catalogue = fid_registry_build::workspace_catalogue().unwrap();
    let manifest = fid_registry_build::build_workspace(&catalogue).unwrap();
    let CValue::Obj(m) = fid_canon::parse(&manifest.bytes).unwrap() else { panic!() };
    let CValue::Arr(commands) = &m["commands"] else { panic!() };
    let schema = |id: &str, major: u32| {
        commands.iter().find_map(|c| {
            let CValue::Obj(c) = c else { panic!() };
            let same = c["id"] == CValue::Str(id.to_owned()) && c["major"] == CValue::Num(f64::from(major));
            same.then(|| &c["params_schema"])
        })
    };
    let tree = workspace_tree().unwrap();
    let mut args = Args { stdin: &mut std::io::empty(), handles: &mut NoFiles };
    let (mut seen, mut wrong) = (0, Vec::new());
    for cmd in tree.domains.values().flatten() {
        for major in &cmd.majors {
            let id = &cmd.command_id;
            let help = tree.render_command_help(cmd, major, schema(id, major.major));
            let Some((_, rest)) = help.split_once("\nExample:\n") else { continue };
            let line = rest.lines().next().unwrap();
            for part in line.split(" --").skip(1) {
                let (flag, value) = part.split_once(' ').unwrap_or((part, ""));
                let name = flag.replace('-', "_");
                // Behind `--params` are the values that no shell takes: they are read below, like all others.
                if flag == "params" {
                    continue;
                }
                let Some(param) = major.params.iter().find(|p| p.name == name) else {
                    wrong.push(format!("{id}: {line}: there is no --{flag}"));
                    continue;
                };
                if let Err(e) = args.array_items(param, value.trim_matches('"')) {
                    wrong.push(format!("{id}: {line}: {}", e.error.unwrap().message));
                }
                seen += 1;
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    assert!(seen > 100, "{seen}");
}

/// The example of every command is a call that the bus takes, whether it is typed or in a file. What the words in
/// capitals stand for cannot be known, so they are named here and not passed over.
#[test]
fn every_example_is_a_call() {
    let catalogue = fid_registry_build::workspace_catalogue().unwrap();
    let manifest = fid_registry_build::build_workspace(&catalogue).unwrap();
    let CValue::Obj(m) = fid_canon::parse(&manifest.bytes).unwrap() else { panic!() };
    let CValue::Arr(commands) = &m["commands"] else { panic!() };
    let (mut seen, mut wrong) = (0, Vec::new());
    for c in commands {
        let CValue::Obj(c) = c else { panic!() };
        let (CValue::Str(id), CValue::Obj(schema)) = (&c["id"], &c["params_schema"]) else { panic!() };
        let Some(CValue::Arr(all)) = schema.get("examples") else { continue };
        let compiled = Compiled::compile(&without_refs(&c["params_schema"])).unwrap();
        for example in all {
            seen += 1;
            if let Err(e) = compiled.evaluate(&filled(example), &Units(&catalogue)) {
                wrong.push(format!("{id}: {}: {} {}", json(example), e.pointer, e.message));
            }
        }
    }
    assert!(wrong.is_empty(), "{} of {seen}: {wrong:#?}", wrong.len());
    assert!(seen > 40, "{seen}");
}

fn json(v: &CValue) -> String {
    String::from_utf8(fid_canon::to_canonical_bytes(v).unwrap()).unwrap()
}

/// `v` with an ID in the place of each word that stands for one, such as `ELEMENT_ID`.
fn filled(v: &CValue) -> CValue {
    match v {
        CValue::Str(s) if s.ends_with("_ID") => CValue::Str("0190aaaa-0000-7000-8000-000000000001".into()),
        CValue::Str(s) if s.ends_with("_DIGEST") => CValue::Str(format!("sha256:{}", "0".repeat(64))),
        CValue::Arr(all) => CValue::Arr(all.iter().map(filled).collect()),
        CValue::Obj(o) => CValue::Obj(o.iter().map(|(k, v)| (k.clone(), filled(v))).collect()),
        v => v.clone(),
    }
}

/// A schema that does not ask whether the project has the things that are named: an example has no project.
fn without_refs(v: &CValue) -> CValue {
    match v {
        CValue::Arr(all) => CValue::Arr(all.iter().map(without_refs).collect()),
        CValue::Obj(o) => {
            CValue::Obj(o.iter().filter(|(k, _)| *k != "x-ref").map(|(k, v)| (k.clone(), without_refs(v))).collect())
        }
        v => v.clone(),
    }
}

struct Units<'a>(&'a fid_registry::Catalogue);

impl Hooks for Units<'_> {
    fn literal(&self, kind: &str, value: &CValue) -> Result<Normalised, BusError> {
        fid_bus::unit::normalise_value(value, kind, self.0)
    }
    fn entity(&self, _: &str) -> RefLookup {
        RefLookup::Missing
    }
}

struct NoFiles;

impl HandleReader for NoFiles {
    fn open<'a>(&'a mut self, _: &str) -> Result<Box<dyn std::io::Read + 'a>, String> {
        Err("no files here".into())
    }
}

/// D-072: nothing in this program waits for a person, so no text of these commands may say so.
#[test]
fn no_uncertainty_command_says_that_it_waits_for_a_person() {
    let catalogue = fid_registry_build::workspace_catalogue().unwrap();
    let manifest = fid_registry_build::build_workspace(&catalogue).unwrap();
    let CValue::Obj(m) = fid_canon::parse(&manifest.bytes).unwrap() else { panic!() };
    let CValue::Arr(commands) = &m["commands"] else { panic!() };
    let mut seen = 0;
    for c in commands {
        let CValue::Obj(o) = c else { panic!() };
        let CValue::Str(id) = &o["id"] else { panic!() };
        if !["unc.", "decide.", "rdl."].iter().any(|d| id.starts_with(d)) {
            continue;
        }
        let all = String::from_utf8(fid_canon::to_canonical_bytes(c).unwrap()).unwrap();
        for words in ["until a person", "until a human", "until somebody", "a person has to adopt", "must adopt"] {
            assert!(!all.contains(words), "{id}: {words}");
        }
        seen += 1;
    }
    assert!(seen > 25, "{seen}");
}

#[test]
fn the_program_finds_the_schema_of_a_command() {
    let id = fid_types::CommandId::parse("construct.relate_elements@1").unwrap();
    assert!(matches!(workspace_params(&id), Some(CValue::Obj(o)) if o.contains_key("properties")));
    let gone = fid_types::CommandId::parse("construct.relate_elements@99").unwrap();
    assert_eq!(workspace_params(&gone), None);
}

/// A call builds the commands of its noun only, and they are those of the whole tree. A word that is no noun gets
/// the whole tree, so that the refusal can name the nearest one.
#[test]
fn the_tree_of_a_noun_is_a_part_of_the_whole() {
    let whole = workspace_tree().unwrap();
    let of = |args: &[&str]| workspace_tree_for(&args.iter().map(|a| (*a).to_string()).collect::<Vec<_>>()).unwrap();
    assert!(whole.domains.len() > 20);
    for (noun, commands) in &whole.domains {
        let part = of(&[noun, "anything"]);
        assert_eq!(part.domains.len(), 1, "{noun}");
        assert_eq!(part.domains.get(noun), Some(commands), "{noun}");
        assert_eq!((&part.manifest_digest, &part.not_available), (&whole.manifest_digest, &whole.not_available));
    }
    for args in [&[][..], &["--help"], &["projct", "list-elements"], &["mcp"]] {
        assert_eq!(of(args).domains, whole.domains, "{args:?}");
    }
}
