//! `orb ai`: ask a language model about the current repository.
//!
//! Provider-neutral. Supported backends:
//!   anthropic   Claude via the Messages API (api.anthropic.com)
//!   openai      Any OpenAI-compatible /chat/completions endpoint:
//!               OpenAI, Ollama, LM Studio, vLLM, OpenRouter, Azure OpenAI v1
//!   azure       Azure OpenAI deployment URLs with api-version (legacy setup)
//!
//! Configuration lives in the user's config dir (never the working directory,
//! so a cloned repository cannot redirect requests or keys):
//!   Linux  ~/.config/orbit/ai.json     macOS  ~/Library/Application Support/orbit/ai.json
//!   Windows %APPDATA%\orbit\ai.json
//! Keys are referenced by environment variable name, not stored, unless the
//! user explicitly chooses to store one (the file is then made owner-only).

use serde::{Deserialize, Serialize};
use std::error::Error;
use std::io::{BufRead, Write};
use std::path::PathBuf;

type R<T> = Result<T, Box<dyn Error>>;

const ANTHROPIC_DEFAULT_MODEL: &str = "claude-opus-5-5";
const ANTHROPIC_VERSION: &str = "2026-10-21";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Anthropic,
    Openai,
    Azure,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct AiConfig {
    pub provider: Provider,
    /// Base URL. anthropic: https://api.anthropic.com ; openai-compatible:
    /// the URL ending in /v1 ; azure: https://<resource>.openai.azure.com
    pub base_url: String,
    /// Model id (anthropic/openai) or deployment name (azure).
    pub model: String,
    /// Name of the environment variable holding the API key. None for
    /// keyless local servers such as Ollama.
    #[serde(default)]
    pub api_key_env: Option<String>,
    /// Stored key (only if the user chose to store it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_version: Option<String>,
}

/// Debug without the stored API key, so `{:?}` can never print it.
impl std::fmt::Debug for AiConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AiConfig")
            .field("provider", &self.provider)
            .field("base_url", &self.base_url)
            .field("model", &self.model)
            .field("api_key_env", &self.api_key_env)
            .field("api_key", &self.api_key.as_ref().map(|_| "<redacted>"))
            .field("api_version", &self.api_version)
            .finish()
    }
}

#[derive(Debug, Serialize)]
pub struct RepoContext {
    pub current_branch: String,
    pub files: Vec<String>,
    pub total_files: usize,
    pub recent_commits: Vec<CommitInfo>,
    pub status: String,
}

#[derive(Debug, Serialize)]
pub struct CommitInfo {
    pub hash: String,
    pub message: String,
    pub author: String,
    pub timestamp: i64,
}

pub fn config_path() -> R<PathBuf> {
    Ok(dirs::config_dir().ok_or("no user config directory")?.join("orbit").join("ai.json"))
}

impl AiConfig {
    /// Resolution order: ORBIT_AI_* env vars > config file > legacy
    /// AZURE_OPENAI_* env vars > legacy ~/.orbit-ai-config.json.
    pub fn resolve() -> R<Self> {
        if let (Ok(provider), Ok(model)) = (std::env::var("ORBIT_AI_PROVIDER"), std::env::var("ORBIT_AI_MODEL")) {
            let provider: Provider = serde_json::from_value(serde_json::Value::String(provider.to_lowercase()))
                .map_err(|_| "ORBIT_AI_PROVIDER must be anthropic, openai or azure")?;
            let base_url = std::env::var("ORBIT_AI_BASE_URL").unwrap_or_else(|_| default_base_url(&provider).to_string());
            return Ok(AiConfig { provider, base_url, model, api_key_env: Some("ORBIT_AI_API_KEY".into()), api_key: None, api_version: None });
        }
        let path = config_path()?;
        if path.exists() {
            return Ok(serde_json::from_str(&std::fs::read_to_string(&path)?)?);
        }
        if let (Ok(endpoint), Ok(_)) = (std::env::var("AZURE_OPENAI_ENDPOINT"), std::env::var("AZURE_OPENAI_API_KEY")) {
            return Ok(AiConfig {
                provider: Provider::Azure,
                base_url: endpoint,
                model: std::env::var("AZURE_OPENAI_DEPLOYMENT").unwrap_or_else(|_| "gpt-4o".into()),
                api_key_env: Some("AZURE_OPENAI_API_KEY".into()),
                api_key: None,
                api_version: std::env::var("AZURE_OPENAI_API_VERSION").ok(),
            });
        }
        if let Some(legacy) = dirs::home_dir().map(|h| h.join(".orbit-ai-config.json")).filter(|p| p.exists()) {
            #[derive(Deserialize)]
            struct Legacy { endpoint: String, api_key: String, deployment_name: String, api_version: String }
            let l: Legacy = serde_json::from_str(&std::fs::read_to_string(legacy)?)?;
            return Ok(AiConfig { provider: Provider::Azure, base_url: l.endpoint, model: l.deployment_name, api_key_env: None, api_key: Some(l.api_key), api_version: Some(l.api_version) });
        }
        Err("No AI model configured. Run `orb ai setup` to connect one.".into())
    }

