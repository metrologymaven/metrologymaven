//! Machine and user display preferences. None affect recorded geometry.
fid_store::fid_settings! {
    pub fn point_settings;
    {
        key: "viz.render.point_budget",
        owner: "viz",
        schema: r#"{"type":"integer","minimum":1,"maximum":4294967295}"#,
        default: "5000000",
        scopes: [User, Machine],
        admin: false,
    }
    {
        key: "viz.render.gpu_mem_fraction",
        owner: "viz",
        schema: r#"{"type":"number","minimum":0.001,"maximum":1,"x-quantity":"dimensionless","x-unit":"1"}"#,
        default: "0.7",
        scopes: [User, Machine],
        admin: false,
    }
    {
        key: "viz.render.upload_per_frame",
        owner: "viz",
        schema: r#"{"type":"integer","minimum":12,"maximum":4294967295}"#,
        default: "67108864",
        scopes: [User, Machine],
        admin: false,
    }
    {
        key: "viz.render.point_path",
        owner: "viz",
        schema: r#"{"type":"string","enum":["auto","compute64","twopass32","sprites"]}"#,
        default: r#""auto""#,
        scopes: [User, Machine],
        admin: false,
    }
    {
        key: "viz.render.point_splat",
        owner: "viz",
        schema: r#"{"type":"string","enum":["pixel","hqs_surfel"]}"#,
        default: r#""pixel""#,
        scopes: [User, Machine],
        admin: false,
    }
}
