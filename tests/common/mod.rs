//! Sandbox that drives the real `skap` binary with a private HOME, config
//! directory and a fake `docker`. Nothing here needs network or Docker.

// Every test binary compiles its own copy and uses only parts of it.
#![allow(dead_code)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

pub const SKAP: &str = env!("CARGO_BIN_EXE_skap");

/// Logs every call as `<cwd basename>|<args>`. Containers are "running" as
/// soon as [`Sandbox::docker_up`] was called; calls whose arguments contain
/// `$FAKE_DOCKER_FAIL` fail.
const FAKE_DOCKER: &str = r#"#!/bin/sh
echo "$(basename "$PWD")|$*" >> "$FAKE_DOCKER_DIR/log"
if [ "$1 $2" = "compose ps" ]; then
  [ -f "$FAKE_DOCKER_DIR/up" ] && echo '{"Name":"x","Service":"app","State":"running"}'
  exit 0
fi
if [ "$1 $2 $3" = "compose config --services" ]; then echo "${FAKE_SERVICES:-app}"; exit 0; fi
if [ -n "$FAKE_DOCKER_FAIL" ]; then case "$*" in *"$FAKE_DOCKER_FAIL"*) exit 1;; esac; fi
exit 0
"#;

pub struct Sandbox {
    pub root: PathBuf,
}

pub struct Out {
    pub code: i32,
    pub out: String,
    pub err: String,
}

impl Out {
    fn new(o: Output) -> Self {
        Self {
            code: o.status.code().unwrap_or(-1),
            out: String::from_utf8_lossy(&o.stdout).into(),
            err: String::from_utf8_lossy(&o.stderr).into(),
        }
    }

    pub fn ok(self) -> Self {
        assert_eq!(self.code, 0, "stdout:\n{}\nstderr:\n{}", self.out, self.err);
        self
    }

    pub fn fails(self) -> Self {
        assert_ne!(self.code, 0, "expected failure, stdout:\n{}", self.out);
        assert!(!self.err.contains("panicked"), "{}", self.err);
        self
    }
}

impl Sandbox {
    /// Tests run in parallel and probe real ports, so give each its own
    /// `base_port`, at least 10 apart.
    pub fn new(base_port: u16) -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let root = std::env::temp_dir().join(format!(
            "skap-it-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&root);
        for d in ["home", "dev", "bin", "docker"] {
            fs::create_dir_all(root.join(d)).unwrap();
        }
        // macOS: /var -> /private/var
        let root = fs::canonicalize(root).unwrap();
        let s = Self { root };
        s.fake_bin("docker", FAKE_DOCKER);
        s.write(
            "home/.gitconfig",
            "[user]\nname = T\nemail = t@example.invalid\n",
        );
        s.skap(&["config", "set", "base_port", &base_port.to_string()])
            .ok();
        s
    }

    /// Put an executable script named `name` in front of the PATH.
    pub fn fake_bin(&self, name: &str, body: &str) {
        let path = self.root.join("bin").join(name);
        fs::write(&path, body).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// Default working directory for [`skap`](Self::skap).
    pub fn dev(&self) -> PathBuf {
        self.root.join("dev")
    }

    pub fn cmd_in(&self, bin: &str, dir: &Path, args: &[&str]) -> Command {
        let mut cmd = Command::new(bin);
        let path = format!(
            "{}:{}",
            self.root.join("bin").display(),
            std::env::var("PATH").unwrap()
        );
        cmd.args(args)
            .current_dir(dir)
            .stdin(Stdio::null())
            .env("HOME", self.root.join("home"))
            .env("XDG_CONFIG_HOME", self.root.join("home/.config"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("PATH", path)
            .env("FAKE_DOCKER_DIR", self.root.join("docker"))
            .env("NO_COLOR", "1")
            .env("CI", "1");
        cmd
    }

    pub fn skap_in(&self, dir: &Path, args: &[&str]) -> Out {
        Out::new(self.cmd_in(SKAP, dir, args).output().unwrap())
    }

    pub fn skap(&self, args: &[&str]) -> Out {
        self.skap_in(&self.dev(), args)
    }

    pub fn sh(&self, dir: &Path, script: &str) -> Out {
        Out::new(self.cmd_in("sh", dir, &["-c", script]).output().unwrap())
    }

    /// Path of a file in skap's config directory.
    pub fn cfg(&self, file: &str) -> PathBuf {
        self.root.join("home/.config/skap").join(file)
    }

    pub fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.root.join(rel)).unwrap()
    }

    pub fn write(&self, rel: &str, contents: &str) {
        let path = self.root.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    /// Parse one of skap's config files.
    pub fn toml(&self, file: &str) -> toml::Value {
        toml::from_str(&fs::read_to_string(self.cfg(file)).unwrap()).unwrap()
    }

    /// Create a git repo with `files` outside of `dev`; returns its path,
    /// usable as clone URL.
    pub fn git_repo(&self, name: &str, files: &[(&str, &str)]) -> String {
        for (file, contents) in files {
            self.write(&format!("src/{name}/{file}"), contents);
        }
        let dir = self.root.join("src").join(name);
        self.sh(&dir, "git init -q && git add -A && git commit -qm x")
            .ok();
        dir.to_string_lossy().into_owned()
    }

    pub fn docker_up(&self) {
        self.write("docker/up", "");
    }

    pub fn docker_log(&self) -> String {
        fs::read_to_string(self.root.join("docker/log")).unwrap_or_default()
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        // Keep the evidence of a failed test.
        if !std::thread::panicking() {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
}
