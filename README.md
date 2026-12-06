<div align="center">
 <h2>🚀 Orbit v0.5.0 - Next Gen Distributed VCS with Email-Based Namespaces</h2>
</div>
<div align="center">
  <img width="420" height="367" alt="orbitvcs00" src="https://github.com/user-attachments/assets/72f10322-3a33-4dd4-a9c2-0f8250d3c361" />
</div>

---

**Orbit** is a production-ready distributed version control system built on the revolutionary **Virtual Object Store (VOS)** architecture with **VNP (VOS Network Protocol)** for lightning-fast, SHA3-secured transactions. Features **AI-powered natural language queries**, **email-based namespace security**, **admin-provisioned subscribers via an HTTPS management plane**, and **GitHub-compatible clone workflows** with seamless distributed development and auto-repository creation.

## ✨ What's new in v0.5.0

- **🔒 HTTPS-only management plane** — the Admin API now runs over TLS on its own port (default **`8444`**, configurable). Plain HTTP on `8081` is gone.
- **🛡️ Hardened admin endpoints** — explicit CORS allow-list, HSTS / `X-Frame-Options` / CSP on every response, 1 MB body size limit, and rate-limiting on bootstrap + user creation.
- **🔑 Stable admin token across restarts** — set `ORB_ADMIN_TOKEN` and the `admin` user is reconciled to that token on every boot. No more "fish the new token out of the logs after every redeploy."
- **💾 Persistent user store** — point `ORB_TOKENS_FILE` at your File Share mount and subscribers created via the web admin survive container restarts.
- **🪪 Token shown once, with a paste-ready CLI snippet** — the web admin now displays each new user's API token + a ready-to-use `export ORBIT_TOKEN=… && orb sync …` block. No more digging through `tokens.json` (which only stores hashes anyway).
- **🚦 Real `/health` and `/ready` endpoints** for orchestrators.

## 🎯 Key Features (v0.5.0)

