#!/bin/sh
# Installs the KingsCode headless daemon (`kingscode`) from a GitHub release.
#
#   curl -fsSL https://kingscode.dev/install.sh | sh
#
# Environment overrides:
#   KINGSCODE_VERSION        Version to install (e.g. 0.2.8); default: the latest release.
#   KINGSCODE_DOWNLOAD_BASE  Base URL of the release assets; default:
#                            https://github.com/Derrickkoko1234/KingsCode/releases/download/v<version>
#                            file:///abs/dir is supported for tests (KINGSCODE_VERSION is then required).
#   KINGSCODE_INSTALL_DIR    Where versions are installed; default: $HOME/.local/lib/kingscode
#   KINGSCODE_BIN_DIR        Where the `kingscode` symlink is created; default: $HOME/.local/bin
#
# Never uses sudo. Older versions are kept; `current` points at the installed one.
set -eu

# Everything runs inside main(), called on the last line, so a download cut off midway
# through `curl ... | sh` never executes a partial script.
main() {

REPO="Derrickkoko1234/KingsCode"
API_LATEST="https://api.github.com/repos/${REPO}/releases/latest"

error() {
  echo "error: $*" >&2
  exit 1
}

fetch() {
  url=$1
  dest=$2
  case "$url" in
    file://*)
      cp "${url#file://}" "$dest"
      return
      ;;
  esac
  if command -v curl >/dev/null 2>&1; then
    curl -fsSL "$url" -o "$dest"
  elif command -v wget >/dev/null 2>&1; then
    wget -qO "$dest" "$url"
  else
    error "curl or wget is required to download KingsCode."
  fi
}

sha256_of() {
  file=$1
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$file" | awk '{ print $1 }'
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$file" | awk '{ print $1 }'
  else
    error "sha256sum or shasum is required to verify the download."
  fi
}

absolute_path() {
  case "$1" in
    /*) printf '%s\n' "$1" ;;
    *) printf '%s\n' "$(pwd)/$1" ;;
  esac
}

# --- detect the release label -------------------------------------------------

system=$(uname -s)
machine=$(uname -m)
if [ "$system" = "Darwin" ] && [ "$machine" = "x86_64" ]; then
  # Under Rosetta, report the native Apple Silicon build.
  translated=$(sysctl -n sysctl.proc_translated 2>/dev/null || true)
  if [ "$translated" = "1" ]; then
    machine=arm64
  fi
fi
case "${system}/${machine}" in
  Linux/x86_64 | Linux/amd64) label=linux-x64 ;;
  Linux/aarch64 | Linux/arm64) label=linux-arm64 ;;
  Darwin/arm64) label=macos-arm64 ;;
  Darwin/x86_64) label=macos-x64 ;;
  *)
    error "unsupported platform ${system}/${machine}; KingsCode ships Linux (x86_64, arm64) and macOS (arm64, x86_64) builds."
    ;;
esac

# --- resolve the version and download base ------------------------------------

tmp=$(mktemp -d)
staging=""
cleanup() {
  rm -rf "$tmp"
  if [ -n "$staging" ] && [ -d "$staging" ]; then
    rm -rf "$staging"
  fi
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM

version=${KINGSCODE_VERSION:-}
base=${KINGSCODE_DOWNLOAD_BASE:-}
case "$base" in
  file://*)
    [ -n "$version" ] || error "KINGSCODE_VERSION is required with a file:// KINGSCODE_DOWNLOAD_BASE."
    ;;
esac
if [ -z "$version" ]; then
  fetch "$API_LATEST" "$tmp/latest.json"
  version=$(sed -n 's/.*"tag_name":[[:space:]]*"\([^"]*\)".*/\1/p' "$tmp/latest.json" | head -n 1)
  [ -n "$version" ] || error "could not read the latest version from ${API_LATEST}."
fi
version=${version#v}
if [ -z "$base" ]; then
  base="https://github.com/${REPO}/releases/download/v${version}"
fi
base=${base%/}

# --- download and verify ------------------------------------------------------

asset="kingscode-daemon-${version}-${label}.tar.gz"
fetch "${base}/${asset}" "${tmp}/${asset}"
fetch "${base}/SHA256SUMS.txt" "${tmp}/SHA256SUMS.txt"

expected=$(awk -v name="$asset" '$2 == name { print $1; exit }' "${tmp}/SHA256SUMS.txt")
[ -n "$expected" ] || error "SHA256SUMS.txt has no checksum for ${asset}."
actual=$(sha256_of "${tmp}/${asset}")
[ "$actual" = "$expected" ] || error "checksum mismatch for ${asset}: expected ${expected}, got ${actual}."

# --- install ------------------------------------------------------------------

install_dir=$(absolute_path "${KINGSCODE_INSTALL_DIR:-$HOME/.local/lib/kingscode}")
bin_dir=$(absolute_path "${KINGSCODE_BIN_DIR:-$HOME/.local/bin}")
version_dir="${install_dir}/versions/${version}"

mkdir -p "${install_dir}/versions" "$bin_dir"
staging=$(mktemp -d "${install_dir}/versions/.${version}.XXXXXX")
tar -xzf "${tmp}/${asset}" -C "$staging" --strip-components 1
[ -f "${staging}/bin/kingscode" ] || error "the archive is missing bin/kingscode."
chmod +x "${staging}/bin/kingscode"
[ -f "${staging}/share/kingscode/web/index.html" ] ||
  error "the archive is missing share/kingscode/web/index.html."

backup=""
if [ -e "$version_dir" ]; then
  backup="${install_dir}/versions/.${version}.old.$$"
  rm -rf "$backup"
  mv "$version_dir" "$backup"
fi
if ! mv "$staging" "$version_dir"; then
  if [ -n "$backup" ]; then
    mv "$backup" "$version_dir"
  fi
  error "could not move the new version into ${version_dir}."
fi
staging=""
if [ -n "$backup" ]; then
  rm -rf "$backup"
fi

ln -sfn "$version_dir" "${install_dir}/current"
ln -sfn "${install_dir}/current/bin/kingscode" "${bin_dir}/kingscode"

echo "Installed kingscode ${version} (${label}) in ${version_dir}"
case ":${PATH:-}:" in
  *":${bin_dir}:"*) ;;
  *)
    echo "Add ${bin_dir} to your PATH, for example:"
    echo "  export PATH=\"${bin_dir}:\$PATH\""
    ;;
esac
echo
echo "Next steps:"
echo "  kingscode service install"
echo "  kingscode pair"
}

main "$@"
