//! End-to-end tests of skap's own files: registry.toml, ports.toml, config.toml.

mod common;

use std::collections::BTreeSet;
use std::fs;
use std::process::Stdio;

use common::{Sandbox, SKAP};

/// `(number of reservations, distinct ports)` in ports.toml.
fn reserved(s: &Sandbox) -> (usize, usize) {
    let file = s.toml("ports.toml");
    let ports: Vec<i64> = file["ports"]
        .as_table()
        .unwrap()
        .values()
        .flat_map(|services| services.as_table().unwrap().values())
        .map(|p| p.as_integer().unwrap())
        .collect();
    (ports.len(), ports.iter().collect::<BTreeSet<_>>().len())
}

fn project_count(s: &Sandbox) -> usize {
    let file = s.toml("registry.toml");
    file["projects"].as_table().unwrap().len()
}

#[test]
fn parallel_new_loses_nothing() {
    let s = Sandbox::new(27000);
    let children: Vec<_> = (0..10)
        .map(|i| {
            s.cmd_in(SKAP, &s.dev(), &["new", &format!("p{i}")])
                .stdout(Stdio::null())
                .spawn()
                .unwrap()
        })
        .collect();
    for mut child in children {
        assert!(child.wait().unwrap().success());
    }
    assert_eq!(project_count(&s), 10);
    assert_eq!(reserved(&s), (10, 10));
}

#[test]
fn parallel_new_with_the_same_name_has_one_winner() {
    let s = Sandbox::new(27020);
    let children: Vec<_> = (0..5)
        .map(|_| {
            s.cmd_in(SKAP, &s.dev(), &["new", "same"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap()
        })
        .collect();
    let winners = children
        .into_iter()
        .filter_map(|mut child| child.wait().unwrap().success().then_some(()))
        .count();
    assert_eq!(winners, 1);
    assert!(s.dev().join("same/docker-compose.yml").exists());
}

#[test]
fn services_get_distinct_ports_across_projects() {
    let s = Sandbox::new(27040);
    s.skap(&["new", "a", "react"]).ok();
    s.skap(&["new", "b", "react"]).ok();
    assert_eq!(reserved(&s), (4, 4));
}

#[test]
fn failed_new_leaves_nothing_behind() {
    let s = Sandbox::new(27060);
    // libgit2 refuses to start with a broken config, after rendering.
    s.write("home/.gitconfig", "[broken\n");
    s.skap(&["new", "a"]).fails();
    assert!(!s.dev().join("a").exists());
    assert_eq!((project_count(&s), reserved(&s)), (0, (0, 0)));

    s.write("home/.gitconfig", "");
    s.skap(&["new", "a"]).ok();
}

#[test]
fn new_keeps_foreign_directory_and_reports_port_exhaustion() {
    let s = Sandbox::new(27070);
    s.write("dev/mine/file", "x");
    s.skap(&["new", "mine"]).fails();
    assert_eq!(s.read("dev/mine/file"), "x");

    let err = s
        .skap(&["new", "a", "react", "--port", "65535"])
        .fails()
        .err;
    assert!(err.contains("kein freier Port"), "{err}");
    assert!(!s.dev().join("a").exists());
}

#[test]
fn corrupt_registry_is_reported_and_untouched() {
    let s = Sandbox::new(27080);
    fs::write(s.cfg("registry.toml"), "[projects\n").unwrap();
    s.skap(&["new", "a"]).fails();
    let raw = fs::read_to_string(s.cfg("registry.toml")).unwrap();
    assert_eq!(raw, "[projects\n");
    assert!(!s.dev().join("a").exists());
}

#[test]
fn flat_ports_file_is_migrated() {
    let s = Sandbox::new(27090);
    s.skap(&["new", "my-app", "rust-cli"]).ok();
    let flat = "[ports]\nmy-app-frontend = 27090\nmy-app-backend  = 27091\n";
    fs::write(s.cfg("ports.toml"), flat).unwrap();
    s.skap(&["new", "b"]).ok();
    let ports = &s.toml("ports.toml")["ports"];
    assert_eq!(ports["my-app"]["frontend"].as_integer(), Some(27090));
    assert!(ports["b"]["app"].as_integer().unwrap() > 27091);
    s.skap(&["delete", "my-app", "--yes"]).ok();
    assert!(s.toml("ports.toml")["ports"].get("my-app").is_none());
}

#[test]
fn partial_config_uses_defaults() {
    let s = Sandbox::new(27100);
    fs::write(s.cfg("config.toml"), "[defaults]\neditor = \"vim\"\n").unwrap();
    let get = |key: &str| s.skap(&["config", "get", key]).ok().out.trim().to_string();
    assert_eq!(get("editor"), "vim");
    assert_eq!(get("license"), "MIT");
    assert_eq!(get("base_port"), "3000");
}
