//! End-to-end tests of single commands.

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use common::Sandbox;

const TEMPLATES: [&str; 12] = [
    "docker-only",
    "react",
    "next",
    "vue",
    "svelte",
    "express",
    "fastapi",
    "django",
    "axum",
    "go-api",
    "rust-cli",
    "go-cli",
];

fn files_below(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.file_name().unwrap() == ".git" {
            continue;
        }
        if path.is_dir() {
            files.extend(files_below(&path));
        } else {
            files.push(path);
        }
    }
    files
}

#[test]
fn all_templates_render_clean() {
    let s = Sandbox::new(26100);
    for template in TEMPLATES {
        let name = format!("p-{template}");
        s.skap(&["new", &name, template]).ok();
        for file in files_below(&s.dev().join(&name)) {
            let text = fs::read_to_string(&file).unwrap();
            assert!(file.extension().is_none_or(|e| e != "tera"), "{file:?}");
            for marker in ["project_name", "_port }}", "{%"] {
                assert!(!text.contains(marker), "unrendered {marker} in {file:?}");
            }
            // tsconfig.json may contain comments.
            if file.extension().is_some_and(|e| e == "json") && !file.ends_with("tsconfig.json") {
                serde_json::from_str::<serde_json::Value>(&text)
                    .unwrap_or_else(|e| panic!("{file:?}: {e}"));
            }
            if file.extension().is_some_and(|e| e == "toml") {
                toml::from_str::<toml::Value>(&text).unwrap_or_else(|e| panic!("{file:?}: {e}"));
            }
        }
    }
}

#[test]
fn every_template_file_is_embedded() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let data = fs::read_to_string(root.join("src/core/templates_data.rs")).unwrap();
    for file in files_below(&root.join("templates")) {
        let rel = file.strip_prefix(root).unwrap().to_str().unwrap();
        if !rel.starts_with("templates/_common") {
            assert!(
                data.contains(&format!("../../{rel}\"")),
                "{rel} not embedded"
            );
        }
    }
}

#[test]
fn new_works_without_git_identity() {
    let s = Sandbox::new(26160);
    s.write("home/.gitconfig", "");
    s.skap(&["new", "a"]).ok();
}

#[test]
fn clone_recognises_compose_yml() {
    let s = Sandbox::new(26200);
    let compose = "services:\n  app:\n    image: x\n    ports:\n      - \"26205:80\"\n";
    let url = s.git_repo("c", &[("compose.yml", compose)]);
    s.skap(&["clone", &url]).ok();
    let entry = &s.toml("registry.toml")["projects"]["c"];
    assert_eq!(entry["docker"].as_bool(), Some(true));
    assert_eq!(entry["ports"][0].as_integer(), Some(26205));
}

#[test]
fn clone_only_registers_real_ports() {
    let s = Sandbox::new(26210);
    let compose =
        "services:\n  app:\n    image: x\n    ports:\n      - \"127.0.0.1:26215:80\"\n    \
                   environment:\n      - \"URL=http://db:5432/x\"\n    \
                   extra_hosts:\n      - \"h2:1.2.3.4\"\n";
    let url = s.git_repo("v", &[("docker-compose.yml", compose)]);
    s.skap(&["clone", &url]).ok();
    let ports = s.toml("registry.toml")["projects"]["v"]["ports"].clone();
    assert_eq!(ports.as_array().unwrap(), &[toml::Value::Integer(26215)]);
}

#[test]
fn delete_leaves_similarly_named_project_alone() {
    let s = Sandbox::new(26230);
    s.skap(&["new", "api"]).ok();
    s.skap(&["new", "api-gw"]).ok();
    s.skap(&["delete", "api", "--yes"]).ok();
    assert!(!s.dev().join("api").exists() && s.dev().join("api-gw").exists());
    assert!(s.toml("ports.toml")["ports"].get("api-gw").is_some());
    s.skap(&["delete", "api-gw", "--keep-files"]).ok();
    assert!(s.dev().join("api-gw").exists());
}

#[test]
fn move_into_itself_fails() {
    let s = Sandbox::new(26250);
    s.skap(&["new", "a"]).ok();
    s.skap(&["move", "a", "a/inner"]).fails();
    assert!(!s.dev().join("a/inner").exists());
}

#[test]
fn rename_updates_everything() {
    let s = Sandbox::new(26260);
    s.skap(&["new", "a", "react"]).ok();
    s.docker_up();
    s.skap(&["rename", "a", "b"]).ok();
    let compose = s.read("dev/b/docker-compose.yml");
    assert!(compose.contains("container_name: b-frontend") && compose.contains("b-backend"));
    assert!(s.read("dev/b/.skap.toml").contains("name = \"b\""));
    let ports = s.toml("ports.toml");
    assert!(ports["ports"].get("a").is_none() && ports["ports"].get("b").is_some());
    let log = s.docker_log();
    assert!(
        log.contains("a|compose down") && log.contains("b|compose up -d"),
        "{log}"
    );
}

