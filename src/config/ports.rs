//! Port registry (`~/.config/skap/ports.toml`).
//!
//! Tracks which ports skap has handed out so that subsequent
//! projects/services don't accidentally collide with each other.
//!
//! Ports are stored per project (`project -> service -> port`) rather
//! than as a single flat `"<project>-<service>"` string key. A flat key
//! is ambiguous under prefix matching: deleting/renaming project "api"
//! would also match reservations belonging to an unrelated project
//! named "api-gateway". Keying by the exact project name removes that
//! ambiguity entirely. Files still using flat keys are migrated on load.

use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use super::registry::Registry;
use crate::utils::fs::write_atomic;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PortRegistry {
    #[serde(default)]
    pub ports: BTreeMap<String, BTreeMap<String, u16>>,
}

/// On-disk shape: nested tables, or the flat `"<project>-<service>" = port`
/// keys of early versions (possibly mixed).
#[derive(Deserialize)]
struct PortsFile {
    #[serde(default)]
    ports: BTreeMap<String, Entry>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Entry {
    Services(BTreeMap<String, u16>),
    Flat(u16),
}

impl PortsFile {
    /// Resolve flat keys against the registered `projects`; the longest
    /// matching name wins ("api-gateway-app" belongs to "api-gateway").
    ///
    /// Keys without a registered project are kept, split at the last dash:
    /// they still show up in `skap ports list` under the same label and
    /// keep blocking their port, and `skap new` clears leftovers when it
    /// (re-)uses the project name.
    fn migrate(self, projects: &[String]) -> PortRegistry {
        let mut reg = PortRegistry::default();
        let mut flat = Vec::new();
        for (key, entry) in self.ports {
            match entry {
                Entry::Services(services) => {
                    reg.ports.insert(key, services);
                }
                Entry::Flat(port) => flat.push((key, port)),
            }
        }
        for (key, port) in flat {
            let (project, service) = projects
                .iter()
                .filter_map(|p| Some((p.as_str(), key.strip_prefix(p.as_str())?)))
                .filter_map(|(p, rest)| Some((p, rest.strip_prefix('-')?)))
                .filter(|(_, service)| !service.is_empty())
                .max_by_key(|(p, _)| p.len())
                .or_else(|| key.rsplit_once('-'))
                .unwrap_or((&key, "app"));
            // An entry already in the new format is the more recent one.
            reg.ports
                .entry(project.to_string())
                .or_default()
                .entry(service.to_string())
                .or_insert(port);
        }
        reg
    }
}

impl PortRegistry {
    pub fn path() -> Result<PathBuf> {
        Ok(super::config_dir()?.join("ports.toml"))
    }

    pub fn load() -> Result<Self> {
        let path = Self::path()?;
        let raw = super::read_or_create(&path, "", 0o644)?;
        let file: PortsFile =
            toml::from_str(&raw).with_context(|| format!("failed to parse {}", path.display()))?;
        let has_flat_keys = file.ports.values().any(|e| matches!(e, Entry::Flat(_)));
        let projects = if has_flat_keys {
            Registry::load()?.projects.into_keys().collect()
        } else {
            Vec::new()
        };
        Ok(file.migrate(&projects))
    }

    pub fn save(&self) -> Result<()> {
        let path = Self::path()?;
        let raw = toml::to_string_pretty(self).context("failed to serialize port registry")?;
        write_atomic(&path, &raw)
    }

    /// Reserve `port` for `service` under `project`.
    pub fn reserve(&mut self, project: &str, service: &str, port: u16) {
        self.ports
            .entry(project.to_string())
            .or_default()
            .insert(service.to_string(), port);
    }

    /// All ports currently reserved for any project/service.
    pub fn reserved(&self) -> Vec<u16> {
        self.ports
            .values()
            .flat_map(|m| m.values().copied())
            .collect()
    }

    /// Drop every reservation belonging to the given project. Used when a
    /// project is deleted or its ports are re-assigned.
    pub fn release_project(&mut self, project: &str) {
        self.ports.remove(project);
    }

