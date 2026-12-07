#!/bin/sh
# Orbit installer: installs `orb` (CLI) and `orb-server` (on-demand server).
#
#   curl -fsSL https://get.orbitvcs.com | sh
#   curl -fsSL https://get.orbitvcs.com | sh -s -- --version v0.7.0 --no-ai
#
# Environment overrides:
#   ORBIT_VERSION       tag to install (default: latest release)
#   ORBIT_INSTALL_DIR   install directory (default: $HOME/.local/bin)
#   ORBIT_REPO          GitHub owner/repo (default: passadis/orbit)
#   ORBIT_NO_PROMPT=1   never prompt (CI); same as --no-ai
#
# The script only writes to ORBIT_INSTALL_DIR, verifies the SHA-256 of the
# archive against the release's SHA256SUMS, and never uses sudo.

set -eu

REPO="${ORBIT_REPO:-passadis/orbit}"
VERSION="${ORBIT_VERSION:-latest}"
INSTALL_DIR="${ORBIT_INSTALL_DIR:-$HOME/.local/bin}"
PROMPT=1
[ "${ORBIT_NO_PROMPT:-}" = "1" ] && PROMPT=0

while [ $# -gt 0 ]; do
    case "$1" in
        --version) VERSION="$2"; shift 2 ;;
        --dir) INSTALL_DIR="$2"; shift 2 ;;
        --no-ai|--yes|-y) PROMPT=0; shift ;;
        -h|--help)
            sed -n '2,14p' "$0" 2>/dev/null || true
            exit 0 ;;
        *) echo "orbit-install: unknown option $1" >&2; exit 2 ;;
    esac
done

say() { printf '%s\n' "$*"; }
err() { printf 'orbit-install: error: %s\n' "$*" >&2; exit 1; }
need() { command -v "$1" >/dev/null 2>&1 || err "'$1' is required"; }

need uname
need tar
need mkdir
need mktemp

if command -v curl >/dev/null 2>&1; then
    fetch() { curl --proto '=https' --tlsv1.2 -fsSL "$1" -o "$2"; }
elif command -v wget >/dev/null 2>&1; then
    fetch() { wget --https-only -q "$1" -O "$2"; }
else
    err "curl or wget is required"
fi

if command -v sha256sum >/dev/null 2>&1; then
    sha256() { sha256sum "$1" | cut -d' ' -f1; }
elif command -v shasum >/dev/null 2>&1; then
    sha256() { shasum -a 256 "$1" | cut -d' ' -f1; }
else
    err "sha256sum or shasum is required to verify the download"
fi

os="$(uname -s)"
arch="$(uname -m)"
case "$os" in
    Linux)  os_part="unknown-linux-musl" ;;
    Darwin) os_part="apple-darwin" ;;
    MINGW*|MSYS*|CYGWIN*)
        err "on Windows run: irm https://get.orbitvcs.com/install.ps1 | iex" ;;
    *) err "unsupported OS: $os" ;;
esac
case "$arch" in
    x86_64|amd64) arch_part="x86_64" ;;
    arm64|aarch64) arch_part="aarch64" ;;
    *) err "unsupported architecture: $arch" ;;
esac
# Rosetta: prefer the native arm64 build on Apple silicon.
if [ "$os" = "Darwin" ] && [ "$arch_part" = "x86_64" ] && \
   [ "$(sysctl -n sysctl.proc_translated 2>/dev/null || echo 0)" = "1" ]; then
    arch_part="aarch64"
fi
target="${arch_part}-${os_part}"
asset="orbit-${target}.tar.gz"

if [ "$VERSION" = "latest" ]; then
    base="https://github.com/${REPO}/releases/latest/download"
else
    base="https://github.com/${REPO}/releases/download/${VERSION}"
fi

tmp="$(mktemp -d 2>/dev/null || mktemp -d -t orbit)"
trap 'rm -rf "$tmp"' EXIT INT TERM

say "Orbit installer: ${target} (${VERSION})"
fetch "${base}/${asset}" "${tmp}/${asset}" || err "download failed: ${base}/${asset}"
fetch "${base}/SHA256SUMS" "${tmp}/SHA256SUMS" || err "download failed: ${base}/SHA256SUMS"

# Accept both "hash  file" and "hash *file" (binary-mode) lines; exact name match.
expected="$(awk -v a="$asset" '{ f = $2; sub(/^\*/, "", f); sub(/\r$/, "", f); if (f == a) { print $1; exit } }' "${tmp}/SHA256SUMS")"
[ -n "$expected" ] || err "${asset} is not listed in SHA256SUMS"
actual="$(sha256 "${tmp}/${asset}")"
[ "$expected" = "$actual" ] || err "checksum mismatch for ${asset} (expected ${expected}, got ${actual})"
say "  checksum verified"

tar -xzf "${tmp}/${asset}" -C "$tmp"
mkdir -p "$INSTALL_DIR"
for bin in orb orb-server; do
    [ -f "${tmp}/${bin}" ] || continue
    # Copy to a temp name then rename, so a running orb-server is not corrupted.
    cp "${tmp}/${bin}" "${INSTALL_DIR}/.${bin}.new"
    chmod 0755 "${INSTALL_DIR}/.${bin}.new"
    mv -f "${INSTALL_DIR}/.${bin}.new" "${INSTALL_DIR}/${bin}"
    say "  installed ${INSTALL_DIR}/${bin}"
done
[ -x "${INSTALL_DIR}/orb" ] || err "archive did not contain the orb binary"
# Web admin UI for `orb server start`: <prefix>/share/orbit/web next to <prefix>/bin.
if [ -f "${tmp}/web/index.html" ]; then
    share_dir="$(dirname "$INSTALL_DIR")/share/orbit"
    mkdir -p "$share_dir"
    rm -rf "${share_dir}/web.new" && cp -R "${tmp}/web" "${share_dir}/web.new"
    rm -rf "${share_dir}/web" && mv "${share_dir}/web.new" "${share_dir}/web"
    say "  installed web UI to ${share_dir}/web"
fi

case ":${PATH}:" in
    *":${INSTALL_DIR}:"*) on_path=1 ;;
    *) on_path=0 ;;
esac

say ""
"${INSTALL_DIR}/orb" --version 2>/dev/null || true

# Offer to connect an AI model. Reads from the terminal, not stdin (stdin is
# this script when piped from curl). Skipped when there is no terminal.
if [ "$PROMPT" = "1" ] && [ -r /dev/tty ] && [ -w /dev/tty ]; then
    printf 'Connect an AI model to Orbit now (Claude, OpenAI, Ollama, ...)? [y/N] ' > /dev/tty
    answer=""
    read -r answer < /dev/tty || answer=""
    case "$answer" in
        y|Y|yes|YES) "${INSTALL_DIR}/orb" ai setup < /dev/tty > /dev/tty 2>&1 || \
                         say "AI setup did not finish; run 'orb ai setup' any time." ;;
        *) say "Skipped. Run 'orb ai setup' any time." ;;
    esac
fi

say ""
say "Next steps:"
if [ "$on_path" = "0" ]; then
    say "  export PATH=\"${INSTALL_DIR}:\$PATH\"   # add to your shell profile"
fi
say "  orb init && orb save -m \"first snapshot\"     # local versioning"
say "  orb server start                              # private server; you become its admin"
say "  orb admin create teammate@example.com         # one-time invite (no tokens, no passwords)"
say "  orb login https://<server> --invite <CODE>    # enroll this device with a team server"
say "  orb ai \"what changed this week?\"              # ask your connected model"
say "  claude mcp add orbit -- orb mcp               # or any MCP client: repo tools for AI agents"
