//! One cancellable request per viewport. Matching keys alone do not revive
//! a cancelled request after the user switches A -> B -> A.
use super::spec::{self, ColorMapSpec};
pub use fid_scan_cmp::band::{BandSet, Binned, Error};
use fid_types::Digest;
use std::{
    collections::VecDeque,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Key {
    pub field: Digest,
    pub bands: Digest,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Empty,
    Updating(Option<Error>),
    Ready,
}
/// Host dispatch to compare.surface_bin@1. A viewport owns no measurement
/// samples and cannot calculate its own bins, mesh weights or status mask.
pub trait Command {
    fn compare_surface_bin(
        &self,
        field: &str,
        expected: Digest,
        bands: &BandSet,
        cancel: &dyn Fn() -> bool,
    ) -> Result<Binned, Error>;
}

#[derive(Clone)]
pub struct Request {
    field: String,
    pub key: Key,
    pub bands: BandSet,
    cancel: Arc<AtomicBool>,
}
impl Request {
    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
    pub fn run(&self, executor: &dyn Command, job_cancel: &dyn Fn() -> bool) -> Result<Binned, Error> {
        let cancelled = || self.cancelled() || job_cancel();
        if cancelled() {
            return Err(Error::Cancelled);
        }
        executor.compare_surface_bin(&self.field, self.key.field, &self.bands, &cancelled)
    }
}
pub struct Viewport {
    cache: VecDeque<(Key, Arc<Binned>)>,
    active: Option<(Digest, Key)>,
    pending: Option<Arc<AtomicBool>>,
    shown: Option<Arc<Binned>>,
    state: State,
}
impl Default for Viewport {
    fn default() -> Self {
        Self { cache: VecDeque::new(), active: None, pending: None, shown: None, state: State::Empty }
    }
}
impl Drop for Viewport {
    fn drop(&mut self) {
        self.cancel();
    }
}
impl Viewport {
    pub fn state(&self) -> State {
        self.state
    }
    pub fn shown(&self) -> Option<&Binned> {
        self.shown.as_deref()
    }
    fn cancel(&mut self) {
        if let Some(flag) = self.pending.take() {
            flag.store(true, Ordering::Relaxed);
        }
    }
    pub fn change(&mut self, field: Digest, s: &ColorMapSpec) -> Result<Option<Request>, spec::Error> {
        let bands = match spec::to_band_set(s) {
            Ok(b) => b,
            Err(e) => {
                self.cancel();
                self.active = None;
                self.state = State::Updating(Some(Error::BadBandSet));
                return Err(e);
            }
        };
        let key = Key { field, bands: bands.digest() };
        if self.active == Some((s.digest(), key)) && matches!(self.state, State::Ready | State::Updating(None)) {
            return Ok(None);
        }
        self.cancel();
        self.active = Some((s.digest(), key));
        if let Some(i) = self.cache.iter().position(|(k, _)| *k == key) {
            if let Some((k, b)) = self.cache.remove(i) {
                self.shown = Some(b.clone());
                self.cache.push_back((k, b));
                self.state = State::Ready;
                return Ok(None);
            }
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.pending = Some(cancel.clone());
        self.state = State::Updating(None);
        Ok(Some(Request { field: s.field().to_owned(), key, bands, cancel }))
    }
    pub fn complete(&mut self, request: Request, result: Result<Binned, Error>) -> bool {
        if self.active.map(|(_, k)| k) != Some(request.key)
            || !self.pending.as_ref().is_some_and(|flag| Arc::ptr_eq(flag, &request.cancel))
        {
            return false;
        }
        match result {
            Ok(b) if b.field_digest == request.key.field && b.band_set_digest == request.key.bands => {
                let bins = Arc::new(b);
                self.cache.push_back((request.key, bins.clone()));
                if self.cache.len() > 8 {
                    self.cache.pop_front();
                }
                self.shown = Some(bins);
                self.state = State::Ready;
            }
            Ok(_) => {
                self.state = State::Updating(Some(Error::Stale));
                self.pending = None;
                return false;
            }
            Err(e) => self.state = State::Updating(Some(e)),
        }
        self.pending = None;
        true
    }
}
