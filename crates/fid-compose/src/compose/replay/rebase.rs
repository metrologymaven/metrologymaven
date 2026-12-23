//! Runs the commands of a branch again on a target that has moved on (spec node `CORE.RPL.RETGT.REBASE`,
//! decision D-126).
//!
//! `fid_replay::rebase` finds the commands and compares. This is the project that they run on: a scratch copy
//! of the whole journal, as for a replay, whose state is that of the target head and then follows the new
//! results. The project itself is only read. A [`Trial`] holds the drafts and keeps the copy, because a command
//! that gives something else on the target may have made new blobs, and only the copy has them.

use super::*;
use fid_journal::{Journal, ObservedInput, RecordedCall};
use fid_replay::rebase::{rebase, Entries, History, Limits, RebaseError, RebaseResult, Side, Stop, Target};

/// What a branch gives on another head.
pub(crate) struct Trial {
    pub(crate) result: RebaseResult,
    scratch: Scratch,
}

impl fmt::Debug for Trial {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Trial").field("result", &self.result).finish_non_exhaustive()
    }
}

impl Trial {
    /// Puts the blobs that the drafts name into `store`, where most of them are already. Until an entry names
    /// them there, they are files that belong to nothing, as after a commit that failed.
    pub(crate) fn bring_blobs(&self, store: &Store) -> Result<(), BusError> {
        let failed = |e: &dyn fmt::Display| {
            BusError::Internal(InternalReason::Storage, Detail::new(&format!("a new blob: {e}")))
        };
        for step in &self.result.steps {
            let fid_journal::DraftBody::Command(made) = &step.draft.body else { continue };
            let events = made.events.iter().map(|e| Event::from_value(e.clone())).collect::<Result<Vec<_>, _>>()?;
            for digest in fid_bus::pipeline::project_blob_refs(&events)? {
                let address = fid_types::Digest::from_bytes(digest.0);
                store.blobs().carry(self.scratch.store.blobs(), &address).map_err(|e| failed(&e))?;
            }
        }
        Ok(())
    }
}

/// Most bytes of a file that a command read, as many as a replay serves.
const MAX_FILE: u64 = fid_store::cas::CHUNK_SIZE;

fn program(e: impl fmt::Display) -> RebaseError {
    RebaseError::Failed(e.to_string())
}

/// The entries of the project, each checked when it is read.
struct Journaled<'a>(&'a Store);

impl Entries for Journaled<'_> {
    fn entry(&self, entry: &fid_types::Digest) -> Result<VerifiedEntry, String> {
        let row: Option<(i64, Option<String>)> = self
            .0
            .read(|conn| {
                let mut st = conn.prepare("SELECT seq, prev_hash FROM entries WHERE hash = ?1 AND stream = ?2")?;
                let mut rows = st.query_map((entry.to_string(), RECORD_STREAM), |r| Ok((r.get(0)?, r.get(1)?)))?;
                rows.next().transpose()
            })
            .map_err(|e| e.to_string())?;
        let missing = || format!("entry {entry} is not in the journal");
        let (seq, prev) = row.ok_or_else(missing)?;
        let before = u64::try_from(seq).ok().and_then(|s| s.checked_sub(1)).ok_or_else(missing)?;
        let prev = prev.as_deref().and_then(parse_digest).ok_or_else(missing)?;
        let mut found = None;
        Journal::visit_verified_range(self.0, RECORD_STREAM, (before > 0).then_some((before, prev)), seq, |e| {
            found = Some(e);
            Ok::<(), std::convert::Infallible>(())
        })
        .map_err(|e| e.to_string())?
        .unwrap_or_else(|never| match never {});
        found.ok_or_else(missing)
    }
}

/// The scratch copy at the target, and what the commands have made of it.
struct Ground<'a, 'b> {
    bus: &'b Replay<'a>,
    steps: std::cell::RefMut<'b, Steps>,
    held: Held,
    cancel: &'b CancelToken,
    /// The elements that the target has, and those that the source had before the next command.
    on_target: BTreeSet<String>,
    on_source: BTreeSet<String>,
    /// The commands of the source from the ancestor on that `on_source` does not have yet, also those that are
    /// not run because the target has them.
    way: std::vec::IntoIter<(Digest, Vec<OutputDigest>)>,
}

