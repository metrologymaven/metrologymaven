//! Historical command lifecycle catalog and deterministic migrator chain resolution
//! (`CORE.RPL.EXEC.LOOP` REQ-002, REQ-003, AC-2, AC-3).
//!
//! Unlike [`crate::subst::CommandCatalog`] (which enforces `CORE.REG.VER.LIFE` active-manifest
//! rules rejecting migrators whose source major is `removed`), [`ReplayCatalog`] resolves
//! historical recorded commands whose original major is `State::Removed` (or absent from the
//! current retained set) by following strictly ascending migrator chains to a retained major
//! (`State::Active | State::Deprecated | State::Hidden`).

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;

use fid_canon::{parse_with_limits, to_canonical_bytes, CValue, MAX_DEPTH};
use fid_journal::verify::MAX_PAYLOAD_BYTES;
use fid_registry::{LifecycleDecl, MigratorRecord, State};
use fid_types::{CommandId, CommandName};

use super::types::{
    canonical_command_key, ensure_canonical_command_id, MigratorId, ReplayLimits, RunError, DEFAULT_MAX_COMMANDS,
    DEFAULT_MAX_MIGRATORS, MAX_COMMANDS_CAP, MAX_MIGRATORS_CAP, MAX_MIGRATOR_ID_BYTES,
};

/// Pure deterministic argument transformation for one command major upgrade (`REQ-003`).
pub trait MigratorTransform {
    fn migrate(&self, args: &CValue) -> Result<CValue, String>;
}

impl<F> MigratorTransform for F
where
    F: Fn(&CValue) -> Result<CValue, String>,
{
    fn migrate(&self, args: &CValue) -> Result<CValue, String> {
        self(args)
    }
}

/// One validated historical argument migrator (`from_major >= 1`, `to_major > from_major`).
pub struct ReplayMigrator {
    pub id: MigratorId,
    pub command: CommandName,
    pub from_major: u32,
    pub to_major: u32,
    transform: Box<dyn MigratorTransform>,
}

impl fmt::Debug for ReplayMigrator {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReplayMigrator")
            .field("id", &self.id)
            .field("command", &self.command)
            .field("from_major", &self.from_major)
            .field("to_major", &self.to_major)
            .finish()
    }
}

impl ReplayMigrator {
    /// Constructs a validated migrator (`from_major >= 1`, `to_major > from_major`, ID length
    /// within [`MAX_MIGRATOR_ID_BYTES`]).
    pub fn new(
        id: MigratorId,
        command: CommandName,
        from_major: u32,
        to_major: u32,
        transform: impl MigratorTransform + 'static,
    ) -> Result<Self, RunError> {
        if id.as_str().len() > MAX_MIGRATOR_ID_BYTES {
            return Err(RunError::CatalogInvalid(format!(
                "migrator ID {:?} exceeds {MAX_MIGRATOR_ID_BYTES} bytes",
                id.as_str()
            )));
        }
        if from_major < 1 {
            return Err(RunError::CatalogInvalid(format!(
                "migrator {id} for {command}: from_major must be >= 1 (got {from_major})"
            )));
        }
        if to_major <= from_major {
            return Err(RunError::CatalogInvalid(format!(
                "migrator {id} for {command}: to_major ({to_major}) must be greater than from_major ({from_major})"
            )));
        }
        Ok(Self { id, command, from_major, to_major, transform: Box::new(transform) })
    }

    /// Builds a [`ReplayMigrator`] from a `fid-registry` [`MigratorRecord`] and transform.
    pub fn from_record(record: &MigratorRecord, transform: impl MigratorTransform + 'static) -> Result<Self, RunError> {
        let id = MigratorId::from_migrator_record(record);
        Self::new(id, record.command.clone(), record.from_major, record.to_major, transform)
    }

    /// Applies the pure transform and checks that the result is valid canonical JSON within
    /// `MAX_PAYLOAD_BYTES` and `fid_canon::MAX_DEPTH` (rejecting non-finite numbers and excessive
    /// nesting fail-closed).
    pub fn apply(&self, args: &CValue) -> Result<CValue, String> {
        let out = self.transform.migrate(args)?;
        let bytes =
            to_canonical_bytes(&out).map_err(|e| format!("migrator {} produced non-canonical args: {e}", self.id))?;
        if bytes.len() > MAX_PAYLOAD_BYTES {
            return Err(format!(
                "migrator {} output exceeds MAX_PAYLOAD_BYTES ({} > {MAX_PAYLOAD_BYTES})",
                self.id,
                bytes.len()
            ));
        }
        parse_with_limits(&bytes, MAX_PAYLOAD_BYTES, MAX_DEPTH)
            .map_err(|e| format!("migrator {} output violated canonical depth/size bounds: {e}", self.id))?;
        Ok(out)
    }
}

