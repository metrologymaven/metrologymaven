//! What a payload of each kind of block that `report.add_block@1` takes holds, with an example that can be used
//! as it is. The help of the command and its refusals say it from here.

/// The payload of one kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Example {
    pub kind: &'static str,
    pub what: &'static str,
    pub payload: &'static str,
}

/// Every kind, by its name.
pub const EXAMPLES: [Example; 5] = [
    Example {
        kind: "footer",
        what: "a line at the foot of every page, with the runs of a header",
        payload: r#"{"schema":"footer_block@1","runs":[{"kind":"page","page_field":"page_number"},{"kind":"literal","text":{"text":" of ","untrusted":true}},{"kind":"page","page_field":"page_count"}]}"#,
    },
    Example {
        kind: "header",
        what: "a line at the top of every page. Its runs are literal texts and page fields: page_number, page_count, \
               report_id or resolved_report_digest",
        payload: r#"{"schema":"header_block@1","runs":[{"kind":"literal","text":{"text":"Inspection report","untrusted":true}}]}"#,
    },
    Example {
        kind: "image",
        what: "a PNG or JPEG picture (mime image/png or image/jpeg) by the digest of its bytes, with its size in \
               pixels as texts and a caption or null. No command puts a picture into a project yet",
        payload: r#"{"schema":"image_block@1","digest":"sha256:0000000000000000000000000000000000000000000000000000000000000000","mime":"image/png","width_px":"640","height_px":"480","caption":{"text":"Setup","untrusted":true}}"#,
    },
    Example {
        kind: "table",
        what:
            "a table of characteristics. Its columns are id, name, type, nominal, lower_limit, upper_limit, measured, \
               deviation, decision, decision_rule, uncertainty, evaluation_basis, source_label, stage, run or tag; \
               header (a text as in the other blocks), filter (outcomes, tags) and sort (source, descending) may be \
               left out",
        payload: r#"{"schema":"table_block@1","columns":[{"source":"name"},{"source":"measured"},{"source":"uncertainty"},{"source":"decision"}]}"#,
    },
    Example {
        kind: "text",
        what: "a paragraph of runs",
        payload: r#"{"schema":"text_block@1","runs":[{"kind":"literal","text":{"text":"All sizes in mm.","untrusted":true}}]}"#,
    },
];

/// The example of `kind`.
pub fn of(kind: &str) -> Option<&'static Example> {
    EXAMPLES.iter().find(|e| e.kind == kind)
}

/// The names of the kinds, as a sentence lists them.
pub fn kinds() -> String {
    EXAMPLES.map(|e| e.kind).join(", ")
}

/// All kinds with their examples, one below the other.
pub fn help() -> String {
    EXAMPLES.iter().map(|e| format!("\n{}: {}.\n    {}", e.kind, e.what, e.payload)).collect()
}
