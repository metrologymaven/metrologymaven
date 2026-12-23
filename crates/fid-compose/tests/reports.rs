//! Reports of a project with an identity, whose ID is not the namespace of its entity IDs.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{obj, plain_host, roots, send, temp_dir, text_at, tracker, Track};
use fid_bus::principal::{Channel, ChannelKind, Identity, Principal, PrincipalId, SessionId, SessionKey, SessionTable};
use fid_bus_api::PortKind;
use fid_canon::CValue;
use fid_compose::{Composition, InProcessHost, ProjectRef};
use fid_project::{SystemSource, Uuid};
use fid_project_cmd::lifecycle::{create_project, open_project, save_project_as, RecentProjects};
use fid_store::OpenMode;
use fid_surface::{Envelope, Outcome};
use std::path::Path;
use std::sync::Arc;

struct Desktop(SessionKey);
impl Channel for Desktop {
    fn kind(&self) -> ChannelKind {
        ChannelKind::Gui
    }
    fn authenticated_identity(&self) -> Option<Identity> {
        Some(Identity::new(PrincipalId::new("inspector").unwrap()))
    }
    fn session(&self) -> &SessionKey {
        &self.0
    }
}

fn person() -> Principal {
    let mut table = SessionTable::new();
    let channel = Desktop(table.open_session(SessionId::new("report-session").unwrap()).unwrap());
    table.derive_principal(&channel).unwrap()
}

fn s(text: &str) -> CValue {
    CValue::Str(text.to_owned())
}

fn open(base: &Path, name: &str) -> Track {
    let access = roots("work", "export", base);
    let mut host =
        InProcessHost::with_host(plain_host(), PortKind::Cli, access, Composition::workspace().unwrap()).unwrap();
    host.open_project(ProjectRef::Handle(format!("root:work/{name}")), OpenMode::Write).unwrap();
    tracker(host.into_transport())
}

fn done(t: &mut Track, command: &str, params: &[(&str, CValue)]) -> CValue {
    let Envelope { outcome, result, error, .. } = send(t, command, obj(params));
    assert!(matches!(outcome, Outcome::Committed | Outcome::Computed), "{command}: {error:?}");
    result.unwrap()
}

#[test]
fn a_report_belongs_to_the_project_id_and_stays_in_a_copy() {
    let base = temp_dir("report-project");
    let (actor, access, mut recent) = (person(), roots("work", "export", &base), RecentProjects::new());
    let digest = fid_canon::digest_bytes(b"reports");
    let manifests = fid_journal::entry::Manifests { kernel: digest, registry: digest, kernel_state: None };
    let clock = Arc::new(fid_journal::append::SystemClock);
    let at = |target: &str| obj(&[("target", s(target)), ("label", s("Housing"))]);
    let (session, made) =
        create_project(&actor, &access, &mut recent, &at("root:work/p"), &mut SystemSource, clock.clone(), manifests)
            .unwrap();
    drop(session);
    assert_ne!(made.project, made.namespace);

    let create = |t: &mut Track, project: Uuid| {
        send(t, "report.create_report@1", obj(&[("title", s("First")), ("project", s(&project.to_string()))]))
    };
    let mut t = open(&base, "p");
    let first = text_at(&create(&mut t, made.project).result.unwrap(), &["report_id"]).unwrap();
    // Its namespace means the open project too, and anything else is refused with the ID to use.
    let by_namespace = create(&mut t, made.namespace);
    assert_eq!(by_namespace.outcome, Outcome::Committed, "{:?}", by_namespace.error);
    let other = Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0009);
    let refused = create(&mut t, other).error.unwrap().message;
    assert!(refused.contains(&other.to_string()) && refused.contains(&made.project.to_string()), "{refused}");
    // Without a project, it is the open one.
    let second = done(&mut t, "report.create_report@1", &[("title", s("Second"))]);
    let second = text_at(&second, &["report_id"]).unwrap();
    drop(t);

    let source = obj(&[("source", s("root:work/p"))]);
    let (session, _) =
        open_project(&actor, &access, &mut recent, &source, &mut SystemSource, clock, manifests).unwrap();
    let copy =
        save_project_as(&session, &actor, &access, &mut recent, &at("root:work/copy"), &mut SystemSource).unwrap();
    drop(session);
    assert_eq!(copy.namespace, made.namespace);
    assert_ne!(copy.project, made.project);

    let mut t = open(&base, "copy");
    for (report, title) in [(&first, "First"), (&second, "Second")] {
        let shown = done(&mut t, "report.show_report@1", &[("report", s(report))]);
        assert_eq!(text_at(&shown, &["title", "text"]).unwrap(), title);
    }
    done(&mut t, "report.add_page@1", &[("report", s(&first))]);
    assert_eq!(create(&mut t, copy.project).outcome, Outcome::Committed);
    assert!(create(&mut t, made.project).error.is_some());
    drop(t);
    std::fs::remove_dir_all(base).unwrap();
}
