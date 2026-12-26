//! `skap archive` – mark a project as archived (hide & stop).

use anyhow::Result;

use crate::cli::ProjectArgs;
use crate::commands::common::resolve_project;
use crate::config;
use crate::core::docker;
use crate::utils::output;

pub async fn run(args: ProjectArgs) -> Result<()> {
    let (name, entry) = resolve_project(args.project.as_deref())?;
    let dir = std::path::PathBuf::from(&entry.path);
    if entry.docker && dir.exists() && docker::has_compose(&dir) {
        let _ = docker::compose(&dir, &["down"]);
    }
    config::update_state(|registry, _| {
        registry.require_mut(&name)?.archived = true;
        Ok(())
    })?;
    output::success(&format!("{name} archiviert"));
    Ok(())
}
