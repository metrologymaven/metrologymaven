//! The opacity of entities in one view: `view.set_transparency@1` (`VIZ.VIEW.TRANSP`).
use crate::state::{EntityId, TransparencyEntry, ViewState, ViewStateError};
use crate::visib::model::{EntityFacts, EntityQuery, QueryError};
use fid_canon::CValue as V;
use std::collections::BTreeSet;
use std::fmt;

/// Why a call changes nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// Not a decimal from 0 to 1 with at most 3 decimals.
    OpacityOutOfRange(String),
    UnknownEntity(String),
    Query(QueryError),
    InvalidParams(&'static str),
    State(ViewStateError),
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OpacityOutOfRange(text) => {
                write!(f, "OpacityOutOfRange: {text} is not a decimal from 0 to 1 with at most 3 decimals")
            }
            Self::UnknownEntity(id) => write!(f, "UnknownEntity: {id}"),
            Self::Query(e) => write!(f, "InvalidQuery: {e}"),
            Self::InvalidParams(why) => write!(f, "InvalidParams: {why}"),
            Self::State(e) => write!(f, "{e}"),
        }
    }
}
impl std::error::Error for Error {}

/// The value of an opacity, `0` to `1` with at most 3 decimals. The nearest f64 of such a decimal
/// is written back as the same digits, so the stored number is the one that was typed.
pub fn opacity(text: &str) -> Result<f64, Error> {
    let wrong = || Error::OpacityOutOfRange(text.chars().take(32).collect());
    let (whole, part) = text.split_once('.').unwrap_or((text, "0"));
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !matches!(whole, "0" | "1") || !digits(part) || part.len() > 3 {
        return Err(wrong());
    }
    text.parse().ok().filter(|v: &f64| (0. ..=1.).contains(v)).ok_or_else(wrong)
}

/// Sets the opacity of the entities named by ID or by a query. Opacity 1 removes their entries,
/// because opaque is the default. On an error the view is as it was.
pub fn set_transparency(view: &mut ViewState, document: &[EntityFacts<'_>], params: &V) -> Result<(), Error> {
    let V::Obj(args) = params else { return Err(Error::InvalidParams("an object is expected")) };
    let Some(V::Str(text)) = args.get("opacity") else { return Err(Error::InvalidParams("opacity is missing")) };
    let alpha = opacity(text)?;
    let targets: BTreeSet<EntityId> = match (args.get("entities"), args.get("query")) {
        (Some(V::Arr(list)), None) => {
            let known: BTreeSet<EntityId> = document.iter().map(|e| e.id).collect();
            let one = |v: &V| {
                let V::Str(text) = v else { return Err(Error::InvalidParams("entities is a list of IDs")) };
                let id = EntityId::parse(text).ok().filter(|id| known.contains(id));
                id.ok_or_else(|| Error::UnknownEntity(text.clone()))
            };
            list.iter().map(one).collect::<Result<_, _>>()?
        }
        (None, Some(V::Str(text))) => {
            let query = EntityQuery::parse(text).map_err(Error::Query)?;
            document.iter().filter(|e| query.matches(e)).map(|e| e.id).collect()
        }
        _ => return Err(Error::InvalidParams("give either entities or a query")),
    };
    if targets.is_empty() {
        return Err(Error::InvalidParams("no entity is meant"));
    }
    let mut next = view.clone();
    next.transparency.retain(|t| !targets.contains(&t.entity));
    if alpha < 1. {
        next.transparency.extend(targets.into_iter().map(|entity| TransparencyEntry { entity, alpha }));
    }
    next.validate().map_err(Error::State)?;
    next.sort_collections();
    *view = next;
    Ok(())
}
