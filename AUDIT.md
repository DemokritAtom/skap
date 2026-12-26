# AUDIT – Stand und Fahrplan

Arbeitsdokument, damit eine neue Session direkt weitermachen kann.
Branch: `claude/kind-gates-9z3bi7` (nie direkt auf `main`).

## Was soll skap können?

Schlankes Rust-CLI, das Dev-Projekte lokal von der Erstellung (12 eingebaute Templates) über
Docker-Compose-Lifecycle, Ports und Git-Remotes bis zur Archivierung verwaltet. Linux und macOS,
ein Binary, Verteilung über npm und `install.sh`. Die README ist die Spezifikation.

## Ausgangszustand (Commit 2db01f9, 2026-12-26)

| Prüfung | Ergebnis |
|---|---|
| `cargo build` | ok (3 ungenutzte Crates gemeldet: bollard, indicatif, sysinfo) |
| `cargo test` | 18 Unit-Tests grün, keine Integrationstests |
| `cargo fmt --check`, `cargo clippy -D warnings` | ok |
| CI auf `main` | grün |
| Release-Workflow | bei allen Tags v0.1.1 bis v0.1.4 rot: `publish-crate` schlägt fehl (Crate `skap` existiert nicht auf crates.io). Binaries und npm 0.1.4 sind trotzdem veröffentlicht |

