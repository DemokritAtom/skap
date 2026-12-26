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

## Arbeitspakete

| Paket | Inhalt | Status |
|---|---|---|
| P1 Fundament | Sperre, Migration, Compose-Erkennung, Port-Parser, sichere Dateischreiber, Test-Harness | in Arbeit |
| P2 Verteilung | npm, install.sh, Workflows (Worktree-Branch `wip/dist`, lokal) | in Arbeit |
| P3 Lifecycle | delete, move, rename, clone, clean, run, open, unarchive, adopt | offen |
| P4 Erzeugen/Reparieren | new, add, fix, Lizenztexte, Stack-Tabelle | offen |
| P5 Templates | alle 12 real bauen und reparieren | in Arbeit (Worktree-Branch `wip/templates`, lokal) |
| P6 UX und Doku | Hilfe, list/status/doctor, init-shell, templates, README | offen |

## Funde (geprüft, nach Priorität)

Quelle: sechs parallele Audits plus Gegenprüfung durch einen frischen Agent. Alles reproduziert,
außer wo "gelesen" steht. Erledigtes wird abgehakt.

### 1. Kaputt oder unsicher

- [ ] K1 `clean`/`logs` ohne eigene Compose-Datei treffen den Stack des Elternordners; `clean --volumes` löschte dessen Volume (P1/P3)
- [ ] K2 `move` speichert relative Pfade; `delete` aus anderem cwd löschte einen fremden Ordner (P3)
- [ ] K3 Verschachtelte Projekte: ohne Namen wird das äußere getroffen, auch von `delete` (P1)
- [ ] K4 `npm install -g` 0.1.4 hängt nach dem Download (Redirect-Antwort nicht konsumiert), npm 12 führt postinstall gar nicht aus (P2)
- [ ] K5 x86_64-Linux-Binary braucht GLIBC_2.39, läuft nicht auf Debian 12 oder Alpine (P2)
- [ ] K6 Schreibzugriffe folgen Symlinks aus geklonten Repos (`.env`, `*.tmp`), Dateien außerhalb überschreibbar (P1)
- [ ] K7 `delete` stoppt Container vor der Rückfrage, Vorauswahl ist "Alles löschen" (P3)
- [ ] K8 Tokens: config.toml 0644, `config set` gibt Token aus, `redact` panikt bei Nicht-ASCII (P1)
- [ ] K9 `add git` committet `.env`; `certs/key.pem` nicht ignoriert (P4)
- [ ] K10 Paralleles `new`: Einträge gehen verloren, Ports doppelt; `add`/`fix` schreiben veraltete Einträge zurück (P1)
- [ ] K11 Flaches ports.toml aus npm 0.1.0 bricht `new`, `delete`, `rename`, `doctor` (P1)
- [ ] K12 `rename`/`move` ändern den Compose-Projektnamen, Volumes wirken leer (P3)
- [ ] K13 Gleicher Compose-Projektname: `stop`/`clean` treffen fremde Stacks (P3)
- [ ] K14 `clone` legt keine `.env` an, `start` scheitert (P3)
- [ ] K15 `compose.yml`/`compose.yaml` uneinheitlich erkannt; `delete` lässt Container laufen (P1/P3)
- [ ] K16 `add db` erzeugt ungültiges Compose (vorhandene volumes, zweiter Aufruf), YAML-Injection im DB-Namen, Ports auf allen Interfaces (P4)
- [ ] K17 `fix ports`: eigene Container gelten als Konflikt, nicht betroffene Ports gehen verloren, Parser falsch (P1/P4)
- [ ] K18 GitLab-Token wird bei Redirects weitergegeben; Zugangsdaten in Clone-URLs landen in registry.toml (P3/P4)
- [ ] K19 `git clone` ohne `--`: Argument-Injection (P3)
- [ ] K20 Exit-Code 0 trotz Fehler: start/stop/restart ohne Compose, `fix all`, `fix deps`, Editor fehlt; `run` verliert den Container-Exit-Code (P3/P4)
- [ ] K21 `fix permissions` folgt Symlinks nach außen (P4)
- [ ] K22 Installer ohne Checksummen, curl-Fehler in install.sh ignoriert (P2)
- [ ] K23 Release-Workflow immer rot; Schreibrechte für alle Jobs; Actions nicht gepinnt (P2)

