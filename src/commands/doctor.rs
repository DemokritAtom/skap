//! `skap doctor` – system & project diagnosis.

use std::collections::HashMap;
use std::process::Command;

use anyhow::Result;
use colored::Colorize;

use crate::commands::common::docker_statuses;
use crate::config::ports::PortRegistry;
use crate::config::registry::Registry;
use crate::core::docker;
use crate::utils::output;

pub async fn run() -> Result<()> {
    section("SYSTEM");
    let tools = [
        ("Docker", "docker", &["--version"][..]),
        ("Git", "git", &["--version"]),
        ("Node", "node", &["--version"]),
        ("Python", "python3", &["--version"]),
        ("Go", "go", &["version"]),
        ("Rust", "rustc", &["--version"]),
    ];
    for (label, bin, args) in tools.iter() {
        match Command::new(bin).args(*args).output() {
            Ok(out) if out.status.success() => {
                let v = String::from_utf8_lossy(&out.stdout)
                    .lines()
                    .next()
                    .unwrap_or("")
                    .to_string();
                println!(
                    "  {}  {:<10} {}",
                    output::check().green(),
                    label,
                    v.dimmed()
                );
            }
            _ => println!("  {}  {:<10} not installed", output::cross().red(), label),
        }
    }

    let registry = Registry::load()?;
    let port_reg = PortRegistry::load()?;
    let mut recommendations: Vec<String> = Vec::new();

    println!();
    section("PROJEKTE");
    if registry.projects.is_empty() {
        println!("  {}", "(none)".dimmed());
    }
    let statuses = docker_statuses(registry.projects.values());
    for ((name, e), status) in registry.projects.iter().zip(statuses) {
        let path = std::path::Path::new(&e.path);
        if !path.exists() {
            println!(
                "  {}  {:<15} path missing ({})",
                output::cross().red(),
                name,
                e.path
            );
            recommendations.push(format!("skap archive {name}  (path missing)"));
            continue;
        }
        if e.docker {
            match status {
                docker::Status::Up => {
                    println!("  {}  {:<15} alles ok", output::check().green(), name)
                }
                docker::Status::Down => {
                    println!("  {}  {:<15} stopped", output::dot().dimmed(), name)
                }
                docker::Status::Error => {
                    println!(
                        "  {}  {:<15} compose error",
                        output::caution().yellow(),
                        name
                    );
                    recommendations.push(format!("skap fix docker {name}"));
                }
                docker::Status::Unknown => {
                    println!("  {}  {:<15} no docker", output::dot().dimmed(), name)
                }
            }
        } else {
            println!("  {}  {:<15} (no docker)", output::dot().dimmed(), name);
        }
    }

    // Port conflicts: find any reserved port that is also bound by another
    // process not started by skap's compose stacks.
    println!();
    section("PORT-KONFLIKTE");
    let mut by_port: HashMap<u16, Vec<String>> = HashMap::new();
    for (key, port) in port_reg.entries() {
        by_port.entry(port).or_default().push(key);
    }
    let mut had_conflict = false;
    for (port, owners) in &by_port {
        if owners.len() > 1 {
            had_conflict = true;
            println!(
                "  {}  Port {}  shared by: {}",
                output::caution().yellow(),
                port,
                owners.join(", ")
            );
        }
    }
    if !had_conflict {
        println!("  {}", "keine".dimmed());
    }

    if !recommendations.is_empty() {
        println!();
        section("EMPFEHLUNGEN");
        for r in &recommendations {
            println!("  {} {r}", output::arrow());
        }
    }
    Ok(())
}

fn section(title: &str) {
    println!("{}", title.bold());
}
