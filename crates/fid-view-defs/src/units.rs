//! The display units of a user (`I18N.UNITS.PREF`). They choose what is shown and change no value. A
//! project cannot set them: two people read the same project, each in their own units.
fid_store::fid_settings! {
    pub fn unit_settings;
    {
        key: "units.length",
        owner: "units",
        schema: r#"{"type":"string","enum":["mm","in"]}"#,
        default: r#""mm""#,
        scopes: [User],
        admin: false,
    }
    {
        key: "units.angle",
        owner: "units",
        schema: r#"{"type":"string","enum":["deg","rad"]}"#,
        default: r#""deg""#,
        scopes: [User],
        admin: false,
    }
}