#[test]
fn nested_project_resolves_to_innermost() {
    let s = Sandbox::new(26270);
    s.skap(&["new", "a"]).ok();
    s.skap_in(&s.dev().join("a"), &["new", "z"]).ok();
    let out = s.skap_in(&s.dev().join("a/z"), &["open", "--print-path"]);
    assert!(out.ok().out.trim().ends_with("/a/z"));
}

#[test]
fn config_set_hides_token_and_keeps_file_private() {
    use std::os::unix::fs::PermissionsExt;
    let s = Sandbox::new(26310);
    let mode = |path: PathBuf| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(s.cfg("")), 0o700);
    assert_eq!(mode(s.cfg("config.toml")), 0o600);
    // Files written by older versions are world-readable.
    fs::set_permissions(s.cfg("config.toml"), fs::Permissions::from_mode(0o644)).unwrap();
    let out = s
        .skap(&["config", "set", "github_token", "dummy-not-a-secret"])
        .ok();
    assert!(!out.out.contains("dummy-not"), "{}", out.out);
    assert_eq!(mode(s.cfg("config.toml")), 0o600);
}

#[test]
fn run_on_host_forwards_exit_code() {
    let s = Sandbox::new(26350);
    s.skap(&["new", "a"]).ok();
    assert_eq!(s.skap(&["run", "a", "sh", "-c", "exit 7"]).code, 7);
}

#[test]
fn projects_with_missing_directory_can_be_removed() {
    let s = Sandbox::new(26440);
    s.skap(&["new", "a"]).ok();
    fs::remove_dir_all(s.dev().join("a")).unwrap();
    assert!(s.skap(&["doctor"]).ok().out.contains("path missing"));
    s.skap(&["archive", "a"]).ok();
    s.skap(&["delete", "a", "--yes"]).ok();
}

/// A project without compose file inside a project that has one: docker would
/// pick up the outer file and e.g. delete the outer project's volumes.
#[test]
fn docker_commands_never_hit_a_parent_project() {
    let s = Sandbox::new(26460);
    s.skap(&["new", "outer"]).ok();
    s.skap_in(&s.dev().join("outer"), &["new", "inner", "rust-cli"])
        .ok();
    let err = s.skap(&["clean", "inner", "--all"]).fails().err;
    assert!(err.contains("keine Compose-Datei"), "{err}");
    s.skap(&["logs", "inner"]).fails();
    s.skap(&["list"]).ok();
    assert!(!s.docker_log().contains("inner|"), "{}", s.docker_log());
}

/// A cloned repository must not make skap write outside of it.
#[test]
fn symlinks_in_a_repo_are_not_written_through() {
    let s = Sandbox::new(26470);
    s.write("home/.profile", "original\n");
    s.write("src/evil/.env.example", "INJECTED=1\n");
    s.write("src/evil/Cargo.toml", "");
    let evil = s.root.join("src/evil");
    for link in [".env", ".clippy.toml", "docker-compose.yml.tmp"] {
        std::os::unix::fs::symlink("../../home/.profile", evil.join(link)).unwrap();
    }
    std::os::unix::fs::symlink("../../home", evil.join(".github")).unwrap();
    let url = s.git_repo("evil", &[]);
    s.skap(&["clone", &url]).ok();

    for cmd in [["fix", "env"], ["add", "lint"], ["add", "ci"]] {
        let err = s.skap(&[cmd[0], cmd[1], "evil"]).fails().err;
        assert!(err.contains("Symlink"), "{cmd:?}: {err}");
    }
    s.skap(&["add", "docker", "evil"]).ok();

    assert_eq!(s.read("home/.profile"), "original\n");
    assert!(!s.root.join("home/workflows").exists());
}

#[test]
fn closed_output_pipe_is_no_error() {
    let s = Sandbox::new(26480);
    let run = |args: &[&str]| {
        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        let mut cmd = s.cmd_in(common::SKAP, &s.dev(), args);
        cmd.stdout(writer).output().unwrap()
    };
    for args in [&["new", "a"][..], &["list"], &["doctor"], &["--help"]] {
        let out = run(args);
        assert!(out.status.success(), "{args:?}: {out:?}");
    }
    assert!(s.dev().join("a/.skap.toml").exists());
}

#[test]
fn ascii_mode_prints_no_symbols() {
    let s = Sandbox::new(26490);
    s.skap(&["new", "a", "--no-git"]).ok();
    for args in [
        &["list"][..],
        &["status", "a"],
        &["ports", "list"],
        &["tag", "list"],
        &["doctor"],
        &["rename", "a", "b"],
    ] {
        let out = s.skap(args).ok();
        let symbol = |c: char| "✓✗⚠·→─•🟢⚪🔴".contains(c);
        assert!(!out.out.contains(symbol), "{args:?}: {}", out.out);
        assert!(!out.err.contains(symbol), "{args:?}: {}", out.err);
    }
}
