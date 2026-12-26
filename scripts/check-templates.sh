#!/usr/bin/env bash
# Creates a project from every template, builds it and waits until it runs.
#
# Usage: scripts/check-templates.sh [template...]   (default: all)
#
# Needs docker compose, curl, cargo and go. Set SKAP_BIN to use an existing
# binary; otherwise a debug build is made.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
WAIT_SECONDS=120

if [ -z "${SKAP_BIN:-}" ]; then
  cargo build --manifest-path "$ROOT/Cargo.toml"
  SKAP_BIN="${CARGO_TARGET_DIR:-$ROOT/target}/debug/skap"
fi
SKAP_BIN="$(realpath "$SKAP_BIN")"

if [ $# -eq 0 ]; then
  for file in "$ROOT"/templates/*/template.toml; do
    set -- "$@" "$(basename "$(dirname "$file")")"
  done
fi

WORK="$(mktemp -d)"
project="" # set while a compose stack may exist

compose_down() {
  [ -n "$project" ] || return 0
  (cd "$WORK/$project" && docker compose down --volumes --rmi local --timeout 5) >/dev/null 2>&1 || true
  project=""
}

cleanup() {
  compose_down
  # Containers write root-owned files into their bind mounts.
  rm -rf "$WORK" 2>/dev/null || sudo -n rm -rf "$WORK" 2>/dev/null || echo "bleibt liegen: $WORK" >&2
}
trap cleanup EXIT
trap 'exit 130' INT TERM

# Published ports of services without a healthcheck have to answer HTTP.
# docker-only starts no server on purpose, running is all it can do.
probe_ports() { # template
  [ "$1" != docker-only ] || return 0
  local port
  for port in $(docker compose ps --format json |
    jq -rs 'flatten | .[] | select(.Health == "") | .Publishers[]?.PublishedPort | select(. > 0)' | sort -u); do
    echo "warte auf http://127.0.0.1:$port"
    curl -sS -o /dev/null --retry 30 --retry-delay 2 --retry-all-errors --max-time 10 "http://127.0.0.1:$port" || return 1
  done
}

check() { # template
  # Own config so the user's registry stays untouched; the build tools below
  # keep the real HOME and thus their caches.
  (cd "$WORK" && HOME="$WORK" XDG_CONFIG_HOME="$WORK/.config" "$SKAP_BIN" new "$project" "$1") || return 1
  cd "$WORK/$project" || return 1
  if [ -f docker-compose.yml ]; then
    docker compose build || return 1
    if docker compose up -d --wait --wait-timeout "$WAIT_SECONDS" && probe_ports "$1"; then
      return 0
    fi
    docker compose ps --all
    docker compose logs --tail 50
    return 1
  elif [ -f Cargo.toml ]; then
    cargo build
  elif [ -f go.mod ]; then
    go build ./...
  else
    echo "weder docker-compose.yml noch Cargo.toml noch go.mod vorhanden"
    return 1
  fi
}

passed=()
failed=()
for template in "$@"; do
  project="skapcheck-$template"
  echo "=== $template"
  # A subshell, so that check's cd does not leak.
  if (check "$template"); then
    passed+=("$template")
  else
    failed+=("$template")
  fi
  compose_down
done

echo
echo "=== Ergebnis"
for template in ${passed[@]+"${passed[@]}"}; do echo "PASS $template"; done
for template in ${failed[@]+"${failed[@]}"}; do echo "FAIL $template"; done
[ ${#failed[@]} -eq 0 ]
