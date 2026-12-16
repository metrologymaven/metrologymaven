//! Registry declaration for RPT.STATS.SPC.LIM. The chart may describe a length, an angle
//! or another measured quantity. The line coordinates are coefficients of the result's
//! shared `unit`: the number alone is the ratio of a measurement to one such unit.

use fid_registry::{CommandDef, DefError};

/// The read-only control-limit command, exposed on both generated surfaces.
pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    Ok(vec![CommandDef::from_json(include_bytes!("compute_limits.json"))?])
}

#[cfg(test)]
mod tests {
    use super::*;
    use fid_canon::CValue;
    use fid_registry::{tool_name, validate_with, CommandDecl, Limits, QuantityKinds};

    // This command needs only the dimensionless kind from the workspace catalogue.
    struct Coefficients;

    impl QuantityKinds for Coefficients {
        fn has_kind(&self, kind: &str) -> bool {
            kind == "dimensionless"
        }
        fn accepts(&self, kind: &str, unit: &str) -> bool {
            self.has_kind(kind) && unit == "1"
        }
    }

    #[test]
    fn registry_agrees_with_kernel_and_surfaces() -> Result<(), Box<dyn std::error::Error>> {
        let defs = command_defs()?;
        let [def] = defs.as_slice() else { return Err("expected one statistics command".into()) };
        let errors = validate_with(&[CommandDecl::from_def(def)], &Limits::default(), &Coefficients);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(format!("{}@{}", def.id, def.major), crate::COMPUTE_LIMITS);
        assert_eq!(tool_name(&def.id, def.major), crate::MCP_COMPUTE_LIMITS);
        let [algorithm] = def.algorithms.as_slice() else { return Err("expected one limits algorithm".into()) };
        assert_eq!(algorithm.to_string(), fid_stats::LIMITS_ALGORITHM_ID);
        let CValue::Obj(params) = &def.params_schema else { return Err("no parameter schema".into()) };
        let CValue::Obj(props) = &params["properties"] else { return Err("no parameter properties".into()) };
        let CValue::Obj(minimum) = &props["min_subgroups"] else { return Err("no min_subgroups schema".into()) };
        assert_eq!(minimum["default"], CValue::Num(f64::from(fid_stats::DEFAULT_MIN_SUBGROUPS)));
        Ok(())
    }
}