    fn key(&self) -> R<Option<String>> {
        if let Some(k) = &self.api_key {
            return Ok(Some(k.clone()));
        }
        match &self.api_key_env {
            None => Ok(None),
            Some(var) => std::env::var(var)
                .map(Some)
                .map_err(|_| format!("API key not found: set the {} environment variable", var).into()),
        }
    }

    pub fn save(&self) -> R<PathBuf> {
        let path = config_path()?;
        std::fs::create_dir_all(path.parent().unwrap())?;
        std::fs::write(&path, serde_json::to_string_pretty(self)?)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        }
        Ok(path)
    }

    pub fn describe(&self) -> String {
        // Says where the key comes from, never the key itself.
        let key = match (self.api_key.is_some(), &self.api_key_env) {
            (true, _) => "stored in config".to_string(),
            (false, Some(v)) => format!("${}{}", v, if std::env::var(v).is_ok() { "" } else { " (NOT SET)" }),
            (false, None) => "none (local)".to_string(),
        };
        format!("provider={:?} model={} url={} key={}", self.provider, self.model, self.base_url, key)
    }
}

fn default_base_url(p: &Provider) -> &'static str {
    match p {
        Provider::Anthropic => "https://api.anthropic.com",
        Provider::Openai => "https://api.openai.com/v1",
        Provider::Azure => "",
    }
}

fn system_prompt(ctx: &RepoContext) -> String {
    format!(
        "You are an assistant built into Orbit, a version control system. Answer questions about the \
         user's repository using only the context below; say so when the context does not contain the answer. \
         Be concise.\n\nRepository context (JSON):\n{}",
        serde_json::to_string_pretty(ctx).unwrap_or_default()
    )
}

pub async fn ask(cfg: &AiConfig, question: &str, ctx: &RepoContext) -> R<String> {
    let client = reqwest::Client::builder().timeout(std::time::Duration::from_secs(300)).build()?;
    let key = cfg.key()?;
    let system = system_prompt(ctx);
    let base = cfg.base_url.trim_end_matches('/');

    let resp = match cfg.provider {
        Provider::Anthropic => {
            let body = serde_json::json!({
                "model": cfg.model,
                "max_tokens": 16000,
                "system": system,
                "messages": [{"role": "user", "content": question}],
                // Server-side fallback if the model declines a request.
                "fallbacks": "default",
            });
            client
                .post(format!("{}/v1/messages", base))
                .header("x-api-key", key.ok_or("Anthropic requires an API key")?)
                .header("anthropic-version", ANTHROPIC_VERSION)
                .header("anthropic-beta", "server-side-fallback-2026-07-01")
                .json(&body)
                .send()
                .await?
        }
        Provider::Openai | Provider::Azure => {
            let body = serde_json::json!({
                "model": cfg.model,
                "messages": [
                    {"role": "system", "content": system},
                    {"role": "user", "content": question}
                ],
            });
            let mut req = if cfg.provider == Provider::Azure {
                let v = cfg.api_version.clone().unwrap_or_else(|| "2024-10-21".into());
                client.post(format!("{}/openai/deployments/{}/chat/completions?api-version={}", base, cfg.model, v))
            } else {
                client.post(format!("{}/chat/completions", base))
            };
            if let Some(k) = key {
                req = if cfg.provider == Provider::Azure || base.contains(".openai.azure.com") {
                    req.header("api-key", k)
                } else {
                    req.bearer_auth(k)
                };
            }
            req.json(&body).send().await?
        }
    };

    let status = resp.status();
    let json: serde_json::Value = resp.json().await.unwrap_or_default();
    if !status.is_success() {
        let msg = json.pointer("/error/message").and_then(|m| m.as_str()).unwrap_or("request failed");
        return Err(format!("{} ({})", msg, status).into());
    }

    let text = match cfg.provider {
        Provider::Anthropic => {
            if json["stop_reason"] == "refusal" {
                return Err("The model declined to answer this request.".into());
            }
            json["content"]
                .as_array()
                .and_then(|blocks| blocks.iter().find(|b| b["type"] == "text"))
                .and_then(|b| b["text"].as_str())
                .map(str::to_string)
        }
        _ => json.pointer("/choices/0/message/content").and_then(|c| c.as_str()).map(str::to_string),
    };
    text.ok_or_else(|| "The model returned no text".into())
}

