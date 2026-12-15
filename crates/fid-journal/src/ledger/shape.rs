//! Object shapes of `schema/access-ledger-entry.schema.json`: for every object in an Access
//! Ledger entry header, its required and optional keys, each property's schema (nested objects
//! shown as `object`) and any further keywords. The Rust validator reads its key lists from
//! here, and the `schema_matches_rust_constants` test compares every entry with the published
//! JSON Schema so the two cannot drift apart unnoticed. Every shape has
//! `additionalProperties: false`.

use crate::entry::ObjectShape;

/// Shape of the root Access Ledger entry header (`schema/access-ledger-entry.schema.json`).
pub const LEDGER_ENTRY_SHAPE: ObjectShape = ObjectShape {
    pointer: "",
    required: &[
        "schema_version",
        "kind",
        "stream",
        "seq",
        "prev",
        "branch",
        "logical_parent",
        "time",
        "principal",
        "ai_assistance",
        "manifests",
        "principal_pseudonym",
        "client",
        "tool",
        "inner_command",
        "args_commit",
        "result_commit",
        "decision",
        "trace_id",
        "hash",
    ],
    optional: &["reason_commit", "human_assertion", "consent_ref", "approval_ref", "egress", "linked_entry"],
    props: &[
        ("schema_version", r##"{"const":1}"##),
        ("kind", r##"{"const":"access_ledger"}"##),
        ("stream", r##"{"const":"access_ledger"}"##),
        ("seq", r##"{"$ref":"#/$defs/seq"}"##),
        ("prev", r##"{"$ref":"#/$defs/digest"}"##),
        ("branch", r##"{"$ref":"#/$defs/branch"}"##),
        (
            "logical_parent",
            r##"{"anyOf":[{"type":"null"},{"$ref":"#/$defs/digest","not":{"const":"sha256:0000000000000000000000000000000000000000000000000000000000000000"}}]}"##,
        ),
        ("time", r##"object"##),
        ("principal", r##"object"##),
        ("ai_assistance", r##"{"enum":["none","suggested","authored","executed"]}"##),
        ("manifests", r##"object"##),
        ("reason_commit", r##"{"$ref":"#/$defs/digest"}"##),
        ("human_assertion", r##"{"$ref":"#/$defs/text"}"##),
        ("principal_pseudonym", r##"{"$ref":"#/$defs/pseudonym"}"##),
        ("client", r##"object"##),
        ("tool", r##"{"$ref":"#/$defs/tool"}"##),
        ("inner_command", r##"{"$ref":"#/$defs/command_ref"}"##),
        ("args_commit", r##"{"$ref":"#/$defs/digest"}"##),
        ("result_commit", r##"{"$ref":"#/$defs/digest"}"##),
        ("decision", r##"{"enum":["allowed","denied","request_filed"]}"##),
        ("consent_ref", r##"{"$ref":"#/$defs/ref_id"}"##),
        ("approval_ref", r##"{"$ref":"#/$defs/ref_id"}"##),
        ("egress", r##"object"##),
        ("trace_id", r##"{"$ref":"#/$defs/trace_id"}"##),
        (
            "linked_entry",
            r##"{"$ref":"#/$defs/digest","not":{"const":"sha256:0000000000000000000000000000000000000000000000000000000000000000"}}"##,
        ),
        ("hash", r##"{"$ref":"#/$defs/digest"}"##),
    ],
    extra: r##"{}"##,
};

/// Shape of `time`.
pub const LEDGER_TIME_SHAPE: ObjectShape = ObjectShape {
    pointer: "/properties/time",
    required: &["utc", "mono_ns", "sync"],
    optional: &[],
    props: &[
        ("utc", r##"{"$ref":"#/$defs/utc"}"##),
        ("mono_ns", r##"{"$ref":"#/$defs/u64"}"##),
        ("sync", r##"{"$ref":"#/$defs/text"}"##),
    ],
    extra: r##"{}"##,
};

/// Shape of `principal`.
pub const LEDGER_PRINCIPAL_SHAPE: ObjectShape = ObjectShape {
    pointer: "/properties/principal",
    required: &["kind", "commit"],
    optional: &["on_behalf_of_commit"],
    props: &[
        ("kind", r##"{"enum":["human","agent","script","service","device","system"]}"##),
        ("commit", r##"{"$ref":"#/$defs/digest"}"##),
        ("on_behalf_of_commit", r##"{"$ref":"#/$defs/digest"}"##),
    ],
    extra: r##"{}"##,
};

/// Shape of `manifests`.
pub const LEDGER_MANIFESTS_SHAPE: ObjectShape = ObjectShape {
    pointer: "/properties/manifests",
    required: &["registry", "kernel"],
    optional: &[],
    props: &[("registry", r##"{"$ref":"#/$defs/digest"}"##), ("kernel", r##"{"$ref":"#/$defs/digest"}"##)],
    extra: r##"{}"##,
};

/// Shape of `client` (CONSTITUTION C6 untrusted self-asserted metadata).
pub const LEDGER_CLIENT_SHAPE: ObjectShape = ObjectShape {
    pointer: "/properties/client",
    required: &[],
    optional: &["client_name", "client_version", "model_name"],
    props: &[
        ("client_name", r##"{"$ref":"#/$defs/untrusted_client_text"}"##),
        ("client_version", r##"{"$ref":"#/$defs/untrusted_client_text"}"##),
        ("model_name", r##"{"$ref":"#/$defs/untrusted_client_text"}"##),
    ],
    extra: r##"{"x-untrusted":true}"##,
};

/// Shape of `egress`.
pub const LEDGER_EGRESS_SHAPE: ObjectShape = ObjectShape {
    pointer: "/properties/egress",
    required: &["artifact", "destination"],
    optional: &[],
    props: &[("artifact", r##"{"$ref":"#/$defs/digest"}"##), ("destination", r##"{"$ref":"#/$defs/destination"}"##)],
    extra: r##"{}"##,
};

/// Every object shape of `schema/access-ledger-entry.schema.json`.
pub const LEDGER_SHAPES: [ObjectShape; 6] = [
    LEDGER_ENTRY_SHAPE,
    LEDGER_TIME_SHAPE,
    LEDGER_PRINCIPAL_SHAPE,
    LEDGER_MANIFESTS_SHAPE,
    LEDGER_CLIENT_SHAPE,
    LEDGER_EGRESS_SHAPE,
];
