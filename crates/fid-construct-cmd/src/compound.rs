//! Command boundary for typed construction requests. The host resolves
//! handles and reads authorised geometry before handing it to the kernel.
use fid_construct::{
    compound::command_rows,
    contract::{self, ConstructError, ConstructEvent, ConstructParams, Construction, ElementGeom, Evaluation},
};
use fid_registry::{CommandDef, DefError};
use fid_types::CommandId;

pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    let fid_canon::CValue::Arr(defs) =
        fid_canon::parse(include_bytes!("compound.json")).map_err(|_| DefError::Json("compound"))?
    else {
        return Err(DefError::Json("compound"));
    };
    let rows = command_rows().map_err(|e| DefError::BadAlgorithm(e.to_string()))?;
    if rows.len() != defs.len() {
        return Err(DefError::Json("compound"));
    }
    defs.into_iter()
        .zip(rows)
        .map(|(v, row)| {
            let fid_canon::CValue::Obj(fields) = &v else { return Err(DefError::Json("definition")) };
            if fields.get("id") != Some(&fid_canon::CValue::Str(row.command().name().into())) {
                return Err(DefError::BadId(row.command().to_string()));
            }
            CommandDef::from_value(v)
        })
        .collect()
}
/// Evaluate once. Fail before appending when the command and algorithm
/// disagree, input geometry is invalid, or any step fails.
pub fn execute(
    command: &CommandId,
    algorithm: &dyn Construction,
    inputs: &[ElementGeom<'_>],
    params: &ConstructParams,
    dry_run: bool,
    journal: &mut Vec<ConstructEvent>,
) -> Result<Evaluation, ConstructError> {
    let def = command_rows()?
        .into_iter()
        .find(|r| r.command() == command)
        .ok_or(ConstructError::InvalidDecl { field: "command" })?;
    let evaluation = contract::run(algorithm, inputs, params)?;
    if !def.algorithms().contains(evaluation.decl().algorithm()) {
        return Err(ConstructError::InvalidDecl { field: "algorithm" });
    }
    if !dry_run {
        journal.push(evaluation.event(command)?)
    }
    Ok(evaluation)
}

/// Area thresholds are authored and consumed in square metres.
pub fn area_units() -> &'static str {
    r#"{"format":"fid-quantity-kinds/1","kinds":[{"canonical":"m2","kind":"area","units":[{"den":"1","num":"1","pi":false,"symbol":"m2"}]}]}"#
}

#[cfg(test)]
mod tests {
    use super::*;
    use fid_construct::{
        compound::Geometry,
        contract::ElementId,
        deriv_sys::{Frame, System, SystemKind},
    };
    #[test]
    fn command_binding_and_journal() -> Result<(), Box<dyn std::error::Error>> {
        let mut journal = Vec::new();
        let input =
            [Geometry::Frame(Frame { origin: [2., 0., 1.], columns: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]] })
                .input()];
        let params = System::params(SystemKind::Csys, 1e-9)?;
        let system = System::new(ElementId::from_bytes([1; 16])?)?;
        let command = CommandId::parse("construct.create_system_element@1")?;
        let wrong = CommandId::parse("construct.make_set@1")?;
        assert!(execute(&wrong, &system, &input, &params, false, &mut journal).is_err());
        let preview = execute(&command, &system, &input, &params, true, &mut journal)?;
        assert!(journal.is_empty());
        execute(&command, &system, &input, &params, false, &mut journal)?;
        assert_eq!(journal.len(), 1);
        assert_eq!(journal.first().map(|e| e.payload_bytes()), Some(preview.event(&command)?.payload_bytes()));
        Ok(())
    }
}
