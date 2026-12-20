//! CLI and named-tool entry points for body reads, extraction, organisation,
//! inline evaluation and projection. Document commands use the caller's
//! branch-local GEO.TYPES.REG transaction just as selection commands do.

use crate::{
    adapter::*,
    cad_groups::{Collections, TopologyLookup, COMMANDS},
    cad_nominal::{Nominals, EXTRACT_NOMINAL},
    cad_topo::{self, BodySource, DESCRIBE_BODY, VALIDATE_BODY},
    dist_cmds::{self, ProjectionInputs, PROJECT_POINTS},
    nurbs_cmds::{self, EVALUATE_CURVE, EVALUATE_SURFACE, INVERT_POINT},
    ConversionRecord, FramePrincipal, GeoTx, SelectionRegistry, Surface,
};
use crate::{ElementTree, GeoCmdError, TreeEntry};
use std::{collections::BTreeMap, io::Read};

#[cfg(not(target_family = "wasm"))]
pub mod bus;

/// Replay stages document IDs alongside the dependency index. The immutable
/// geometry can be very large, so keep the original tree borrowed.
struct ReplayTree<'a> {
    base: &'a dyn ElementTree,
    edits: BTreeMap<Uuid, Option<&'static str>>,
    additions: BTreeMap<Uuid, TreeEntry>,
}
impl ElementTree for ReplayTree<'_> {
    fn get(&self, id: &Uuid) -> Option<&TreeEntry> {
        if self.edits.contains_key(id) {
            self.additions.get(id)
        } else {
            self.base.get(id)
        }
    }
    fn insert(&mut self, _: Uuid, _: TreeEntry) -> std::result::Result<(), GeoCmdError> {
        Err(GeoCmdError::Internal("geometry insert during CAD document replay"))
    }
    fn replace(&mut self, _: &Uuid, _: TreeEntry) -> std::result::Result<TreeEntry, GeoCmdError> {
        Err(GeoCmdError::Internal("geometry replacement during CAD document replay"))
    }
    fn document_edits(&mut self, edits: BTreeMap<Uuid, Option<&'static str>>) -> std::result::Result<(), GeoCmdError> {
        for (id, kind) in edits {
            if let Some(kind) = kind {
                self.additions.insert(id, TreeEntry::Other { kind: kind.into() });
                self.edits.insert(id, Some(kind));
            } else {
                self.additions.remove(&id);
                if self.base.get(&id).is_some() {
                    self.edits.insert(id, None);
                } else {
                    self.edits.remove(&id);
                }
            }
        }
        Ok(())
    }
}

