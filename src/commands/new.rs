//! `skap new` – create a new project from a template.
//!
//! Workflow:
//!  1. Resolve template (positional/flag, default `docker-only`).
//!  2. Claim the target directory (cwd / `<name>`); refuse if it exists.
//!  3. Auto-assign free ports for every service of the template (or honour
//!     `--port` as the new base port) and register the project.
//!  4. Render the template into the target directory.
//!  5. Create a license file.
//!  6. Optionally `git init` + initial commit.
//!  7. Write the `.skap.toml` marker file.
//!  8. Point to `skap add github|gitlab` for the remote.
//!
//! If any of steps 4-7 fails, 2 and 3 are undone.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use chrono::Utc;

use crate::cli::NewArgs;
use crate::commands::common::validate_project_name;
use crate::config::{self, global::GlobalConfig, registry::ProjectEntry};
use crate::core::git as skap_git;
use crate::core::ports as port_core;
use crate::core::project_file::ProjectFile;
use crate::core::templates::Template;
use crate::utils::fs::{copy_project_file, write_project_file};
use crate::utils::output;

pub async fn run(args: NewArgs) -> Result<()> {
    validate_project_name(&args.name)?;
    let cfg = GlobalConfig::load()?;

    // 1. resolve template
    let template_name = args
        .template_flag
        .clone()
        .or_else(|| args.template.clone())
        .unwrap_or_else(|| "docker-only".to_string());
    let template = Template::load_builtin(&template_name)?;

    // 2.-3. claim name, directory and ports in one step, so that parallel
    // `skap new` calls can't end up with the same ones.
    let target_dir: PathBuf = std::env::current_dir()?.join(&args.name);
    let base_port = args.port.unwrap_or(cfg.ports.base_port);
    let services: Vec<(String, u16)> = template
        .meta
        .services
        .iter()
        .map(|s| (s.name.clone(), s.port_offset))
        .collect();
    let want_git = !args.no_git && cfg.defaults.git;
    let want_docker = !args.no_docker && cfg.defaults.docker;
    let mut dir_created = false;
    let claimed = config::update_state(|registry, port_reg| {
        if registry.get(&args.name).is_some() {
            bail!("ein Projekt namens '{}' ist bereits registriert", args.name);
        }
        if target_dir.symlink_metadata().is_ok() {
            bail!("Zielordner existiert bereits: {}", target_dir.display());
        }
        // Leftovers of an unregistered project with the same name.
        port_reg.release_project(&args.name);
        let ports = port_core::assign_ports(&args.name, &services, port_reg, base_port)?;
        if !want_docker {
            port_reg.release_project(&args.name);
        }
        let mut entry_ports: Vec<u16> = if want_docker {
            ports.values().copied().collect()
        } else {
            Vec::new()
        };
        entry_ports.sort();
        registry.insert(
            args.name.clone(),
            ProjectEntry {
                path: target_dir.to_string_lossy().into_owned(),
                template: template_name.clone(),
                created: Utc::now(),
                tags: args.tags.clone(),
                docker: want_docker,
                git: want_git,
                git_remote: String::new(),
                ports: entry_ports,
                archived: false,
            },
        );
        std::fs::create_dir(&target_dir)
            .with_context(|| format!("{} konnte nicht angelegt werden", target_dir.display()))?;
        dir_created = true;
        Ok(ports)
    });
    if claimed.is_err() && dir_created {
        let _ = std::fs::remove_dir(&target_dir);
    }
    let ports = claimed?;

    // 4.-7. fill the directory
    if let Err(e) = scaffold(&args, &cfg, &template, &target_dir, &ports) {
        if let Err(undo) = roll_back(&args.name, &target_dir) {
            output::warn(&format!("Aufräumen unvollständig: {undo:#}"));
        }
        return Err(e);
    }

    // 8. optional remote – delegated to `skap add github/gitlab` for now.
    if args.git_remote {
        let private_flag = if args.private { " --private" } else { "" };
        output::warn(&format!(
            "--git-remote: please run `skap add github{private_flag}` or `skap add gitlab{private_flag}` to publish (token-aware)",
        ));
    }

    // 9. open editor if requested
    if args.editor {
        let _ = std::process::Command::new(&cfg.defaults.editor)
            .arg(&target_dir)
            .spawn();
    }

    println!();
    output::info(&format!("Starten mit: skap start {}", args.name));
    Ok(())
}

