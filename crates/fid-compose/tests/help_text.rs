//! `fid <domain> <command> --help` says everything that the registry says of the parameters.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::CValue;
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
            let CValue::Obj(e) = &all[0] else { panic!("{id}: an example is not an object") };
            assert!(e.keys().all(|k| properties.contains_key(k)), "{id}: the example has unknown parameters");
            if let Some(CValue::Arr(required)) = schema.get("required") {
                assert!(required.iter().all(|r| matches!(r, CValue::Str(r) if e.contains_key(r))), "{id}: example");
            }
            assert!(help.contains("Example:"), "{id}: the example cannot be written as a command line");
            examples += 1;
        }
    }
    assert!(texts > 600, "{texts}");
    println!("{texts} descriptions, {examples} examples");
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
