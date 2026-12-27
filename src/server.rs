//! `orb server`: run an Orbit server on this machine on demand, or deploy one.
//!
//!   orb server start [--port 8443] [--public] [--foreground]
//!   orb server status | stop | logs
//!   orb server deploy azure [--path .] [--ref vX.Y.Z]
//!       -> azd up; an empty/new path first gets the repo cloned at this orb's release tag
//!
//! The first start makes you the server's administrator: it arms a one-time
//! bootstrap invite, pins the server's self-signed certificate, and enrolls
//! this device with a fresh Ed25519 key. No password or token is ever stored.
//! Everything lives in a per-user data dir (`orb server status` prints it).

use clap::Subcommand;
use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

type R<T> = Result<T, Box<dyn Error>>;

pub const AZD_TEMPLATE: &str = "passadis/orbit";

#[derive(Subcommand, Debug)]
pub enum ServerCmd {
    /// Start a local server (background by default) and log in as its admin
    Start {
        #[arg(long, default_value_t = 8443)]
        port: u16,
        /// Run in this terminal instead of the background
        #[arg(long)]
        foreground: bool,
        /// Listen on all interfaces instead of localhost only
        #[arg(long)]
        public: bool,
        /// Admin email for a new server (default: $ORBIT_AUTHOR_EMAIL or <user>@localhost)
        #[arg(long)]
        admin: Option<String>,
    },
    /// Stop the local server
    Stop,
    /// Show whether the local server is running and how to connect
    Status,
    /// Print the last lines of the server log
    Logs,
    /// Deploy a server to Azure Container Apps with azd (Bicep)
    ///
    /// In an empty or new directory, first clones the Orbit repository at this
    /// orb's own release tag, so the server matches the CLI.
    Deploy {
        #[arg(value_parser = ["azure"])]
        target: String,
        /// Directory with the template (a checkout of the Orbit repository), or an empty/new one to clone it into
        #[arg(long, default_value = ".")]
        path: PathBuf,
        /// Tag or branch to clone when the directory has no template (default: this orb's release, e.g. v0.7.1)
        #[arg(long = "ref", value_name = "REF")]
        git_ref: Option<String>,
    },
}

fn data_dir() -> R<PathBuf> {
    if let Some(dir) = std::env::var_os("ORBIT_SERVER_HOME") {
        return Ok(PathBuf::from(dir));
    }
    Ok(dirs::data_local_dir().ok_or("no user data directory")?.join("orbit").join("server"))
}

struct Paths {
    dir: PathBuf,
}

impl Paths {
    fn cert(&self) -> PathBuf {
        self.dir.join("tls").join("server.crt")
    }
    fn pid(&self) -> PathBuf {
        self.dir.join("server.pid")
    }
    fn log(&self) -> PathBuf {
        self.dir.join("server.log")
    }
    fn port(&self) -> PathBuf {
        self.dir.join("port")
    }
    fn invite(&self) -> PathBuf {
        self.dir.join("bootstrap-invite")
    }
    fn port_value(&self) -> u16 {
        std::fs::read_to_string(self.port()).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(8443)
    }
    fn origin(&self) -> String {
        format!("https://localhost:{}", self.port_value())
    }
}

/// orb-server next to the running orb binary, else on PATH.
fn server_binary() -> R<PathBuf> {
    let name = if cfg!(windows) { "orb-server.exe" } else { "orb-server" };
    if let Some(dir) = std::env::current_exe()?.parent() {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            if dir.join(name).is_file() {
                return Ok(dir.join(name));
            }
        }
    }
    Err("orb-server not found next to orb or on PATH. Reinstall with the installer, which ships both binaries.".into())
}

fn invite_code() -> R<String> {
    const A: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let mut b = [0u8; 20];
    getrandom::getrandom(&mut b).map_err(|e| format!("no OS randomness: {}", e))?;
    let s: String = b.iter().map(|x| A[(*x as usize) % 32] as char).collect();
    Ok(format!("{}-{}-{}-{}", &s[..5], &s[5..10], &s[10..15], &s[15..]))
}

