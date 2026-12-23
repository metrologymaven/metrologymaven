//! `import.file@1`, the format listings and the geometry imports and exports of the first-party
//! registry ([`fid_io_formats`]). Payloads go to the project store while the import is prepared, and
//! the commit makes them reachable: a refused or cancelled import leaves only unreferenced blobs.
use super::*;
use crate::assets::{self, Asset, Assets};
use crate::role::{Roles, NOT_IN_THE_FILE};
use crate::scan;
use fid_bus::handler::CancelToken;
use fid_io_cloud::ascii::{self, CloudExport};
use fid_io_cloud::doc::{Role, LOAD_BYTES};
use fid_io_cloud::{e57, las, ptx};
use fid_io_mesh::{obj, ply, staged::Staged, stl, tmf};
use fid_io_reg::detect::{list, OriginFilter};
use fid_io_reg::env::import::{ImportError, PreparedImport, IMPORT_FILE};
use fid_io_reg::report::FormatId;
use fid_io_reg::roots::Direction;
use fid_scan_cmd::Element;

/// Warnings that an export begins with: code and text.
type Notes = &'static [(&'static str, &'static str)];

/// The largest file whose bytes an entry keeps, so that a replay can read them again.
const RECORDED: u64 = fid_store::cas::CHUNK_SIZE;

pub(crate) fn generic(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    listings(set, &parts.free.roots)?;
    let defs = fid_io_formats::command_defs().map_err(failure)?;
    register(set, parts, defs.into_iter().filter(|d| d.id == "import.file").collect(), import)
}

/// The listings read what is built into the program and what is in an import folder, with a project or
/// without.
pub(crate) fn listings(set: &mut HandlerSet, roots: &Arc<Roots>) -> Result<(), BusError> {
    for direction in [Direction::Import, Direction::Export] {
        set.register(list::list_def(direction).map_err(failure)?, Box::new(Listing(direction)))?;
    }
    let files = fid_io_formats::files::list_files_def().map_err(failure)?;
    set.register(files, Box::new(super::files::ListFiles(Arc::clone(roots))))
}

pub(crate) fn meshes(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    for def in fid_io_mesh::mesh_command_defs().map_err(failure)? {
        let run = if def.id.starts_with("import.") { import } else { export };
        register(set, parts, vec![def], run)?;
    }
    Ok(())
}

pub(crate) fn clouds(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    for def in fid_io_cloud::command_defs().map_err(failure)? {
        let run = if def.id.starts_with("import.") { import } else { export };
        register(set, parts, vec![def], run)?;
    }
    Ok(())
}

pub(crate) fn cad(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    register(set, parts, fid_io_cad::command_defs().map_err(failure)?, import)
}

struct Listing(Direction);
impl Handler for Listing {
    fn run(&self, view: &dyn StateView, p: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.run_with_result(view, p, ctx).map(|r| r.0)
    }
    fn run_with_result(
        &self,
        _: &dyn StateView,
        p: &ValidParams,
        _: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        let origin = match fields(p.value())?.get("origin") {
            Some(Str(s)) => OriginFilter::from_wire(s).ok_or_else(|| bad("origin"))?,
            _ => OriginFilter::Any,
        };
        let reg = fid_io_formats::registry().map_err(|e| failure(format!("{} {}", e.family, e.code)))?;
        Ok((Vec::new(), Some(wire(&list::list_formats_value(&reg, self.0, origin))?)))
    }
}

fn formats() -> Result<fid_io_reg::Registry, BusError> {
    fid_io_formats::registry().map_err(|e| failure(format!("{} {}", e.family, e.code)))
}

pub(crate) fn assets(host: &Host) -> Result<&Assets, BusError> {
    host.assets.as_deref().ok_or_else(|| missing("no project store"))
}

/// The refusal of an import, under the bus code of its kind.
pub(crate) fn import_refused(e: ImportError) -> BusError {
    refused(e, None)
}

