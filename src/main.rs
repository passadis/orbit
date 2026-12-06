use clap::{Args, Parser, Subcommand};
use std::error::Error;

mod admin;
mod ai;
mod client_tls;
mod fetch;
mod history;
mod ignore;
mod index;
mod mcp;
mod objects;
mod remote;
mod repo;
mod server;
mod status;
mod sync;
mod vos;

type R<T> = Result<T, Box<dyn Error>>;

#[derive(Parser, Debug)]
#[command(
    author = "Orbit Development Team",
    version,
    about = "Orbit: content-addressed version control with signed, token-free sync.",
    long_about = "Orbit stores snapshots in a content-addressed object store (Keccak-256 ids, \
                  zstd, content-defined chunking for large files) and syncs over HTTPS. \
                  Each device holds its own Ed25519 key and signs every request (RFC 9421); \
                  there are no tokens or passwords to leak."
)]
struct OrbCli {
    /// Skip TLS certificate verification (unsafe; for throwaway test servers).
    /// Prefer `orb trust <url>` or ORBIT_CA_CERT for a self-signed server.
    #[arg(long, global = true)]
    insecure: bool,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Initialize a new Orbit repository in the current directory
    Init,
    /// Save changes to the repository, creating a new commit
    Save {
        #[arg(short, long, help = "Commit message describing the changes")]
        message: String,
    },
    /// Check the status of the working directory
    #[command(alias = "status")]
    Check,
    /// Show the commit history
    #[command(alias = "log")]
    History,
    /// Revert files to their last committed state
    Revert {
        #[arg(help = "Files to revert to HEAD state")]
        files: Vec<String>,
    },
    /// Import a Git repository into Orbit format
    Fetch {
        #[arg(help = "Git repository URL (e.g., https://github.com/user/repo.git)")]
        url: String,
        #[arg(short, long, help = "Target directory name")]
        target: Option<String>,
    },
    /// Synchronize with the remote: fetch, fast-forward or merge, then push
    Sync {
        /// https://server/<namespace>/<repo>; remembered after the first sync
        url: Option<String>,
        /// Overwrite the remote branch even if it has commits you don't have
        #[arg(long)]
        force: bool,
    },
    /// Write a commit's files into the working directory (default HEAD)
    Checkout {
        commit_id: Option<String>,
    },
    /// Clone a repository from an Orbit server
    Clone {
        /// https://server/<namespace>/<repo>
        url: String,
        directory: Option<String>,
        #[arg(long, help = "Skip writing files after clone")]
        no_checkout: bool,
    },
    /// List repositories you can access on a server
    ListRepos {
        /// Server URL (default: this repository's remote, or your only login)
        server: Option<String>,
    },
    /// Enroll this device with a server: invite code, SSO, or CI identity
    Login {
        /// Server URL, e.g. https://orbit.example.com
        server: String,
        /// One-time invite code from an administrator (or $ORBIT_INVITE)
        #[arg(long)]
        invite: Option<String>,
        /// Name shown for this device in `orb admin users`
        #[arg(long)]
        device: Option<String>,
        /// In GitHub Actions: exchange the job's OIDC token for a short-lived key
        #[arg(long)]
        github_actions: bool,
        /// Key lifetime in seconds (default: no expiry for people, 1h for CI)
        #[arg(long)]
        ttl: Option<u64>,
    },
    /// Revoke this device's key on a server and delete it locally
    Logout {
        server: String,
    },
    /// Show who you are on each server you are logged in to
    Whoami {
        server: Option<String>,
    },
    /// Pin a server's self-signed certificate after checking its fingerprint
    Trust {
        /// Server URL, e.g. https://orbit.example.com:8443
        url: String,
        /// Expected SHA-256 fingerprint; pins only on a match
        #[arg(long)]
        fingerprint: Option<String>,
        /// Pin without asking (only when you obtained the fingerprint another way)
        #[arg(long, short = 'y')]
        yes: bool,
    },
    /// Administer a server: users, invites, keys, grants, CI trust
    Admin {
        /// Server URL (default: this repository's remote, or your only login)
        #[arg(long, global = true)]
        server: Option<String>,
        #[command(subcommand)]
        cmd: admin::AdminCmd,
    },
    /// Serve this repository to AI clients over the Model Context Protocol (stdio)
    Mcp,
    /// Ask an AI model about your repository (`orb ai setup` to connect one)
    Ai(AiArgs),
    /// Run an Orbit server on this machine, or deploy one to Azure
    Server {
        #[command(subcommand)]
        action: server::ServerCmd,
    },
}

