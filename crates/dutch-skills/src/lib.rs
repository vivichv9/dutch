//! Hierarchical `AGENTS.md` loading and progressive-disclosure `SKILL.md` support.
//!
//! Global instructions and skills come from the Dutch config directory. Local
//! project skills are loaded only when the project is trusted according to
//! [`dutch_config::ProjectTrustState`].

#![cfg_attr(test, allow(clippy::todo))]

mod agents;
mod error;
mod loader;
mod skill;

pub use agents::{
    AGENTS_MD_FILE, AGENTS_OVERRIDE_MD_FILE, AgentsMdDocument, AgentsMdLayer, AgentsMdLayerKind,
    AgentsMdLoader,
};
pub use dutch_config::{DEFAULT_AGENTS_MD_MAX_BYTES, ProjectTrustState};
pub use error::SkillsError;
pub use loader::SkillLoader;
pub use skill::{SKILL_MD_FILE, Skill, SkillDescriptor, SkillId, SkillSource};