/// Validated, strictly ascending, duplicate-free migrator graph for historical replay (`REQ-003`).
#[derive(Debug)]
pub struct MigratorRegistry {
    migrators: Vec<ReplayMigrator>,
    /// `(command_name, from_major) -> { to_major -> index in `migrators` }`.
    edges: BTreeMap<(String, u32), BTreeMap<u32, usize>>,
    max_migrators: usize,
}

impl Default for MigratorRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl MigratorRegistry {
    pub fn new() -> Self {
        Self { migrators: Vec::new(), edges: BTreeMap::new(), max_migrators: DEFAULT_MAX_MIGRATORS }
    }

    pub fn with_max_migrators(max_migrators: usize) -> Self {
        Self { migrators: Vec::new(), edges: BTreeMap::new(), max_migrators: max_migrators.min(MAX_MIGRATORS_CAP) }
    }

    pub fn len(&self) -> usize {
        self.migrators.len()
    }

    pub fn is_empty(&self) -> bool {
        self.migrators.is_empty()
    }

    /// Registers one migrator edge, rejecting duplicates and enforcing `max_migrators`.
    pub fn register(&mut self, migrator: ReplayMigrator) -> Result<(), RunError> {
        if self.migrators.len() >= self.max_migrators {
            return Err(RunError::LimitExceeded(format!(
                "migrator registry reached max_migrators ({})",
                self.max_migrators
            )));
        }
        let key = (migrator.command.as_str().to_string(), migrator.from_major);
        let to_major = migrator.to_major;
        let outgoing = self.edges.entry(key).or_default();
        if outgoing.contains_key(&to_major) {
            return Err(RunError::CatalogInvalid(format!(
                "duplicate migrator edge {}@{} -> {}@{}",
                migrator.command, migrator.from_major, migrator.command, to_major
            )));
        }
        let idx = self.migrators.len();
        self.migrators.push(migrator);
        outgoing.insert(to_major, idx);
        Ok(())
    }

    /// Deterministic BFS resolving the shortest migrator chain from `(command_name, start_major)`
    /// to any major satisfying `is_retained`, breaking equal-length ties by lowest next major at
    /// each step and bounding depth by `max_hops`.
    pub fn resolve_chain(
        &self,
        command_name: &str,
        start_major: u32,
        max_hops: usize,
        is_retained: impl Fn(u32) -> bool,
    ) -> Option<(u32, Vec<&ReplayMigrator>)> {
        if max_hops == 0 {
            return None;
        }
        let mut visited: BTreeSet<u32> = BTreeSet::new();
        let mut queue: VecDeque<(u32, Vec<usize>)> = VecDeque::new();
        visited.insert(start_major);
        queue.push_back((start_major, Vec::new()));

        while let Some((cur, path)) = queue.pop_front() {
            if path.len() >= max_hops {
                continue;
            }
            let Some(outgoing) = self.edges.get(&(command_name.to_string(), cur)) else {
                continue;
            };
            for (&next_major, &edge_idx) in outgoing {
                if !visited.insert(next_major) {
                    continue;
                }
                let mut next_path = Vec::with_capacity(path.len() + 1);
                next_path.extend_from_slice(&path);
                next_path.push(edge_idx);
                if is_retained(next_major) {
                    let chain: Vec<&ReplayMigrator> =
                        next_path.into_iter().filter_map(|i| self.migrators.get(i)).collect();
                    return Some((next_major, chain));
                }
                if next_path.len() < max_hops {
                    queue.push_back((next_major, next_path));
                }
            }
        }
        None
    }
}

/// Resolution outcome for one recorded `(command, major)` against [`ReplayCatalog`].
#[derive(Debug)]
pub enum ResolvedCommand<'a> {
    /// Dispatched directly to the recorded major (`Active`, `Deprecated`, or `Hidden`).
    Direct { command: CommandId, hidden_major: bool },
    /// Migrated along an ordered chain of migrators to a retained target major.
    Migrated { target: CommandId, hidden_major: bool, chain: Vec<&'a ReplayMigrator> },
    /// Command major is removed or unknown and no migrator chain reaches a retained major.
    Missing,
}