    /// Swap ports of `project` according to `changes` (old -> new). Ports
    /// without a reservation so far get one named `port-<new>`.
    pub fn replace_ports(&mut self, project: &str, changes: &BTreeMap<u16, u16>) {
        let services = self.ports.entry(project.to_string()).or_default();
        let known: Vec<u16> = services.values().copied().collect();
        for port in services.values_mut() {
            *port = *changes.get(port).unwrap_or(port);
        }
        for (_, new) in changes.iter().filter(|(old, _)| !known.contains(old)) {
            services.insert(format!("port-{new}"), *new);
        }
    }

    /// Move every reservation from `old` to `new` (used by `skap rename`).
    pub fn rename_project(&mut self, old: &str, new: &str) {
        if let Some(services) = self.ports.remove(old) {
            self.ports.insert(new.to_string(), services);
        }
    }

    /// Flattened `(display_key, port)` pairs for listing, sorted by
    /// project then service.
    pub fn entries(&self) -> Vec<(String, u16)> {
        self.ports
            .iter()
            .flat_map(|(project, services)| {
                services
                    .iter()
                    .map(move |(service, port)| (format!("{project}-{service}"), *port))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Regression test: deleting/releasing a project whose name is a
    /// string-prefix of another project's name must not touch the other
    /// project's reservations. This used to break when reservations were
    /// keyed by a flat `"<project>-<service>"` string and matched via
    /// `starts_with("<project>-")`.
    #[test]
    fn release_project_does_not_affect_prefix_colliding_project() {
        let mut reg = PortRegistry::default();
        reg.reserve("api", "app", 3000);
        reg.reserve("api-gateway", "app", 3001);

        reg.release_project("api");

        assert_eq!(reg.reserved(), vec![3001]);
        assert!(reg.ports.contains_key("api-gateway"));
        assert!(!reg.ports.contains_key("api"));
    }

    #[test]
    fn rename_project_does_not_affect_prefix_colliding_project() {
        let mut reg = PortRegistry::default();
        reg.reserve("api", "app", 3000);
        reg.reserve("api-gateway", "app", 3001);

        reg.rename_project("api", "svc");

        assert!(!reg.ports.contains_key("api"));
        assert_eq!(*reg.ports.get("svc").unwrap().get("app").unwrap(), 3000);
        assert_eq!(
            *reg.ports.get("api-gateway").unwrap().get("app").unwrap(),
            3001
        );
    }

    #[test]
    fn replace_ports_keeps_services_and_other_ports() {
        let mut reg = PortRegistry::default();
        reg.reserve("shop", "web", 3000);
        reg.reserve("shop", "db", 5432);
        reg.replace_ports("shop", &BTreeMap::from([(3000, 3005), (9000, 9001)]));
        let shop = &reg.ports["shop"];
        assert_eq!(
            (shop["web"], shop["db"], shop["port-9001"]),
            (3005, 5432, 9001)
        );
    }

    #[test]
    fn flat_keys_are_migrated() {
        let raw = "[ports]\n\
            api-app = 3000\n\
            api-gateway-app = 3001\n\
            api-gateway-my-db = 5432\n\
            gone-web = 3002\n\
            odd = 3003\n\
            [ports.api]\n\
            app = 4000\n\
            db = 5433\n";
        let file: PortsFile = toml::from_str(raw).unwrap();
        let reg = file.migrate(&["api".to_string(), "api-gateway".to_string()]);
        assert_eq!(
            reg.entries(),
            [
                ("api-app".to_string(), 4000),
                ("api-db".to_string(), 5433),
                ("api-gateway-app".to_string(), 3001),
                ("api-gateway-my-db".to_string(), 5432),
                ("gone-web".to_string(), 3002),
                ("odd-app".to_string(), 3003),
            ]
        );
        assert!(reg.ports["api-gateway"].contains_key("my-db"));
        assert!(!reg.ports["api"].contains_key("gateway-app"));
    }

    #[test]
    fn entries_are_flattened_and_prefixed() {
        let mut reg = PortRegistry::default();
        reg.reserve("proj", "app", 3000);
        reg.reserve("proj", "db", 5432);
        let mut entries = reg.entries();
        entries.sort();
        assert_eq!(
            entries,
            vec![
                ("proj-app".to_string(), 3000),
                ("proj-db".to_string(), 5432),
            ]
        );
    }
}