/// Forget a project whose creation failed half-way. Only called for a
/// directory this process has created itself.
fn roll_back(name: &str, target_dir: &Path) -> Result<()> {
    config::update_state(|registry, port_reg| {
        registry.remove(name);
        port_reg.release_project(name);
        Ok(())
    })?;
    std::fs::remove_dir_all(target_dir)
        .with_context(|| format!("{} konnte nicht entfernt werden", target_dir.display()))
}

/// Render the template and set up license, git and the marker file.
fn scaffold(
    args: &NewArgs,
    cfg: &GlobalConfig,
    template: &Template,
    target_dir: &Path,
    ports: &BTreeMap<String, u16>,
) -> Result<()> {
    let template_name = &template.meta.template.name;
    let license = args.license.as_ref().unwrap_or(&cfg.defaults.license);
    let author = skap_git::detect_author_name();
    let ctx = crate::core::templates::make_context(&args.name, license, &author, ports);
    template
        .render_to(target_dir, &ctx)
        .with_context(|| format!("Template '{template_name}' konnte nicht gerendert werden"))?;

    // Bootstrap a .env from .env.example so docker compose env_file works
    // out of the box. Users can then edit .env without touching the
    // committed example.
    if target_dir.join(".env.example").exists() && !target_dir.join(".env").exists() {
        let _ = copy_project_file(target_dir, ".env.example", ".env");
    }

    output::success(&format!(
        "Projekt \"{}\" erstellt  ({})",
        args.name,
        target_dir.display()
    ));
    output::success(&format!("Template: {template_name}"));

    if !license.eq_ignore_ascii_case("none") {
        write_license(target_dir, license, &author)?;
        output::step(&format!("Lizenzdatei: {license}"));
    }

    if !args.no_git && cfg.defaults.git {
        skap_git::init_with_initial_commit(target_dir, "Initial commit (skap)")?;
        output::success("Git initialisiert (initial commit)");
    }

    let want_docker = !args.no_docker && cfg.defaults.docker;
    if want_docker {
        let summary: Vec<String> = ports.iter().map(|(svc, p)| format!("{svc}:{p}")).collect();
        output::success(&format!(
            "Docker Compose generiert (Ports: {})",
            summary.join(", ")
        ));
    } else {
        // If user opted out, drop the freshly written compose file/Dockerfile
        // for a cleaner project skeleton.
        for f in ["docker-compose.yml", "Dockerfile"] {
            let p = target_dir.join(f);
            if p.exists() {
                let _ = std::fs::remove_file(&p);
            }
        }
        output::step("Docker übersprungen (--no-docker)");
    }
    output::step("Registriert in skap registry");

    // Per-project marker file (.skap.toml). Always written so that other
    // contributors who clone the repo can run `skap doctor` immediately.
    let marker_ports = if want_docker {
        ports.clone()
    } else {
        BTreeMap::new()
    };
    ProjectFile::new(&args.name, template_name, marker_ports)
        .save(target_dir)
        .ok();
    Ok(())
}

fn write_license(target_dir: &Path, name: &str, author: &str) -> Result<()> {
    let year = Utc::now().format("%Y");
    let body = match name.to_ascii_uppercase().as_str() {
        "MIT" => format!(
            "MIT License\n\nCopyright (c) {year} {author}\n\nPermission is hereby granted, free of charge, to any person obtaining a copy\nof this software and associated documentation files (the \"Software\"), to deal\nin the Software without restriction, including without limitation the rights\nto use, copy, modify, merge, publish, distribute, sublicense, and/or sell\ncopies of the Software, and to permit persons to whom the Software is\nfurnished to do so, subject to the following conditions:\n\nThe above copyright notice and this permission notice shall be included in\nall copies or substantial portions of the Software.\n\nTHE SOFTWARE IS PROVIDED \"AS IS\", WITHOUT WARRANTY OF ANY KIND.\n"
        ),
        "APACHE" | "APACHE-2.0" => format!(
            "Apache License 2.0\nCopyright {year} {author}\n\nLicensed under the Apache License, Version 2.0 (the \"License\");\nyou may not use this file except in compliance with the License.\nYou may obtain a copy of the License at\n\n    http://www.apache.org/licenses/LICENSE-2.0\n"
        ),
        "GPL" | "GPL-3.0" => format!(
            "GNU General Public License v3.0\nCopyright (C) {year} {author}\nSee https://www.gnu.org/licenses/gpl-3.0.txt for the full text.\n"
        ),
        other => format!("{other} License\nCopyright (c) {year} {author}\n"),
    };
    write_project_file(target_dir, "LICENSE", &body)?;
    Ok(())
}
