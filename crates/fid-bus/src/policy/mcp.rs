//! The setting of what `fid mcp` does when no desktop app is running (spec node
//! `AUTO.MCP.MODES.SELECT`). `fid-mcp` is a surface crate and may not link the settings layer, so its
//! declaration is here, beside the other settings that bound what an agent can reach.

fid_store::fid_settings! {
    pub fn mcp_settings;
    {
        key: "mcp.app_closed_action",
        owner: "mcp",
        schema: r#"{"type": "string", "enum": ["headless", "launch", "refuse"]}"#,
        default: "\"refuse\"",
        scopes: [User],
        admin: true,
    }
}