/// The same for a file of `size` bytes.
fn refused(e: ImportError, size: Option<u64>) -> BusError {
    let (family, reason) = e.bus_code();
    BusError::from_wire(family, reason, &super::refusals::text(&e, size)).unwrap_or_else(|| bad(&e))
}

pub(super) fn import(
    host: &Host,
    view: &dyn StateView,
    tree: &Tree,
    ctx: &HandlerCtx,
    args: &Fields,
    dry: bool,
) -> Reply {
    let mut params = args.clone();
    if dry {
        params.insert("dry_run".into(), Bool(true));
    }
    let source = file(&host.roots, ctx, &host.def, "source", text(&params, "source")?)?;
    params.insert("source".into(), Str(source));
    let generic = host.id == IMPORT_FILE;
    if let Some(Str(format)) = params.get("format").filter(|_| generic) {
        own_command(format)?;
    }
    let params = ImportParams::from_value(&Obj(params), generic).map_err(import_refused)?;
    let (reg, roots) = (formats()?, root_set(&host.roots)?);
    let stop = ctx.cancel().flag();
    let mut env = ImportEnv::new(&reg, &roots, who(ctx), ctx.entry_principal()?, tree, host.namespace);
    env.cancel = stop.as_deref();
    let project = assets(host)?;
    let mut blobs = imports::Stored::new(project.store());
    env.keeps_up_to = RECORDED;
    // Before a reader opens it: the entry has the bytes, for a replay.
    let files = host.files(&roots, env.principal, &[&params.source], dry)?;
    let command: Box<dyn ImportRun> = match host.id.as_str() {
        IMPORT_FILE => Box::new(fid_io_formats::import_file().map_err(import_refused)?),
        "import.mesh_stl@1" => Box::new(stl::import_mesh_stl_command().map_err(import_refused)?),
        "import.mesh_ply@1" => Box::new(ply::import_mesh_ply_command().map_err(import_refused)?),
        "import.mesh_obj@1" => Box::new(obj::import_mesh_obj_command().map_err(import_refused)?),
        "import.cloud_ascii@1" => Box::new(ascii::import_command().map_err(import_refused)?),
        "import.cloud_e57@1" => Box::new(e57::import_command().map_err(import_refused)?),
        "import.cloud_las@1" => Box::new(las::import_command().map_err(import_refused)?),
        "import.cloud_ptx@1" => Box::new(ptx::import_command().map_err(import_refused)?),
        // Its file can be kept in the project store as well.
        cmd::IMPORT => Box::new(cmd::import_command().map_err(|e| bad(e.code))?),
        "import.cad_step@1" => Box::new(fid_io_cad::step::import_command().map_err(import_refused)?),
        other => return Err(failure(format!("no reader for {other}"))),
    };
    let plan = command.prepare(&env, &params, Some(&mut blobs)).map_err(|e| match e.code() {
        "format_unknown" if generic => unknown_format(&reg, &params, |format| {
            let named = ImportParams { format: Some(format.clone()), dry_run: true, ..params.clone() };
            command.prepare(&env, &named, None).err()
        }),
        _ => {
            let file = roots.resolve_import(env.principal, &params.source).ok();
            refused(e, file.and_then(|f| f.file.metadata().ok()).map(|m| m.len()))
        }
    })?;
    super::blind::refuse(&plan)?;
    files.keep(&roots)?;
    staged(view, &plan, &blobs)
}

