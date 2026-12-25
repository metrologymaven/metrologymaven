//! Pure declarations shared with the workspace manifest generator.
fid_store::fid_settings! {
    pub fn redaction_settings;
    {
        key: "capture.redacted_panels",
        owner: "capture",
        schema: r#"{"type":"array","items":{"type":"string","minLength":3,"maxLength":128}}"#,
        default: "[]",
        scopes: [User],
        admin: false,
    }
}
