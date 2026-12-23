//! Results of scan commands in the project (D-137). What a command made is stored with it as one blob, whose address
//! stands in its event, so that opening a project and every later command read it instead of computing it again. A
//! result stays what it was read and reported as, also when a later version of the program has a better method;
//! then it is said to be of an older one.
//!
//! It is computed again only where somebody asks for that (a replay that verifies, a full check), and where the blob
//! is missing or damaged: then with a word. A result of a version that stored none is computed, and the next command
//! that needs it and writes stores it along with its own.
use super::*;
use fid_scan_cmp::DeviationField;

/// The member of an event with the address of its stored result.
const KEPT: &str = "kept";
/// The member with those of earlier events that had none.
const EARLIER: &str = "kept_earlier";

/// Where a stored result is.
#[derive(Clone, Copy)]
struct Place {
    address: [u8; 32],
    bytes: u64,
}
impl Place {
    fn of(v: &V) -> Option<Place> {
        let address = Digest::parse(string(v, "address").ok()?).ok()?.to_bytes();
        Some(Place { address, bytes: string(v, "bytes").ok()?.parse().ok()? })
    }
    fn value(&self) -> BTreeMap<String, V> {
        let address = text(Digest::from_bytes(self.address).as_str());
        BTreeMap::from([("address".to_owned(), address), ("bytes".to_owned(), text(&self.bytes.to_string()))])
    }
}

/// What is known of the stored results of a project while it is read.
#[derive(Default)]
pub(super) struct Kept {
    /// Everything is computed again.
    pub verify: bool,
    /// Those that a later event stored, by the entry of the event that made them.
    later: BTreeMap<String, Place>,
    /// Results without a stored one that were computed now, by their entry.
    without: Vec<(String, Vec<u8>)>,
}
impl Kept {
    pub fn new(view: &dyn StateView, verify: bool) -> Kept {
        let mut later = BTreeMap::new();
        for (_, event) in view.project_events() {
            let body = event.body();
            let Some(V::Arr(rows)) = member(body, EARLIER).filter(|_| string(body, "domain").ok() == Some(DOMAIN))
            else {
                continue;
            };
            later.extend(rows.iter().filter_map(|r| Some((string(r, "entry").ok()?.to_owned(), Place::of(r)?))));
        }
        Kept { verify, later, without: Vec::new() }
    }
}

/// The elements that an event made, as it recorded them.
fn made(body: &V) -> Option<Vec<(Uuid, Digest)>> {
    let V::Arr(rows) = member(body, "project_outputs")? else { return None };
    let one = |row: &V| Some((id(row, "element").ok()?, Digest::parse(string(row, "digest").ok()?).ok()?));
    rows.iter().map(one).collect()
}
/// Whether the results of a command are stored: those of the storage commands are in chunks of their own.
fn is_kept(command: &str) -> bool {
    !matches!(command, CONVERT | BUILD_LOD | VERIFY | COLORMAP | PREVIEW)
        && (!points::is(command) || points::evaluates(command))
}

/// Whether an event has its result stored with it.
pub(super) fn is_stored(body: &V) -> bool {
    member(body, KEPT).is_some()
}

/// What to say of a comparison that another version of its method made; `None` for the method of this version.
pub(super) fn older(field: &DeviationField) -> Option<String> {
    let from = field.provenance();
    let made = from.algorithm_id.to_string();
    (made != from.method.algorithm()).then(|| {
        format!(
            "made with another version of the method ({made}, this program has {}); compare again for the values of \
             this one",
            from.method.algorithm()
        )
    })
}

/// What reading the stored result of an event gave.
pub(super) enum Read {
    /// It is read, and there is nothing to compute.
    Done,
    /// It has to be computed. With a stored result that could be read, that one stands when the two differ.
    Compute(Option<Vec<u8>>),
}

