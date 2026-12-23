//! An assistant that connects with plain `fid mcp` gets from two files to a report as PDF with nothing but what the
//! server tells it (REQ-AUTO.MCP.SRV-009): no `--server`, no page of the documentation, no person. And what is refused
//! to it stays refused, by whatever profile it came to the command.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
mod computer;

use computer::*;
use fid_canon::{parse, CValue as V};
use fid_geo_types::{FrameRef, Mesh};
use fid_io_mesh::builder::{BuiltMesh, MeshImportCounts, SourcePrecision};
use fid_io_mesh::tmf;
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::Arc;

/// A plate of 20 x 20 mm at the height `z` in metres, as a 3MF file.
fn plate(z: f64) -> Vec<u8> {
    let n = 21u64;
    let points: Vec<[f64; 3]> = (0..n * n).map(|k| [(k % n) as f64 * 1e-3, (k / n) as f64 * 1e-3, z]).collect();
    let cell = |k: u64| {
        let a = k / (n - 1) * n + k % (n - 1);
        [[a, a + 1, a + n + 1], [a, a + n + 1, a + n]]
    };
    let triangles: Vec<[u64; 3]> = (0..(n - 1) * (n - 1)).flat_map(cell).collect();
    let mesh = Mesh::from_points(FrameRef::from_bytes([1; 16]), &points, &triangles).unwrap();
    let counts = MeshImportCounts {
        vertices: mesh.vertex_count(),
        faces: mesh.triangle_count(),
        degenerate_faces: 0,
        non_manifold_edges: 0,
        unreferenced_vertices: 0,
    };
    let geometry = BuiltMesh { mesh, source_precision: SourcePrecision::F64, counts, custom_attrs: BTreeMap::new() };
    tmf::write(&[tmf::Item { object: 1, geometry: Arc::new(geometry), frames: vec![tmf::IDENTITY] }], None).unwrap()
}

/// `fid mcp` as a client starts it.
struct Assistant {
    process: Child,
    to: Option<ChildStdin>,
    from: BufReader<ChildStdout>,
    next: u32,
    told: String,
    /// A client of MCP 2026-07-28: no handshake, nothing to enable, and it calls only what is listed.
    listed: Option<Vec<String>>,
}

const META: &str = r#""_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}}"#;

