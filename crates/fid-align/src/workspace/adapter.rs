//! Typed front ends for alignment project commands. The caller has already
//! resolved CLI input handles and the project's unique names. No path is
//! opened by this module.
use super::{invalid, missing, obj, text, EditError, Fields, Workspace, R, V};
use crate::rps_run::{Actor, Sources, ITERATIVE, VECTOR};
use fid_uuid::Uuid;
use std::collections::BTreeMap;
pub struct Invocation<'a> {
    pub entity: Option<Uuid>,
    pub actor: Actor<'a>,
    pub sources: &'a Sources,
    pub labels: &'a BTreeMap<String, Uuid>,
    pub documents: &'a BTreeMap<String, V>,
}
fn check(command: &str, p: &Fields) -> R<()> {
    let defs = super::command_defs().map_err(|_| invalid())?;
    let def = defs.iter().find(|d| format!("{}@{}", d.id, d.major) == command).ok_or_else(invalid)?;
    let V::Obj(schema) = &def.params_schema else { return Err(invalid()) };
    let Some(V::Obj(props)) = schema.get("properties") else { return Err(invalid()) };
    if p.keys().any(|n| !props.contains_key(n)) {
        return Err(invalid());
    }
    Ok(())
}
impl Invocation<'_> {
    fn reference(&self, s: &str) -> R<V> {
        let id = crate::element::parse_id(s).or_else(|| self.labels.get(s).copied()).ok_or_else(missing)?;
        Ok(text(&id.to_string()))
    }
    pub fn invoke(&self, project: &mut Workspace, command: &str, params: &V) -> R<V> {
        let V::Obj(o) = params else { return Err(invalid()) };
        check(command, o)?;
        match command {
            ITERATIVE | VECTOR => project.run_rps(command, self.entity, params, self.sources, self.actor.clone()),
            _ => project.execute_by(command, self.entity, params, Some(&self.actor), &Default::default()),
        }
    }
    pub fn mcp(&self, project: &mut Workspace, tool: &str, params: &V) -> R<V> {
        let method = tool.strip_prefix("align_").ok_or_else(invalid)?;
        self.invoke(project, &format!("align.{method}@1"), params)
    }
    pub fn cli(&self, project: &mut Workspace, args: &[&str]) -> R<V> {
        let (name, args) = args.split_first().ok_or_else(invalid)?;
        let command = format!("align.{}@1", name.replace('-', "_"));
        let mut fields = Fields::new();
        let mut args = args.iter().copied().peekable();
        while let Some(flag) = args.next() {
            if flag == "--json" {
                continue;
            }
            let key = flag.strip_prefix("--").ok_or_else(invalid)?.replace('-', "_");
            let v = if key == "dry_run" {
                V::Bool(true)
            } else {
                let arg = args.next().ok_or_else(invalid)?;
                match key.as_str() {
                    "unit" | "mode" | "name" | "rename" => text(arg),
                    "translate" | "threshold" | "search_length" => {
                        if args.peek().is_some_and(|a| !a.starts_with("--")) {
                            let unit = args.next().ok_or_else(invalid)?;
                            if fields.insert("unit".into(), text(unit)).is_some_and(|old| old != text(unit)) {
                                return Err(invalid());
                            }
                        }
                        if key == "translate" {
                            V::Arr(arg.split(',').map(text).collect())
                        } else {
                            text(arg)
                        }
                    }
                    "max_iterations" => V::Num(f64::from(arg.parse::<u32>().map_err(|_| invalid())?)),
                    "members" | "remove" | "add" => {
                        V::Arr(arg.split(',').map(|s| self.reference(s)).collect::<R<_>>()?)
                    }
                    "primary" | "secondary" | "tertiary" => V::Arr(
                        arg.split(',').map(|s| self.reference(s).map(|x| obj([("point", x)]))).collect::<R<_>>()?,
                    ),
                    "points" | "rotation" => {
                        self.documents.get(arg).cloned().ok_or_else(|| EditError::new("input_handle_required"))?
                    }
                    "set_alignment" if arg == "none" => V::Null,
                    _ => self.reference(arg)?,
                }
            };
            if fields.insert(key, v).is_some() {
                return Err(invalid());
            }
        }
        self.invoke(project, &command, &V::Obj(fields))
    }
}