impl Projection<'_> {
    /// Whether what a result was made from is still the same, as far as it is here: another scan under the ID of the
    /// old one is not what was compared.
    fn same_inputs(&self, body: &V, bytes: &[u8]) -> bool {
        // The comparison points have a journal of their own.
        let own = member(body, points::EVENT).and_then(|e| member(e, "inputs"));
        let inputs = match own {
            Some(V::Arr(rows)) => rows
                .iter()
                .map(|row| Some((id(row, "element").ok()?, string(row, "digest").ok()?.to_owned())))
                .collect(),
            _ => fid_scan_cmd::kept_inputs(bytes),
        };
        let inputs: Option<Vec<(Uuid, String)>> = inputs;
        inputs.is_some_and(|all| {
            all.iter().all(|(id, was)| self.project.elements.get(id).is_none_or(|e| e.digest().as_str() == was))
        })
    }

    /// Makes the elements of an event from its stored result; the answer that came with them.
    fn adopt(&mut self, command: &str, params: &V, body: &V, bytes: &[u8]) -> Option<V> {
        if !self.same_inputs(body, bytes) {
            return None;
        }
        let done = self.project.journal.len();
        let result = self.project.adopt(command, params, &made(body)?, bytes)?;
        if !points::is(command) && same_result(body, &result).is_err() {
            self.project.journal.truncate(done);
            return None;
        }
        self.keep_unjudged(&result);
        Some(result)
    }

    /// Reads the stored result of the event `body` of `entry`, unless everything is to be computed again.
    pub(super) fn read_kept(
        &mut self,
        entry: &fid_canon::Digest,
        command: &str,
        params: &V,
        body: &V,
    ) -> Result<Read, HandlerError> {
        let place = member(body, KEPT).and_then(Place::of).or_else(|| self.kept.later.get(&entry_key(entry)).copied());
        let (Some(place), true) = (place, is_kept(command)) else { return Ok(Read::Compute(None)) };
        self.poll()?;
        // What is compared or labelled later is read beside it.
        self.imported(params)?;
        self.placed(params)?;
        let ids = outputs(body);
        ids.iter().for_each(|i| drop(self.remarks.remove(i)));
        let store = Storage { store: Arc::clone(&self.host.store), cancel: self.cancel.clone(), publish: false };
        let bytes = store.get_blob(&place.address, place.bytes);
        self.poll()?;
        let Ok(bytes) = bytes else {
            let why = "computed again: what was stored of it is missing or damaged";
            self.remarks.extend(ids.into_iter().map(|i| (i, why.to_owned())));
            return Ok(Read::Compute(None));
        };
        // An earlier run of the same command gave the same elements.
        let before: Vec<_> = ids
            .iter()
            .map(|i| (*i, self.project.elements.get(i).cloned(), self.project.effects.get(i).cloned()))
            .collect();
        let done = self.project.journal.len();
        if self.adopt(command, params, body, &bytes).is_none() {
            return Ok(Read::Compute(None));
        }
        let elements = &self.project.elements;
        let other =
            |i: &Uuid| if let Some(Element::Field { field, .. }) = elements.get(i) { older(field) } else { None };
        let other: Vec<(Uuid, String)> = ids.iter().filter_map(|i| Some((*i, other(i)?))).collect();
        // This version cannot check what another version of the method gave.
        if !self.kept.verify || !other.is_empty() {
            self.remarks.extend(other);
            return Ok(Read::Done);
        }
        self.project.journal.truncate(done);
        for (i, element, effect) in before {
            self.project.elements.remove(&i);
            self.project.effects.remove(&i);
            self.project.elements.extend(element.map(|e| (i, e)));
            self.project.effects.extend(effect.map(|e| (i, e)));
        }
        Ok(Read::Compute(Some(bytes)))
    }

    /// Computed again, the result was another one or none: the stored one stands, with a word.
    pub(super) fn stands(&mut self, command: &str, params: &V, body: &V, bytes: &[u8], done: usize) -> bool {
        self.project.journal.truncate(done);
        let stands = self.adopt(command, params, body, bytes).is_some();
        if stands {
            let why = "computed again it gives something else; what is stored stands";
            self.remarks.extend(outputs(body).into_iter().map(|i| (i, why.to_owned())));
        }
        stands
    }

    /// Notes the result of an event that was computed because it has no stored one, for the next command that writes.
    pub(super) fn note_unkept(&mut self, entry: &fid_canon::Digest, command: &str, body: &V, result: &V) {
        let key = entry_key(entry);
        if is_kept(command) && member(body, KEPT).is_none() && !self.kept.later.contains_key(&key) {
            self.kept.without.extend(self.project.keep(result, &outputs(body)).map(|bytes| (key, bytes)));
        }
    }

    /// Stores what the command of `body` made, and what was computed for it without a stored result, and notes both in
    /// the event. A dry run gives the same event and stores nothing.
    pub(super) fn keep_results(
        &mut self,
        command: &str,
        body: &mut V,
        result: &V,
        store: &Storage,
    ) -> Result<(), HandlerError> {
        let own = self.project.keep(result, &outputs(body)).filter(|_| is_kept(command));
        let V::Obj(body) = body else { return Err(mismatch()) };
        let mut put = |bytes: &[u8]| -> Result<Place, HandlerError> {
            let address = store.put_blob(bytes).map_err(|_| refused("chunk_staging_failed"))?;
            if let Some(V::Arr(refs)) = body.get_mut("blob_refs") {
                refs.push(text(Digest::from_bytes(address).as_str()));
            }
            Ok(Place { address, bytes: bytes.len() as u64 })
        };
        let own = own.map(|b| put(&b)).transpose()?;
        let mut earlier = Vec::new();
        // The entry can name only so many blobs; the rest waits for the next command.
        for (entry, bytes) in std::mem::take(&mut self.kept.without).into_iter().take(MAX_EARLIER) {
            self.cancel.is_cancelled().then_some(()).map_or(Ok(()), |()| Err(HandlerError::Cancelled))?;
            let mut row = put(&bytes)?.value();
            row.insert("entry".into(), text(&entry));
            earlier.push(V::Obj(row));
        }
        body.extend(own.map(|p| (KEPT.to_owned(), V::Obj(p.value()))));
        if !earlier.is_empty() {
            body.insert(EARLIER.into(), V::Arr(earlier));
        }
        Ok(())
    }
}
/// The most earlier results that one command stores along.
const MAX_EARLIER: usize = 256;

fn entry_key(entry: &fid_canon::Digest) -> String {
    Digest::from_bytes(entry.0).as_str().to_owned()
}