#[derive(Args, Debug)]
#[command(args_conflicts_with_subcommands = true)]
struct AiArgs {
    #[command(subcommand)]
    cmd: Option<AiCmd>,
    /// Your question, e.g. orb ai "what changed in the last commit?"
    question: Option<String>,
}

#[derive(Subcommand, Debug)]
enum AiCmd {
    /// Connect a model: Claude, a local Ollama model, or any OpenAI-compatible endpoint
    Setup {
        #[arg(long, help = "anthropic | ollama | openai | azure")]
        provider: Option<String>,
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        base_url: Option<String>,
        #[arg(long, help = "Environment variable that holds the API key")]
        api_key_env: Option<String>,
    },
    /// Show the configured model and send a test request
    Status,
}

/// Context sent to the model: branch, tracked file paths (not contents),
/// recent commit messages, and an unsaved-changes summary.
fn build_repo_context() -> R<ai::RepoContext> {
    const MAX_FILES: usize = 300;
    let index = index::VosIndex::load().unwrap_or_else(|_| index::VosIndex::new());
    let mut files: Vec<String> = index.entries.keys().cloned().collect();
    files.sort();
    let total_files = files.len();
    files.truncate(MAX_FILES);
    Ok(ai::RepoContext {
        current_branch: repo::get_current_branch().unwrap_or_else(|_| "main".into()),
        files,
        total_files,
        recent_commits: repo::get_recent_commits(10)?,
        status: if total_files == 0 { "no commits yet".into() } else { format!("{} tracked files", total_files) },
    })
}

async fn run(cli: OrbCli) -> R<()> {
    let insecure = cli.insecure || std::env::var("ORBIT_INSECURE_SKIP_VERIFY").map_or(false, |v| v == "1");
    match cli.command {
        Commands::Init => repo::init()?,
        Commands::Save { message } => {
            repo::save_snapshot(&message)?;
        }
        Commands::Check => status::check_status()?,
        Commands::History => history::show_history()?,
        Commands::Revert { files } => history::revert_files(files)?,
        Commands::Fetch { url, target } => fetch::fetch_git_repository(&url, target.as_deref())?,
        Commands::Sync { url, force } => sync::sync(sync::SyncArgs { url, force, insecure }).await?,
        Commands::Checkout { commit_id } => sync::checkout(commit_id.as_deref())?,
        Commands::Clone { url, directory, no_checkout } => sync::clone(&url, directory.as_deref(), insecure, no_checkout).await?,
        Commands::ListRepos { server } => sync::list_repos(server.as_deref(), insecure).await?,
        Commands::Login { server, invite, device, github_actions, ttl } => {
            remote::login(remote::LoginArgs { server, invite, device, github_actions, ttl, insecure }).await?
        }
        Commands::Logout { server } => remote::logout(&server, insecure).await?,
        Commands::Whoami { server } => remote::whoami(server.as_deref(), insecure).await?,
        Commands::Trust { url, fingerprint, yes } => client_tls::trust(&url, fingerprint.as_deref(), yes).await?,
        Commands::Admin { server, cmd } => admin::run(server.as_deref(), insecure, cmd).await?,
        Commands::Mcp => mcp::serve()?,
        Commands::Ai(AiArgs { cmd: Some(AiCmd::Setup { provider, model, base_url, api_key_env }), .. }) => {
            ai::setup(ai::SetupArgs { provider, model, base_url, api_key_env }).await?
        }
        Commands::Ai(AiArgs { cmd: Some(AiCmd::Status), .. }) => ai::status().await?,
        Commands::Ai(AiArgs { question: Some(q), .. }) => {
            let cfg = ai::AiConfig::resolve()?;
            let ctx = build_repo_context()?;
            println!("🤖 {}", ai::ask(&cfg, &q, &ctx).await?);
        }
        Commands::Ai(_) => return Err("usage: orb ai \"<question>\" | orb ai setup | orb ai status".into()),
        Commands::Server { action } => server::run(action).await?,
    }
    Ok(())
}

#[tokio::main]
async fn main() {
    if std::env::var_os("ORBIT_TOKEN").is_some() {
        eprintln!("ℹ️  ORBIT_TOKEN is ignored since v0.7: devices enroll once with `orb login <server> --invite <CODE>`");
    }
    let cli = OrbCli::parse();
    if let Err(e) = run(cli).await {
        eprintln!("❌ {}", e);
        std::process::exit(1);
    }
}
