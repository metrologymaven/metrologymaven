//! D-101, D-112: an agent hears that the machine settings are not used, and neither why nor any path but the
//! fixed one. The test calls every command of the program as an agent, for each kind of machine file that
//! is not used, on a session as `fid mcp` opens it. Most commands are refused for other reasons before they
//! read anything; what they say is checked too.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
mod computer;

use common::{send, smallest, tracker};
use computer::{mode, Computer};
use fid_bus_api::PortKind;
use fid_canon::to_canonical_bytes;
use fid_compose::{workspace_defs, InProcessHost, ProjectRef};
use fid_store::OpenMode;

/// The folder of a person, which a link names.
const SECRET: &str = "/home/ada-lovelace";
/// Set for the run of this test inside of the other computer.
const INSIDE: &str = "FID_TEST_AGENT_INSIDE";

/// Prints everything that an agent is told.
fn as_an_agent() {
    let mut host = InProcessHost::for_process(PortKind::Mcp).unwrap();
    println!("TOLD {:?}", host.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).map(|_| ()));
    let mut transport = tracker(host.into_transport());
    for def in workspace_defs().unwrap() {
        let command = format!("{}@{}", def.id, def.major);
        let answer = send(&mut transport, &command, smallest(&def.params_schema));
        let text = String::from_utf8(to_canonical_bytes(&answer.to_value()).unwrap()).unwrap();
        println!("TOLD {command} {text}");
    }
    println!("TOLD the end");
}

#[test]
fn an_agent_is_not_told_why() {
    if std::env::var_os(INSIDE).is_some() {
        return as_an_agent();
    }
    let pc = Computer::with_project("agent-told");
    let settings = pc.base.join("etc/fiducial/settings.json");
    let good = std::fs::read_to_string(&settings).unwrap();
    let link = |path: &str, target: &str| {
        let path = pc.base.join(path);
        let _ = std::fs::remove_file(&path);
        std::os::unix::fs::symlink(target, path).unwrap();
    };
    let home = pc.base.display().to_string();
    let told = |what: &str| {
        let out = pc.beside("an_agent_is_not_told_why", INSIDE);
        assert!(out.contains("TOLD the end"), "{what}: {out}");
        let told: Vec<&str> = out.lines().filter(|l| l.contains("TOLD ")).collect();
        for line in &told {
            let hidden = [
                SECRET,
                "ada-lovelace",
                "it is a link",
                "can change it",
                "cannot be read",
                "loked",
                "chmod",
                "pich",
                "policy.toml",
                "does not show whose",
                "is not valid",
                "no setting",
                &home,
            ];
            assert!(!hidden.iter().any(|h| line.contains(h)), "{what}: {line}");
        }
        let told = told.join("\n");
        let refused = told.contains("The machine settings are not used; a person can see why");
        assert_eq!(refused, what != "in order" && what != "a missing folder", "{what}");
        told
    };
    // In order: the agent works, and does not see the folder either.
    let folder = pc.base.display().to_string();
    assert!(!told("in order").contains(&folder));

    link("etc/fiducial/settings.json", &format!("{SECRET}/settings.json"));
    told("a link");
    std::fs::remove_file(&settings).unwrap();
    pc.administer("settings.json", &good.replace("fid-settings/1\"", &format!("fid-settings/2\",\"loked{SECRET}\":1")));
    told("an unknown member");
    let locked = good.replace("fid-settings/1\"", "fid-settings/2\",\"locked\":{\"report.grid_pich\":25}");
    pc.administer("settings.json", &locked);
    told("a name that is no setting");
    pc.administer("settings.json", &" ".repeat(1024 * 1024 + 1));
    told("too large");
    pc.administer("settings.json", &good);
    mode(&pc.base.join("etc"), 0o777);
    told("others can change the system folder");
    mode(&pc.base.join("etc"), 0o755);
    mode(&settings, 0o666);
    told("others can change it");
    mode(&settings, 0o644);
    pc.administer("policy.toml", "");
    told("an old policy file");
    std::fs::remove_file(pc.base.join("etc/fiducial/policy.toml")).unwrap();
    // A folder that is not there any more: the file is in order and the root is not.
    pc.administer("settings.json", &good.replace(&folder, SECRET));
    told("a missing folder");
    std::fs::rename(pc.base.join("etc/fiducial"), pc.base.join("kept")).unwrap();
    link("etc/fiducial", SECRET);
    told("the folder is a link");
}
