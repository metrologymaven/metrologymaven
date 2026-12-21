//! WGSL resource bindings through the naga WGSL front end (the leaf's Design: "parse WGSL with
//! naga front end for bindings"). Only the front end runs: no validation, no backend, no GPU.

/// A global variable with a `@group(g) @binding(b)` attribute.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct WgslBinding {
    pub group: u32,
    pub binding: u32,
    pub name: Option<String>,
}

/// The resource bindings of one WGSL module, sorted by (group, binding, name). A parse error
/// is returned as (1-based line if known, message); a front-end panic is caught and reported
/// as an error too, so the tool fails closed instead of crashing.
pub fn bindings(source: &str) -> Result<Vec<WgslBinding>, (Option<u32>, String)> {
    checked_bindings(source, &[])
}
/// Changing a vertex shader to read a new channel requires updating its declaration.
pub fn checked_bindings(
    source: &str,
    passes: &[crate::manifest::VertexPass],
) -> Result<Vec<WgslBinding>, (Option<u32>, String)> {
    let parsed = std::panic::catch_unwind(|| naga::front::wgsl::parse_str(source));
    let module = match parsed {
        Ok(Ok(module)) => module,
        Ok(Err(e)) => {
            let line = e.location(source).map(|l| l.line_number);
            return Err((line, e.message().to_string()));
        }
        Err(_) => return Err((None, "the WGSL front end stopped unexpectedly".to_string())),
    };
    for pass in passes {
        let vertex = module
            .entry_points
            .iter()
            .find(|e| e.name == pass.entry && e.stage == naga::ShaderStage::Vertex)
            .ok_or_else(|| (None, format!("missing vertex entry {}", pass.entry)))?;
        let mut streams = Vec::new();
        for arg in &vertex.function.arguments {
            if let Some(naga::Binding::Location { location, .. }) = &arg.binding {
                streams.push((*location, arg.name.as_deref().unwrap_or("")));
            }
        }
        streams.sort();
        if streams.iter().map(|(_, n)| *n).ne(pass.streams.iter().map(String::as_str)) {
            return Err((None, format!("{} vertex streams differ from manifest", pass.entry)));
        }
    }
    let mut out: Vec<WgslBinding> = module
        .global_variables
        .iter()
        .filter_map(|(_, var)| {
            var.binding.as_ref().map(|rb| WgslBinding { group: rb.group, binding: rb.binding, name: var.name.clone() })
        })
        .collect();
    out.sort();
    Ok(out)
}
