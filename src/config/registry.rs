//! Project registry (`~/.config/skap/registry.toml`).
//!
//! Tracks every project skap has created or adopted: its path, template,
//! creation time, tags, and which optional features are enabled.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::utils::fs::write_atomic;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Registry {
    #[serde(default)]
    pub projects: BTreeMap<String, ProjectEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectEntry {
    pub path: String,
    pub template: String,
    pub created: DateTime<Utc>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub docker: bool,
    #[serde(default)]
    pub git: bool,
    #[serde(default)]
    pub git_remote: String,
    #[serde(default)]
    pub ports: Vec<u16>,
    #[serde(default)]
    pub archived: bool,
}

impl ProjectEntry {
    /// Apply to `self` what changed between `before` and `after`. Commands
    /// that work on a copy for a while use this to avoid reverting changes
    /// other skap processes made to the entry in the meantime.
    pub fn apply_changes(&mut self, before: &Self, after: &Self) {
        if before.docker != after.docker {
            self.docker = after.docker;
        }
        if before.git != after.git {
            self.git = after.git;
        }
        if before.git_remote != after.git_remote {
            self.git_remote = after.git_remote.clone();
        }
        if before.ports != after.ports {
            self.ports
                .retain(|p| !before.ports.contains(p) || after.ports.contains(p));
            self.ports
                .extend(after.ports.iter().filter(|p| !before.ports.contains(p)));
            self.ports.sort();
            self.ports.dedup();
        }
    }
}

impl Registry {
    pub fn path() -> Result<PathBuf> {
        Ok(super::config_dir()?.join("registry.toml"))
    }

    /// Load the registry, creating an empty one if missing.
    pub fn load() -> Result<Self> {
        let path = Self::path()?;
        let raw = super::read_or_create(&path, "", 0o644)?;
        toml::from_str(&raw).with_context(|| format!("failed to parse {}", path.display()))
    }

    pub fn save(&self) -> Result<()> {
        let path = Self::path()?;
        let raw = toml::to_string_pretty(self).context("failed to serialize registry")?;
        write_atomic(&path, &raw)
    }

    /// Insert or replace a project entry.
    pub fn insert(&mut self, name: String, entry: ProjectEntry) {
        self.projects.insert(name, entry);
    }

    /// Remove a project from the registry.
    pub fn remove(&mut self, name: &str) -> Option<ProjectEntry> {
        self.projects.remove(name)
    }

    /// Locate a project by name.
    pub fn get(&self, name: &str) -> Option<&ProjectEntry> {
        self.projects.get(name)
    }

    pub fn get_mut(&mut self, name: &str) -> Option<&mut ProjectEntry> {
        self.projects.get_mut(name)
    }

    /// [`get_mut`](Self::get_mut) with a user-facing error.
    pub fn require_mut(&mut self, name: &str) -> Result<&mut ProjectEntry> {
        self.get_mut(name)
            .with_context(|| format!("Projekt '{name}' ist nicht registriert"))
    }

    /// Find the project whose path is, or contains, `cwd` – the innermost
    /// one if projects are nested. Used when the user omits the project name
    /// and we infer it from the working dir.
    pub fn find_by_path(&self, cwd: &Path) -> Option<(&String, &ProjectEntry)> {
        let cwd = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
        self.projects
            .iter()
            .filter_map(|(name, e)| {
                let p = std::fs::canonicalize(&e.path).unwrap_or_else(|_| PathBuf::from(&e.path));
                let depth = p.components().count();
                cwd.starts_with(&p).then_some((depth, name, e))
            })
            .max_by_key(|(depth, ..)| *depth)
            .map(|(_, name, e)| (name, e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: &str) -> ProjectEntry {
        ProjectEntry {
            path: path.into(),
            template: "react".into(),
            created: Utc::now(),
            tags: vec![],
            docker: false,
            git: false,
            git_remote: String::new(),
            ports: vec![3000, 3001],
            archived: false,
        }
    }

    #[test]
    fn find_by_path_prefers_innermost_project() {
        let mut reg = Registry::default();
        reg.insert("a-outer".into(), entry("/nonexistent/ws"));
        reg.insert("b-inner".into(), entry("/nonexistent/ws/apps/web"));
        reg.insert("c-sibling".into(), entry("/nonexistent/ws/apps/web2"));
        let find = |p: &str| reg.find_by_path(Path::new(p)).map(|(n, _)| n.as_str());
        assert_eq!(find("/nonexistent/ws/apps/web/src"), Some("b-inner"));
        assert_eq!(find("/nonexistent/ws/apps/web"), Some("b-inner"));
        assert_eq!(find("/nonexistent/ws/apps"), Some("a-outer"));
        assert_eq!(find("/nonexistent"), None);
    }

    #[test]
    fn apply_changes_keeps_concurrent_edits() {
        let before = entry("/p");
        let mut after = before.clone();
        after.docker = true;
        after.ports = vec![3001, 4000];

        let mut current = before.clone();
        current.tags.push("client".into());
        current.archived = true;
        current.ports.push(5432);
        current.apply_changes(&before, &after);

        assert!(current.docker && current.archived);
        assert_eq!(current.tags, ["client"]);
        assert_eq!(current.ports, [3001, 4000, 5432]);
    }
}