/// Lifecycle states and historical argument migrators used by the replay execution loop.
#[derive(Debug)]
pub struct ReplayCatalog {
    states: BTreeMap<(String, u32), State>,
    migrators: MigratorRegistry,
    max_commands: usize,
}

impl Default for ReplayCatalog {
    fn default() -> Self {
        Self::new()
    }
}

impl ReplayCatalog {
    pub fn new() -> Self {
        Self { states: BTreeMap::new(), migrators: MigratorRegistry::new(), max_commands: DEFAULT_MAX_COMMANDS }
    }

    pub fn with_limits(limits: &ReplayLimits) -> Self {
        Self {
            states: BTreeMap::new(),
            migrators: MigratorRegistry::with_max_migrators(limits.max_migrators),
            max_commands: limits.max_commands.min(MAX_COMMANDS_CAP),
        }
    }

    /// Builds a catalog from validated `fid-registry` [`LifecycleDecl`] records.
    pub fn from_decls(decls: &[LifecycleDecl], limits: &ReplayLimits) -> Result<Self, RunError> {
        limits.validate()?;
        let mut catalog = Self::with_limits(limits);
        for d in decls {
            catalog.register_decl(d)?;
        }
        Ok(catalog)
    }

    /// Registers one `(CommandId, State)` lifecycle entry, rejecting non-canonical leading-zero
    /// command IDs, duplicates, and exceeding `max_commands`.
    pub fn register_command(&mut self, command: CommandId, state: State) -> Result<(), RunError> {
        let key = ensure_canonical_command_id(&command)?;
        if self.states.contains_key(&key) {
            return Err(RunError::CatalogInvalid(format!("command {command} is declared more than once")));
        }
        if self.states.len() >= self.max_commands {
            return Err(RunError::LimitExceeded(format!(
                "replay catalog reached max_commands ({})",
                self.max_commands
            )));
        }
        self.states.insert(key, state);
        Ok(())
    }

    /// Validates and registers one [`LifecycleDecl`].
    pub fn register_decl(&mut self, decl: &LifecycleDecl) -> Result<(), RunError> {
        decl.validate().map_err(|e| RunError::CatalogInvalid(e.to_string()))?;
        self.register_command(decl.command.clone(), decl.lifecycle.state)
    }

    /// Registers one historical argument migrator (`from_major` may be `State::Removed` or absent).
    pub fn register_migrator(&mut self, migrator: ReplayMigrator) -> Result<(), RunError> {
        self.migrators.register(migrator)
    }

    /// Returns the declared lifecycle state for `command`, if any (keyed canonically by
    /// `(name, major)`).
    pub fn state(&self, command: &CommandId) -> Option<State> {
        self.states.get(&canonical_command_key(command)).copied()
    }

    /// Returns a reference to the underlying [`MigratorRegistry`].
    pub fn migrators(&self) -> &MigratorRegistry {
        &self.migrators
    }

    /// Resolves how a recorded `command` should be dispatched (`REQ-002`, `REQ-003`).
    pub fn resolve(&self, recorded: &CommandId, max_hops: usize) -> ResolvedCommand<'_> {
        let Ok(cmd_name) = CommandName::parse(recorded.name()) else {
            return ResolvedCommand::Missing;
        };
        let key = canonical_command_key(recorded);
        match self.states.get(&key) {
            Some(State::Active | State::Deprecated) => {
                let Ok(canonical) = CommandId::new(&cmd_name, recorded.major()) else {
                    return ResolvedCommand::Missing;
                };
                ResolvedCommand::Direct { command: canonical, hidden_major: false }
            }
            Some(State::Hidden) => {
                let Ok(canonical) = CommandId::new(&cmd_name, recorded.major()) else {
                    return ResolvedCommand::Missing;
                };
                ResolvedCommand::Direct { command: canonical, hidden_major: true }
            }
            Some(State::Removed) | None => {
                let name_str = recorded.name().to_string();
                let is_retained = |major: u32| -> bool {
                    self.states
                        .get(&(name_str.clone(), major))
                        .is_some_and(|s| matches!(s, State::Active | State::Deprecated | State::Hidden))
                };
                let Some((target_major, chain)) =
                    self.migrators.resolve_chain(recorded.name(), recorded.major(), max_hops, is_retained)
                else {
                    return ResolvedCommand::Missing;
                };
                let Ok(target) = CommandId::new(&cmd_name, target_major) else {
                    return ResolvedCommand::Missing;
                };
                let hidden_major = matches!(self.states.get(&(name_str, target_major)), Some(State::Hidden));
                ResolvedCommand::Migrated { target, hidden_major, chain }
            }
        }
    }
}