/// Many files do not say what they are. The refusal names the formats of files with that extension,
/// or all of them when the caller named one that does not exist.
///
/// When only one format has the extension, `read` tries it: a file that was cut off no longer looks like
/// what it is, and its reader can say what is wrong.
fn unknown_format(
    reg: &fid_io_reg::Registry,
    params: &ImportParams,
    read: impl FnOnce(&FormatId) -> Option<ImportError>,
) -> BusError {
    let extension = fid_io_reg::detect::extension_of(&params.source).filter(|_| params.format.is_none());
    let fits = |d: &&fid_io_reg::FormatDescriptor| extension.as_ref().is_none_or(|e| d.extensions().contains(e));
    let found = reg.list(Direction::Import, OriginFilter::Any).into_iter().filter(fits).map(|d| d.id().as_str());
    let command = |id: &str| fid_io_formats::OWN_COMMAND_ONLY.iter().find(|(f, _)| *f == id).map(|(_, c)| *c);
    let (other, own): (Vec<&str>, Vec<&str>) = found.partition(|id| command(id).is_some());
    if let ([only], [], Some(ending)) = (own.as_slice(), other.as_slice(), &extension) {
        if let Some(e) = FormatId::new(only).ok().and_then(|f| read(&f)) {
            if matches!(e.code(), "malformed" | "truncated_file" | "checksum_mismatch") {
                let detail = format!(
                    "{} The file ends in .{ending} and was read as {only}",
                    dot(super::refusals::text(&e, None))
                );
                let (family, reason) = e.bus_code();
                return BusError::from_wire(family, reason, &detail).unwrap_or_else(|| bad(&e));
            }
        }
    }
    let mut ways = Vec::new();
    if !own.is_empty() {
        ways.push(format!("give the format: {}", own.join(" or ")));
    }
    if !other.is_empty() {
        ways.push(format!("use {}", other.into_iter().filter_map(command).collect::<Vec<_>>().join(" or ")));
    }
    let why = match &params.format {
        Some(format) => format!("there is no format {}", format.as_str()),
        None => "the file does not begin as a file of a known format does. It may be damaged or cut off".into(),
    };
    bad(format!("format_unknown: {why}; {}", ways.join(", or ")))
}

fn dot(mut text: String) -> String {
    if !text.ends_with(['.', ')']) {
        text.push('.');
    }
    text
}

/// A result file needs more than a reader: name the command that has it.
fn own_command(format: &str) -> Result<(), BusError> {
    match fid_io_formats::OWN_COMMAND_ONLY.iter().find(|(f, _)| *f == format) {
        Some((_, command)) => Err(bad(format!("format_unknown: read {format} with {command}"))),
        None => Ok(()),
    }
}

/// The commit of an import whose payloads are in the project store. The document model reads QIF
/// entities as JSON values, so those stay in the event.
pub(crate) fn staged(view: &dyn StateView, plan: &PreparedImport, stored: &imports::Stored<'_>) -> Reply {
    if plan.event().format.as_str() == cmd::ID && !plan.events().is_empty() {
        let mut blobs = MemoryBlobs::default();
        let store = stored.store.blobs();
        for digest in imports::addresses(plan)?.into_iter().chain([plan.event().blob_manifest]) {
            let bytes = store.read_object(&digest, 16 << 20).map_err(failure)?;
            blobs.blobs.insert(digest, bytes);
        }
        return imports::staged_import(plan, blobs);
    }
    let record = plan.event();
    let roles = Roles::read(view)?;
    roles.own_unit(&record.provenance, plan.unit().symbol())?;
    let role = roles.of_import(&record.provenance)?;
    imports::stored_import(plan, stored, role)
}

/// A mesh or cloud of the project in metres: imported, or made by a scan or mesh command.
pub(crate) fn geometry(
    host: &Host,
    view: &dyn StateView,
    tree: &Tree,
    ctx: &HandlerCtx,
    id: &str,
) -> Result<Staged, BusError> {
    let key = Uuid::parse(id).map_err(|_| bad("invalid element ID"))?;
    let points = |cloud: &fid_geo_types::PointCloud| {
        fid_geo_types::PointSet::new(cloud.frame(), cloud.buffer().clone(), cloud.attributes().clone())
            .map(Staged::Points)
            .map_err(failure)
    };
    if let Some(found) = assets::reference(view, &key, Some(&tree.active_stage()))? {
        return match assets(host)?.load(view, &found, ctx.cancel())? {
            Asset::Mesh(mesh) => Ok(Staged::Mesh((*mesh).clone())),
            Asset::Cloud(cloud) => points(&cloud),
            Asset::Cad(_) => Err(bad("an exact CAD body has no mesh or points to export")),
        };
    }
    let cancel: &CancelToken = ctx.cancel();
    let made = host.scan.as_ref().map(|s: &Arc<scan::Host>| s.snapshot(view, cancel)).transpose();
    let made = made.map_err(|_| failure("scan elements unavailable"))?;
    match made.as_ref().and_then(|s| s.project.elements.get(&key)) {
        Some(Element::Mesh(mesh)) => Ok(Staged::Mesh((**mesh).clone())),
        Some(Element::DerivedMesh(output)) => Ok(Staged::Mesh(output.mesh().clone())),
        Some(Element::Cloud(cloud)) => points(&cloud.data),
        _ => Err(BusError::Validation(
            ValidationReason::BadReference,
            Detail::new(&format!("{id} is not a mesh or a point cloud of this project")),
        )),
    }
}