fn write_private(path: &Path, contents: &str) -> R<()> {
    std::fs::write(path, contents)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

fn read_pid(p: &Paths) -> Option<u32> {
    std::fs::read_to_string(p.pid()).ok()?.trim().parse().ok()
}

fn alive(pid: u32) -> bool {
    if cfg!(windows) {
        Command::new("tasklist")
            .args(["/FI", &format!("PID eq {}", pid), "/NH"])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).contains(&pid.to_string()))
            .unwrap_or(false)
    } else {
        Command::new("kill").args(["-0", &pid.to_string()]).stderr(Stdio::null()).status().map_or(false, |s| s.success())
    }
}

async fn wait_for_port(port: u16) -> bool {
    for _ in 0..75 {
        if tokio::net::TcpStream::connect(("127.0.0.1", port)).await.is_ok() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    false
}

fn default_admin() -> String {
    if let Ok(e) = std::env::var("ORBIT_AUTHOR_EMAIL") {
        if orbit_core::names::is_valid_email(&e) {
            return e.to_ascii_lowercase();
        }
    }
    let user = std::env::var("USER").or_else(|_| std::env::var("USERNAME")).unwrap_or_else(|_| "admin".into());
    let clean: String = user.to_ascii_lowercase().chars().filter(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-' || *c == '_').collect();
    format!("{}@localhost", if clean.is_empty() { "admin".into() } else { clean })
}

fn print_connect_help(p: &Paths) {
    let origin = p.origin();
    println!("   API + web:  {}", origin);
    println!("   Data:       {}", p.dir.display());
    if let Ok(der) = std::fs::read(p.cert()).map_err(|e| e.to_string()).and_then(|pem| first_cert_der(&pem)) {
        println!("   TLS:        SHA-256 {}", crate::client_tls::fingerprint(&der));
    }
    println!();
    println!("   orb whoami");
    println!("   orb admin create teammate@example.com     # prints a one-time invite");
    println!("   orb sync {}/<namespace>/<repo>", origin);
}

fn first_cert_der(pem: &[u8]) -> Result<Vec<u8>, String> {
    {
    use rustls::pki_types::{pem::PemObject, CertificateDer};
    CertificateDer::pem_slice_iter(pem).next().ok_or("no certificate")?.map(|c| c.as_ref().to_vec()).map_err(|e| e.to_string())
    }
}

pub async fn run(cmd: ServerCmd) -> R<()> {
    let p = Paths { dir: data_dir()? };
    match cmd {
        ServerCmd::Start { port, foreground, public, admin } => start(&p, port, foreground, public, admin).await,
        ServerCmd::Stop => stop(&p),
        ServerCmd::Status => {
            match read_pid(&p).filter(|pid| alive(*pid)) {
                Some(pid) => {
                    println!("🟢 Orbit server running (pid {})", pid);
                    print_connect_help(&p);
                }
                None => println!("⚪ Orbit server is not running. Start it with: orb server start"),
            }
            Ok(())
        }
        ServerCmd::Logs => {
            let log = std::fs::read_to_string(p.log()).map_err(|_| "no server log yet")?;
            for line in log.lines().rev().take(40).collect::<Vec<_>>().into_iter().rev() {
                println!("{}", line);
            }
            Ok(())
        }
        ServerCmd::Deploy { target: _, path, git_ref } => deploy_azure(&path, git_ref),
    }
}

async fn start(p: &Paths, port: u16, foreground: bool, public: bool, admin: Option<String>) -> R<()> {
    if let Some(pid) = read_pid(p).filter(|pid| alive(*pid)) {
        println!("🟢 Already running (pid {})", pid);
        print_connect_help(p);
        return Ok(());
    }
    let bin = server_binary()?;
    std::fs::create_dir_all(&p.dir)?;
    std::fs::write(p.port(), port.to_string())?;
    let admin = admin.unwrap_or_else(default_admin).to_ascii_lowercase();
    if !orbit_core::names::is_valid_email(&admin) {
        return Err(format!("{} is not a valid admin email (use --admin you@example.com)", admin).into());
    }
    // A fresh server gets a one-time invite for its admin; once used the
    // server remembers it and ignores it on later starts.
    let first_run = !p.dir.join("users.json").exists();
    if first_run && !p.invite().exists() {
        write_private(&p.invite(), &invite_code()?)?;
    }
    let invite = std::fs::read_to_string(p.invite()).ok().map(|s| s.trim().to_string());

    let mut cmd = Command::new(&bin);
    cmd.current_dir(&p.dir)
        .env("ORB_LISTEN", format!("{}:{}", if public { "0.0.0.0" } else { "127.0.0.1" }, port))
        .env("ORB_DATA_DIR", &p.dir)
        .env("ORB_TLS", "self-signed")
        .env("ORB_DOMAIN", "localhost");
    if let Some(code) = &invite {
        cmd.env("ORB_BOOTSTRAP_ADMIN", &admin).env("ORB_BOOTSTRAP_INVITE", code);
    }
    if let Some(web) = web_root() {
        cmd.env("ORB_WEB_ROOT", web);
    }

    if foreground {
        if let Some(code) = &invite {
            println!("🔑 Admin {}: log in from another terminal with  orb login https://localhost:{} --invite {}", admin, port, code);
        }
        println!("🚀 Starting {} in the foreground (Ctrl+C to stop)", bin.display());
        let status = cmd.status()?;
        return if status.success() { Ok(()) } else { Err(format!("orb-server exited with {}", status).into()) };
    }

    let log = std::fs::File::create(p.log())?;
    cmd.stdin(Stdio::null()).stdout(log.try_clone()?).stderr(log);
    #[cfg(windows)]
    {
        // Windows hands every inheritable handle to the child, including a
        // pipe our caller attached to stdout (`orb server start | grep`): the
        // pipe would then stay open for the server's lifetime and the caller
        // would never see EOF. Make our std handles non-inheritable first.
        extern "system" {
            fn GetStdHandle(n: u32) -> *mut std::ffi::c_void;
            fn SetHandleInformation(h: *mut std::ffi::c_void, mask: u32, flags: u32) -> i32;
        }
        const HANDLE_FLAG_INHERIT: u32 = 1;
        for n in [-10i32, -11, -12] {
            // SAFETY: plain Win32 calls on this process's own std handles.
            unsafe {
                let h = GetStdHandle(n as u32);
                if !h.is_null() && h as isize != -1 {
                    SetHandleInformation(h, HANDLE_FLAG_INHERIT, 0);
                }
            }
        }
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }
    let child = cmd.spawn()?;
    std::fs::write(p.pid(), child.id().to_string())?;

    if !wait_for_port(port).await || !alive(child.id()) {
        let log = std::fs::read_to_string(p.log()).unwrap_or_default();
        let tail: Vec<_> = log.lines().rev().take(15).collect();
        return Err(format!("orb-server did not come up. Last log lines:\n{}", tail.into_iter().rev().collect::<Vec<_>>().join("\n")).into());
    }
    println!("🚀 Orbit server started (pid {})", child.id());

    // The certificate was generated on this machine: pin it without asking.
    let der = first_cert_der(&std::fs::read(p.cert())?)?;
    crate::client_tls::pin("localhost", port, &der)?;

    if let Some(code) = invite {
        if crate::remote::load_credential(&p.origin()).is_none() {
            crate::remote::login(crate::remote::LoginArgs {
                server: p.origin(),
                invite: Some(code),
                device: None,
                github_actions: false,
                ttl: None,
            })
            .await?;
        }
        let _ = std::fs::remove_file(p.invite());
    }
    print_connect_help(p);
    Ok(())
}

/// The web admin build next to the binaries (installed as `web/`), if any.
fn web_root() -> Option<PathBuf> {
    if let Some(w) = std::env::var_os("ORB_WEB_ROOT") {
        return Some(PathBuf::from(w));
    }
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    [dir.join("web"), dir.join("..").join("share").join("orbit").join("web")].into_iter().find(|d| d.join("index.html").is_file())
}

fn stop(p: &Paths) -> R<()> {
    let Some(pid) = read_pid(p).filter(|pid| alive(*pid)) else {
        println!("⚪ Orbit server is not running");
        let _ = std::fs::remove_file(p.pid());
        return Ok(());
    };
    let ok = if cfg!(windows) {
        Command::new("taskkill").args(["/PID", &pid.to_string(), "/F"]).stdout(Stdio::null()).status()?.success()
    } else {
        Command::new("kill").arg(pid.to_string()).status()?.success()
    };
    if !ok {
        return Err(format!("could not stop pid {}", pid).into());
    }
    let _ = std::fs::remove_file(p.pid());
    println!("🛑 Orbit server stopped");
    Ok(())
}

/// The GitHub repository holding the azd template: `ORBIT_REPO` (as for the
/// installers, so a fork can point at itself), else upstream.
fn template_repo() -> String {
    std::env::var("ORBIT_REPO").ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| AZD_TEMPLATE.to_string())
}

/// This orb's release tag: the template version that matches it.
fn release_tag() -> String {
    format!("v{}", env!("CARGO_PKG_VERSION"))
}

/// The version in azure.yaml's `template: orbit@X.Y.Z`, if present.
fn template_version(azure_yaml: &str) -> Option<String> {
    azure_yaml.lines().find_map(|l| l.trim().strip_prefix("template: orbit@").map(|v| v.trim().to_string()))
}

fn is_empty_dir(path: &Path) -> R<bool> {
    if !path.exists() {
        return Ok(true);
    }
    Ok(path.is_dir() && path.read_dir()?.next().is_none())
}

/// Clone the template at `git_ref` into `path` (new or empty). A git clone, not
/// `azd init`, so a later upgrade is `git checkout <new tag>` in place.
fn fetch_template(path: &Path, git_ref: &str) -> R<()> {
    let repo = template_repo();
    let url = format!("https://github.com/{}.git", repo);
    println!("📦 Getting the Orbit {} template from {} into {}", git_ref, repo, path.display());
    let status = Command::new("git")
        .args(["-c", "advice.detachedHead=false", "clone", "--quiet", "--branch", git_ref, &url])
        .arg(path)
        .status()
        .map_err(|_| "git is not installed (needed to get the template): https://git-scm.com/downloads")?;
    if !status.success() {
        return Err(format!(
            "could not clone {} at {}. If that isn't a published release, choose one with --ref (e.g. --ref v0.7.0, or --ref main for the newest code).",
            repo, git_ref
        )
        .into());
    }
    Ok(())
}

fn deploy_azure(path: &Path, git_ref: Option<String>) -> R<()> {
    let azd = if cfg!(windows) { "azd.exe" } else { "azd" };
    if Command::new(azd).arg("version").stdout(Stdio::null()).status().is_err() {
        return Err("Azure Developer CLI (azd) is not installed: https://aka.ms/azd-install".into());
    }
    let ours = env!("CARGO_PKG_VERSION");
    match std::fs::read_to_string(path.join("azure.yaml")) {
        Err(_) if is_empty_dir(path)? => fetch_template(path, &git_ref.unwrap_or_else(release_tag))?,
        Err(_) => {
            return Err(format!(
                "no azure.yaml in {} and it isn't empty. Deploy from a new folder:\n   orb server deploy azure --path orbit-azure\nor run this in a checkout of {}.",
                path.display(),
                template_repo()
            )
            .into())
        }
        Ok(yaml) => {
            if let Some(theirs) = template_version(&yaml).filter(|v| v != ours) {
                println!(
                    "⚠️  {} holds the Orbit {} template, but this orb is {}: azd deploys {}'s server.\n   To deploy {} instead, run in that folder: git fetch --tags && git checkout v{}",
                    path.display(),
                    theirs,
                    ours,
                    theirs,
                    ours,
                    ours
                );
            }
        }
    }
    println!("☁️  Running `azd up` in {} (provisions Container Apps + Azure Files + Key Vault, builds and deploys)", path.display());
    let status = Command::new(azd).arg("up").current_dir(path).status()?;
    if !status.success() {
        return Err("azd up failed".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_template_version() {
        let yaml = "name: orbit\nmetadata:\n  template: orbit@0.7.1\nservices:\n";
        assert_eq!(template_version(yaml).as_deref(), Some("0.7.1"));
        assert_eq!(template_version("name: orbit\n"), None);
    }

    #[test]
    fn release_tag_is_the_crate_version() {
        assert_eq!(release_tag(), format!("v{}", env!("CARGO_PKG_VERSION")));
    }
}
