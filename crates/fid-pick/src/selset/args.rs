//! Palette field inputs. A point pair is installed atomically after the second
//! accepted pick. Neither this adapter nor a pick submits the target command.
use crate::{Error, Neighbourhood, PickHit, Session};
use fid_canon::CValue as V;
use fid_shell::palette::forms::{CommandForm, FieldValue};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Point,
    Pair,
    Feature,
}
#[derive(Clone, Debug)]
pub struct Binder {
    path: String,
    kind: Kind,
    first: Option<PickHit>,
}
#[derive(Debug, PartialEq, Eq)]
pub enum Prompt {
    PickSecond,
    NotAFeature,
    Complete,
}

fn slots(form: &mut CommandForm, path: &str, n: usize) -> Result<(), Error> {
    let Some(FieldValue::Array(items)) = form.value_at(path) else { return Err(Error::Form) };
    let current = items.len();
    if current > n {
        return Err(Error::Form);
    }
    for _ in current..n {
        form.add_array_item(path).map_err(|_| Error::Form)?;
    }
    Ok(())
}
fn set_id(form: &mut CommandForm, path: &str, hit: PickHit, feature: bool) -> Result<(), Error> {
    let result = if matches!(form.value_at(path), Some(FieldValue::EntityRef { .. })) {
        form.set_entity_ref(path, hit.entity.to_string(), feature.then_some("feature"))
    } else {
        form.set_text(path, hit.entity.to_string())
    };
    result.map_err(|_| Error::Form)
}
fn write(form: &mut CommandForm, path: &str, hit: PickHit) -> Result<(), Error> {
    set_id(form, &format!("{path}/entity"), hit, false)?;
    let key = format!("{path}/point_m");
    slots(form, &key, 3)?;
    for (k, v) in hit.point_m.into_iter().enumerate() {
        form.set_canonical_numeric_text(&format!("{key}/{k}"), v.to_string()).map_err(|_| Error::Form)?;
    }
    Ok(())
}
impl Binder {
    /// Recognise typed pick hints on an existing field of a generated form.
    pub fn new(form: &CommandForm, path: &str, schema: &V) -> Result<Self, Error> {
        form.field_id_at(path).map_err(|_| Error::Form)?;
        let V::Obj(o) = schema else { return Err(Error::Form) };
        let Some(V::Str(tag)) = o.get("x-ui").and_then(|ui| match ui {
            V::Obj(ui) => ui.get("pick"),
            _ => None,
        }) else {
            return Err(Error::Form);
        };
        let kind = match tag.trim_start_matches("pick:") {
            "point" => Kind::Point,
            "point_pair" => Kind::Pair,
            "feature" => Kind::Feature,
            _ => return Err(Error::Form),
        };
        Ok(Self { kind, path: path.into(), first: None })
    }
    pub fn click(
        &mut self,
        form: &mut CommandForm,
        session: &Session,
        view: &str,
        x: u32,
        y: u32,
    ) -> Result<Prompt, Error> {
        let hit = session.pick(view, x, y, Neighbourhood::One)?.ok_or(Error::NoHit)?;
        let mut next = form.clone();
        match self.kind {
            Kind::Feature => {
                if !session.targets.get(&hit.entity).is_some_and(|target| target.feature) {
                    return Ok(Prompt::NotAFeature);
                }
                set_id(&mut next, &self.path, hit, true)?;
            }
            Kind::Point => write(&mut next, &self.path, hit)?,
            Kind::Pair => {
                let Some(first) = self.first else {
                    self.first = Some(hit);
                    return Ok(Prompt::PickSecond);
                };
                slots(&mut next, &self.path, 2)?;
                write(&mut next, &format!("{}/0", self.path), first)?;
                write(&mut next, &format!("{}/1", self.path), hit)?;
                self.first = None;
            }
        }
        *form = next;
        Ok(Prompt::Complete)
    }
}
impl Prompt {
    pub fn message(&self) -> &'static str {
        match self {
            Self::PickSecond => "Pick the second point",
            Self::NotAFeature => "not a feature",
            Self::Complete => "",
        }
    }
}
