//! Whether points and meshes are the design or a measurement. An import says it, and what a scan command
//! makes has the role of what it was made from. This is the one place that decides it, for every command,
//! and the event that made the element keeps it.
use crate::{
    assets,
    interop::{bad, imports::GEOMETRY},
    scan,
};
use fid_bus::{
    error::{BusError, Detail, PreconditionReason},
    handler::{EntityId, StateView},
};
use fid_canon::CValue as V;
use fid_geo_cmd::given::POINT_SET_TYPE;
use fid_io_cad::doc as cad;
use fid_io_cloud::doc::Role;
use fid_project::Uuid;
use std::collections::{BTreeMap, BTreeSet};

/// The key of the role in an event, with [`NOT_STATED`] when nobody said it, and null for a result that is
/// neither points nor a mesh.
pub(crate) const KEY: &str = "role";
const NOT_STATED: &str = "not_stated";

/// The exports of points and meshes. Their events say which file holds which elements.
pub(crate) const EXPORTS: [&str; 7] = [
    "export.cloud_ascii@1",
    "export.cloud_e57@1",
    "export.cloud_las@1",
    "export.mesh_3mf@1",
    "export.mesh_obj@1",
    "export.mesh_ply@1",
    "export.mesh_stl@1",
];

/// The formats of [`EXPORTS`] whose files do not hold their unit.
const WITHOUT_UNIT: [&str; 4] = ["cloud-ascii", "mesh-obj", "mesh-ply", "mesh-stl"];

/// What an export says about nominal points, as the code and the text of a warning.
pub(crate) const NOT_IN_THE_FILE: [(&str, &str); 1] = [(
    "role_not_in_file",
    "This is the design and not a measurement, and the file does not say so. This project recognises the file as long \
     as nobody changes it. Anybody else has to be told.",
)];

fn member<'a>(v: &'a V, key: &str) -> Option<&'a V> {
    if let V::Obj(o) = v {
        o.get(key)
    } else {
        None
    }
}

/// How an event writes a role.
pub(crate) fn value(role: Option<Role>) -> V {
    V::Str(role.map_or(NOT_STATED, Role::as_str).into())
}

/// The role that the options of an import state, by its provenance.
fn stated(provenance: &V) -> Option<Role> {
    match member(member(provenance, "options")?, KEY) {
        Some(V::Str(role)) => Role::from_wire(role),
        _ => None,
    }
}

/// The roles of the elements at one state of the project.
pub(crate) struct Roles<'a> {
    view: &'a dyn StateView,
    /// What the scan commands made: points and meshes.
    made: BTreeMap<Uuid, Option<Role>>,
    /// The digests of the files that this project wrote from the design.
    files: BTreeSet<String>,
    /// The units of the numbers in files that this project wrote and that do not say them, by digest.
    units: BTreeMap<String, BTreeSet<String>>,
}

