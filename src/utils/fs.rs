//! Filesystem helpers used across skap.
//!
//! Two kinds of writes with different trust levels:
//!  * skap's own config files ([`write_atomic`], [`write_atomic_private`])
//!    follow symlinks, so dotfile managers keep working.
//!  * files inside a project ([`write_project_file`], [`copy_project_file`])
//!    never do: the project may be a cloned, untrusted repository in which
//!    e.g. `.env` links to a file outside of it.

use std::fs::{File, OpenOptions, Permissions};
use std::io::{ErrorKind, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};

/// Replace a config file atomically. Follows symlinks (the link's target is
/// replaced, not the link) and keeps the permissions of an existing file.
pub fn write_atomic(path: &Path, contents: &str) -> Result<()> {
    replace_file(&follow_links(path), contents.as_bytes(), None)
}

/// Like [`write_atomic`], but the result is always readable by the owner
/// only – even for a pre-existing file with wider permissions.
pub fn write_atomic_private(path: &Path, contents: &str) -> Result<()> {
    replace_file(&follow_links(path), contents.as_bytes(), Some(0o600))
}

/// Create `path` with `contents` unless something already exists there.
/// Losing that race against another process is not an error.
pub fn create_if_missing(path: &Path, contents: &str, mode: u32) -> Result<()> {
    let created = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(path);
    match created {
        Ok(mut f) => f
            .write_all(contents.as_bytes())
            .with_context(|| format!("failed to write {}", path.display())),
        Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(e).with_context(|| format!("failed to create {}", path.display())),
    }
}

/// Write `root/rel` atomically, creating missing parent directories.
/// Refuses to go through a symlink anywhere below `root`.
pub fn write_project_file(root: &Path, rel: &str, contents: &str) -> Result<()> {
    replace_file(&project_path(root, rel)?, contents.as_bytes(), None)
}

/// Copy `root/from_rel` to `root/to_rel`; same symlink rules as
/// [`write_project_file`], for the source as well.
pub fn copy_project_file(root: &Path, from_rel: &str, to_rel: &str) -> Result<()> {
    let from = project_path(root, from_rel)?;
    let contents = std::fs::read(&from)
        .with_context(|| format!("{} konnte nicht gelesen werden", from.display()))?;
    replace_file(&project_path(root, to_rel)?, &contents, None)
}

/// `root/rel`, provided that neither it nor any directory between it and
/// `root` is a symlink. `root` itself may be one – the user chose it.
pub fn project_path(root: &Path, rel: &str) -> Result<PathBuf> {
    let mut path = root.to_path_buf();
    for part in Path::new(rel).components() {
        let Component::Normal(part) = part else {
            bail!("ungültiger Pfad im Projekt: {rel}");
        };
        path.push(part);
        if path.is_symlink() {
            bail!(
                "{} ist ein Symlink – aus Sicherheitsgründen schreibt skap in Projekten nicht durch Symlinks",
                path.display()
            );
        }
    }
    Ok(path)
}

/// Resolve a chain of symlinks at `path` itself, including dangling ones
/// (which `canonicalize` would reject).
fn follow_links(path: &Path) -> PathBuf {
    let mut path = path.to_path_buf();
    for _ in 0..40 {
        let Ok(target) = std::fs::read_link(&path) else {
            break;
        };
        path = path.parent().unwrap_or(Path::new("")).join(target);
    }
    path
}

