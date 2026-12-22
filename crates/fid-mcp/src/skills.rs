//! The Skills emitter (spec node `AUTO.MCP.SKILLS`): one folder with a `SKILL.md` for each task
//! guide the manifest declares.
//!
//! A Skill tells an agent which tools to call in which order for one task. It is made of what the
//! guide declares and of the fixed text below, and of nothing else: no values, no results. A guide
//! that names a command which does not exist, which an agent can never call, or which the guide's
//! own server profile does not serve is refused, and with it every Skill. A step that only a person
//! may carry out is written as a request to one.
//!
//! D0: a pure function of the projection and the profiles.

use crate::profiles::{domain_of, ProfileSpec};
use crate::text::first_forbidden;
use crate::tools::{tool_for, ToolKind};
use fid_canon::{to_canonical_bytes, CValue};
use fid_surface::{GuideProjection, Projection, SurfaceProjection};
use fid_types::CommandId;
use std::collections::BTreeMap;
use std::fmt;

/// The name of this surface.
pub const SURFACE: &str = "skills";
/// The file in each Skill folder.
pub const SKILL_FILE: &str = "SKILL.md";

/// One generated Skill.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skill {
    /// The ID of its guide.
    pub guide: String,
    pub title: String,
    /// The server profile it is for.
    pub profile: String,
    /// `<guide ID with hyphens>/SKILL.md`.
    pub path: String,
    pub text: String,
    /// The commands it names, each once, in order of ID.
    pub commands: Vec<CommandId>,
}

/// Why the Skills cannot be generated. No Skill is written then.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkillError {
    /// A step names a command or major that is not in the manifest (REQ-002).
    UnknownCommand { guide: String, command: String },
    /// A step names a command an agent can never call or request: M1, S1, A0, or one that is not
    /// offered to agents (REQ-003).
    ForbiddenStep { guide: String, command: String },
    /// The guide's profile does not exist (no command) or does not serve a step's command.
    ProfileMismatch { guide: String, profile: String, command: Option<String> },
    /// A text of the guide holds a character no tool text may hold.
    ForbiddenCharacter { guide: String, code_point: u32 },
    /// Two guide IDs give one folder.
    SameFolder { guide: String, folder: String },
    /// A command has no tool form.
    Tool { guide: String, detail: String },
}

impl SkillError {
    /// Stable machine-readable code.
    pub fn code(&self) -> &'static str {
        match self {
            SkillError::UnknownCommand { .. } => "unknown_command",
            SkillError::ForbiddenStep { .. } => "forbidden_step",
            SkillError::ProfileMismatch { .. } => "profile_mismatch",
            SkillError::ForbiddenCharacter { .. } => "forbidden_character",
            SkillError::SameFolder { .. } => "same_folder",
            SkillError::Tool { .. } => "tool_failed",
        }
    }
}

impl fmt::Display for SkillError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let code = self.code();
        match self {
            SkillError::UnknownCommand { guide, command } => {
                write!(f, "{code}: guide {guide} names {command}, which is not in the manifest")
            }
            SkillError::ForbiddenStep { guide, command } => {
                write!(f, "{code}: guide {guide} names {command}, which an agent can neither call nor request")
            }
            SkillError::ProfileMismatch { guide, profile, command: None } => {
                write!(f, "{code}: guide {guide} is for the profile {profile:?}, which does not exist")
            }
            SkillError::ProfileMismatch { guide, profile, command: Some(command) } => {
                write!(f, "{code}: guide {guide} is for the profile {profile:?}, which does not serve {command}")
            }
            SkillError::ForbiddenCharacter { guide, code_point } => {
                write!(f, "{code}: a text of guide {guide} holds U+{code_point:04X}")
            }
            SkillError::SameFolder { guide, folder } => {
                write!(f, "{code}: guide {guide} would share the folder {folder} with another guide")
            }
            SkillError::Tool { guide, detail } => write!(f, "{code}: guide {guide}: {detail}"),
        }
    }
}

impl std::error::Error for SkillError {}

