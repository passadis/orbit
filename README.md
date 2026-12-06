<div align="center">
 <h2>🚀 Orbit v0.7: content-addressed version control with token-free sync, a one-command server, and AI built in</h2>
</div>
<div align="center">
  <img width="420" height="367" alt="orbitvcs00" src="https://github.com/user-attachments/assets/72f10322-3a33-4dd4-a9c2-0f8250d3c361" />
</div>

---

**Orbit** is a version control system written in Rust. Snapshots form a
content-addressed object graph (commits → trees → files → chunks, Keccak-256
ids). They sync over HTTPS to an Orbit server that you can start on your laptop
with one command or deploy to Azure Container Apps with `azd up`.

There are no tokens or passwords. Each device (laptop, browser, CI job) holds its
own Ed25519 key and signs every request. The server stores only public keys.

## Install

```bash
# macOS / Linux: static binaries, SHA-256 verified, installs to ~/.local/bin
curl -fsSL https://orbit.sh | sh
# (or: curl -fsSL https://raw.githubusercontent.com/passadis/orbit/main/install.sh | sh)

# Windows (PowerShell)
irm https://orbit.sh/install.ps1 | iex
```

The installer ships `orb` (CLI), `orb-server`, and the web admin UI. At the end
it offers to connect an AI model (you can also run `orb ai setup` later).
Options: `--version vX.Y.Z`, `--dir <path>`, `--no-ai`. Environment variables:
`ORBIT_VERSION`, `ORBIT_INSTALL_DIR`, `ORBIT_NO_PROMPT=1`. To build from source:
`cargo install --path .` (and `--path server`).

## Quick start

```bash
orb init
orb save -m "first snapshot"

# A private server on this machine. The first start makes you its admin:
# it pins the server's certificate and enrolls this device. Nothing to copy.
orb server start --admin you@example.com
orb sync https://localhost:8443/you/my-project

# Invite a teammate (prints a one-time code, valid 72 h)
orb admin create teammate@example.com

# ...they run, on their machine:
orb login https://your-server --invite XXXXX-XXXXX-XXXXX-XXXXX
orb clone https://your-server/you/my-project      # after: orb admin grant teammate@example.com you/my-project

# AI
orb ai setup && orb ai "what changed in the last three commits?"
claude mcp add orbit -- orb mcp                    # repository tools for any MCP client
```

## Commands

| Command | What it does |
|---|---|
| `orb init` | Create `.orb/` in the current directory |
| `orb save -m "msg"` | Snapshot the working tree (respects `.orbignore`); finishes a merge |
| `orb check` (`status`) | Modified / new / deleted files (hashes only files whose size or mtime changed) |
| `orb history` (`log`) | Commit history, newest first |
| `orb checkout [commit]` | Write a commit's files into the working tree |
| `orb revert [files]` | Restore files to the last snapshot |
| `orb fetch <git-url>` | Import a Git repository with its full history |
| `orb sync [url] [--force]` | Fetch, then fast-forward, merge (three-way), or push. Remembers the URL |
| `orb clone <url> [dir]` | Clone and check out |
| `orb list-repos [server]` | Repositories you can read |
| `orb login <server> --invite CODE` | Enroll this device (also `--github-actions`, or SSO via the device-code flow) |
| `orb logout <server>` / `orb whoami` | Revoke this device's key / show your identities |
| `orb trust <url> [--fingerprint F]` | Pin a self-signed server certificate |
| `orb admin users\|create\|invite\|revoke\|delete\|grant\|permissions\|repos` | Manage users and device keys |
| `orb admin trust add\|list\|rm` | Allow CI identities (GitHub Actions, Azure, …) to enroll short-lived keys |
| `orb mcp` | Model Context Protocol server on stdio: status, log, show, diff, read_file, search |
| `orb ai "question"` / `setup` / `status` | Ask a model about the repository / connect one / test it |
| `orb server start\|stop\|status\|logs` | Run `orb-server` locally in the background |
| `orb server deploy azure` | `azd up` with this repository's template |

