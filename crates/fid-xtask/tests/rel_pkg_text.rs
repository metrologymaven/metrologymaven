//! ECO.REL.PKG: what a package says that its app can read, the program can read.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

/// The formats in brackets, as in "(3MF, STL)", each have an import command in the registry.
#[test]
fn an_app_names_only_formats_that_it_can_import() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../packaging/package.toml");
    let table: toml::Table = std::fs::read_to_string(path).unwrap().parse().unwrap();
    let catalogue = fid_registry_build::workspace_catalogue().unwrap();
    let manifest = fid_registry_build::build_workspace(&catalogue).unwrap();
    let manifest = String::from_utf8(manifest.bytes).unwrap();
    let mut seen = 0;
    for (app, text) in table["summary_of"].as_table().unwrap() {
        let text = text.as_str().unwrap();
        let formats = text.split_once('(').and_then(|(_, rest)| rest.split_once(')')).map_or("", |(inside, _)| inside);
        for format in formats.split(", ").filter(|f| !f.is_empty()) {
            let format = format.to_ascii_lowercase();
            let commands = ["mesh", "cad", "cloud"].map(|kind| format!("\"import.{kind}_{format}\""));
            assert!(commands.iter().any(|c| manifest.contains(c)), "{app}: nothing imports {format}: {text}");
            seen += 1;
        }
    }
    assert!(seen > 0);
}
