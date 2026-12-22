//! A project in a temporary folder with an import folder, called with a session of its own for every
//! step, so that all state comes from the journal; and readers of JSON answers.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::common::*;
use fid_bus::policy::fs::Roots;
use fid_bus_api::PortKind;
use fid_canon::CValue::{self, Arr, Null, Num, Obj, Str};
use fid_compose::ProjectRef;
use fid_store::OpenMode;
use std::fs;
use std::path::{Path, PathBuf};

pub fn s(t: &str) -> CValue {
    Str(t.into())
}

pub fn at<'a>(v: &'a CValue, path: &[&str]) -> &'a CValue {
    path.iter().fold(v, |v, key| match v {
        Obj(o) => o.get(*key).unwrap_or_else(|| panic!("no {key} in {v:?}")),
        Arr(a) => a.get(key.parse::<usize>().unwrap()).unwrap_or_else(|| panic!("no {key} in {v:?}")),
        _ => panic!("no {key} in {v:?}"),
    })
}

pub fn number(v: &CValue, path: &[&str]) -> f64 {
    let Num(n) = at(v, path) else { panic!("{path:?} is {:?}", at(v, path)) };
    *n
}

pub fn list<'a>(v: &'a CValue, path: &[&str]) -> &'a [CValue] {
    let Arr(items) = at(v, path) else { panic!("{path:?} is no list") };
    items
}

/// The project is `p`, approved for export as `root:work/p`; the import folder is `in`, `root:src/`.
pub struct Lab(pub PathBuf);

impl Lab {
    pub fn new(name: &str) -> Lab {
        let base = temp_dir(name);
        new_project(&base);
        fs::create_dir(base.join("in")).unwrap();
        Lab(base)
    }

    /// A session of its own for every call, so all state comes from the journal.
    pub fn call(&self, command: &str, params: &[(&str, CValue)]) -> fid_surface::Envelope {
        send(&mut self.session(), command, obj(params))
    }

    /// The call as a dry run.
    pub fn dry(&self, command: &str, params: &[(&str, CValue)]) -> fid_surface::Envelope {
        let mut t = self.session();
        let command = fid_types::CommandId::parse(command).unwrap();
        let id = t.submit_dry_run(command, obj(params), std::time::Duration::from_secs(60)).unwrap();
        t.pump(&mut ());
        t.take(id).unwrap().envelope
    }

    /// One session, for a test that makes many calls.
    pub fn session(&self) -> Track {
        let root = |dir: &Path, id: &str, kind: &str| {
            obj(&[("id", s(id)), ("kind", s(kind)), ("path", s(dir.to_str().unwrap()))])
        };
        let roots = Arr(vec![root(&self.0, "work", "export"), root(&self.0.join("in"), "src", "import")]);
        let mut h = host(plain_host(), PortKind::Cli, Roots::from_value(&roots).unwrap())
            .with_catalog_settings(self.0.join("settings"));
        h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
        tracker(h.into_transport())
    }

    pub fn ok(&self, command: &str, params: &[(&str, CValue)]) -> CValue {
        let reply = self.call(command, params);
        assert!(reply.error.is_none(), "{command}: {reply:?}");
        reply.result.unwrap_or(Null)
    }

    /// Imports tables that nobody described: the first call shows how they are read and stores nothing, the
    /// second one stores them by that reading.
    pub fn store(&self, command: &str, params: &[(&'static str, CValue)]) -> CValue {
        let before = self.entries();
        let seen = self.ok(command, params);
        assert_eq!(self.entries(), before, "{command} stored a table that nobody described");
        let reading = match &seen {
            Obj(o) if o.contains_key("metadata") => at(&seen, &["metadata", "reading", "text"]).clone(),
            _ => Arr(list(&seen, &["readings"]).iter().map(|r| at(r, &["reading"]).clone()).collect()),
        };
        self.ok(command, &[params, &[("reading", reading)]].concat())
    }

    pub fn refused(&self, command: &str, params: &[(&str, CValue)]) -> String {
        let before = self.entries();
        let reply = self.call(command, params);
        assert_eq!(self.entries(), before, "{command} was refused and still wrote");
        reply.error.unwrap_or_else(|| panic!("{command} was not refused: {:?}", reply.result)).message
    }

    pub fn entries(&self) -> usize {
        journal_headers(&self.0.join("p")).len()
    }
}

impl Drop for Lab {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