impl<'a> Roles<'a> {
    pub fn read(view: &'a dyn StateView) -> Result<Roles<'a>, BusError> {
        let mut roles = Roles { view, made: BTreeMap::new(), files: BTreeSet::new(), units: BTreeMap::new() };
        for (_, event) in view.project_events() {
            if EXPORTS.contains(&event.type_id().as_str()) {
                roles.wrote(event.body())?;
            }
            let Some((params, outputs)) = scan::made_by(event) else { continue };
            let role = match member(event.body(), KEY) {
                Some(V::Str(s)) => Role::from_wire(s),
                // Neither points nor a mesh, such as a field.
                Some(_) => continue,
                // An event of an earlier version does not say it.
                _ => roles.of_sources(params)?,
            };
            roles.made.extend(outputs.into_iter().map(|id| (id, role)));
        }
        Ok(roles)
    }

    /// The role of points, a mesh or a CAD body: `Some(None)` when nobody said it, `None` for anything else,
    /// such as a selection or a field.
    pub fn of(&self, element: &Uuid) -> Result<Option<Option<Role>>, BusError> {
        match self.made.get(element) {
            Some(role) => Ok(Some(*role)),
            None => self.imported(element),
        }
    }

    /// The role of an element that no scan command made. A CAD body is a design. For points it is what their
    /// import said, or that the file was an export of nominal points of this project.
    fn imported(&self, element: &Uuid) -> Result<Option<Option<Role>>, BusError> {
        let Some(entity) = self.view.entity(&EntityId::new(&element.to_string())?) else { return Ok(None) };
        Ok(match entity.kind {
            cad::ELEMENT_TYPE => Some(Some(Role::Nominal)),
            POINT_SET_TYPE => Some(None),
            kind if GEOMETRY.contains(&kind) => {
                Some(assets::provenance(self.view, entity.body)?.and_then(|p| self.of_file(p)))
            }
            _ => None,
        })
    }

    /// The role of what a file holds: what the options of its import say, or else what this project wrote
    /// into it.
    fn of_file(&self, provenance: &V) -> Option<Role> {
        stated(provenance).or_else(|| self.wrote_design(provenance).then_some(Role::Nominal))
    }

    fn wrote_design(&self, provenance: &V) -> bool {
        matches!(member(provenance, "sha256"), Some(V::Str(s)) if self.files.contains(s))
    }

    /// Refuses another unit for a file than the one in which this project wrote it itself.
    pub fn own_unit(&self, provenance: &V, unit: &str) -> Result<(), BusError> {
        let Some(V::Str(sha256)) = member(provenance, "sha256") else { return Ok(()) };
        match self.units.get(sha256) {
            Some(wrote) if !wrote.contains(unit) => {
                let wrote = wrote.iter().map(String::as_str).collect::<Vec<_>>().join(" or ");
                Err(bad(format!("unit_conflict: this project wrote this file itself, in {wrote} and not in {unit}")))
            }
            _ => Ok(()),
        }
    }

    /// Notes a file that an export wrote from the design, and its unit when the file cannot say it.
    fn wrote(&mut self, export: &V) -> Result<(), BusError> {
        let (Some(V::Str(sha256)), Some(source)) = (member(export, "sha256"), member(export, "source")) else {
            return Ok(());
        };
        let silent = matches!(member(export, "format"), Some(V::Str(f)) if WITHOUT_UNIT.contains(&f.as_str()));
        if silent {
            let unit = match member(export, "options").and_then(|o| member(o, "unit")) {
                Some(V::Str(unit)) => unit.clone(),
                // An export without a unit writes metres.
                _ => "m".to_string(),
            };
            self.units.entry(sha256.clone()).or_default().insert(unit);
        }
        if self.of_sources(source)? == Some(Role::Nominal) {
            self.files.insert(sha256.clone());
        }
        Ok(())
    }

    /// The role of what a command makes from the elements that `params` names, under whatever key.
    /// Nominal points among others make a nominal result: it is not what was measured.
    pub fn of_sources(&self, params: &V) -> Result<Option<Role>, BusError> {
        let (mut found, mut all) = (None, true);
        let mut pending = vec![params];
        while let Some(v) = pending.pop() {
            match v {
                V::Obj(o) => pending.extend(o.values()),
                V::Arr(items) => pending.extend(items),
                V::Str(s) => {
                    let Ok(id) = Uuid::parse(s) else { continue };
                    match self.of(&id)? {
                        Some(Some(Role::Nominal)) => return Ok(Some(Role::Nominal)),
                        Some(Some(Role::Actual)) => found = Some(Role::Actual),
                        Some(None) => all = false,
                        None => {}
                    }
                }
                _ => {}
            }
        }
        Ok(found.filter(|_| all))
    }

    /// Refuses the design where a command takes a measurement. A comparison with it would report a part
    /// that nobody measured.
    pub fn measured(&self, element: &Uuid) -> Result<(), BusError> {
        if self.of(element)? != Some(Some(Role::Nominal)) {
            return Ok(());
        }
        let text =
            "nominal_as_actual: this is the design and not a measurement. It is a CAD body, or it was imported as \
                    nominal, or it was made from points that were imported as nominal. Give the scan as `actual`. If \
                    the points were measured, import them with the role actual.";
        Err(BusError::Precondition(PreconditionReason::False, Detail::new(text)))
    }

    /// Refuses a measurement where a comparison takes the design: every deviation would have the wrong sign
    /// and would be that of the design from the part.
    pub fn designed(&self, element: &Uuid) -> Result<(), BusError> {
        if self.of(element)? != Some(Some(Role::Actual)) {
            return Ok(());
        }
        let text = "actual_as_nominal: this is a measurement and not the design. It was imported as actual, or it was \
                    made from points that were. Give the design as `nominal` and the scan as `actual`. To compare two \
                    measurements, use compare.surface_actual.";
        Err(BusError::Precondition(PreconditionReason::False, Detail::new(text)))
    }

    /// What a comparison says about sides whose role nobody stated, as warnings like those of an import.
    pub fn doubts(&self, params: &V) -> Result<Vec<V>, BusError> {
        let mut unknown = Vec::new();
        for (key, meant) in [("actual", "measurement"), ("nominal", "design")] {
            let Some(V::Str(id)) = member(params, key) else { continue };
            let Ok(id) = Uuid::parse(id) else { continue };
            if self.of(&id)? == Some(None) {
                unknown.push((key, meant));
            }
        }
        let said = match unknown.as_slice() {
            [] => return Ok(Vec::new()),
            [(key, meant)] => format!("The program does not know whether `{key}` is the {meant}: nobody said it. "),
            _ => "The program does not know which of the two is the measurement: nobody said it. ".to_string(),
        };
        let said = said
            + "If they are the wrong way round, every deviation has the wrong sign. State it with the parameter `role` \
               of the import: `actual` for a measurement, `nominal` for the design.";
        Ok(vec![V::Obj(BTreeMap::from([
            ("code".to_string(), V::Str("role_not_stated".into())),
            (
                "detail".to_string(),
                V::Obj(BTreeMap::from([("text".to_string(), V::Str(said)), ("truncated".to_string(), V::Bool(false))])),
            ),
        ]))])
    }

    /// The role of what an import brings. Who says that the design was measured is refused.
    pub fn of_import(&self, provenance: &V) -> Result<Option<Role>, BusError> {
        let role = self.of_file(provenance);
        if role == Some(Role::Actual) && self.wrote_design(provenance) {
            return Err(bad(
                "nominal_as_actual: this project wrote this file itself, from points that are the design and not a \
                 measurement. Import it with the role nominal.",
            ));
        }
        Ok(role)
    }
}