/// Notes what the outputs of an entry do to the elements that are there.
fn outputs_of(outputs: &[OutputDigest], there: &mut BTreeSet<String>) {
    for output in outputs {
        let Some(id) = &output.entity else { continue };
        if output.digest == fid_journal::TOMBSTONE {
            there.remove(id);
        } else {
            there.insert(id.clone());
        }
    }
}

impl Ground<'_, '_> {
    /// An element that `entry` made on its branch and that the target has as well. Most commands would refuse
    /// that; one that does not would write over it.
    fn made_twice(&self, entry: &VerifiedEntry) -> Option<String> {
        let HeaderBody::Command(command) = &entry.header().body else { return None };
        let ids =
            command.outputs.iter().filter(|o| o.digest != fid_journal::TOMBSTONE).filter_map(|o| o.entity.as_ref());
        ids.into_iter().find(|id| !self.on_source.contains(*id) && self.on_target.contains(*id)).cloned()
    }

    fn files(&self, record: &ReplayRecord) -> Result<BTreeMap<[u8; 32], Arc<[u8]>>, Stop> {
        let mut files = BTreeMap::new();
        for observed in &record.observations {
            let ObservedInput::Blob { digest, .. } = observed else { continue };
            let address = fid_types::Digest::from_bytes(digest.0);
            let bytes = self.steps.scratch.store.blobs().read_object(&address, MAX_FILE);
            let bytes = bytes.map_err(|e| Stop::Conflict {
                code: "missing_input".to_string(),
                why: format!("a file that the command read cannot be read from the project: {e}"),
            })?;
            files.insert(digest.0, Arc::from(bytes));
        }
        Ok(files)
    }