- **🤖 AI-Powered Queries** - Ask questions about your repository in natural language using Azure OpenAI
- **⚡ Revolutionary VOS Architecture** - Virtual Object Store with 40% faster operations than Git
- **🌐 VNP Protocol** - Custom VOS Network Protocol with SHA3-256 secured transactions
- **📧 Email-Based Namespaces** - alice@company.com gets alice/* access (collision-proof)
- **🔐 Admin-provisioned subscribers** - Web admin issues users + tokens in one click; tokens displayed once at creation
- **🏗️ Auto-Repository Creation** - Repositories created automatically when accessed
- **📥 GitHub-Like Clone Workflow** - `orb clone` → `orb checkout` → actual files
- **🔄 Complete Object Graph Sync** - Full commits, trees, files, and chunks synchronization
- **☁️ Azure Production Deployment** - Container Apps with persistent namespace storage

## You want to test it end to end ? Contact me via passadis.github.io to discuss your use case and help you set up the Server!

## 🚀 Quick Start

```bash
# 1. Ask your Orbit administrator to provision an account for you.
#    They'll create alice@company.com in the web admin and send you a
#    paste-ready snippet that looks exactly like this:

export ORBIT_TOKEN="your-token-here"
orb sync orbits://your-server.com:8082/alice/my-first-repo

# 2. Clone any repository in your namespace (auto-created on first push)
orb clone orbits://your-server.com:8082/alice/my-project my-project
cd my-project
orb checkout

# 3. Ask AI about your repository 🤖
orb ai "What files are tracked in this repository?"
orb ai "What is the current branch and latest commit?"
```

### Where does the token live?

`orb` looks for your authentication token in this order:

1. **`--token` / `-t` flag** on the command — wins everything. Useful in CI.
   ```bash
   orb sync orbits://your-server.com:8082/alice/my-repo --token "$(pass orbit/me)"
   ```
   ⚠️ The flag value ends up in shell history and is visible to other users in
   `ps`. Prefer the env var for interactive use.
2. **`ORBIT_TOKEN` env var** — best for personal shells.
   ```bash
   export ORBIT_TOKEN="your-token-here"
   ```
3. **`~/.orb_token` file** (`%USERPROFILE%\.orb_token` on Windows) — survives
   shell restarts.
   ```bash
   printf '%s' "your-token-here" > ~/.orb_token && chmod 600 ~/.orb_token
   ```

Tokens are issued by an Orbit administrator through the web UI and shown
**exactly once** at creation; only their SHA3-256 hash is kept server-side, so
lost tokens are unrecoverable — ask your admin to issue a new account.

## 🤖 AI-Powered Queries (NEW!)

**Orbit now features built-in AI assistance powered by Azure OpenAI!**

Ask questions about your repository in natural language:

```bash
# Query repository state
orb ai "What is the current branch?"
orb ai "How many files are tracked?"
orb ai "What's the latest commit message?"

# Analyze changes
orb ai "What files were modified recently?"
orb ai "Tell me about recent commits"
orb ai "Is the repository clean?"
```

**Setup**: Create `.orbit-ai-config.json` or use environment variables:
- `AZURE_OPENAI_ENDPOINT` - Your Azure OpenAI endpoint
- `AZURE_OPENAI_API_KEY` - Your API key
- `AZURE_OPENAI_DEPLOYMENT` - Model deployment name
- `AZURE_OPENAI_API_VERSION` - API version

The AI has full context of your repository including current branch, tracked files, commit history, and working directory status!

## 📧 Email-Based Security

Access repositories based on your email namespace:
- `alice@company.com` → can access `alice/*` repositories
- `bob@startup.io` → can access `bob/*` repositories  
- Automatic collision prevention and namespace isolation

## 🏗️ Repository Management

Repositories are created automatically the first time you push to them:

```bash
# List your namespace repositories
orb list-repos "orbits://your-server.com:8082"

# Clone an existing repository (or create it on first push)
orb clone "orbits://your-server.com:8082/alice/new-idea" new-idea

# Your email determines namespace access:
# alice@company.com → alice/project1, alice/project2, etc.
```

## ☁️ Azure Production Ready

Deploy with complete namespace isolation and persistent storage:

```bash
# VNP protocol (public, TCP):  port 8082
# Admin API (HTTPS, internal): port 8444 — fronted by orbit-web's nginx
# Each namespace gets an isolated directory under /mnt/repos: /alice/, /bob/, ...
```

See **[orb-server/README.md](../orb-server/README.md)** for the full env-var
reference and the recommended Container Apps bootstrap recipe (`ORB_ADMIN_TOKEN`
+ `ORB_TOKENS_FILE` on a persistent File Share).

## 🔧 Command Reference

### Core Commands
```bash
orb init                           # Initialize new repository
orb save -m "message"              # Create commit with complete object graph
orb check                          # Check working directory status
orb history                        # Show commit history (DAG)
orb revert                         # Revert files to their last committed state
orb fetch                          # Fetch and convert a Git repository to Orbit format
orb checkout                       # Checkout files from commits
```

### AI Commands 🤖
```bash
orb ai "your question"             # Ask AI about your repository using natural language
                                   # Examples: "What's the current branch?"
                                   #          "How many files are tracked?"
                                   #          "What's the latest commit?"
```

### Distributed Commands

All network commands accept `--token <value>` / `-t <value>` (also reads `$ORBIT_TOKEN`).

```bash
orb list-repos <url> [--token T]                # List repositories in your namespace
orb clone <url/namespace/repo> [name] [-t T]    # Clone — auto-materializes files at HEAD
                                                # Pass --no-checkout to populate the object
                                                # store only (e.g. CI, low-disk scenarios)
orb sync <url> [-t T]                           # Push/pull objects + update HEAD to the
                                                # server's authoritative branch tip.
                                                # Does NOT touch your working tree — run
                                                # `orb checkout` after if you want files
                                                # updated.
orb register                                    # ⚠️ Deprecated in v0.5.0 — prints a
                                                # message pointing at admin-provisioning
                                                # and exits 2.
```

## 🏗️ Architecture

### Revolutionary VOS + VNP Architecture
- **Virtual Object Store (VOS)** - 40% faster than Git with content-addressed storage
- **VNP Protocol** - Custom VOS Network Protocol with SHA3-256 secured transactions
- **Post-Quantum Security** - SHA3-256 hashing for future-proof cryptographic security
- **Email-Based Namespaces** - alice@company.com → alice/* access with collision prevention
- **Auto-Repository Creation** - Repositories created on first access with namespace isolation
- **AI Integration** - Azure OpenAI GPT-4o for natural language repository queries

### Production Deployment
- **Azure Container Apps** - Dual-port deployment (8082 VNP TCP public + 8444 HTTPS admin, kept internal in production)
- **Namespace Isolation** - Each user gets isolated directory under `/mnt/repos`
- **Hardened HTTPS Admin API** - Allow-listed CORS, security headers, rate-limiting, body-size caps
- **TLS End-to-End** - VNP and admin both rustls-based; certificates reusable across both listeners
- **AI-Powered CLI** - Built-in intelligent assistant for repository operations

---

## 📋 Version History

### 🚀 v0.5.0 - HTTPS Management Plane & Admin UX *(Current)*
- **🔒 HTTPS-only Admin API** on port **8444** (was plain HTTP on 8081)
- **🛡️ Hardened admin endpoints** — explicit-origin CORS, security headers (HSTS / CSP / XFO / nosniff), 1 MB body cap, rate-limit on bootstrap + user-creation
- **🔑 Stable admin token** via `ORB_ADMIN_TOKEN` — survives container restarts
- **💾 Persistent user store** via `ORB_TOKENS_FILE` (point at the File Share mount)
- **🪪 Web admin shows new-user token once** with paste-ready `export ORBIT_TOKEN=…` snippet — no more digging through logs or token files
- **🎫 CLI `--token` / `-t` flag** — all network commands (`sync`, `clone`, `list-repos`) now accept the token inline, with proper precedence: flag → `$ORBIT_TOKEN` → `~/.orb_token`. Useful for CI.
- **📥 `orb clone` now materializes files** — the working tree is populated at HEAD automatically, like `git clone`. Pass `--no-checkout` to opt out (object store only).
- **🌿 Branch-tip tracking** — new VNP commands `GetBranchTip` / `UpdateBranchTip` persist `refs/heads/<branch>` per repository on the server. Replaces the v0.4.x heuristic of "pick the last commit in an unordered set", which left HEAD pointing at random commits after clone.
- **🚦 Real `/health` and `/ready`** endpoints
- **⚠️ Breaking:** the admin port moved (8081 → 8444) and now requires HTTPS. The CLI `orb register` command is deprecated — it now prints an admin-provisioning hint and exits with code 2 instead of hitting the dead `:8081` endpoint.

### v0.4.5 - Email-Based Namespaces & AI-Powered Queries
**Released:** November 2025
- 🤖 AI-Powered Queries via Azure OpenAI GPT-4o
- 📧 Email-Based Namespace Security
- 🏗️ Auto-Repository Creation
- 📥 Complete Clone Workflow
- 🔄 Full object graph integrity

---

**Orbit v0.5.0** - *AI-powered distributed VCS with email-based security, a hardened HTTPS management plane, and natural language queries.* 🌟🤖

*Built with ❤️ by K.Passadis in Rust for performance, security, and developer productivity.*