pub struct Context<'a, 'tx> {
    pub tx: &'a mut GeoTx<'tx>,
    pub source: &'a dyn BodySource,
    pub topology: &'a dyn TopologyLookup,
    pub selections: &'a SelectionRegistry,
    pub principal: &'a FramePrincipal,
    pub cancel: &'a dyn dist_cmds::Cancellation,
    /// True while recording or running a Command Program.
    pub recording: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct JournalEntry {
    pub command: String,
    pub principal: FramePrincipal,
    pub params: V,
    pub result: V,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Activity {
    pub command: String,
    pub surface: Surface,
    pub conversion: Option<ConversionRecord>,
    pub outcome: &'static str,
}
#[derive(Clone, Debug, Default)]
pub struct CadDocument {
    pub collections: Collections,
    pub nominals: Nominals,
    pub journal: Vec<JournalEntry>,
    pub activity: Vec<Activity>,
}

impl CadDocument {
    /// A command ID without its major. All commands here implement major 1.
    pub fn execute(&mut self, ctx: &mut Context<'_, '_>, surface: Surface, cmd: &str, params: &V) -> Result<V> {
        let mut conversion = None;
        if ctx.cancel.is_cancelled() {
            return Err(error("cancelled", cmd));
        }
        let read = match cmd {
            DESCRIBE_BODY | VALIDATE_BODY => cad_topo::execute(ctx.tx.tree, ctx.source, cmd, params),
            EVALUATE_CURVE | EVALUATE_SURFACE | INVERT_POINT => nurbs_cmds::execute(cmd, params),
            PROJECT_POINTS => {
                let input = ProjectionInputs {
                    tree: ctx.tx.tree,
                    selections: ctx.selections,
                    bodies: ctx.source,
                    config: Default::default(),
                    cancel: ctx.cancel,
                };
                dist_cmds::project_points(&input, params).map(|p| {
                    let value = p.to_value();
                    conversion = p.conversion;
                    value
                })
            }
            EXTRACT_NOMINAL if object(params)?.get("dry_run") == Some(&V::Bool(true)) => {
                self.nominals.extract(ctx.tx, ctx.source, ctx.selections, params)
            }
            _ => {
                let entry = self.commit(ctx, cmd, params, None)?;
                let result = entry.result.clone();
                self.journal.push(entry);
                return Ok(result);
            }
        };
        if ctx.recording {
            self.activity.push(Activity {
                command: format!("{cmd}@1"),
                surface,
                conversion,
                outcome: read.as_ref().err().map_or("ok", CommandError::code),
            });
        }
        read
    }

    fn commit(
        &mut self,
        ctx: &mut Context<'_, '_>,
        cmd: &str,
        params: &V,
        recorded: Option<&JournalEntry>,
    ) -> Result<JournalEntry> {
        let result = if cmd == EXTRACT_NOMINAL {
            if object(params)?.get("dry_run") == Some(&V::Bool(true)) {
                return Err(bad("preview cannot be replayed as a write"));
            }
            self.nominals.extract(ctx.tx, ctx.source, ctx.selections, params)?
        } else if COMMANDS.contains(&cmd) {
            let id = if let Some(entry) = recorded { Some(uuid(get(object(&entry.result)?, "id")?)?) } else { None };
            self.collections.change(ctx.tx, ctx.topology, cmd, params, id)?
        } else {
            return Err(error("unknown_command", crate::error::kept(cmd)));
        };
        Ok(JournalEntry {
            command: format!("{cmd}@1"),
            principal: recorded.map_or(ctx.principal, |e| &e.principal).clone(),
            params: params.clone(),
            result,
        })
    }

    /// Replay a sequence against the same starting project, retaining recorded
    /// UUIDv7 observations. Reject divergence without publishing a partial state.
    pub fn replay_exact(&mut self, ctx: &mut Context<'_, '_>, entries: &[JournalEntry]) -> Result<()> {
        self.replay_with(ctx, entries, |_| Ok(()))
    }

    /// Prepare the bus projection before committing any of the staged edits.
    fn replay_with<T>(
        &mut self,
        ctx: &mut Context<'_, '_>,
        entries: &[JournalEntry],
        project: impl FnOnce(&Self) -> Result<T>,
    ) -> Result<T> {
        let mut staged =
            Self { collections: self.collections.clone(), nominals: self.nominals.clone(), ..Self::default() };
        let mut edges = ctx.tx.edges.clone();
        let mut states = ctx.tx.states.clone();
        let mut tree = ReplayTree { base: ctx.tx.tree, edits: BTreeMap::new(), additions: BTreeMap::new() };
        let mut tx = GeoTx {
            tree: &mut tree,
            edges: &mut edges,
            states: &mut states,
            mode: ctx.tx.mode,
            namespace: ctx.tx.namespace,
            source: ctx.tx.source,
        };
        let mut local = Context {
            tx: &mut tx,
            source: ctx.source,
            topology: ctx.topology,
            selections: ctx.selections,
            principal: ctx.principal,
            cancel: ctx.cancel,
            recording: false,
        };
        for (i, entry) in entries.iter().enumerate() {
            let cmd = entry.command.strip_suffix("@1").ok_or_else(|| error("unknown_command", &entry.command))?;
            let actual = staged.commit(&mut local, cmd, &entry.params, Some(entry))?;
            if actual != *entry {
                return Err(error("replay_mismatch", cmd).at(i));
            }
            staged.journal.push(actual);
        }
        let projection = project(&staged)?;
        let edits = tree.edits;
        ctx.tx.tree.document_edits(edits)?;
        *ctx.tx.edges = edges;
        *ctx.tx.states = states;
        self.collections = staged.collections;
        self.nominals = staged.nominals;
        self.journal.extend(staged.journal);
        Ok(projection)
    }

    pub fn invoke_mcp(&mut self, ctx: &mut Context<'_, '_>, tool: &str, params: &[u8]) -> Result<Vec<u8>> {
        let name = tool.strip_prefix("geo_").ok_or_else(|| error("unknown_command", crate::error::kept(tool)))?;
        json(&self.execute(ctx, Surface::Mcp, &format!("geo.{name}"), &parse(params)?)?)
    }

    pub fn invoke_cli(&mut self, ctx: &mut Context<'_, '_>, args: &[&str]) -> Result<Vec<u8>> {
        let (cmd, params) = parse_cli(args, ctx.principal)?;
        json(&self.execute(ctx, Surface::Cli, &cmd, &params)?)
    }
}

fn json_argument(s: &str, principal: &FramePrincipal) -> Result<V> {
    if s.trim_start().starts_with(['[', '{']) {
        return parse(s.as_bytes());
    }
    if !matches!(principal, FramePrincipal::Human { .. }) {
        return Err(error("raw_path_refused", "agents must provide inline geometry or an element ID"));
    }
    let mut bytes = vec![];
    std::fs::File::open(s).map_err(bad)?.take(16 * 1024 * 1024 + 1).read_to_end(&mut bytes).map_err(bad)?;
    parse(&bytes)
}
fn parse_cli(args: &[&str], principal: &FramePrincipal) -> Result<(String, V)> {
    if args.len() > 100_000 {
        return Err(bad("too many arguments"));
    }
    let [sub, rest @ ..] = args else {
        return Err(bad("missing subcommand"));
    };
    let cmd = format!("geo.{}", sub.replace('-', "_"));
    let mut fields = Fields::new();
    let mut it = rest.iter().copied().peekable();
    while let Some(arg) = it.next() {
        if arg == "--json" {
            continue;
        }
        let (key, v) = if let Some(name) = arg.strip_prefix("--") {
            let key = name.replace('-', "_");
            let mut take = || it.next().ok_or_else(|| bad(format!("missing {arg} argument")));
            let val = match key.as_str() {
                "merge" | "dry_run" => V::Bool(true),
                "summary" => match it.peek().copied() {
                    Some("false" | "true") => V::Bool(it.next() == Some("true")),
                    _ => V::Bool(true),
                },
                "page" | "cap" | "grid" | "order" => V::Num(take()?.parse::<u32>().map_err(bad)?.into()),
                "def" | "params" | "direction" => json_argument(take()?, principal)?,
                "points" => {
                    let s = take()?;
                    if Uuid::parse(s).is_ok() {
                        text(s)
                    } else {
                        json_argument(s, principal)?
                    }
                }
                "faces" | "edges" | "vertices" | "add" | "remove" => {
                    let mut values = vec![];
                    while it.peek().is_some_and(|s| !s.starts_with("--")) {
                        let Some(v) = it.next() else { break };
                        if v.starts_with('[') {
                            values.extend_from_slice(array(&parse(v.as_bytes())?)?);
                        } else if v.starts_with('{') {
                            values.push(parse(v.as_bytes())?);
                        } else {
                            values.push(text(v));
                        }
                    }
                    match values.as_slice() {
                        [] => return Err(bad("expected one or more IDs")),
                        [V::Str(s)] if matches!(s.as_str(), "all" | "<all>") => text(s),
                        _ => V::Arr(values),
                    }
                }
                _ => text(take()?),
            };
            (key, val)
        } else {
            let key = if sub.ends_with("-group") {
                "group"
            } else if sub.ends_with("-layer") {
                "layer"
            } else {
                "body"
            };
            (key.into(), text(arg))
        };
        if fields.insert(key, v).is_some() {
            return Err(bad("duplicate argument"));
        }
    }
    Ok((cmd, V::Obj(fields)))
}