    fn draft(&mut self, entry: &VerifiedEntry) -> Result<EntryDraft, Stop> {
        let stop = |e: BusStepError| Stop::Failed(e.message);
        let header = entry.header();
        let conflict = |code: &str, why: String| Stop::Conflict { code: code.to_string(), why };
        if let Some(id) = self.made_twice(entry) {
            return Err(conflict("id_exists", format!("the target has the element {id} already")));
        }
        let HeaderBody::Command(command) = &header.body else { return Err(Stop::Failed("no command".to_string())) };
        let name = format!("{}@{}", command.id, command.major);
        // The gaps of an old entry do not tell what this program knows of the command.
        if crate::observe::AUDITED.binary_search(&name.as_str()).is_err() {
            return Err(conflict(
                "not_audited",
                "nobody has checked that the command reads only its entry".to_string(),
            ));
        }
        let def = self.bus.composition.defs.get(&name);
        let def =
            def.ok_or_else(|| conflict("unknown_command", "this program does not have the command".to_string()))?;
        let args = entry.payload().values.get(&Field::Args).cloned().unwrap_or(CValue::Null);
        let record = entry.payload().values.get(&Field::Replay).ok_or_else(|| Stop::Failed("no record".to_string()))?;
        let record = ReplayRecord::from_value(record).map_err(|e| Stop::Failed(e.to_string()))?;
        let roots = self.bus.roots(&self.steps, def, &args).map_err(stop)?;
        // It is a new entry of this program, so a text that names a version names this one.
        let outside = Outside { files: self.files(&record)?, roots, ..Outside::default() };

        let head = self.bus.then.branch_head(WORKING_BRANCH).map_err(|e| Stop::Failed(e.to_string()))?;
        let agent = header.principal.kind == fid_types::PrincipalKind::Agent;
        let made_on = self.bus.made_on(header).map_err(stop)?;
        let branch = made_on.as_ref().map_or(header.branch.as_str(), BranchName::as_str);
        let own = agent.then(|| (branch.to_string(), self.held.clone()));
        let main = (self.held.clone(), head.unwrap_or(GENESIS_PREV));
        self.bus.place(&mut self.steps, main, own).map_err(stop)?;
        let salts = entry.payload().recorded_salts();
        let (given, read) = crate::observe::replay(&record, &salts, Some(outside), || {
            self.bus.run.draft(entry, made_on.as_ref(), self.cancel)
        });
        if let Some(why) = self.steps.no_room() {
            return Err(Stop::Failed(why));
        }
        let mut draft = match (given, read) {
            (Err(NotRun::Cancelled), _) => return Err(Stop::Cancelled),
            (Err(NotRun::Failed(e @ BusError::Internal(..))), Ok(())) => {
                return Err(Stop::Failed(format!("the command fails: {e}: {}", e.detail().as_untrusted_str())));
            }
            (_, Err(e)) => {
                return Err(conflict(
                    fid_replay::rebase::OTHER_INPUTS,
                    format!("the command reads other inputs: {e:?}"),
                ))
            }
            (Err(NotRun::Failed(e)), Ok(())) => {
                return Err(conflict(
                    e.code().as_str(),
                    format!("the command fails: {}", e.detail().as_untrusted_str()),
                ));
            }
            (Err(NotRun::Never(why) | NotRun::Refused(why) | NotRun::NotAllowed(why)), Ok(())) => {
                return Err(conflict("not_allowed", why));
            }
            (Err(NotRun::NoEntry), Ok(())) => {
                return Err(conflict("no_change", "the command changes nothing on the target".to_string()));
            }
            (Ok(draft), Ok(())) => draft,
        };
        let fid_journal::DraftBody::Command(made) = &mut draft.body else {
            return Err(Stop::Failed("a command gave no command".to_string()));
        };
        // It was served what was recorded and has asked for all of it, or the run would not be here.
        let decided = made.replay.take().unwrap_or_default();
        made.replay = Some(Box::new(ReplayRecord {
            context: self.bus.composition.replay_context(self.bus.past.namespace),
            observations: record.observations,
            gaps: self.bus.composition.host_gaps().iter().map(ToString::to_string).collect(),
            ..*decided
        }));
        let events = made.events.iter().map(|e| Event::from_value(e.clone())).collect::<Result<Vec<_>, _>>();
        let events = events.map_err(|e| Stop::Failed(e.to_string()))?;
        let mut after = self.held.clone();
        after
            .apply(&events)
            .and_then(|()| after.note_operations(header.hash, &origin(header), &events))
            .map_err(|e| conflict("does_not_fit", format!("the project cannot hold the result: {e}")))?;
        self.held = after;
        outputs_of(&made.outputs, &mut self.on_target);
        Ok(draft)
    }
}

impl Target for Ground<'_, '_> {
    fn run(&mut self, entry: &VerifiedEntry, _: &RecordedCall, _: &dyn CancelCheck) -> Result<EntryDraft, Stop> {
        while let Some((hash, _)) = self.way.as_slice().first() {
            if *hash == entry.header().hash {
                break;
            }
            if let Some((_, outputs)) = self.way.next() {
                outputs_of(&outputs, &mut self.on_source);
            }
        }
        self.draft(entry)
    }
}