- [ ] T1 axum: Image `rust:1.79` zu alt, danach landet das Dummy-Binary im Image: `skap start` scheitert (P5)
- [ ] T2 next: `COPY public` ohne Ordner, Build scheitert; `.next`-Volume liefert alten Stand (P5)
- [ ] T3 go-cli: `go.sum` fehlt, README-Befehl scheitert (P5)
- [ ] T4 react: Vite-Proxy zeigt im Container auf localhost, Backend unerreichbar (P5)
- [ ] T5 Projektnamen wie `App.v2`, `2app` ergeben ungültige Crate-Namen (P5)
- [ ] T6 Verwundbare oder veraltete Versionen: next 14, vite 5, Django 5.0, fastapi, svelte 4 (P5)
- [ ] T7 django: Admin ohne CSS, `DATABASE_URL` ignoriert, unsichere Defaults; `.env`-Secret in jedem Projekt gleich (P5/P4)

### 2. Halbfertig

- [ ] H1 `new --git-remote` legt nichts an; `add github/gitlab` pusht nicht, prüft das Repo erst nach dem Anlegen (P4)
- [ ] H2 Neues Projekt ist sofort "dirty": `.skap.toml` und Docker-Löschung nach dem Commit (P4)
- [ ] H3 Lizenztexte sind Stummel, vorhandene LICENSE wird überschrieben (P4)
- [ ] H4 `add ci`, `makefile`, `docker`, `lint`, `devcontainer` sind stack-unabhängige Platzhalter (P4)
- [ ] H5 rust-cli/go-cli werden als Docker-Projekt registriert (P4)
- [ ] H6 `fix env` trägt leere statt der Beispielwerte ein (P4)
- [ ] H7 Kein Weg zurück aus dem Archiv (P3)
- [ ] H8 `run` nutzt bei mehreren Services nie den Container (P3)
- [ ] H9 Interaktive Befehle ohne Terminal nicht nutzbar (`add db`, `add license`, `fix ports`) (P4)
- [ ] H10 `skap open`: Wrapper aus der README defekt, Terminal-Editoren defekt (P3/P6)

- [ ] H11 Template-READMEs nennen nicht funktionierende Befehle und einen falschen Repo-Link; keine Tests enthalten (P5)
- [ ] H12 `node_modules`-Volume verdeckt neue Abhängigkeiten nach Rebuild (P5)

### 3. Verbesserungen

- [ ] V1 Unbekannte Templates/Features ohne Liste oder Vorschlag; Hilfetexte lückenhaft (P6)
- [ ] V2 `--no-emoji` inkonsequent, Spalten mit Emoji verschoben, Panik bei geschlossener Pipe (P1)
- [ ] V3 `list`/`doctor` fragen Docker seriell ab: 20 Projekte 1,6 s (P1)
- [ ] V4 macOS: Config-Pfad weicht von der README ab (gelesen) (P1)
- [ ] V5 README an vielen Stellen falsch (crates.io, ports.toml, Beispielausgaben, `delete` fehlt) (P6)
- [ ] V6 Toter Code, ungenutzte Crates, Cargo.lock ignoriert (P1)

### 4. Neue Features (höchstens fünf, schlank)

- [ ] F1 `skap adopt [pfad]`: bestehendes lokales Projekt registrieren (P3)
- [ ] F2 `skap init-shell bash|zsh`: korrekter `open`-Wrapper plus Completions (P6)
- [ ] F3 `skap unarchive` (P3)
- [ ] F4 `skap start --build` und Ausgabe der URLs (P3)
- [ ] F5 `skap templates` (P6)

Bewusst nicht: TUI, Secrets-Verwaltung, Template-Registry, `list --json`, eigene Templates.

### Verworfen oder korrigiert

- "`run` ohne TTY scheitert": widerlegt, funktioniert.
- "v0.1.1 schreibt das alte ports.toml": falsch, nur npm 0.1.0 (5.5. bis 22.7.2026 einzige npm-Version).
- Vorschlag "`name:` in die Compose-Datei schreiben" bei `rename`: gefährlich (Kollision mit neuem Projekt gleichen Namens, Diff im geteilten Repo).

## Annahmen und Entscheidungen

- `COMPOSE_PROJECT_NAME` wird bei `rename`/`move` lokal in `.env` festgehalten, nur wenn sonst Volumes verloren wirkten.
- Config liegt auf allen Systemen unter `$XDG_CONFIG_HOME/skap` oder `~/.config/skap` (wie README). Ein vorhandener alter macOS-Ort wird weiter genutzt.
- Linux-Binaries werden statisch (musl) gebaut.
- Neue Ausgaben auf Deutsch, keine Komplettübersetzung.
- Versionsnummer, Tag, Release und Veröffentlichung bleiben beim Nutzer.
