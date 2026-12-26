//! Configuration sub-system: global config, project registry, port registry.
//!
//! All configuration files live under `~/.config/skap/` and are lazily
//! created on first read with sane defaults.

pub mod global;
pub mod ports;
pub mod registry;

use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::utils::fs::create_if_missing;

/// Returns the directory holding all skap configuration files
/// (`~/.config/skap` on Linux and macOS). Creates it if missing.
pub fn config_dir() -> Result<PathBuf> {
    let home = dirs::home_dir().context("could not determine the home directory")?;
    let xdg = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
    let dir = resolve_config_dir(xdg.as_deref(), &home, cfg!(target_os = "macos"));
    // Private: the directory holds API tokens.
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .with_context(|| format!("could not create config directory {}", dir.display()))?;
    Ok(dir)
}

/// `$XDG_CONFIG_HOME/skap` (ignored unless absolute, per the XDG spec),
/// else `~/.config/skap`. On macOS, skap <= 0.1.4 used `~/Library/Application
/// Support/skap`; that one stays in use as long as it is the only one.
fn resolve_config_dir(xdg: Option<&Path>, home: &Path, macos: bool) -> PathBuf {
    let base = match xdg {
        Some(p) if p.is_absolute() => p.to_path_buf(),
        _ => home.join(".config"),
    };
    let dir = base.join("skap");
    let legacy = home.join("Library/Application Support/skap");
    if macos && !dir.exists() && legacy.exists() {
        return legacy;
    }
    dir
}

/// Read a config file, creating it with `default` first if it is missing.
/// Never replaces a file that another process creates at the same moment.
fn read_or_create(path: &Path, default: &str, mode: u32) -> Result<String> {
    if !path.exists() {
        create_if_missing(path, default, mode)?;
    }
    std::fs::read_to_string(path).with_context(|| format!("failed to read {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_dir_prefers_absolute_xdg() {
        let home = Path::new("/nonexistent/home");
        let default = home.join(".config/skap");
        let dir = |xdg: Option<&str>| resolve_config_dir(xdg.map(Path::new), home, false);
        assert_eq!(dir(None), default);
        assert_eq!(dir(Some("/xdg")), Path::new("/xdg/skap"));
        assert_eq!(dir(Some("relative")), default);
        assert_eq!(dir(Some("")), default);
    }

    #[test]
    fn config_dir_keeps_legacy_macos_location() {
        let home = std::env::temp_dir().join(format!("skap-cfg-{}", std::process::id()));
        let legacy = home.join("Library/Application Support/skap");
        let modern = home.join(".config/skap");
        std::fs::create_dir_all(&legacy).unwrap();

        assert_eq!(resolve_config_dir(None, &home, true), legacy);
        assert_eq!(resolve_config_dir(None, &home, false), modern);
        std::fs::create_dir_all(&modern).unwrap();
        assert_eq!(resolve_config_dir(None, &home, true), modern);

        std::fs::remove_dir_all(&home).ok();
    }
}
