//! Docker / `docker compose` integration.
//!
//! We shell out to the `docker` CLI rather than talking to the daemon
//! directly. This keeps the binary small, avoids permission issues with
//! `/var/run/docker.sock`, and matches what users expect when reading
//! skap's output.

use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};

use anyhow::{bail, Context, Result};
use serde_json::Value;

/// Container status as reported by `docker compose ps`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// At least one service is running.
    Up,
    /// Services exist but none are running.
    Down,
    /// `docker compose ps` returned an error.
    Error,
    /// No compose file in the project (or docker not installed).
    Unknown,
}

/// Returns true if the `docker` binary is on PATH.
pub fn is_installed() -> bool {
    which::which("docker").is_ok()
}

/// The project's compose file, in docker's own order of precedence.
pub fn compose_file(project_dir: &Path) -> Option<PathBuf> {
    [
        "compose.yaml",
        "compose.yml",
        "docker-compose.yml",
        "docker-compose.yaml",
    ]
    .iter()
    .map(|f| project_dir.join(f))
    .find(|f| f.is_file())
}

/// True iff the project directory has a docker compose configuration.
pub fn has_compose(project_dir: &Path) -> bool {
    compose_file(project_dir).is_some()
}

/// `docker compose` command for `project_dir`.
///
/// Refuses to run without a compose file in that very directory: docker
/// would silently use the one of a parent directory instead, and e.g.
/// `down -v` would then hit an unrelated project. (Passing the file via
/// `-f` is no alternative, that disables `*.override.yml` files.)
fn compose_command(project_dir: &Path) -> Result<Command> {
    if !project_dir.is_dir() {
        bail!("Projektordner fehlt: {}", project_dir.display());
    }
    if !has_compose(project_dir) {
        bail!(
            "keine Compose-Datei in {} (anlegen mit: skap add docker)",
            project_dir.display()
        );
    }
    let mut cmd = Command::new("docker");
    cmd.arg("compose").current_dir(project_dir);
    Ok(cmd)
}

/// Probe the compose stack status.
pub fn status(project_dir: &Path) -> Status {
    let Ok(mut cmd) = compose_command(project_dir) else {
        return Status::Unknown;
    };
    if !is_installed() {
        return Status::Unknown;
    }
    match cmd
        .args(["ps", "--format", "json"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    {
        Ok(out) if out.status.success() => parse_status(&String::from_utf8_lossy(&out.stdout)),
        _ => Status::Error,
    }
}

/// Status of many projects, in the order of `dirs`. Each probe spawns
/// `docker`, which takes a noticeable moment – so run some in parallel.
pub fn statuses(dirs: &[PathBuf]) -> Vec<Status> {
    const WORKERS: usize = 8;
    let chunk_size = dirs.len().div_ceil(WORKERS).max(1);
    std::thread::scope(|scope| {
        let workers: Vec<_> = dirs
            .chunks(chunk_size)
            .map(|chunk| scope.spawn(|| chunk.iter().map(|d| status(d)).collect::<Vec<_>>()))
            .collect();
        workers
            .into_iter()
            .flat_map(|w| w.join().expect("status probe panicked"))
            .collect()
    })
}

/// Interpret `docker compose ps --format json`: one object per line, or a
/// single array in compose < 2.21.
fn parse_status(json: &str) -> Status {
    let docs: Result<Vec<Value>, _> = serde_json::Deserializer::from_str(json)
        .into_iter()
        .collect();
    let Ok(docs) = docs else {
        return Status::Error;
    };
    let running = docs
        .iter()
        .flat_map(|doc| {
            doc.as_array()
                .map_or(std::slice::from_ref(doc), Vec::as_slice)
        })
        .any(|container| container["State"] == "running");
    if running {
        Status::Up
    } else {
        Status::Down
    }
}

/// Run `docker compose <args>` inside `project_dir` and inherit stdio so
/// the user sees compose's progress directly. Fails unless compose succeeds.
pub fn compose(project_dir: &Path, args: &[&str]) -> Result<()> {
    if !compose_status(project_dir, args)?.success() {
        bail!("docker compose {} fehlgeschlagen", args.join(" "));
    }
    Ok(())
}

/// Like [`compose`], but leaves judging the exit status to the caller.
pub fn compose_status(project_dir: &Path, args: &[&str]) -> Result<ExitStatus> {
    compose_command(project_dir)?
        .args(args)
        .status()
        .context("`docker` konnte nicht gestartet werden. Ist Docker installiert?")
}

/// List the service names declared in the compose file.
pub fn services(project_dir: &Path) -> Result<Vec<String>> {
    let out = compose_command(project_dir)?
        .args(["config", "--services"])
        .output()
        .with_context(|| "failed to invoke `docker compose config`")?;
    if !out.status.success() {
        bail!(
            "docker compose config --services failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_both_ps_formats() {
        let up = r#"{"Name":"a","State":"running"}"#;
        let exited = r#"{"Name":"b", "Labels":"x=\"State\":\"running\"", "State":"exited"}"#;
        assert_eq!(parse_status(""), Status::Down);
        assert_eq!(parse_status("[]"), Status::Down);
        assert_eq!(parse_status(exited), Status::Down);
        assert_eq!(parse_status(&format!("{exited}\n{up}\n")), Status::Up);
        assert_eq!(parse_status(&format!("[{exited}, {up}]")), Status::Up);
        assert_eq!(parse_status("WARN: nope"), Status::Error);
    }

    #[test]
    fn compose_file_follows_docker_precedence_and_guards_parent() {
        let root = std::env::temp_dir().join(format!("skap-docker-{}", std::process::id()));
        let child = root.join("child");
        std::fs::create_dir_all(&child).unwrap();
        for f in [
            "docker-compose.yaml",
            "docker-compose.yml",
            "compose.yml",
            "compose.yaml",
        ] {
            std::fs::write(root.join(f), "services: {}\n").unwrap();
            assert_eq!(compose_file(&root), Some(root.join(f)));
        }
        // Must fail before docker is even started.
        let err = |dir: &Path| compose(dir, &["down"]).unwrap_err().to_string();
        assert!(err(&child).contains("keine Compose-Datei"));
        assert!(services(&child).is_err());
        assert_eq!(status(&child), Status::Unknown);
        assert!(err(&root.join("gone")).contains("Projektordner fehlt"));
        std::fs::remove_dir_all(&root).ok();
    }
}
