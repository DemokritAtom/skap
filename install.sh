#!/usr/bin/env sh
# Shell installer for skap.
#
# Usage: curl -fsSL https://raw.githubusercontent.com/DemokritAtom/skap/main/install.sh | sh
#
# Environment:
#   SKAP_VERSION      version to install, e.g. 0.1.4 (default: latest release)
#   SKAP_INSTALL_DIR  target directory (default: ~/.local/bin)
set -eu

REPO_URL="https://github.com/DemokritAtom/skap"
PROTO="=https"
STAGING=""

die() {
  echo "Fehler: $*" >&2
  exit 1
}

cleanup() {
  [ -z "$STAGING" ] || rm -rf "$STAGING"
}

need() {
  command -v "$1" >/dev/null 2>&1 || die "'$1' wird benötigt, ist aber nicht installiert"
}

fetch() { # url file
  curl -fsSL --proto "$PROTO" --connect-timeout 30 --speed-limit 1 --speed-time 30 -o "$2" "$1" ||
    die "Download fehlgeschlagen: $1"
}

# The redirect target of /releases/latest names the tag; unlike the API it is
# not rate limited.
latest_version() {
  url="$(curl -fsSLI --proto "$PROTO" --connect-timeout 30 -o /dev/null -w '%{url_effective}' \
    "$REPO_URL/releases/latest")" || die "neueste Version nicht ermittelbar ($REPO_URL/releases/latest)"
  echo "${url##*/}"
}

detect_target() { # libc
  os="$(uname -s)"
  arch="$(uname -m)"
  case "$arch" in
    x86_64 | amd64) arch="x86_64" ;;
    aarch64 | arm64) arch="aarch64" ;;
    *) die "nicht unterstützte Plattform: $os $arch" ;;
  esac
  case "$os" in
    Linux) echo "$arch-unknown-linux-$1" ;;
    Darwin) echo "$arch-apple-darwin" ;;
    *) die "nicht unterstützte Plattform: $os $arch" ;;
  esac
}

verify() { # dir asset
  expected="$(awk -v f="$2" '$2 == f || $2 == "*" f { print $1; exit }' "$1/SHA256SUMS")"
  [ -n "$expected" ] || die "SHA256SUMS enthält keinen Eintrag für $2"
  if command -v sha256sum >/dev/null 2>&1; then
    actual="$(sha256sum "$1/$2")"
  else
    actual="$(shasum -a 256 "$1/$2")"
  fi
  [ "${actual%% *}" = "$expected" ] || die "Prüfsumme von $2 stimmt nicht, Installation abgebrochen"
}

# Everything runs from here so that a truncated `curl | sh` executes nothing.
main() {
  need curl
  need tar
  need awk
  command -v sha256sum >/dev/null 2>&1 || need shasum

  # Test hook; restricted to loopback so it cannot weaken the https requirement.
  if [ -n "${SKAP_TEST_BASE_URL:-}" ]; then
    case "$SKAP_TEST_BASE_URL" in
      http://127.0.0.1:*[!0-9]*) die "SKAP_TEST_BASE_URL darf nur auf http://127.0.0.1:<port> zeigen" ;;
      http://127.0.0.1:*) REPO_URL="$SKAP_TEST_BASE_URL" PROTO="=http" ;;
      *) die "SKAP_TEST_BASE_URL darf nur auf http://127.0.0.1:<port> zeigen" ;;
    esac
  fi

  install_dir="${SKAP_INSTALL_DIR:-${HOME:?HOME ist nicht gesetzt}/.local/bin}"
  version="${SKAP_VERSION:-$(latest_version)}"
  version="v${version#v}"
  case "$version" in
    v[0-9]*.[0-9]*.[0-9]*) ;;
    *) die "ungültige oder unbekannte Version: $version" ;;
  esac
  case "$version" in
    *[!0-9A-Za-z.+-]*) die "ungültige Version: $version" ;;
  esac

  # Releases up to 0.1.4 predate the static musl builds and SHA256SUMS. Listing
  # them (rather than tolerating any 404) keeps the checksum mandatory from then on.
  case "$version" in
    v0.1.[0-4]) legacy=1 libc="gnu" ;;
    *) legacy="" libc="musl" ;;
  esac
  target="$(detect_target "$libc")"
  asset="skap-$version-$target.tar.gz"
  base="$REPO_URL/releases/download/$version"

  mkdir -p "$install_dir" || die "$install_dir lässt sich nicht anlegen"
  [ ! -d "$install_dir/skap" ] || die "$install_dir/skap ist ein Verzeichnis"
  # Staging inside the target directory makes the final mv an atomic rename.
  STAGING="$(mktemp -d "$install_dir/.skap.XXXXXX")" || die "keine Schreibrechte in $install_dir"
  trap cleanup EXIT
  trap 'exit 129' HUP
  trap 'exit 130' INT
  trap 'exit 143' TERM

  echo "Lade $base/$asset"
  fetch "$base/$asset" "$STAGING/$asset"
  if [ -n "$legacy" ]; then
    echo "Warnung: $version wurde ohne SHA256SUMS veröffentlicht, Prüfsumme nicht geprüft" >&2
  else
    fetch "$base/SHA256SUMS" "$STAGING/SHA256SUMS"
    verify "$STAGING" "$asset"
  fi

  # -o: as root, do not take over the archive's owner.
  tar -xzof "$STAGING/$asset" -C "$STAGING" skap || die "$asset lässt sich nicht entpacken"
  chmod 755 "$STAGING/skap"
  if ! "$STAGING/skap" --version >/dev/null 2>&1; then
    [ -z "$legacy" ] || echo "Hinweis: skap bis 0.1.4 braucht unter Linux glibc 2.39 oder neuer" >&2
    die "das Binary läuft auf diesem System nicht; Alternative: cargo install --git https://github.com/DemokritAtom/skap"
  fi
  mv -f "$STAGING/skap" "$install_dir/skap"

  echo "Installiert: $install_dir/skap ($version)"
  case ":$PATH:" in
    *":$install_dir:"*) ;;
    *) echo "Hinweis: $install_dir ist nicht im PATH" ;;
  esac
}

main "$@"