/// What an export has to say about these elements: whether one of them is the design.
pub(crate) fn notes(view: &dyn StateView, source: &SourceRef) -> Result<Notes, BusError> {
    let nominal = Roles::read(view)?.of_sources(&source.to_value())? == Some(Role::Nominal);
    let notes: Notes = if nominal { &NOT_IN_THE_FILE } else { &[] };
    Ok(notes)
}

/// Clouds for a file that holds each as its scanner had it. What a command made is where the project
/// has it, without a scanner.
fn scans(
    host: &Host,
    view: &dyn StateView,
    tree: &Tree,
    ctx: &HandlerCtx,
    ids: &[String],
) -> Result<Vec<e57::ScanExport>, BusError> {
    let mut left = LOAD_BYTES;
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        let key = Uuid::parse(id).map_err(|_| bad("invalid element ID"))?;
        let found = assets::reference(view, &key, Some(&tree.active_stage()))?;
        let scan = found.map(|r| assets(host)?.scan(view, &r, left)).transpose()?.flatten();
        let (cloud, pose) = match scan {
            Some(scan) => scan,
            None => match geometry(host, view, tree, ctx, id)? {
                Staged::Points(set) => {
                    let (frame, buffer, attributes) = (set.frame(), set.buffer().clone(), set.attributes().clone());
                    (fid_geo_types::PointCloud::new(frame, buffer, attributes).map_err(failure)?, None)
                }
                Staged::Mesh(_) => return Err(bad("this format holds point clouds, not a mesh")),
            },
        };
        let size = fid_geo_ooc::ChannelSet::of(cloud.attributes()).record_bytes().saturating_mul(cloud.len());
        left = left.checked_sub(size).ok_or_else(|| bad("too many points for one export: export fewer clouds"))?;
        let name = tree.element(&key).map_or_else(|| id.clone(), |e| e.name().as_untrusted_str().to_string());
        out.push(e57::ScanExport { cloud, pose, name });
    }
    Ok(out)
}

/// The names of the points of an imported cloud.
fn labels(host: &Host, view: &dyn StateView, tree: &Tree, id: &str) -> Result<Option<Vec<String>>, BusError> {
    let key = Uuid::parse(id).map_err(|_| bad("invalid element ID"))?;
    match assets::reference(view, &key, Some(&tree.active_stage()))? {
        Some(found) => assets(host)?.labels(view, &found),
        None => Ok(None),
    }
}

