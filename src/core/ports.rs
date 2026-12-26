//! Port-scanning and -assignment helpers.
//!
//! Two sources of "in use" ports are consulted:
//!  * the persistent [`PortRegistry`] in `~/.config/skap/ports.toml`
//!  * a live `TcpListener::bind` probe to detect ports occupied by other
//!    processes right now.

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, TcpListener};

use anyhow::{Context, Result};

use crate::config::ports::PortRegistry;

/// Returns true if no process currently listens on the given port. Avoids
/// the need for an external `ss` / `netstat` dependency.
///
/// Loopback is probed separately because macOS happily binds a wildcard
/// address while another process listens on 127.0.0.1 or ::1.
pub fn is_port_free(port: u16) -> bool {
    let addrs: [IpAddr; 4] = [
        Ipv4Addr::UNSPECIFIED.into(),
        Ipv4Addr::LOCALHOST.into(),
        Ipv6Addr::UNSPECIFIED.into(),
        Ipv6Addr::LOCALHOST.into(),
    ];
    // Any other error (privileged port, no IPv6) says nothing about usage.
    addrs.iter().all(|addr| {
        !matches!(TcpListener::bind((*addr, port)), Err(e) if e.kind() == ErrorKind::AddrInUse)
    })
}

/// Find the next free port at or above `base`, skipping any port that is
/// already bound, reserved in the persistent registry, or listed in `extra`
/// (used when allocating multiple ports in one batch).
pub fn find_free_port_excluding(base: u16, registry: &PortRegistry, extra: &[u16]) -> Result<u16> {
    let reserved = registry.reserved();
    (base.max(1)..=u16::MAX)
        .find(|p| !reserved.contains(p) && !extra.contains(p) && is_port_free(*p))
        .with_context(|| format!("kein freier Port ab {base} gefunden – niedrigeren Port wählen"))
}

/// Assign one free port per service and reserve them in the registry (all
/// or, on error, none). Returns a `service_name -> port` map.
///
/// `services` is a list of `(service_name, port_offset)` pairs; the
/// offset is added to `base_port` to determine the *preferred* starting
/// point for that service. The next free port at or above the preference
/// is then chosen.
pub fn assign_ports(
    project: &str,
    services: &[(String, u16)],
    registry: &mut PortRegistry,
    base_port: u16,
) -> Result<BTreeMap<String, u16>> {
    let mut assigned = BTreeMap::new();
    let mut taken: Vec<u16> = Vec::new();
    for (svc, offset) in services {
        let preferred = base_port.saturating_add(*offset);
        let port = find_free_port_excluding(preferred, registry, &taken)?;
        taken.push(port);
        assigned.insert(svc.clone(), port);
    }
    for (svc, port) in &assigned {
        registry.reserve(project, svc, *port);
    }
    Ok(assigned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_free_port_excluding_skips_reserved_ports() {
        let mut registry = PortRegistry::default();
        registry.reserve("proj", "a", 3000);
        registry.reserve("proj", "b", 3001);
        // 3000 and 3001 are reserved (not necessarily bound), so the
        // search should skip past both even though nothing is actually
        // listening on them.
        let port = find_free_port_excluding(3000, &registry, &[]).unwrap();
        assert!(port >= 3002, "expected port >= 3002, got {port}");
    }

    #[test]
    fn find_free_port_excluding_skips_extra() {
        let registry = PortRegistry::default();
        let port = find_free_port_excluding(3000, &registry, &[3000, 3001, 3002]).unwrap();
        assert!(port >= 3003, "expected port >= 3003, got {port}");
    }

    /// Regression test: searching from near the top of the u16 range must
    /// terminate instead of looping forever. Every port from `base` to
    /// `u16::MAX` is marked reserved, forcing the search to walk all the
    /// way to the top and report an error.
    #[test]
    fn find_free_port_excluding_terminates_near_u16_max() {
        let mut registry = PortRegistry::default();
        let base: u16 = 65530;
        for (i, port) in (base..=u16::MAX).enumerate() {
            registry.reserve("proj", &format!("svc{i}"), port);
        }
        assert!(find_free_port_excluding(base, &registry, &[]).is_err());
    }

    #[test]
    fn assign_ports_fails_instead_of_handing_out_duplicates() {
        let mut registry = PortRegistry::default();
        let services = vec![("app".to_string(), 0u16), ("db".to_string(), 1u16)];
        assert!(assign_ports("proj", &services, &mut registry, u16::MAX).is_err());
        assert!(registry.reserved().is_empty());
    }

    #[test]
    fn loopback_and_ipv6_listeners_count_as_used() {
        for addr in ["127.0.0.1:0", "[::1]:0", "[::]:0"] {
            // No IPv6 on this machine: nothing to check.
            let Ok(listener) = TcpListener::bind(addr) else {
                continue;
            };
            let port = listener.local_addr().unwrap().port();
            assert!(!is_port_free(port), "{addr} not detected");
        }
    }

    #[test]
    fn assign_ports_gives_distinct_ports_per_service() {
        let mut registry = PortRegistry::default();
        let services = vec![("app".to_string(), 0u16), ("db".to_string(), 1u16)];
        let assigned = assign_ports("proj", &services, &mut registry, 4000).unwrap();
        assert_ne!(assigned["app"], assigned["db"]);
        assert_eq!(registry.reserved().len(), 2);
    }
}
