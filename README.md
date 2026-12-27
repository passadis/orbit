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

> **Public beta.** Orbit is young software. Keep a copy of anything important
> elsewhere, and read [Authentication](#authentication-device-keys-no-tokens)
> before using it for sensitive code.

## 1. Install

**macOS / Linux**

```bash
curl -fsSL https://get.orbitvcs.com | sh
```

**Windows (PowerShell)**

```powershell
irm https://get.orbitvcs.com/install.ps1 | iex
```

Then **open a new terminal** (so `PATH` picks up the new folder) and check:

```bash
orb --version
```

What the installer does:

1. Picks the archive for your system: Linux x64 or ARM64 (static), macOS Intel
   or Apple Silicon, Windows x64 or ARM64.
2. Downloads it from [GitHub Releases](https://github.com/passadis/orbit/releases)
   and **refuses to install if its SHA-256 doesn't match** the release's
   `SHA256SUMS`.
3. Installs `orb` (the CLI), `orb-server` and the web admin UI, without sudo or
   admin rights:
   - macOS/Linux: to `~/.local/bin`, with the web UI in `~/.local/share/orbit/web`.
   - Windows: to `%LOCALAPPDATA%\Programs\orbit`.
4. Offers to connect an AI model. Optional; you can run `orb ai setup` any time.

<details>
<summary>Options, a specific version, upgrading, uninstalling, building from source</summary>

| You want | macOS / Linux | Windows (PowerShell) |
|---|---|---|
| A specific version (also how to install a pre-release such as `v0.7.0-rc.3`) | `curl -fsSL https://get.orbitvcs.com \| sh -s -- --version v0.7.0` | `$env:ORBIT_VERSION="v0.7.0"; irm https://get.orbitvcs.com/install.ps1 \| iex` |
| Another install folder | `… \| sh -s -- --dir /opt/orbit/bin` | `$env:ORBIT_INSTALL_DIR="C:\tools\orbit"` before the command |
| No questions (CI) | `… \| sh -s -- --no-ai` or `ORBIT_NO_PROMPT=1` | `$env:ORBIT_NO_PROMPT="1"` before the command |
| Without the `get.orbitvcs.com` domain (same installer: the latest release's own copy) | `curl -fsSL https://github.com/passadis/orbit/releases/latest/download/install.sh \| sh` | `irm https://github.com/passadis/orbit/releases/latest/download/install.ps1 \| iex` |
| Binaries from a fork's releases | `ORBIT_REPO=you/orbit` (a fork's own release installers default to the fork) | `$env:ORBIT_REPO="you/orbit"` before the command |

- **Upgrade:** run the install command again.
- **Uninstall:** delete `orb` and `orb-server` from the install folder (and
  `~/.local/share/orbit` on macOS/Linux). Your keys and settings live in your
  user config folder (`orbit/` under `~/.config`, `~/Library/Application Support`
  or `%APPDATA%`); delete it too for a clean slate.
- **Manual download:** every release has the archives and `SHA256SUMS` on the
  [Releases page](https://github.com/passadis/orbit/releases).
- **From source** (Rust 1.90+): `cargo install --path .` and
  `cargo install --path server`.

</details>

## 2. Your first repository (on your own)

```bash
mkdir my-project && cd my-project
orb init                          # creates .orb/
echo "hello" > README.txt
orb save -m "first snapshot"      # a commit
orb check                         # what changed since the last save (alias: orb status)
orb history                       # commits, newest first (alias: orb log)
```

Back it up to a private server on your own machine:

```bash
orb server start --admin you@example.com
# First start only: creates the server, pins its self-signed certificate and
# enrolls this device as admin. Nothing to copy or paste.

orb sync https://localhost:8443/you/my-project
# "you" is the part of your email before the @: your namespace.
# Orbit remembers the URL, so next time just run: orb sync
```

`orb server status` shows where the server keeps its data; `orb server stop`
stops it. The web admin UI is at https://localhost:8443/login.

The local server listens on localhost only and its certificate is for
`localhost`. **To work with other people, use a server they can reach: Azure
(next section) or Docker on a host with a real name.**

## 3. A team server on Azure

You need:
- an Azure subscription where you can create resource groups and role
  assignments (Owner, or Contributor + User Access Administrator);
- the [Azure Developer CLI](https://aka.ms/azd-install) (`azd`) and the
  [Azure CLI](https://aka.ms/installazurecli) (`az`);
- on Windows, PowerShell 7 (`pwsh`);
- `orb` installed (step 1), so the deploy can enroll you automatically.

No local Docker is needed: the image is built in Azure.

```bash
azd auth login
az login
orb server deploy azure --path orbit-azure
```

`orb server deploy azure` clones this repository **at the release that matches
your `orb`** (for example `v0.7.1`) into `orbit-azure`, then runs `azd up` there.
`azd up` asks for an environment name, subscription and region. To pick another
version, add `--ref v0.7.0`; for the newest, unreleased code, `--ref main`.

Without `orb`'s help, do the same yourself. Name a release: a bare
`azd init -t passadis/orbit` takes `main`.

```bash
git clone --branch v0.7.1 https://github.com/passadis/orbit orbit-azure
cd orbit-azure && azd up
```

`azd up` takes about 5–10 minutes the first time. When it finishes, it:
- prints your server's URL, such as `https://orbit-xxxx.<id>.<region>.azurecontainerapps.io`;
- has already **enrolled this machine as admin** (by default, your Azure sign-in
  email; change it before `azd up` with `azd env set ORBIT_ADMIN_EMAIL you@example.com`).

Check, and push your first repository:

```bash
orb whoami https://<your-server>
cd my-project
orb sync https://<your-server>/you/my-project
```

What you get (all in your own subscription):
- **Azure Container Apps**: HTTPS on a managed certificate, one replica,
  Consumption plan, no VNet needed.
- **Azure Files** share mounted at `/data`: repositories, users and public keys.
- **Key Vault** holding the one-time bootstrap invite, read through a managed
  identity.
- **Azure Container Registry**, which builds the image.
- **Log Analytics** for logs.

It costs money while it runs. `azd down --purge` removes all of it, including
the repositories. To update to a newer Orbit later, in `orbit-azure`:
`git fetch --tags && git checkout v0.7.2 && azd deploy` (use the new
release's tag). Your repositories and the `.azure` environment stay.

Optional settings, before `azd up`:
- **SSO:** `azd env set ORBIT_OIDC_ISSUER <issuer-url>` and
  `azd env set ORBIT_OIDC_CLIENT_ID <client-id>` (for Entra ID: a public client
  with the device-code flow enabled).
- **Restrict who can connect:** add
  `"allowedCidrs": { "value": ["203.0.113.0/24"] }` to the `parameters` in
  `infra/main.parameters.json`.

If the automatic enrollment didn't happen (for example, `orb` wasn't installed
yet), run `orb login <your-server> --invite $(azd env get-value ORBIT_BOOTSTRAP_INVITE)`
within 7 days.

## 4. Add a teammate

**You** (as admin):

```bash
orb admin create teammate@example.com --grant you/my-project
# Prints a one-time invite code, valid 72 h. Send it to them privately.
```

`--grant` gives them access to your repository. Everyone can always use their
own namespace (`teammate/...`). Add more later with
`orb admin grant teammate@example.com you/my-project you/other`.

**Your teammate:**

```bash
# 1. Install orb (step 1), open a new terminal, then:
orb login https://<your-server> --invite XXXXX-XXXXX-XXXXX-XXXXX
orb clone https://<your-server>/you/my-project
cd my-project
# ...edit files...
orb save -m "my change"
orb sync                          # fetch, merge if needed, push
```

If both of you changed the same lines, `orb sync` writes `<<<<<<<` conflict
markers into those files. Fix them, then `orb save` and `orb sync` again.

A second device for yourself: on an enrolled device, run
`orb admin invite you@example.com`, then `orb login … --invite …` on the new
one. You don't need an admin for that.

## 5. Bring a Git repository

```bash
orb fetch https://github.com/user/repo.git      # creates ./repo
```

This clones the Git repository, imports its full commit history into Orbit,
and then **removes the copy's `.git` folder**. The import is one-way: there is
no export back to Git. Your original Git remote isn't touched.

## 6. AI (optional)

- **`orb ai setup`** connects a model. It finds a local Ollama automatically;
  otherwise pick a provider:
  - **anthropic**: Claude (default model `claude-opus-5-5`)
  - **openai**: OpenAI and compatible endpoints (Ollama, LM Studio, vLLM,
    OpenRouter, Azure OpenAI v1)
  - **azure**: legacy Azure OpenAI deployments

  Settings are stored in your user config folder, never in the repository.
  Then ask: `orb ai "what changed in the last three commits?"`.
  `orb ai status` shows the configuration and sends a test request.
- **What the model sees:** the branch name, up to 300 tracked file paths, the
  file count, and the last 10 commits (message, author, id, time). **Never file
  contents.** Nothing is sent until you run `orb ai setup`. With a local Ollama
  model, nothing leaves your machine.
- **`orb mcp`** is a read-only [MCP](https://modelcontextprotocol.io) server,
  so Claude Code, Claude Desktop, VS Code, Cursor and other MCP clients can
  browse history, diffs and files. Its tools are status, log, show, diff,
  read_file and search. Example: `claude mcp add orbit -- orb mcp`.

## Commands

| Command | What it does |
|---|---|
| `orb init` | Create `.orb/` in the current directory |
| `orb save -m "msg"` | Snapshot the working tree (respects `.orbignore`); also finishes a merge |
| `orb check` (`status`) | Modified / new / deleted files (hashes only files whose size or mtime changed) |
| `orb history` (`log`) | Commit history, newest first |
| `orb checkout [commit]` | Write a commit's files into the working tree (default: the latest) |
| `orb revert [files]` | Restore files to the last snapshot |
| `orb fetch <git-url> [--target dir]` | Import a Git repository with its full history (one-way) |
| `orb sync [url] [--force]` | Fetch, then fast-forward or merge (three-way), then push. Remembers the URL |
| `orb clone <url> [dir]` | Clone and check out |
| `orb list-repos [server]` | Repositories you can read |
| `orb login <server> [--invite CODE]` | Enroll this device: invite, SSO (device-code flow, no `--invite`), or `--github-actions` in CI |
| `orb logout <server>` | Revoke this device's key and delete it locally |
| `orb whoami [server]` | Show your identity on each server |
| `orb trust <url> [--fingerprint F]` | Pin a self-signed server certificate after checking its fingerprint |
| `orb admin users` | Users, their device keys and pending invites |
| `orb admin create <email> [--grant owner/repo] [--read-only] [--admin]` | Create a user and print their one-time invite |
| `orb admin invite <email>` | New invite for an existing user (new device, lost key) |
| `orb admin revoke <email> <key-id>` / `delete <email>` | Revoke one device key / delete a user |
| `orb admin grant <email> <owner/repo>...` | Set the extra repositories a user may access (replaces the list) |
| `orb admin permissions <email> --level read\|write\|admin` | Change a user's role |
| `orb admin repos` | Every repository on the server |
| `orb admin trust add\|list\|rm` | Let CI identities (GitHub Actions, Azure, …) enroll short-lived keys |
| `orb ai "question"` / `setup` / `status` | Ask a model / connect one / test it |
| `orb mcp` | MCP server on stdio (read-only tools) |
| `orb server start [--admin email] [--public] [--port N]` | Run `orb-server` on this machine (background) |
| `orb server stop\|status\|logs` | Manage the local server |
| `orb server deploy azure [--path dir] [--ref vX.Y.Z]` | Run `azd up`; an empty or new folder first gets the template at this `orb`'s release |

Every command exits non-zero on failure, so scripts and CI can rely on it.
`orb <command> --help` shows all options.

## Authentication: device keys, no tokens

| | How |
|---|---|
| Credential | An Ed25519 key per device. The private key never leaves the device (config folder, mode 0600; non-extractable WebCrypto key in browsers) |
| Every request | Signed per [RFC 9421](https://www.rfc-editor.org/rfc/rfc9421) over method, path, query and body digest ([RFC 9530](https://www.rfc-editor.org/rfc/rfc9530)), with a timestamp and nonce. A captured request can't be replayed or altered |
| Server stores | Public keys, plus SHA-256 hashes of pending invites. A stolen `users.json` grants nothing |
| Enrollment | A one-time invite (100-bit; 72 h, or 7 days for the first admin's bootstrap invite), **or** SSO: OIDC device-code flow with Entra ID, Google, Okta, … (`ORB_OIDC_ISSUER`, `ORB_OIDC_CLIENT_ID`) |
| New device | `orb admin invite you@example.com` from a device you already enrolled, so no admin is needed |
| CI | Workload identity federation: `orb admin trust add --subject 'repo:acme/app:ref:refs/heads/main' --email ci@example.com`, then in the workflow (`permissions: id-token: write`) `orb login https://server --github-actions`. The key lives for one hour, and no secret is stored in CI |
| Revocation | `orb admin revoke <email> <key-id>` (or `orb logout`). It takes effect on the next request |
| Transport | HTTPS only; plain HTTP is refused except to localhost. Self-signed servers are pinned with `orb trust` |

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
See [section 3](#3-a-team-server-on-azure). `orb server deploy azure` gets the
template at the release matching your `orb` and runs `azd up`.

### With Docker anywhere

```bash
# Pick your own random invite code; it is the first admin's one-time password.
docker run -d -p 8443:8080 -v orbit-data:/data \
  -e ORB_BOOTSTRAP_ADMIN=you@example.com -e ORB_BOOTSTRAP_INVITE=<your-random-code> \
  ghcr.io/passadis/orbit-server:0.7
orb trust https://localhost:8443          # compare the fingerprint with: docker logs <container>
orb login https://localhost:8443 --invite <your-random-code>
```

The image is distroless (no shell), runs as uid 65532, and is built for
amd64 and arm64 with signed build provenance. All state lives in `/data`.
Its certificate is self-signed for `localhost` unless you set `ORB_DOMAIN` or
provide your own (`ORB_TLS=files`). Behind a TLS-terminating proxy, set
`ORB_TLS=off` and `ORB_TRUST_PROXY=true`. Requests stay signed end to end, so
the proxy can't forge or replay them.

| Server setting | Default |
|---|---|
| `ORB_LISTEN` | `127.0.0.1:8443` (the image uses `0.0.0.0:8080`) |
| `ORB_DATA_DIR` | `orbit-data` (the image uses `/data`) |
| `ORB_TLS` | `self-signed` (`files` with `ORB_TLS_CERT`/`ORB_TLS_KEY`, or `off`) |
| `ORB_DOMAIN` | `localhost`: the name in the self-signed certificate |
| `ORB_TRUST_PROXY` | `false`: set `true` behind a TLS-terminating proxy |
| `ORB_BOOTSTRAP_ADMIN` / `ORB_BOOTSTRAP_INVITE` | first admin and their one-time code (ignored once used) |
| `ORB_OIDC_ISSUER` / `ORB_OIDC_CLIENT_ID` / `ORB_OIDC_ADMINS` / `ORB_OIDC_AUTO_PROVISION` | SSO |
| `ORB_MAX_REQUEST_BYTES` | 64 MiB |
| `ORB_WEB_ROOT` | web admin UI directory (set in the image) |

## How it works

- **Objects** are commits, trees, files and chunks, keyed by the Keccak-256 of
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
- **AI**: `orb mcp`; `orb ai setup` supports Claude, OpenAI-compatible
  endpoints (including local Ollama) and Azure OpenAI.
- **Install**: `get.orbitvcs.com` one-liners, SHA-256 verified, for Linux,
  macOS and Windows (x64 and ARM64); a signed multi-arch server image on GHCR.
- **Migration**: v0.6 repositories are read as-is. Users from a v0.6 server are
  imported. Each user then enrolls a device with `orb admin invite`.

### v0.6.0: Security hardening, one-line install, on-demand server
### v0.5.0: HTTPS management plane
### v0.4.5: Email-based namespaces and AI queries

---

*Built by K. Passadis in Rust. MIT License.*