Every command exits non-zero on failure, so scripts and CI can rely on it.

## Authentication: device keys, no tokens

| | How |
|---|---|
| Credential | An Ed25519 key per device. The private key never leaves the device (config dir, mode 0600; non-extractable WebCrypto key in browsers) |
| Every request | Signed per [RFC 9421](https://www.rfc-editor.org/rfc/rfc9421) over method, path, query, and body digest ([RFC 9530](https://www.rfc-editor.org/rfc/rfc9530)), with a timestamp and nonce. A captured request can't be replayed or altered |
| Server stores | Public keys, plus SHA-256 hashes of pending invites. A stolen `users.json` grants nothing |
| Enrollment | A one-time invite (100-bit, 72 h), **or** SSO: OIDC device-code flow with Entra ID, Google, Okta, … (`ORB_OIDC_ISSUER`, `ORB_OIDC_CLIENT_ID`) |
| New device | `orb admin invite you@example.com` from a device you already enrolled, so no admin is needed |
| CI | Workload identity federation: `orb admin trust add --subject 'repo:acme/app:ref:refs/heads/main' --email ci@example.com`, then in the workflow (`permissions: id-token: write`) `orb login https://server --github-actions`. The key lives for one hour, and no secret is stored in CI |
| Revocation | `orb admin revoke <email> <key-id>` (or `orb logout`). It takes effect on the next request |

A user `alice@company.com` owns the `alice/*` namespace. Extra repositories are
granted per user (`orb admin grant`). The server answers 404 for repositories
you can't read, so their existence isn't confirmed.

## Servers

### On your machine
`orb server start` runs `orb-server` on `https://localhost:8443` with a
self-signed certificate (pinned for you automatically), the web admin UI, and
all state in one directory (`orb server status` shows it; override with
`ORBIT_SERVER_HOME`). It listens on localhost only unless you pass `--public`.

### On Azure (`azd`)

```bash
azd init -t passadis/orbit     # or: git clone https://github.com/passadis/orbit && cd orbit
azd auth login
azd up
```

This provisions:
- **Azure Container Apps** with HTTPS ingress on a managed certificate
  (Consumption plan, no VNet needed).
- An **Azure Files** share mounted at `/data`, holding repositories and the
  user store.
- **Key Vault** with the one-time bootstrap invite, read through a managed
  identity.
- **ACR**, which builds the image, so you don't need Docker locally.
- **Log Analytics** for logs.

The admin defaults to your Azure sign-in (`azd env set ORBIT_ADMIN_EMAIL` to
change it). After deploy, the hook enrolls this machine as admin and prints the
next steps. `azd down --purge` removes everything. Optional parameters:
`ORBIT_OIDC_ISSUER` / `ORBIT_OIDC_CLIENT_ID` for SSO, and `allowedCidrs` to
restrict who can connect.

### With Docker anywhere

```bash
docker run -d -p 8443:8080 -v orbit-data:/data \
  -e ORB_BOOTSTRAP_ADMIN=you@example.com -e ORB_BOOTSTRAP_INVITE=ABCDE-FGHJK-LMNPQ-RSTUV \
  ghcr.io/passadis/orbit-server:0.7
orb trust https://localhost:8443 && orb login https://localhost:8443 --invite ABCDE-FGHJK-LMNPQ-RSTUV
```

The image is distroless (no shell) and runs as uid 65532. All state lives in
`/data`. Behind a TLS-terminating proxy, set `ORB_TLS=off` and
`ORB_TRUST_PROXY=true`. Requests stay signed end to end, so the proxy can't
forge or replay them.

| Server setting | Default |
|---|---|
| `ORB_LISTEN` | `127.0.0.1:8443` |
| `ORB_DATA_DIR` | `orbit-data` |
| `ORB_TLS` | `self-signed` (`files` with `ORB_TLS_CERT`/`ORB_TLS_KEY`, or `off`) |
| `ORB_BOOTSTRAP_ADMIN` / `ORB_BOOTSTRAP_INVITE` | first admin and their one-time code (ignored once used) |
| `ORB_OIDC_ISSUER` / `ORB_OIDC_CLIENT_ID` / `ORB_OIDC_ADMINS` / `ORB_OIDC_AUTO_PROVISION` | SSO |
| `ORB_MAX_REQUEST_BYTES` | 64 MiB |
| `ORB_WEB_ROOT` | web admin UI directory (set in the image) |

## AI

- **`orb mcp`**: a read-only [MCP](https://modelcontextprotocol.io) server, so
  Claude Code, Claude Desktop, VS Code, Cursor, and other MCP clients can browse
  history, diffs, and files. Example: `claude mcp add orbit -- orb mcp`.
- **`orb ai`**: one-shot questions. `orb ai setup` detects a local Ollama and
  stores its settings in your user config directory, never in the repository.
  Supported providers:
  - **anthropic**: Claude (default model `claude-opus-5-5`)
  - **openai**: OpenAI and compatible endpoints (Ollama, LM Studio, vLLM,
    OpenRouter, Azure OpenAI v1)
  - **azure**: legacy Azure OpenAI deployments

  The model receives the branch name, up to 300 tracked paths, and the last 10
  commit messages, but never file contents.

## How it works

- **Objects** are commits, trees, files, and chunks, keyed by the Keccak-256 of
  their content and stored zstd-compressed. Files over 8 MiB are split with
  content-defined chunking (FastCDC, about 2 MiB on average), so editing part of
  a large file stores and transfers only the chunks around the edit.
- **Status**: `.orb/index` caches size and mtime per path, so a clean
  `orb check` hashes nothing.
- **Sync**: one HTTPS API on one port (HTTP/2).
  - The client sends the commits it has and receives the missing commit ids.
  - Fetch walks commits, then trees, then files and chunks, asking only for ids
    it lacks.
  - Push asks which objects the server lacks and uploads them as zstd packs,
    children first. The server stores an object only once everything it
    references is present, so an interrupted transfer never leaves a broken
    repository.
  - The branch moves by compare-and-swap, fast-forward only unless `--force`.
- **Merge**: diverged histories are merged three-way per file. Conflicts get
  `<<<<<<<` markers; resolve them, `orb save`, then `orb sync`.
- **API**: `/v1/info`, `/v1/enroll`, `/v1/me`, `/v1/repos/...`
  (`refs`, `commits`, `objects`, `objects/get`, `objects/missing`), and
  `/v1/admin/...`.

## Version history

### v0.7.0: Device keys, HTTPS sync, merge, chunking, MCP
- **Auth**: bearer tokens and the admin token are gone. Authentication now uses
  per-device Ed25519 keys and RFC 9421 signed requests. Enrollment is by
  one-time invite, OIDC SSO, or CI workload identity federation. The web UI
  signs with a non-extractable WebCrypto key.
- **Transport**: the custom TCP protocol (VNP) and the separate admin port are
  replaced by one HTTPS API with HTTP/2. On Azure this means a managed
  certificate, no VNet, and no certificate pinning.
- **Storage**: zstd objects and packs, content-defined chunking for large files,
  and a server-side completeness invariant.
- **Sync**: three-way merge with conflict markers; `orb sync` remembers its
  remote; fast-forward updates the working tree.
- **AI**: `orb mcp`.
- **Migration**: v0.6 repositories are read as-is. Users from a v0.6 server are
  imported. Each user then enrolls a device with `orb admin invite`.

### v0.6.0: Security hardening, one-line install, on-demand server
### v0.5.0: HTTPS management plane
### v0.4.5: Email-based namespaces and AI queries

---

*Built by K. Passadis in Rust.*
