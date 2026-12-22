//! User-managed Markdown skills. Discovery and trust never execute skill
//! scripts, and model access is limited to a verified per-turn snapshot.

mod catalog;
mod content;
mod files;
mod install;
mod trust;

pub use install::SkillInstallPreview;
pub use trust::{SkillPreview, SkillStatus};

pub(crate) use catalog::{valid_name, SkillHeaders};
#[allow(unused_imports)]
pub(crate) use content::{check_and_read, check_skill, skill_content};
pub(crate) use files::{file_digest, safe_file};
pub(crate) use trust::{status_for, Manifest};

#[cfg(test)]
mod tests;
