//! Global skap configuration (`~/.config/skap/config.toml`).
//!
//! Lazily created on first read with sane defaults.

use std::path::PathBuf;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

use crate::utils::fs::write_atomic_private;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct GlobalConfig {
    pub defaults: Defaults,
    pub ports: PortsSection,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Defaults {
    pub editor: String,
    pub git: bool,
    pub docker: bool,
    pub license: String,
    pub git_provider: String,
    pub github_token: String,
    pub gitlab_token: String,
    pub gitlab_url: String,
    pub emoji: bool,
}

impl Default for Defaults {
    fn default() -> Self {
        Self {
            editor: "code".into(),
            git: true,
            docker: true,
            license: "MIT".into(),
            git_provider: "github".into(),
            github_token: String::new(),
            gitlab_token: String::new(),
            gitlab_url: "https://gitlab.com".into(),
            emoji: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PortsSection {
    pub base_port: u16,
}

impl Default for PortsSection {
    fn default() -> Self {
        Self { base_port: 3000 }
    }
}

impl GlobalConfig {
    /// Path to the global config file.
    pub fn path() -> Result<PathBuf> {
        Ok(super::config_dir()?.join("config.toml"))
    }

    /// Load the config, creating it with defaults if it does not exist.
    pub fn load() -> Result<Self> {
        let path = Self::path()?;
        let raw = super::read_or_create(&path, &Self::default().to_toml()?, 0o600)?;
        toml::from_str(&raw).with_context(|| format!("failed to parse {}", path.display()))
    }

    /// Persist the config to disk atomically.
    pub fn save(&self) -> Result<()> {
        write_atomic_private(&Self::path()?, &self.to_toml()?)
    }

    fn to_toml(&self) -> Result<String> {
        toml::to_string_pretty(self).context("failed to serialize global config")
    }

    /// Set a config value by dotted key, e.g. `editor`, `defaults.editor`,
    /// `ports.base_port`. Returns an error for unknown keys and invalid values.
    pub fn set(&mut self, key: &str, value: &str) -> Result<()> {
        // Allow both `editor` and `defaults.editor` style.
        let key = key.strip_prefix("defaults.").unwrap_or(key);
        let value = value.trim();
        match key {
            "editor" if value.is_empty() => bail!("editor darf nicht leer sein"),
            "editor" => self.defaults.editor = value.into(),
            "git" => self.defaults.git = parse_bool(value)?,
            "docker" => self.defaults.docker = parse_bool(value)?,
            "license" | "default_license" => {
                self.defaults.license = normalize_license(value)?.into()
            }
            "git_provider" => {
                let provider = value.to_ascii_lowercase();
                if !["github", "gitlab"].contains(&provider.as_str()) {
                    bail!("ungültiger git_provider '{value}' – erlaubt: github, gitlab");
                }
                self.defaults.git_provider = provider;
            }
            "github_token" => self.defaults.github_token = value.into(),
            "gitlab_token" => self.defaults.gitlab_token = value.into(),
            "gitlab_url" => {
                let host = value
                    .strip_prefix("https://")
                    .or_else(|| value.strip_prefix("http://"))
                    .unwrap_or("");
                if host.trim_matches('/').is_empty() || host.contains(char::is_whitespace) {
                    bail!("ungültige gitlab_url '{value}' – erwartet: https://<host>");
                }
                self.defaults.gitlab_url = value.trim_end_matches('/').into();
            }
            "emoji" => self.defaults.emoji = parse_bool(value)?,
            "base_port" | "ports.base_port" => {
                let port: u16 = value
                    .parse()
                    .with_context(|| format!("invalid port: {value}"))?;
                // Lower ports are privileged: dev servers can't bind them
                // and macOS/rootless Docker can't publish them.
                if port < 1024 {
                    bail!("base_port muss zwischen 1024 und 65535 liegen, nicht {port}");
                }
                self.ports.base_port = port;
            }
            other => bail!("unknown config key: {other}"),
        }
        Ok(())
    }

    /// Get a config value by dotted key.
    pub fn get(&self, key: &str) -> Result<String> {
        let key = key.strip_prefix("defaults.").unwrap_or(key);
        Ok(match key {
            "editor" => self.defaults.editor.clone(),
            "git" => self.defaults.git.to_string(),
            "docker" => self.defaults.docker.to_string(),
            "license" | "default_license" => self.defaults.license.clone(),
            "git_provider" => self.defaults.git_provider.clone(),
            "github_token" => self.defaults.github_token.clone(),
            "gitlab_token" => self.defaults.gitlab_token.clone(),
            "gitlab_url" => self.defaults.gitlab_url.clone(),
            "emoji" => self.defaults.emoji.to_string(),
            "base_port" | "ports.base_port" => self.ports.base_port.to_string(),
            other => bail!("unknown config key: {other}"),
        })
    }

    /// Like [`get`](Self::get), but with tokens shortened for display.
    pub fn get_redacted(&self, key: &str) -> Result<String> {
        let value = self.get(key)?;
        Ok(if key.ends_with("_token") {
            redact(&value)
        } else {
            value
        })
    }

    /// All key/value pairs for `skap config list`.
    pub fn entries(&self) -> Vec<(&'static str, String)> {
        vec![
            ("editor", self.defaults.editor.clone()),
            ("git", self.defaults.git.to_string()),
            ("docker", self.defaults.docker.to_string()),
            ("license", self.defaults.license.clone()),
            ("git_provider", self.defaults.git_provider.clone()),
            ("github_token", redact(&self.defaults.github_token)),
            ("gitlab_token", redact(&self.defaults.gitlab_token)),
            ("gitlab_url", self.defaults.gitlab_url.clone()),
            ("emoji", self.defaults.emoji.to_string()),
            ("base_port", self.ports.base_port.to_string()),
        ]
    }
}

fn parse_bool(s: &str) -> Result<bool> {
    match s.to_ascii_lowercase().as_str() {
        "true" | "yes" | "1" | "on" => Ok(true),
        "false" | "no" | "0" | "off" => Ok(false),
        other => bail!("expected boolean, got: {other}"),
    }
}

/// Map a license name (any case, including SPDX-style aliases) to the
/// spelling used in config files.
pub fn normalize_license(name: &str) -> Result<&'static str> {
    Ok(match name.trim().to_ascii_lowercase().as_str() {
        "mit" => "MIT",
        "apache" | "apache-2.0" => "Apache",
        "gpl" | "gpl-3.0" => "GPL",
        "bsd-3-clause" => "BSD-3-Clause",
        "none" => "none",
        _ => bail!("unbekannte Lizenz '{name}' – erlaubt: MIT, Apache, GPL, BSD-3-Clause, none"),
    })
}

/// Shorten a secret so that it can be recognised but not used.
fn redact(secret: &str) -> String {
    match secret.chars().count() {
        0 => String::new(),
        1..=12 => "***".into(),
        n => format!("***{}", secret.chars().skip(n - 4).collect::<String>()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_config_falls_back_to_defaults() {
        let raw = "[defaults]\neditor = \"vim\"\n[ports]\n";
        let cfg: GlobalConfig = toml::from_str(raw).unwrap();
        assert_eq!(cfg.defaults.editor, "vim");
        assert_eq!(cfg.defaults.license, "MIT");
        assert!(cfg.defaults.emoji);
        assert_eq!(cfg.ports.base_port, 3000);
        assert!(toml::from_str::<GlobalConfig>("").is_ok());
    }

    #[test]
    fn redact_handles_non_ascii_and_short_secrets() {
        assert_eq!(redact(""), "");
        assert!(!redact("äöü€").contains('ä'));
        assert!(!redact("short-token").contains("oken"));
        assert_eq!(redact("0123456789äöü€"), "***äöü€");
    }

    #[test]
    fn set_validates_and_normalizes() {
        let mut cfg = GlobalConfig::default();
        for (key, value, stored) in [
            ("license", "apache-2.0", "Apache"),
            ("default_license", "gpl-3.0", "GPL"),
            ("license", "bsd-3-clause", "BSD-3-Clause"),
            ("license", "NONE", "none"),
            ("git_provider", "GitLab", "gitlab"),
            ("ports.base_port", "4000", "4000"),
            (
                "gitlab_url",
                "http://git.local:8080/",
                "http://git.local:8080",
            ),
            ("defaults.editor", "code --wait", "code --wait"),
        ] {
            cfg.set(key, value).unwrap();
            assert_eq!(cfg.get(key).unwrap(), stored);
        }
        for (key, value) in [
            ("license", "WTFPL"),
            ("git_provider", "bitbucket"),
            ("base_port", "80"),
            ("base_port", "70000"),
            ("editor", " "),
            ("gitlab_url", "gitlab.com"),
            ("gitlab_url", "https://"),
            ("nope", "x"),
        ] {
            assert!(cfg.set(key, value).is_err(), "{key} = {value}");
        }
    }
}