fn export(host: &Host, view: &dyn StateView, tree: &Tree, ctx: &HandlerCtx, args: &Fields, dry: bool) -> Reply {
    let mut params = args.clone();
    if dry {
        params.insert("dry_run".into(), Bool(true));
    }
    let target = file(&host.roots, ctx, &host.def, "target", text(&params, "target")?)?;
    params.insert("target".into(), Str(target));
    let params = ExportParams::from_value(&Obj(params), false).map_err(bad)?;
    if host.id.as_str() == "export.cloud_e57@1" {
        let ids = match &params.source {
            SourceRef::One(id) => std::slice::from_ref(id),
            SourceRef::Selection(ids) => ids,
        };
        let scans = scans(host, view, tree, ctx, ids)?;
        let (reg, roots) = (formats()?, root_set(&host.roots)?);
        let mut env = ExportEnv::new(&reg, &roots, who(ctx));
        let stop = ctx.cancel().flag();
        env.cancel = stop.as_deref();
        env.notes = notes(view, &params.source)?;
        let refused = |e: fid_io_reg::env::export::ExportError| not_written(&e, &format!("{}: {e}", e.code()));
        let plan = e57::export_command().map_err(refused)?.prepare(&env, &params, &scans[..]);
        return staged_export(plan.map_err(refused)?);
    }
    let id = match &params.source {
        SourceRef::One(id) => id,
        SourceRef::Selection(ids) if ids.len() == 1 => ids.first().ok_or_else(|| bad("no element"))?,
        SourceRef::Selection(_) => return Err(bad("this format holds one element: export each by itself")),
    };
    let source = geometry(host, view, tree, ctx, id)?;
    let (reg, roots) = (formats()?, root_set(&host.roots)?);
    let stop = ctx.cancel().flag();
    let mut env = ExportEnv::new(&reg, &roots, who(ctx));
    env.cancel = stop.as_deref();
    env.notes = notes(view, &params.source)?;
    let refused = |e: fid_io_reg::env::export::ExportError| not_written(&e, &format!("{}: {e}", e.code()));
    let mesh = |s: Staged| match s {
        Staged::Mesh(m) => Ok(m),
        Staged::Points(_) => Err(bad("this format holds a mesh, not a point cloud")),
    };
    // Only a cloud that came from a table has names of points.
    let cloud = |s: Staged| match s {
        Staged::Points(set) => {
            let (frame, buffer, attributes) = (set.frame(), set.buffer().clone(), set.attributes().clone());
            let cloud = fid_geo_types::PointCloud::new(frame, buffer, attributes).map_err(failure)?;
            Ok(CloudExport { cloud, labels: labels(host, view, tree, id)? })
        }
        Staged::Mesh(_) => Err(bad("this format holds a point cloud, not a mesh")),
    };
    let plan = match host.id.as_str() {
        "export.cloud_ascii@1" => ascii::export_command().map_err(refused)?.prepare(&env, &params, &cloud(source)?),
        "export.cloud_las@1" => las::export_command().map_err(refused)?.prepare(&env, &params, &cloud(source)?),
        "export.mesh_stl@1" => stl::export_mesh_stl_command().map_err(refused)?.prepare(&env, &params, &mesh(source)?),
        "export.mesh_ply@1" => {
            ply::export_mesh_ply_command().map_err(refused)?.prepare(&env, &params, &source.into_built())
        }
        "export.mesh_obj@1" => obj::export_mesh_obj_command().map_err(refused)?.prepare(&env, &params, &mesh(source)?),
        other => return Err(failure(format!("no writer for {other}"))),
    };
    staged_export(plan.map_err(refused)?)
}

/// `import.mesh_3mf@1` with the same storage as the other meshes.
pub(crate) fn import_3mf(
    host: &Host,
    view: &dyn StateView,
    tree: &Tree,
    ctx: &HandlerCtx,
    params: &CValue,
    dry: bool,
) -> Reply {
    let mut reg = fid_io_reg::Registry::new();
    tmf::register(&mut reg).map_err(bad)?;
    let roots = root_set(&host.roots)?;
    let stop = ctx.cancel().flag();
    let mut env = ImportEnv::new(&reg, &roots, who(ctx), ctx.entry_principal()?, tree, host.namespace);
    env.cancel = stop.as_deref();
    let project = assets(host)?;
    let mut blobs = imports::Stored::new(project.store());
    env.keeps_up_to = RECORDED;
    let files = host.files(&roots, env.principal, &[text(fields(params)?, "source")?], dry)?;
    let plan = tmf::prepare(&env, params, Some(&mut blobs)).map_err(crate::quality_io::diagnostic)?;
    files.keep(&roots)?;
    staged(view, &plan, &blobs)
}