impl Assistant {
    fn new(pc: &Computer, more: &[&str]) -> Assistant {
        let mut it = Assistant::start(pc, more);
        let hello = it.ask("initialize", r#"{"capabilities":{},"clientInfo":{"name":"c","version":"1"}}"#);
        it.told = text(&hello["result"], "instructions");
        it
    }

    fn start(pc: &Computer, more: &[&str]) -> Assistant {
        let mut process = Command::new("unshare")
            .args(pc.unshare)
            .args(["sh", "-c", r#"mount --bind "$0" /etc && exec "$@""#])
            .arg(pc.base.join("etc"))
            .arg(env!("CARGO_BIN_EXE_fid"))
            .args(["mcp", "--project", "root:work/p", "--agent-name", "helper"])
            .args(more)
            .env_remove("FID_PROJECT")
            .env_remove("XDG_CONFIG_HOME")
            .env("HOME", pc.base.join("home"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let (to, from) = (process.stdin.take(), BufReader::new(process.stdout.take().unwrap()));
        Assistant { process, to, from, next: 1, told: String::new(), listed: None }
    }

    /// The same program for a client of the newer revision.
    fn newer(pc: &Computer) -> Assistant {
        let mut it = Assistant::start(pc, &[]);
        it.listed = Some(vec![]);
        it.told = text(&it.ask("server/discover", "{}")["result"], "instructions");
        let list = it.ask("tools/list", "{}");
        it.listed = Some(items(&list["result"], "tools").iter().map(|t| text(t, "name")).collect());
        it
    }

    fn ask(&mut self, method: &str, params: &str) -> BTreeMap<String, V> {
        let id = self.next;
        self.next += 1;
        let params = match &self.listed {
            Some(_) if params == "{}" => format!("{{{META}}}"),
            Some(_) => format!("{{{META},{}", &params[1..]),
            None => params.to_string(),
        };
        let to = self.to.as_mut().unwrap();
        writeln!(to, r#"{{"id":{id},"jsonrpc":"2.0","method":"{method}","params":{params}}}"#).unwrap();
        if method == "initialize" {
            writeln!(to, r#"{{"jsonrpc":"2.0","method":"notifications/initialized"}}"#).unwrap();
        }
        loop {
            let mut line = String::new();
            assert_ne!(self.from.read_line(&mut line).unwrap(), 0, "the server has ended");
            // Notifications come in between.
            match parse(line.trim_end().as_bytes()).unwrap() {
                V::Obj(reply) if reply.contains_key("id") => return reply,
                _ => {}
            }
        }
    }

    /// The outcome of a tool: its result, or the code and the words of the refusal.
    fn call(&mut self, tool: &str, args: &str) -> Result<V, (String, String)> {
        let reply = self.ask("tools/call", &format!(r#"{{"name":"{tool}","arguments":{args}}}"#));
        if let Some(e) = reply.get("error") {
            return Err(("rpc".into(), text(e, "message")));
        }
        let V::Obj(result) = &reply["result"] else { panic!("{reply:?}") };
        let V::Obj(envelope) = plain(&result["structuredContent"]) else { panic!("{reply:?}") };
        match envelope.get("error") {
            Some(e @ V::Obj(_)) => Err((text(e, "code"), text(e, "message"))),
            _ => Ok(envelope.get("result").cloned().unwrap_or(V::Null)),
        }
    }

    /// Finds the command by a word in its domain, enables its tool and calls it.
    fn find(&mut self, domain: &str, word: &str, args: &str) -> V {
        let found = self.call("tools_search_tools", &format!(r#"{{"domain":"{domain}","keyword":"{word}"}}"#)).unwrap();
        let command = text(&items(&found, "items")[0], "command");
        let tool = text(&items(&found, "items")[0], "tool");
        self.call("tools_describe_tool", &format!(r#"{{"command":"{command}"}}"#)).unwrap();
        match &self.listed {
            Some(listed) => assert!(listed.contains(&tool), "{tool} is not listed"),
            None => _ = self.call("tools_enable_tools", &format!(r#"{{"commands":["{command}"]}}"#)).unwrap(),
        }
        self.call(&tool, args).unwrap_or_else(|e| panic!("{tool} {args}: {e:?}"))
    }

    fn end(mut self) {
        drop(self.to.take());
        assert!(self.process.wait().unwrap().success());
    }
}

/// `v` without the marks around texts that come from the project.
fn plain(v: &V) -> V {
    match v {
        V::Obj(o) => match (o.get("untrusted"), o.get("text")) {
            (Some(V::Bool(true)), Some(text)) => text.clone(),
            _ => V::Obj(o.iter().map(|(k, v)| (k.clone(), plain(v))).collect()),
        },
        V::Arr(a) => V::Arr(a.iter().map(plain).collect()),
        other => other.clone(),
    }
}

fn computer(name: &str) -> Computer {
    let pc = Computer::new(name);
    let (work, scans) = (pc.base.join("work"), pc.base.join("in"));
    pc.approve(&[("work", "export", &work), ("scans", "import", &scans)]);
    std::fs::write(scans.join("part.3mf"), plate(0.)).unwrap();
    std::fs::write(scans.join("scan.3mf"), plate(2e-5)).unwrap();
    pc.done(None, &["project", "create-project", "--target", "root:work/p", "--label", "P"]);
    pc
}

#[test]
fn from_two_files_to_a_report_with_plain_fid_mcp() {
    let pc = computer("mcp-report");
    let mut a = Assistant::new(&pc, &[]);
    // The server offers little at first, and says where the rest is.
    let list = a.ask("tools/list", "{}");
    assert_eq!(items(&list["result"], "tools").len(), 6);
    to_the_report(&pc, a);
}

/// The same for a client of MCP 2026-07-28 that lets its model call only what is listed.
#[test]
fn from_two_files_to_a_report_with_a_newer_client() {
    let pc = computer("mcp-report-newer");
    let a = Assistant::newer(&pc);
    assert!(a.told.contains("--server inspect"), "{}", a.told);
    to_the_report(&pc, a);
}

fn to_the_report(pc: &Computer, mut a: Assistant) {
    for word in ["tools_list_domains", "import", "align", "compare", "report", "PDF", "root:scans (to read from)"] {
        assert!(a.told.contains(word), "{word}: {}", a.told);
    }
    let domains = a.call("tools_list_domains", "{}").unwrap();
    let mut seen = Vec::new();
    for row in items(&domains, "domains") {
        let (domain, about) = (text(row, "domain"), text(row, "about"));
        assert!(!about.is_empty(), "{domain} says nothing of itself: fid-mcp/src/domains.rs");
        seen.push(domain);
    }
    for domain in ["import", "align", "compare", "mesh", "cloud", "report", "export", "unc"] {
        assert!(seen.iter().any(|d| d == domain), "{domain}: {seen:?}");
    }

    let mut known: Vec<String> = Vec::new();
    let mut import = |a: &mut Assistant, file: &str| {
        a.find("import", "3mf", &format!(r#"{{"source":"root:scans/{file}"}}"#));
        let all = a.find("project", "list_elements", "{}");
        let all: Vec<String> = items(&all, "elements").iter().map(|e| text(e, "id")).collect();
        let new = all.iter().find(|id| !known.contains(id)).unwrap().clone();
        known = all;
        new
    };
    let part = import(&mut a, "part.3mf");
    let scan = import(&mut a, "scan.3mf");
    let how = r#""max_distance":{"unit":"mm","value":"2"},"max_angle":{"unit":"deg","value":"45"},"method":"normal""#;
    let compare = format!(r#"{{"actual":"{scan}","nominal":"{part}","alignment":"none",{how}}}"#);
    a.find("compare", "surface_cad", &compare);
    let made = a.find("report", "apply_template", r#"{"template":"tmpl:deviation-summary","title":"Plate"}"#);
    let report = text(&made, "report_id");
    a.find("report", "export_pdf", &format!(r#"{{"resolved":"{report}","root":"root:work","name":"plate.pdf"}}"#));
    a.end();
    assert!(std::fs::read(pc.base.join("work/plate.pdf")).unwrap().starts_with(b"%PDF"));
    let project = Some("root:work/p");
    pc.done(project, &["journal", "verify-chain"]);
    // It did all of it under its own name, on its own branch.
    let entries = pc.done(project, &["journal", "list-entries", "--branch", "agent/helper/1"]).1;
    assert!(items(&entries, "headers").len() >= 4, "{entries:?}");
}

/// That a command can be enabled gives no right: the bus refuses the same calls for the same reason, whether the
/// profile lists the command or not, and nothing is written, to the journal or to a folder.
#[test]
fn an_enabled_command_has_no_more_rights() {
    let pc = computer("mcp-rights");
    let project = Some("root:work/p");
    std::fs::write(pc.base.join("secret.3mf"), plate(0.)).unwrap();
    let made =
        pc.done(project, &["report", "apply-template", "--template", "tmpl:deviation-summary", "--title", "T"]).1;
    let report = text(&made, "report_id");
    let to = |root: &str| format!(r#"{{"resolved":"{report}","root":"{root}","name":"x.pdf"}}"#);
    let calls = [
        // Outside the approved folders: by a path, by a handle that climbs, and in a folder that nobody approved.
        (
            "import.mesh_3mf@1",
            format!(r#"{{"source":"{}"}}"#, pc.base.join("secret.3mf").display()),
            "raw_path_refused",
        ),
        ("import.mesh_3mf@1", r#"{"source":"root:scans/../secret.3mf"}"#.to_string(), "root_escape"),
        ("import.mesh_3mf@1", r#"{"source":"root:other/part.3mf"}"#.to_string(), "policy_refused"),
        // A report that there is, into a folder that is approved for reading only, and into none.
        ("report.export_pdf@1", to("root:scans"), "policy_refused"),
        ("report.export_pdf@1", to("root:other"), "policy_refused"),
        // Out of the approved folder again.
        ("report.export_pdf@1", to("root:work/../in"), "validation_error"),
    ];
    let withheld = [
        ("settings.set_admin_value@1", "changes a setting that only the administrator of this computer decides"),
        ("settings.set_telemetry_consent@1", "is a consent that a person gives in their own name"),
        ("geo.describe_element@1", "is not available yet: this version knows the command and cannot carry it out"),
    ];
    let files = |folder: &str| std::fs::read_dir(pc.base.join(folder)).unwrap().count();
    let written = || {
        // Every entry on every branch, but for the headers of sessions.
        let store = fid_store::Store::open(&pc.base.join("work/p"), fid_store::OpenMode::Read).unwrap();
        let mut n = 0;
        let read = fid_journal::Journal::visit_verified_store::<()>(&store, fid_compose::RECORD_STREAM, |entry| {
            n += u32::from(matches!(entry.header().body, fid_journal::HeaderBody::Command(_)));
            Ok(())
        });
        read.unwrap().unwrap();
        (n, files("work"), files("in"))
    };
    let before = written();
    let mut said = Vec::new();
    for more in [&[][..], &["--server", "inspect"][..]] {
        let mut a = Assistant::new(&pc, more);
        for (command, args, code) in &calls {
            a.call("tools_enable_tools", &format!(r#"{{"commands":["{command}"]}}"#)).unwrap();
            let refused = a.call(&command.trim_end_matches("@1").replace('.', "_"), args).expect_err(args);
            assert_eq!(refused.0, *code, "{args}: {refused:?}");
            said.push(refused);
        }
        for (command, why) in withheld {
            let refused = a.call("tools_enable_tools", &format!(r#"{{"commands":["{command}"]}}"#)).unwrap_err();
            assert_eq!(refused.1, format!("`{command}` {why}"));
            said.push(refused);
        }
        let none = a.call("tools_enable_tools", r#"{"commands":["no.such_command@1"]}"#).unwrap_err();
        assert_eq!(none, ("not_found".to_string(), "command not found".to_string()));
        said.push(none);
        a.end();
    }
    let (core, inspect) = said.split_at(said.len() / 2);
    assert_eq!(core, inspect);
    assert_eq!(written(), before);
    // The same export works where it is allowed, so it was the folder that was refused.
    let mut a = Assistant::new(&pc, &[]);
    a.find("report", "export_pdf", &to("root:work"));
    a.end();
    assert!(pc.base.join("work/x.pdf").exists());
}