/// Write to a temp file next to `path`, then rename it over `path`.
fn replace_file(path: &Path, contents: &[u8], mode: Option<u32>) -> Result<()> {
    let parent = path.parent().unwrap_or(Path::new(""));
    std::fs::create_dir_all(parent)
        .with_context(|| format!("failed to create directory {}", parent.display()))?;
    let mode = mode.or_else(|| {
        let meta = std::fs::metadata(path).ok()?;
        Some(meta.permissions().mode() & 0o7777)
    });

    let (tmp, mut file) = create_temp(path, mode)?;
    let written = (|| {
        // Before the contents: the umask may have widened or narrowed `mode`.
        if let Some(mode) = mode {
            file.set_permissions(Permissions::from_mode(mode))?;
        }
        file.write_all(contents)?;
        file.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written.with_context(|| format!("failed to write {}", path.display()))
}

/// Create a fresh temp file in the directory of `path`. `create_new` never
/// follows a link or reuses a file planted under the same name.
fn create_temp(path: &Path, mode: Option<u32>) -> Result<(PathBuf, File)> {
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let name = path
        .file_name()
        .with_context(|| format!("not a file path: {}", path.display()))?
        .to_string_lossy();
    loop {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let tmp = path.with_file_name(format!(
            ".{name}.{}-{}-{nanos:x}.tmp",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let opened = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode.map_or(0o666, |m| m & 0o700 | 0o200))
            .open(&tmp);
        match opened {
            Ok(file) => return Ok((tmp, file)),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e).with_context(|| format!("failed to create {}", tmp.display())),
        }
    }
}

/// Move a directory tree from `from` to `to`. Tries a plain rename first
/// (fast, atomic); if that fails because the two paths live on different
/// filesystems/mounts (`EXDEV`), falls back to a recursive copy followed
/// by removing the source.
pub fn move_dir(from: &Path, to: &Path) -> Result<()> {
    match std::fs::rename(from, to) {
        Ok(()) => Ok(()),
        Err(e) if e.raw_os_error() == Some(libc_exdev()) => {
            copy_dir_recursive(from, to).with_context(|| {
                format!("failed to copy {} -> {}", from.display(), to.display())
            })?;
            std::fs::remove_dir_all(from).with_context(|| {
                format!(
                    "copied to {} but failed to remove {}",
                    to.display(),
                    from.display()
                )
            })?;
            Ok(())
        }
        Err(e) => {
            Err(e).with_context(|| format!("failed to move {} -> {}", from.display(), to.display()))
        }
    }
}

/// `EXDEV` ("Invalid cross-device link"). Hardcoded instead of pulling in
/// the `libc` crate for a single errno constant; this value is stable
/// across all Linux/macOS/BSD targets skap ships for.
fn libc_exdev() -> i32 {
    18
}

fn copy_dir_recursive(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let src = entry.path();
        let dst = to.join(entry.file_name());
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            copy_dir_recursive(&src, &dst)?;
        } else if file_type.is_symlink() {
            let target = std::fs::read_link(&src)?;
            std::os::unix::fs::symlink(&target, &dst)?;
        } else {
            std::fs::copy(&src, &dst)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch_dir(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("skap-fs-test-{}-{}", std::process::id(), name));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn write_atomic_creates_and_overwrites() {
        let dir = scratch_dir("write-atomic");
        let file = dir.join("nested").join("config.toml");
        write_atomic(&file, "a = 1\n").unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "a = 1\n");
        write_atomic(&file, "a = 2\n").unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "a = 2\n");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn move_dir_same_filesystem_preserves_contents() {
        let base = scratch_dir("move-same-fs");
        let from = base.join("from");
        let to = base.join("to");
        std::fs::create_dir_all(from.join("sub")).unwrap();
        std::fs::write(from.join("a.txt"), "hello").unwrap();
        std::fs::write(from.join("sub").join("b.txt"), "world").unwrap();

        move_dir(&from, &to).unwrap();

        assert!(!from.exists());
        assert_eq!(std::fs::read_to_string(to.join("a.txt")).unwrap(), "hello");
        assert_eq!(
            std::fs::read_to_string(to.join("sub").join("b.txt")).unwrap(),
            "world"
        );
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn copy_dir_recursive_preserves_nested_structure() {
        let base = scratch_dir("copy-recursive");
        let from = base.join("from");
        let to = base.join("to");
        std::fs::create_dir_all(from.join("a").join("b")).unwrap();
        std::fs::write(from.join("a").join("b").join("f.txt"), "data").unwrap();

        copy_dir_recursive(&from, &to).unwrap();

        assert_eq!(
            std::fs::read_to_string(to.join("a").join("b").join("f.txt")).unwrap(),
            "data"
        );
        // Source is untouched by a plain copy.
        assert!(from.join("a").join("b").join("f.txt").exists());
        std::fs::remove_dir_all(&base).ok();
    }

    fn mode(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    fn file_names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn write_atomic_follows_symlink_and_keeps_mode() {
        let dir = scratch_dir("write-link");
        std::fs::create_dir(dir.join("dotfiles")).unwrap();
        let real = dir.join("dotfiles/config.toml");
        std::fs::write(&real, "old").unwrap();
        std::fs::set_permissions(&real, Permissions::from_mode(0o640)).unwrap();
        let link = dir.join("config.toml");
        std::os::unix::fs::symlink("dotfiles/config.toml", &link).unwrap();

        write_atomic(&link, "new").unwrap();

        assert!(link.is_symlink());
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "new");
        assert_eq!(mode(&real), 0o640);
        assert_eq!(file_names(&dir.join("dotfiles")), ["config.toml"]);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn write_atomic_private_tightens_existing_mode() {
        let dir = scratch_dir("write-private");
        let file = dir.join("config.toml");
        write_atomic_private(&file, "a").unwrap();
        assert_eq!(mode(&file), 0o600);
        std::fs::set_permissions(&file, Permissions::from_mode(0o644)).unwrap();
        write_atomic_private(&file, "b").unwrap();
        assert_eq!(mode(&file), 0o600);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn failed_write_leaves_no_temp_file() {
        let dir = scratch_dir("write-fail");
        std::fs::create_dir(dir.join("target")).unwrap();
        std::fs::write(dir.join("target/x"), "").unwrap();
        // Renaming a file over a directory fails.
        assert!(write_atomic(&dir.join("target"), "a").is_err());
        assert_eq!(file_names(&dir), ["target"]);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn concurrent_writers_never_collide() {
        let dir = scratch_dir("write-parallel");
        let file = dir.join("f");
        std::thread::scope(|s| {
            for i in 0..8 {
                let file = &file;
                s.spawn(move || {
                    for _ in 0..20 {
                        write_atomic(file, &i.to_string().repeat(1000)).unwrap();
                    }
                });
            }
        });
        let text = std::fs::read_to_string(&file).unwrap();
        assert_eq!(text.len(), 1000);
        assert!(text.bytes().all(|b| b == text.as_bytes()[0]));
        assert_eq!(file_names(&dir), ["f"]);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn project_writes_refuse_symlinks() {
        let dir = scratch_dir("project-links");
        let root = dir.join("repo");
        std::fs::create_dir(&root).unwrap();
        let victim = dir.join("authorized_keys");
        std::fs::write(&victim, "secret").unwrap();
        std::os::unix::fs::symlink("../authorized_keys", root.join(".env")).unwrap();
        std::os::unix::fs::symlink("..", root.join("sub")).unwrap();
        std::fs::write(root.join("plain"), "x").unwrap();

        // Target, intermediate directory, copy target and copy source.
        assert!(write_project_file(&root, ".env", "evil").is_err());
        assert!(write_project_file(&root, "sub/authorized_keys", "evil").is_err());
        assert!(copy_project_file(&root, "plain", ".env").is_err());
        assert!(copy_project_file(&root, ".env", "copy").is_err());
        assert!(write_project_file(&root, "../authorized_keys", "evil").is_err());

        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "secret");
        assert!(!root.join("copy").exists());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn project_write_ignores_planted_temp_link() {
        let dir = scratch_dir("project-tmp-link");
        let root = dir.join("repo");
        std::fs::create_dir(&root).unwrap();
        let victim = dir.join("profile");
        std::fs::write(&victim, "secret").unwrap();
        for name in ["docker-compose.yml.tmp", "docker-compose.tmp"] {
            std::os::unix::fs::symlink(&victim, root.join(name)).unwrap();
        }
        write_project_file(&root, "docker-compose.yml", "services: {}\n").unwrap();
        write_project_file(&root, ".github/workflows/ci.yml", "x").unwrap();
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "secret");
        assert!(root.join(".github/workflows/ci.yml").exists());
        std::fs::remove_dir_all(&dir).ok();
    }
}
