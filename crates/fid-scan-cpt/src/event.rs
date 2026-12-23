//! Journal events: canonical JSON with the parameters, the digests of what was read and the outcome.
use super::*;
use fid_gdt::chars::cmds::{CharEvent, CreateEnv, CreateRequest};
use fid_gdt::chars::model::CharacteristicInput;
use fid_gdt::chars::qpid::QpidAssigner;

const MAX_BYTES: usize = 64 << 20;

fn inputs(list: &[(Uuid, Digest)]) -> CValue {
    let one = |(id, d): &(Uuid, Digest)| obj([("digest", text(d.as_str())), ("element", text(&id.to_string()))]);
    CValue::Arr(list.iter().map(one).collect())
}

/// Creates the characteristics with new identities.
pub(crate) fn create(
    gdt: &mut GdtState,
    env: &Env<'_>,
    source: &mut dyn ObservationSource,
    who: Principal,
    taken: &[Uuid],
    wanted: &point::Planned,
) -> Result<Vec<CharEvent>> {
    let mut taken = taken.to_vec();
    let mut made = Vec::new();
    for input in &wanted.points {
        let event = {
            let mut ids = QpidAssigner::new(Uuid::NIL, source, &taken);
            let mut env = CreateEnv { ids: &mut ids, plans: env.plans };
            let request = CreateRequest { plan: wanted.plan.clone(), characteristic: input.clone(), qpid: None };
            gdt.create(&mut env, who, request, false)?.planned().clone()
        };
        if let Ok(id) = Uuid::parse(event.characteristic().parts().id.as_str()) {
            taken.push(id);
        }
        made.push(event);
    }
    Ok(made)
}

/// Creates the characteristics again with their recorded identities, if the definitions are the same.
pub(crate) fn recreate(
    gdt: &mut GdtState,
    who: Principal,
    wanted: &point::Planned,
    recorded: &[CharEvent],
) -> Result<()> {
    if wanted.points.len() != recorded.len() {
        return Err(Error::Parameter("event"));
    }
    for (input, event) in wanted.points.iter().zip(recorded) {
        let same = CharacteristicInput::from(event.characteristic().parts().clone()) == *input;
        let plan = matches!(event, CharEvent::Create { plan, .. } if plan.as_str() == wanted.plan);
        if !same || !plan || event.principal() != who || gdt.apply(event, false)?.planned() != event {
            return Err(Error::Parameter("event"));
        }
    }
    Ok(())
}

pub(crate) fn creation(
    spec: &Spec,
    who: Principal,
    params: &CValue,
    wanted: &point::Planned,
    created: &[CharEvent],
) -> Result<Vec<u8>> {
    canonical(&obj([
        ("command", text(&format!("{}@1", spec.id))),
        ("created", CValue::Arr(created.iter().map(CharEvent::to_value).collect())),
        ("inputs", inputs(&wanted.inputs)),
        ("params", params.clone()),
        ("principal", text(who.as_str())),
    ]))
}

pub(crate) fn evaluation(who: Principal, params: &CValue, done: &eval::Evaluated) -> Result<Vec<u8>> {
    canonical(&obj([
        ("command", text(&format!("{}@1", EVALUATE.id))),
        ("inputs", inputs(&done.inputs)),
        ("params", params.clone()),
        ("points", CValue::Arr(done.items.iter().map(eval::Item::journalled).collect())),
        ("principal", text(who.as_str())),
        ("run", text(done.run.as_str())),
    ]))
}

/// The parts of an event that replay starts from.
pub(crate) struct Recorded {
    pub command: String,
    pub principal: Principal,
    pub params: CValue,
    pub created: Vec<CharEvent>,
}

impl Recorded {
    pub fn parse(bytes: &[u8]) -> Option<Recorded> {
        let CValue::Obj(m) = fid_canon::parse_with_limits(bytes, MAX_BYTES, fid_canon::MAX_DEPTH).ok()? else {
            return None;
        };
        let string = |k: &str| if let Some(CValue::Str(s)) = m.get(k) { Some(s.as_str()) } else { None };
        let who = string("principal")?;
        let created = match m.get("created") {
            None => Vec::new(),
            Some(CValue::Arr(list)) => list.iter().map(|v| CharEvent::from_value(v).ok()).collect::<Option<_>>()?,
            Some(_) => return None,
        };
        Some(Recorded {
            command: string("command")?.to_owned(),
            principal: [Principal::Human, Principal::Agent, Principal::Script]
                .into_iter()
                .find(|p| p.as_str() == who)?,
            params: m.get("params")?.clone(),
            created,
        })
    }
}