/// The Skills of every guide of `projection`, by guide ID, or the first thing that is wrong.
pub fn emit(projection: &Projection, profiles: &[ProfileSpec]) -> Result<Vec<Skill>, SkillError> {
    let commands: BTreeMap<&CommandId, &SurfaceProjection> =
        projection.commands.iter().map(|c| (&c.command_id, c)).collect();
    let mut folders = BTreeMap::new();
    let mut out = Vec::new();
    for guide in &projection.guides {
        let folder = guide.id.replace(['.', '_'], "-");
        if folders.insert(folder.clone(), ()).is_some() {
            return Err(SkillError::SameFolder { guide: guide.id.clone(), folder });
        }
        out.push(render(guide, folder, &commands, profiles, projection.manifest_digest.as_str())?);
    }
    Ok(out)
}

/// `text` on one line.
fn line(guide: &GuideProjection, text: &str) -> Result<String, SkillError> {
    match first_forbidden(text) {
        Some(c) => Err(SkillError::ForbiddenCharacter { guide: guide.id.clone(), code_point: u32::from(c) }),
        None => Ok(text.split_whitespace().collect::<Vec<_>>().join(" ")),
    }
}

/// `text` as a value of the front matter: a JSON string is also a YAML one.
fn quoted(text: &str) -> String {
    let bytes = to_canonical_bytes(&CValue::Str(text.to_string())).unwrap_or_default();
    String::from_utf8(bytes).unwrap_or_default()
}

fn render(
    guide: &GuideProjection,
    folder: String,
    commands: &BTreeMap<&CommandId, &SurfaceProjection>,
    profiles: &[ProfileSpec],
    manifest_digest: &str,
) -> Result<Skill, SkillError> {
    let mismatch = |command: Option<&CommandId>| SkillError::ProfileMismatch {
        guide: guide.id.clone(),
        profile: guide.profile.clone(),
        command: command.map(|c| c.as_str().to_string()),
    };
    let profile = profiles.iter().find(|p| p.name == guide.profile).ok_or_else(|| mismatch(None))?;
    let (title, summary) = (line(guide, &guide.title)?, line(guide, &guide.summary)?);
    let mut steps = String::new();
    let mut requests = false;
    for (i, (command, purpose)) in guide.steps.iter().enumerate() {
        let named = |command: &CommandId| (guide.id.clone(), command.as_str().to_string());
        let Some(known) = commands.get(command) else {
            let (guide, command) = named(command);
            return Err(SkillError::UnknownCommand { guide, command });
        };
        let tool = tool_for(known).map_err(|e| SkillError::Tool { guide: guide.id.clone(), detail: e.to_string() })?;
        let Some(tool) = tool else {
            let (guide, command) = named(command);
            return Err(SkillError::ForbiddenStep { guide, command });
        };
        if !profile.commands.contains(command) && !profile.domains.iter().any(|d| d == domain_of(command)) {
            return Err(mismatch(Some(command)));
        }
        let purpose = line(guide, purpose)?;
        let number = i.saturating_add(1);
        match tool.kind {
            ToolKind::Direct => steps.push_str(&format!("{number}. Call `{}`: {purpose}\n", tool.name)),
            ToolKind::RequestOnly => {
                requests = true;
                steps.push_str(&format!("{number}. File a request for a human with `{}`: {purpose}\n", tool.name));
            }
        }
    }
    let mut text = format!(
        "---\nname: {folder}\ndescription: {}\nmanifest_digest: {manifest_digest}\n---\n\
         # {title}\n\n{summary}\n\n## Steps\n\nThese are tools of the server profile `{}`. \
         Look up their parameters with `tools_describe_tool`, and enable a tool that is not listed with \
         `tools_enable_tools`.\n\n{steps}",
        quoted(&summary),
        guide.profile,
    );
    if requests {
        text.push_str(
            "\nA request does nothing by itself: a person decides on it. Do not repeat it, and do not act as if it \
             had been approved.\n",
        );
    }
    let mut named: Vec<CommandId> = guide.steps.iter().map(|(c, _)| c.clone()).collect();
    named.sort();
    named.dedup();
    Ok(Skill {
        guide: guide.id.clone(),
        title,
        profile: guide.profile.clone(),
        path: format!("{folder}/{SKILL_FILE}"),
        text,
        commands: named,
    })
}
