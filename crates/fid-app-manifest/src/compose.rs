//! Order-independent suite selection for validated manifests (ECO.APPS.MANIFEST.COMPOSE).
//! The host keeps app status separate. A conflict never silently chooses a winner.

use crate::catalogue::namespace_of;
use crate::wire::{gap, object, text};
use crate::{AppManifest, Gap, RegistryView, Status};
use fid_canon::{to_canonical_bytes, CValue, CanonError};
use fid_types::SideEffect;
use std::collections::{BTreeMap, BTreeSet};

/// App IDs are keys in the composed selection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppStatus {
    pub status: Status,
    pub status_scope: Option<String>,
    pub known_gaps: Vec<Gap>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Composed {
    pub apps: BTreeMap<String, AppStatus>,
    pub namespaces: BTreeSet<String>,
    pub panels: BTreeSet<String>,
    pub templates: BTreeSet<String>,
    pub forbidden_classes: BTreeSet<SideEffect>,
    pub defaults: BTreeMap<String, CValue>,
    pub layout: String,
}

/// Defaults use canonical JSON text to distinguish e.g. a string from a number.
/// Layouts use their literal IDs. Forbidden commands identify both sides of the conflict.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Conflict {
    pub code: &'static str,
    pub key: String,
    pub values: BTreeMap<String, String>,
}

/// Compose the selections of individually validated apps against the same command registry.
/// Duplicate IDs are reported first, since other findings require an unambiguous app ID.
/// Empty input yields an empty selection with no layout.
pub fn compose(manifests: &[AppManifest], registry: &RegistryView) -> Result<Composed, Vec<Conflict>> {
    let mut by_id = BTreeMap::new();
    let mut duplicates = BTreeSet::new();
    for m in manifests {
        if by_id.insert(&m.id, m).is_some() {
            duplicates.insert(&m.id);
        }
    }
    if !duplicates.is_empty() {
        return Err(duplicates
            .into_iter()
            .map(|id| Conflict { code: "COMPOSE-DUP-ID", key: id.clone(), values: BTreeMap::new() })
            .collect());
    }
    let mut out = Composed::default();
    let mut conflicts = Vec::new();
    let mut layouts = BTreeMap::new();
    let mut settings: BTreeMap<&String, BTreeMap<&String, &CValue>> = BTreeMap::new();
    for (&id, &m) in &by_id {
        out.apps.insert(
            id.clone(),
            AppStatus { status: m.status, status_scope: m.status_scope.clone(), known_gaps: m.known_gaps.clone() },
        );
        out.namespaces.extend(m.namespaces.iter().cloned());
        out.panels.extend(m.panels.iter().cloned());
        out.templates.extend(m.templates.iter().cloned());
        out.forbidden_classes.extend(m.forbidden_classes.iter().copied());
        layouts.insert(id.clone(), m.layout.clone());
        for (key, value) in &m.defaults {
            settings.entry(key).or_default().insert(id, value);
        }
    }
    if let Some(first) = layouts.values().next() {
        if layouts.values().all(|value| value == first) {
            out.layout.clone_from(first);
        } else {
            conflicts.push(Conflict { code: "COMPOSE-LAYOUT", key: "layout".into(), values: layouts });
        }
    }
    for (key, contributors) in settings {
        let Some(&first) = contributors.values().next() else { continue };
        if contributors.values().all(|&value| value == first) {
            out.defaults.insert(key.clone(), first.clone());
        } else {
            let values = contributors
                .into_iter()
                .map(|(id, value)| {
                    // A parsed manifest has only finite JSON values. A manually constructed
                    // nonfinite value still produces a diagnostic instead of a panic.
                    let repr = match to_canonical_bytes(value) {
                        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
                        Err(err) => format!("<{}>", err.code()),
                    };
                    (id.clone(), repr)
                })
                .collect();
            conflicts.push(Conflict { code: "COMPOSE-DEFAULT", key: key.clone(), values });
        }
    }
    for (command, class) in registry.commands() {
        let ns = namespace_of(command);
        if !out.namespaces.contains(ns) || !out.forbidden_classes.contains(class) {
            continue;
        }
        let mut values = BTreeMap::new();
        for (&id, &m) in &by_id {
            let reason = match (m.namespaces.contains(ns), m.forbidden_classes.contains(class)) {
                (true, true) => format!("enables {ns}, forbids {}", class.as_str()),
                (true, false) => format!("enables {ns}"),
                (false, true) => format!("forbids {}", class.as_str()),
                (false, false) => continue,
            };
            values.insert(id.clone(), reason);
        }
        conflicts.push(Conflict { code: "COMPOSE-FORBIDDEN", key: command.as_str().to_owned(), values });
    }
    if conflicts.is_empty() {
        Ok(out)
    } else {
        conflicts.sort();
        Err(conflicts)
    }
}

fn strings(items: &BTreeSet<String>) -> CValue {
    CValue::Arr(items.iter().map(|s| text(s)).collect())
}

fn selection(s: &Composed) -> CValue {
    let apps = s.apps.iter().map(|(id, app)| {
        let status = object([
            ("status", text(app.status.as_str())),
            ("status_scope", app.status_scope.as_deref().map_or(CValue::Null, text)),
            ("known_gaps", CValue::Arr(app.known_gaps.iter().map(gap).collect())),
        ]);
        (id.clone(), status)
    });
    object([
        ("apps", CValue::Obj(apps.collect())),
        ("namespaces", strings(&s.namespaces)),
        ("panels", strings(&s.panels)),
        ("templates", strings(&s.templates)),
        ("forbidden_classes", CValue::Arr(s.forbidden_classes.iter().map(|c| text(c.as_str())).collect())),
        ("defaults", CValue::Obj(s.defaults.clone())),
        ("layout", text(&s.layout)),
    ])
}

/// Canonical JSON of all selection fields or all conflicts, suitable for comparing hosts.
pub fn canonical_bytes(result: &Result<Composed, Vec<Conflict>>) -> Result<Vec<u8>, CanonError> {
    let value = match result {
        Ok(s) => selection(s),
        Err(conflicts) => {
            let rows = conflicts.iter().map(|c| {
                let values = c.values.iter().map(|(id, v)| (id.clone(), text(v))).collect();
                object([("code", text(c.code)), ("key", text(&c.key)), ("values", CValue::Obj(values))])
            });
            object([("conflicts", CValue::Arr(rows.collect()))])
        }
    };
    to_canonical_bytes(&value)
}