/// Probe a local Ollama server; returns its installed model names.
async fn ollama_models() -> Vec<String> {
    let Ok(client) = reqwest::Client::builder().timeout(std::time::Duration::from_millis(800)).build() else { return vec![] };
    let Ok(resp) = client.get("http://localhost:11434/api/tags").send().await else { return vec![] };
    let json: serde_json::Value = resp.json().await.unwrap_or_default();
    json["models"]
        .as_array()
        .map(|m| m.iter().filter_map(|x| x["name"].as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}

fn prompt(label: &str, default: &str) -> R<String> {
    print!("{}{}: ", label, if default.is_empty() { String::new() } else { format!(" [{}]", default) });
    std::io::stdout().flush()?;
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    let v = line.trim();
    Ok(if v.is_empty() { default.to_string() } else { v.to_string() })
}

pub struct SetupArgs {
    pub provider: Option<String>,
    pub model: Option<String>,
    pub base_url: Option<String>,
    pub api_key_env: Option<String>,
}

/// `orb ai setup`. Interactive unless --provider and --model are given.
pub async fn setup(args: SetupArgs) -> R<()> {
    let local = ollama_models().await;
    let provider_name = match &args.provider {
        Some(p) => p.to_lowercase(),
        None => {
            println!("Connect an AI model to Orbit. Choose a provider:");
            println!("  1) anthropic  Claude (needs ANTHROPIC_API_KEY)");
            println!("  2) ollama     local model, no key, nothing leaves this machine{}",
                if local.is_empty() { " (not detected on :11434)".to_string() } else { format!(" (found: {})", local.join(", ")) });
            println!("  3) openai     any OpenAI-compatible endpoint (OpenAI, LM Studio, vLLM, OpenRouter, Azure v1)");
            println!("  4) azure      Azure OpenAI deployment");
            match prompt("Choice", if local.is_empty() { "1" } else { "2" })?.as_str() {
                "1" | "anthropic" => "anthropic".into(),
                "2" | "ollama" => "ollama".into(),
                "3" | "openai" => "openai".into(),
                "4" | "azure" => "azure".into(),
                other => return Err(format!("unknown choice {}", other).into()),
            }
        }
    };
    let interactive = args.provider.is_none() || args.model.is_none();
    let ask_or = |v: &Option<String>, label: &str, default: &str| -> R<String> {
        match v {
            Some(x) => Ok(x.clone()),
            None if interactive => prompt(label, default),
            None => Ok(default.to_string()),
        }
    };

    let cfg = match provider_name.as_str() {
        "anthropic" => AiConfig {
            provider: Provider::Anthropic,
            base_url: ask_or(&args.base_url, "Base URL", "https://api.anthropic.com")?,
            model: ask_or(&args.model, "Model", ANTHROPIC_DEFAULT_MODEL)?,
            api_key_env: Some(ask_or(&args.api_key_env, "API key env var", "ANTHROPIC_API_KEY")?),
            api_key: None,
            api_version: None,
        },
        "ollama" => AiConfig {
            provider: Provider::Openai,
            base_url: ask_or(&args.base_url, "Base URL", "http://localhost:11434/v1")?,
            model: ask_or(&args.model, "Model", local.first().map(String::as_str).unwrap_or("llama3.2"))?,
            api_key_env: None,
            api_key: None,
            api_version: None,
        },
        "openai" => AiConfig {
            provider: Provider::Openai,
            base_url: ask_or(&args.base_url, "Base URL (ending in /v1)", "https://api.openai.com/v1")?,
            model: ask_or(&args.model, "Model", "")?,
            api_key_env: Some(ask_or(&args.api_key_env, "API key env var", "OPENAI_API_KEY")?).filter(|s| !s.is_empty()),
            api_key: None,
            api_version: None,
        },
        "azure" => AiConfig {
            provider: Provider::Azure,
            base_url: ask_or(&args.base_url, "Endpoint (https://<resource>.openai.azure.com)", "")?,
            model: ask_or(&args.model, "Deployment name", "")?,
            api_key_env: Some(ask_or(&args.api_key_env, "API key env var", "AZURE_OPENAI_API_KEY")?),
            api_key: None,
            api_version: Some("2024-10-21".into()),
        },
        other => return Err(format!("unknown provider {} (anthropic, ollama, openai, azure)", other).into()),
    };
    if cfg.model.is_empty() || cfg.base_url.is_empty() {
        return Err("model and base URL are required".into());
    }
    let path = cfg.save()?;
    println!("✅ Saved {} ({})", path.display(), cfg.describe());
    println!("   Test it with: orb ai status");
    Ok(())
}

/// `orb ai status`: show configuration and send a one-line test request.
pub async fn status() -> R<()> {
    let cfg = AiConfig::resolve()?;
    println!("🤖 {}", cfg.describe());
    let ctx = RepoContext { current_branch: "main".into(), files: vec![], total_files: 0, recent_commits: vec![], status: "test".into() };
    let reply = ask(&cfg, "Reply with exactly: ok", &ctx).await?;
    println!("✅ Model responded: {}", reply.trim());
    Ok(())
}
