//! Sparse, per-report presentation state. Removing a block removes its overrides.
//! Style operations never borrow a report mutably.
use super::set::{inherited, invalid, Error, Patch, StyleSet};
use crate::{
    doc::{BlockId, Report},
    tmpl::ver::TemplateBackend,
};
use std::collections::{BTreeMap, BTreeSet};

pub type Overrides = BTreeMap<String, Patch>;
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Edit {
    Set(Patch),
    Clear(String),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Set(Vec<Patch>),
    Apply(Box<StyleSet>),
    Block(BlockId, Vec<Edit>),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Styles {
    base: StyleSet,
    blocks: BTreeSet<BlockId>,
    overrides: BTreeMap<BlockId, Overrides>,
    events: Vec<Event>,
}
impl Styles {
    pub fn new(base: StyleSet, blocks: impl IntoIterator<Item = BlockId>) -> Result<Self, Error> {
        base.validate()?;
        Ok(Self { base, blocks: blocks.into_iter().collect(), overrides: BTreeMap::new(), events: vec![] })
    }
    pub fn for_report(backend: &dyn TemplateBackend, r: &Report) -> Result<Self, Error> {
        Self::new(inherited(backend, r)?, r.pages().iter().flat_map(|p| p.blocks().iter().map(|b| b.id())))
    }
    pub fn sync_blocks(&mut self, r: &Report) {
        self.blocks = r.pages().iter().flat_map(|p| p.blocks().iter().map(|b| b.id())).collect();
        self.overrides.retain(|id, _| self.blocks.contains(id))
    }
    pub fn remove_block(&mut self, id: BlockId) {
        self.blocks.remove(&id);
        self.overrides.remove(&id);
    }
    pub fn show_style(&self) -> &StyleSet {
        &self.base
    }
    pub fn journal(&self) -> &[Event] {
        &self.events
    }
    pub fn set_style(&mut self, patches: Vec<Patch>) -> Result<&StyleSet, Error> {
        if patches.is_empty() {
            return Err(invalid("set"));
        }
        self.base = self.base.edited(&patches)?;
        self.events.push(Event::Set(patches));
        Ok(&self.base)
    }
    pub fn apply_style(&mut self, style: StyleSet) -> Result<&StyleSet, Error> {
        style.validate()?;
        self.events.push(Event::Apply(Box::new(style.clone())));
        self.base = style;
        Ok(&self.base)
    }
    pub fn effective_style(&self, block: BlockId) -> Result<StyleSet, Error> {
        if !self.blocks.contains(&block) {
            return Err(Error::NotFound);
        }
        match self.overrides.get(&block) {
            None => Ok(self.base.clone()),
            Some(v) => self.base.edited(v.values()),
        }
    }
    pub fn set_block_style(&mut self, block: BlockId, edits: Vec<Edit>, dry_run: bool) -> Result<StyleSet, Error> {
        if !self.blocks.contains(&block) {
            return Err(Error::NotFound);
        }
        if edits.is_empty() {
            return Err(invalid("block"));
        }
        let mut next = self.overrides.get(&block).cloned().unwrap_or_default();
        for edit in &edits {
            match edit {
                Edit::Set(p) => {
                    self.base.edited([p])?;
                    next.insert(p.path(), p.clone());
                }
                Edit::Clear(field) => {
                    let valid = matches!(field.as_str(), "table" | "logo")
                        || field.split_once('.').is_some_and(|(k, f)| {
                            self.base.roles.contains_key(k) && matches!(f, "colour" | "size" | "font")
                                || self.base.outcomes.contains_key(k) && matches!(f, "symbol" | "colour")
                        });
                    if !valid {
                        return Err(invalid(field));
                    }
                    next.remove(field);
                }
            }
        }
        let style = self.base.edited(next.values())?;
        if !dry_run {
            if next.is_empty() {
                self.overrides.remove(&block);
            } else {
                self.overrides.insert(block, next);
            }
            self.events.push(Event::Block(block, edits))
        }
        Ok(style)
    }
    pub fn replay(mut initial: Self, journal: &[Event]) -> Result<Self, Error> {
        for e in journal {
            match e.clone() {
                Event::Set(p) => {
                    initial.set_style(p)?;
                }
                Event::Apply(s) => {
                    initial.apply_style(*s)?;
                }
                Event::Block(b, edits) => {
                    initial.set_block_style(b, edits, false)?;
                }
            }
        }
        Ok(initial)
    }
}