impl Replayer {
    /// Runs what `source` has and `target` lacks on a copy of the project at the head of `target`. The project
    /// is not changed. Both heads are those of the caller, so that a promotion compares them again when it
    /// writes the drafts (D-126, 7).
    pub(crate) fn trial(&self, source: Side<'_>, target: Side<'_>, cancel: &CancelToken) -> Result<Trial, RebaseError> {
        if let Some(why) = &self.unread {
            return Err(RebaseError::Damaged(why.clone()));
        }
        let store = &self.past.store;
        let mut history = History::default();
        // What the entries of each path say of its elements.
        let mut outputs: BTreeMap<fid_types::Digest, Vec<OutputDigest>> = BTreeMap::new();
        let mut n = 0usize;
        Journal::visit_verified_store(store, RECORD_STREAM, |entry| {
            n = n.wrapping_add(1);
            if n % 256 == 0 && cancel.is_cancelled() {
                return Err(RebaseError::Cancelled);
            }
            if let HeaderBody::Command(command) = &entry.header().body {
                outputs.insert(fid_types::Digest::from_bytes(entry.header().hash.0), command.outputs.clone());
            }
            history.push(entry.header())
        })
        .map_err(|e| RebaseError::Damaged(e.to_string()))??;

        let composition = &self.composition;
        let span = Span { branch: WORKING_BRANCH.to_string(), from_seq: u64::MAX, to_seq: u64::MAX };
        let bus = Replay::new(composition, &self.past, cancel, self.max_reread, &span, self.scratch.as_deref())
            .map_err(program)?;
        let mut steps = bus.steps.borrow_mut();
        let end = u64::try_from(i64::MAX).unwrap_or(u64::MAX);
        if let Err(e) = bus.advance(&mut steps, end) {
            return Err(if steps.stopped.is_some() { RebaseError::Cancelled } else { program(e.message) });
        }
        let there = |path: &[fid_types::Digest]| {
            let mut found = BTreeSet::new();
            path.iter().filter_map(|entry| outputs.get(entry)).for_each(|o| outputs_of(o, &mut found));
            found
        };
        let (ours, theirs) = (history.path(source.head.as_ref())?, history.path(target.head.as_ref())?);
        let shared = ours.iter().zip(&theirs).take_while(|(a, b)| a == b).count();
        let held = self.past.along(&theirs).map_err(program)?;
        let way: Vec<_> = ours
            .iter()
            .skip(shared)
            .map(|entry| (Digest(entry.to_bytes()), outputs.get(entry).cloned().unwrap_or_default()))
            .collect();
        let mut ground = Ground {
            bus: &bus,
            steps,
            held,
            cancel,
            on_target: there(&theirs),
            on_source: there(ours.get(..shared).unwrap_or_default()),
            way: way.into_iter(),
        };
        let entries = Journaled(store);
        let result = rebase(&history, &entries, source, target, &mut ground, Limits::default(), &Cancelled(cancel))?;
        drop(ground);
        Ok(Trial { result, scratch: bus.steps.into_inner().scratch })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use crate::{HostPort, InProcessHost, ProjectRef, SystemUpgradeClock};
    use fid_bus::port::SessionHost;
    use fid_bus_api::{ApiReply, BusCall, BusPort, PortKind};
    use fid_journal::append::AppendRequest;
    use fid_journal::{DraftBody, Promoted};
    use fid_replay::ReplayOutcome;
    use fid_store::{OpenMode, ProjectLocation};

    const AGENT: &str = "agent/claude/1";

    /// A folder with the project `p`, which the program made.
    struct Lab(PathBuf);

    impl Drop for Lab {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    impl Lab {
        fn new(name: &str) -> Lab {
            let base = std::env::temp_dir().join(format!("fid-rebase-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&base);
            std::fs::create_dir_all(&base).unwrap();
            let lab = Lab(std::fs::canonicalize(base).unwrap());
            let mut port = lab.host(false).into_port();
            done(&mut port, "project.create_project@1", vec![("target", text("root:home/p")), ("label", text("A"))]);
            lab
        }

        fn host(&self, agent: bool) -> InProcessHost {
            let root = vec![("id", text("home")), ("kind", text("export")), ("path", text(self.0.to_str().unwrap()))];
            let roots = fid_bus::policy::fs::Roots::from_value(&CValue::Arr(vec![object(root)])).unwrap();
            let user = crate::process_os_user().unwrap();
            let sessions = Arc::new(SessionHost::new(user, None, Box::new(SystemUpgradeClock)).unwrap());
            let composition = Composition::workspace().unwrap();
            match agent {
                true => InProcessHost::with_agent(sessions, "Claude", roots, composition).unwrap(),
                false => InProcessHost::with_host(sessions, PortKind::Cli, roots, composition).unwrap(),
            }
        }

        fn open(&self, agent: bool) -> HostPort {
            let mut host = self.host(agent);
            host.open_project(ProjectRef::Handle("root:home/p".to_string()), OpenMode::Write).unwrap();
            host.into_port()
        }

        fn store(&self) -> Arc<Store> {
            Arc::new(Store::open(&self.0.join("p"), OpenMode::Read).unwrap())
        }

        fn head(&self, branch: &str) -> fid_types::Digest {
            let sql = "SELECT hash FROM entries WHERE branch = ?1 AND kind IN ('command', 'head_move') \
                       ORDER BY seq DESC LIMIT 1";
            let hash: String = self.store().read(|c| c.query_row(sql, [branch], |r| r.get(0))).unwrap();
            fid_types::Digest::parse(&hash).unwrap()
        }

        fn replayer(&self) -> Replayer {
            Replayer::of(Composition::workspace().unwrap(), self.store())
        }

        /// The branch of the agent on main as both are now. Nothing of the project is changed by it.
        fn trial(&self) -> Trial {
            let before = self.files();
            let side = |branch| Side { branch, head: Some(self.head(branch)) };
            let trial = self.replayer().trial(side(AGENT), side("main"), &CancelToken::never()).unwrap();
            let after = self.files();
            let names = |of: &BTreeMap<PathBuf, Vec<u8>>| of.keys().cloned().collect::<Vec<_>>();
            assert_eq!(names(&after), names(&before));
            assert!(after == before, "the project was changed");
            trial
        }

        /// Every file of the project with its bytes, but the lock and what SQLite makes for each reader.
        fn files(&self) -> BTreeMap<PathBuf, Vec<u8>> {
            let mut out = BTreeMap::new();
            let mut open = vec![self.0.join("p")];
            while let Some(dir) = open.pop() {
                for entry in std::fs::read_dir(dir).unwrap().map(Result::unwrap) {
                    let path = entry.path();
                    if path.is_dir() {
                        open.push(path);
                        continue;
                    }
                    let (name, bytes) = (path.to_string_lossy().into_owned(), std::fs::read(&path).unwrap());
                    let of_readers = name.ends_with("-shm") || (name.ends_with("-wal") && bytes.is_empty());
                    if !of_readers && !path.ends_with("lock") {
                        out.insert(path, bytes);
                    }
                }
            }
            out
        }

        /// Writes the drafts of `trial` to main, as the commit stage of a promotion will. Without `named` nothing
        /// says that they are copies.
        fn write(&self, trial: &Trial, named: bool) {
            trial.bring_blobs(&Store::open(&self.0.join("p"), OpenMode::Write).unwrap()).unwrap();
            let (location, lock) = ProjectLocation::open(&self.0.join("p"), OpenMode::Write).unwrap();
            let journal = Journal::open(location, lock.unwrap(), RECORD_STREAM).unwrap();
            let mut parent = trial.result.target.unwrap();
            for step in &trial.result.steps {
                let mut draft = step.draft.clone();
                draft.branch = "main".to_string();
                draft.logical_parent = Some(Digest(parent.to_bytes()));
                draft.time = crate::host_time();
                let of = |d: &fid_types::Digest| Digest(d.to_bytes());
                draft.promoted =
                    named.then(|| Promoted { from: of(&trial.result.source), entry: of(&step.source_entry) });
                let DraftBody::Command(made) = &draft.body else { panic!() };
                let events: Vec<_> = made.events.iter().map(|e| Event::from_value(e.clone()).unwrap()).collect();
                let mut request = AppendRequest::new(draft);
                request.blobs = fid_bus::pipeline::project_blob_refs(&events).unwrap();
                parent = fid_types::Digest::from_bytes(journal.append(request).unwrap().0);
            }
        }
    }

    fn done(port: &mut HostPort, command: &str, params: Vec<(&str, CValue)>) -> CValue {
        let command = fid_types::CommandId::parse(command).unwrap();
        match port.call(&BusCall { command, params: object(params), dry_run: false }) {
            ApiReply::Committed { result, .. } => result.unwrap_or(CValue::Null),
            other => panic!("{other:?}"),
        }
    }

    fn at(v: &CValue, key: &str) -> String {
        let CValue::Obj(o) = v else { panic!("{v:?}") };
        let CValue::Str(s) = &o[key] else { panic!("{key}: {v:?}") };
        s.clone()
    }

    fn cloud(port: &mut HostPort, name: &str, x: f64) -> String {
        let row = |i: u32| {
            let a = f64::from(i) * 0.5;
            CValue::Arr([x + a.cos(), a.sin(), 1e-3 * f64::from(i % 3)].map(CValue::Num).to_vec())
        };
        let points = CValue::Arr((0..12).map(row).collect());
        at(&done(port, "geo.create_point_set@1", vec![("name", text(name)), ("points", points)]), "element")
    }

    fn outcomes(report: &CValue) -> Vec<(String, String)> {
        let CValue::Obj(o) = report else { panic!() };
        let CValue::Arr(entries) = &o["entries"] else { panic!("{report:?}") };
        entries.iter().map(|e| (at(e, "command"), at(e, "outcome"))).collect()
    }

    /// AC-7 (REQ-002, REQ-005): what an agent did runs on a main that has moved on. Its elements keep their IDs,
    /// the project is not touched, and written to main the drafts are entries that open, show and replay there.
    #[test]
    fn ac7_the_work_of_an_agent_runs_on_a_main_that_has_moved() {
        let lab = Lab::new("moved");
        let shared = cloud(&mut lab.open(false), "shared", 0.0);
        let mut agent = lab.open(true);
        let own = cloud(&mut agent, "own", 5.0);
        let plane =
            at(&done(&mut agent, "fit.ls_plane@1", vec![("element", text(&own)), ("name", text("f"))]), "element");
        done(&mut agent, "project.rename_element@1", vec![("id", text(&shared)), ("name", text("by the agent"))]);
        drop(agent);
        cloud(&mut lab.open(false), "later", 9.0);

        let trial = lab.trial();
        assert_eq!(trial.result.conflict, None);
        let commands: Vec<_> = trial.result.steps.iter().map(|s| (s.command.as_str(), s.outcome)).collect();
        let same = ReplayOutcome::Identical;
        assert_eq!(
            commands,
            [("geo.create_point_set@1", same), ("fit.ls_plane@1", same), ("project.rename_element@1", same)]
        );
        assert!(!trial.result.to_show(), "{:?}", trial.result);
        for (step, id) in trial.result.steps.iter().zip([&own, &plane]) {
            let DraftBody::Command(made) = &step.draft.body else { panic!() };
            assert!(made.outputs.iter().any(|o| o.entity.as_ref() == Some(id)), "{made:?}");
            assert_eq!(made.replay.as_ref().unwrap().gaps, BTreeSet::new());
        }

        lab.write(&trial, true);
        let replayer = lab.replayer();
        let query = ReplayQuery { branch: None, from_seq: None, to_seq: None, trusted_head: None, kernel: None };
        let report = replayer.replay_in(Mode::Exact, &query, &CancelToken::never()).unwrap();
        let said = outcomes(&report);
        assert_eq!(said.len(), 5, "{report:?}");
        assert!(said.iter().all(|(_, outcome)| outcome == "IDENTICAL"), "{report:?}");
        // The elements of all three are there, and work goes on with them.
        let mut port = lab.open(false);
        for (id, name) in [(&own, "a"), (&plane, "b"), (&shared, "c")] {
            done(&mut port, "project.rename_element@1", vec![("id", text(id)), ("name", text(name))]);
        }
        drop(port);

        // The agent goes on, and only that is new (REQ-011).
        let mut agent = lab.open(true);
        cloud(&mut agent, "next", 1.0);
        drop(agent);
        let side = |branch| Side { branch, head: Some(lab.head(branch)) };
        let second = lab.replayer().trial(side("agent/claude/2"), side("main"), &CancelToken::never()).unwrap();
        assert_eq!((second.result.steps.len(), second.result.taken.len()), (1, 0));
        let again = lab.trial();
        assert_eq!((again.result.steps.len(), again.result.taken.len()), (0, 3), "{:?}", again.result);
    }

    /// D-126, 13: both have renamed the same cloud. The step gives what it gave, and the name of the target is
    /// lost with it, so the person is told.
    #[test]
    fn a_step_over_a_change_of_the_target_is_shown() {
        let lab = Lab::new("over");
        let shared = cloud(&mut lab.open(false), "shared", 0.0);
        let mut agent = lab.open(true);
        done(&mut agent, "project.rename_element@1", vec![("id", text(&shared)), ("name", text("by the agent"))]);
        cloud(&mut agent, "own", 5.0);
        drop(agent);
        done(&mut lab.open(false), "project.rename_element@1", vec![("id", text(&shared)), ("name", text("by me"))]);
        let trial = lab.trial();
        let steps = &trial.result.steps;
        let there = fid_types::Digest::from_bytes(lab.head("main").to_bytes());
        assert_eq!((steps[0].outcome, &steps[0].over), (ReplayOutcome::Identical, &vec![there]));
        assert!(steps[1].over.is_empty() && trial.result.to_show());
    }

    /// AC-7 (REQ-004): an ID that is on the target already is a conflict, also when nothing says why.
    #[test]
    fn ac7_an_id_that_is_there_already_is_a_conflict() {
        let lab = Lab::new("twice");
        cloud(&mut lab.open(false), "shared", 0.0);
        cloud(&mut lab.open(true), "own", 5.0);
        cloud(&mut lab.open(false), "later", 9.0);
        lab.write(&lab.trial(), false);
        let trial = lab.trial();
        let conflict = trial.result.conflict.unwrap();
        assert_eq!((conflict.step, conflict.code.as_str()), (1, "id_exists"), "{conflict:?}");
        assert!(trial.result.steps.is_empty());
    }

    /// AC-7, AC-2: a command whose element main has undone does not run there, and those before it have drafts.
    #[test]
    fn ac7_what_main_has_undone_stops_the_agent() {
        let lab = Lab::new("undone");
        let shared = cloud(&mut lab.open(false), "shared", 0.0);
        let mut agent = lab.open(true);
        cloud(&mut agent, "own", 5.0);
        done(&mut agent, "project.rename_element@1", vec![("id", text(&shared)), ("name", text("by the agent"))]);
        drop(agent);
        done(&mut lab.open(false), "journal.undo@1", vec![]);
        let trial = lab.trial();
        // What was undone on main comes back with the branch, and that is said (D-126, 12).
        let steps: Vec<_> = trial.result.steps.iter().map(|s| (s.command.as_str(), s.undone_on_target)).collect();
        assert_eq!(trial.result.conflict, None, "{:?}", trial.result);
        assert_eq!(
            steps,
            [("geo.create_point_set@1", true), ("geo.create_point_set@1", false), ("project.rename_element@1", false)]
        );
        assert!(trial.result.to_show());
    }

    /// A trial that is cancelled gives no result, whenever it is.
    #[test]
    fn a_cancelled_trial_gives_nothing() {
        let lab = Lab::new("cancelled");
        cloud(&mut lab.open(false), "shared", 0.0);
        cloud(&mut lab.open(true), "own", 5.0);
        cloud(&mut lab.open(false), "later", 9.0);
        struct After(std::sync::atomic::AtomicU64, u64);
        impl fid_bus_api::CancelFlag for After {
            fn is_cancelled(&self) -> bool {
                self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst) >= self.1
            }
        }
        let replayer = lab.replayer();
        let side = |branch| Side { branch, head: Some(lab.head(branch)) };
        let mut stopped = 0;
        for limit in 0.. {
            let cancel = CancelToken::of(Arc::new(After(std::sync::atomic::AtomicU64::new(0), limit)));
            match replayer.trial(side(AGENT), side("main"), &cancel) {
                Err(RebaseError::Cancelled) => stopped += 1,
                Ok(trial) => {
                    assert_eq!((trial.result.steps.len(), trial.result.conflict), (1, None));
                    break;
                }
                other => panic!("at {limit}: {other:?}"),
            }
        }
        assert!(stopped > 5, "{stopped}");
    }
}
