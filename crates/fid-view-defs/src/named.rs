//! Named view command schemas shared by the registry and presentation layer.
use fid_registry::{fid_command, fid_commands, CommandDef, DefError, FidSchema};

#[derive(FidSchema)]
pub struct Save {
    #[fid(description = "Viewport identifier.")]
    pub viewport: String,
    #[fid(description = "Untrusted display name.", min_length = 1, max_length = 128, untrusted = true)]
    pub name: String,
}
#[derive(FidSchema)]
pub struct Rename {
    #[fid(description = "Named view UUID.")]
    pub view_id: String,
    #[fid(description = "Untrusted display name.", min_length = 1, max_length = 128, untrusted = true)]
    pub name: String,
}
#[derive(FidSchema)]
pub struct Restore {
    #[fid(description = "Named view UUID.")]
    pub view_id: String,
    #[fid(description = "Target viewport, defaults to main.")]
    pub viewport: Option<String>,
}
#[derive(FidSchema)]
pub struct ById {
    #[fid(description = "Named view UUID.")]
    pub view_id: String,
}
#[derive(FidSchema)]
pub struct Saved {
    #[fid(description = "Named view UUID.")]
    pub view_id: String,
    #[fid(description = "Canonical state SHA-256.")]
    pub digest: String,
}
#[derive(FidSchema)]
pub struct Summary {
    #[fid(description = "Named view UUID.")]
    pub view_id: String,
    #[fid(description = "Untrusted display name.", min_length = 1, max_length = 128, untrusted = true)]
    pub name: String,
    #[fid(description = "Canonical state SHA-256.")]
    pub digest: String,
    #[fid(description = "Creation event digest.")]
    pub created_entry: Option<String>,
}
#[derive(FidSchema)]
pub struct ListParams {}
#[derive(FidSchema)]
pub struct Listing {
    #[fid(description = "Saved views in UUID order.", max_items = 10000)]
    pub views: Vec<Summary>,
}
#[derive(FidSchema)]
pub struct Restored {
    #[fid(description = "Applied canonical state SHA-256.")]
    pub view_state_digest: String,
    #[fid(description = "References that could not be resolved.", max_items = 1600024)]
    pub missing: Vec<Missing>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    UnknownViewport,
    UnknownView,
    InvalidName,
    InvalidId,
    InvalidParams,
    LimitExceeded,
    Malformed,
    UnsupportedVersion,
    DigestMismatch,
    SizeMismatch,
    RenderFailed,
    NothingToUndo,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, FidSchema)]
pub struct Missing {
    #[fid(description = "Reference kind.")]
    pub kind: String,
    #[fid(description = "Unresolved UUID or SHA-256 digest.")]
    pub id: String,
}

#[fid_command(id = "view.save_view", major = 1, title="Save a named view", description="Save a named view in the current project revision.",
 side_effect=W2,mcp_projection=Exposed,determinism=D0,idempotency=None,fs_effect=None,undo=HeadMove,
 preconditions=[],effects=["view.save_view@1"],algorithms=[],exposure=[Cli,Mcp],
 lifecycle(state="active",since="2026-12-19"),web=Available)]
pub fn save_view(ctx: &mut dyn NamedCommands, p: Save) -> Result<Saved, Error> {
    ctx.save_view(p)
}
#[fid_command(id = "view.rename_view", major = 1, title="Rename a saved view", description="Rename a saved view in the current project revision.",
 side_effect=W2,mcp_projection=Exposed,determinism=D0,idempotency=None,fs_effect=None,undo=HeadMove,
 preconditions=[],effects=["view.rename_view@1"],algorithms=[],exposure=[Cli,Mcp],
 lifecycle(state="active",since="2026-12-19"),web=Available)]
pub fn rename_view(ctx: &mut dyn NamedCommands, p: Rename) -> Result<ById, Error> {
    ctx.rename_view(p)
}
#[fid_command(id = "view.delete_view", major = 1, title="Remove a saved view", description="Remove a saved view in the current project revision.",
 side_effect=W2,mcp_projection=Exposed,determinism=D0,idempotency=None,fs_effect=None,undo=HeadMove,
 preconditions=[],effects=["view.delete_view@1"],algorithms=[],exposure=[Cli,Mcp],
 lifecycle(state="active",since="2026-12-19"),web=Available)]
pub fn delete_view(ctx: &mut dyn NamedCommands, p: ById) -> Result<ById, Error> {
    ctx.delete_view(p)
}
#[fid_command(id = "view.list_views", major = 1, title="List named views", description="List named views in the current project revision.",
 side_effect=R0,mcp_projection=Exposed,determinism=D0,idempotency=None,fs_effect=None,undo=NotUndoable,
 preconditions=[],effects=[],algorithms=[],exposure=[Cli,Mcp],
 lifecycle(state="active",since="2026-12-19"),web=Available)]
pub fn list_views(ctx: &mut dyn NamedCommands, p: ListParams) -> Result<Listing, Error> {
    ctx.list_views(p)
}
#[fid_command(id = "view.restore_view", major = 1, title="Restore a named view", description="Restore a named view in the current project revision.",
 side_effect=W2,mcp_projection=Exposed,determinism=D0,idempotency=None,fs_effect=None,undo=HeadMove,
 preconditions=[],effects=["view.restore_view@1"],algorithms=[],exposure=[Cli,Mcp],
 lifecycle(state="active",since="2026-12-19"),web=Available)]
pub fn restore_view(ctx: &mut dyn NamedCommands, p: Restore) -> Result<Restored, Error> {
    ctx.restore_view(p)
}
pub trait NamedCommands {
    fn save_view(&mut self, p: Save) -> Result<Saved, Error>;
    fn rename_view(&mut self, p: Rename) -> Result<ById, Error>;
    fn delete_view(&mut self, p: ById) -> Result<ById, Error>;
    fn list_views(&mut self, _p: ListParams) -> Result<Listing, Error>;
    fn restore_view(&mut self, p: Restore) -> Result<Restored, Error>;
}
fid_commands![save_view, rename_view, delete_view, list_views, restore_view];
pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    Ok(declarations().into_iter().map(|d| d.def).collect())
}
