//! `orb mcp`: a Model Context Protocol server on stdio, so any MCP client
//! (Claude Code, Claude Desktop, VS Code, Cursor, ...) can read an Orbit
//! repository: status, log, show, diff, read_file, search.
//!
//! Read-only by design: no tool writes files, saves, or talks to a server.
//! Run it from the repository root, e.g. `claude mcp add orbit -- orb mcp`.

use crate::history::tree_file_map;
use crate::objects::{Commit, ObjectId};
use crate::{repo, status, vos};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{BufRead, Write};

type R<T> = Result<T, Box<dyn std::error::Error>>;

const MAX_TEXT: usize = 200 * 1024;
const PROTOCOL: &str = "2025-06-18";

fn tools() -> Value {
    json!([
        {"name": "orbit_status", "description": "Unsaved changes in the working tree (modified, untracked, deleted files).",
         "inputSchema": {"type": "object", "properties": {}}, "annotations": {"readOnlyHint": true}},
        {"name": "orbit_log", "description": "Recent commits on main, newest first (id, author, date, message).",
         "inputSchema": {"type": "object", "properties": {"limit": {"type": "integer", "minimum": 1, "maximum": 200, "default": 20}}},
         "annotations": {"readOnlyHint": true}},
        {"name": "orbit_show", "description": "One commit: metadata and the files it added, modified or deleted.",
         "inputSchema": {"type": "object", "properties": {"commit": {"type": "string", "description": "Commit id or unique prefix; default HEAD"}}},
         "annotations": {"readOnlyHint": true}},
        {"name": "orbit_diff", "description": "Unified diff between two commits, or between HEAD and the working tree (to = \"worktree\"). Default: HEAD's parent to HEAD.",
         "inputSchema": {"type": "object", "properties": {
            "from": {"type": "string"}, "to": {"type": "string"},
            "path": {"type": "string", "description": "Only this file or directory prefix"}}},
         "annotations": {"readOnlyHint": true}},
        {"name": "orbit_read_file", "description": "A file's text as of a commit (default HEAD).",
         "inputSchema": {"type": "object", "required": ["path"], "properties": {"path": {"type": "string"}, "commit": {"type": "string"}}},
         "annotations": {"readOnlyHint": true}},
        {"name": "orbit_search", "description": "Case-insensitive text search in the files of a commit (default HEAD); returns path:line: text.",
         "inputSchema": {"type": "object", "required": ["query"], "properties": {"query": {"type": "string"}, "commit": {"type": "string"}, "max_results": {"type": "integer", "default": 100}}},
         "annotations": {"readOnlyHint": true}}
    ])
}

fn load_commit(id: &str) -> R<Commit> {
    Ok(serde_json::from_slice(&vos::load_object(id)?)?)
}

/// Resolve "HEAD", "HEAD~n", a full id or a unique prefix.
fn resolve(spec: Option<&str>) -> R<ObjectId> {
    let head = repo::head_commit()?.ok_or("no commits yet")?;
    let spec = spec.unwrap_or("HEAD").trim();
    if let Some(rest) = spec.strip_prefix("HEAD") {
        let n: usize = if rest.is_empty() { 0 } else { rest.trim_start_matches('~').parse().map_err(|_| format!("bad revision {}", spec))? };
        let mut id = head;
        for _ in 0..n {
            id = load_commit(&id)?.parents.first().cloned().ok_or("history is shorter than that")?;
        }
        return Ok(id);
    }
    let spec = spec.to_ascii_lowercase();
    if spec.len() < 4 || !spec.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(format!("unknown commit {}", spec).into());
    }
    let matches: Vec<ObjectId> = repo::get_local_commits()?.into_iter().filter(|c| c.starts_with(&spec)).collect();
    match matches.as_slice() {
        [one] => Ok(one.clone()),
        [] => Err(format!("no commit matches {}", spec).into()),
        _ => Err(format!("{} is ambiguous", spec).into()),
    }
}

fn files_at(commit: &str) -> R<BTreeMap<String, ObjectId>> {
    tree_file_map(&load_commit(commit)?.tree)
}

fn text_of(bytes: &[u8]) -> Option<String> {
    if bytes.contains(&0) {
        return None;
    }
    String::from_utf8(bytes.to_vec()).ok()
}

fn clip(mut s: String) -> String {
    if s.len() > MAX_TEXT {
        let mut cut = MAX_TEXT;
        while !s.is_char_boundary(cut) {
            cut -= 1;
        }
        s.truncate(cut);
        s.push_str("\n… (truncated)");
    }
    s
}

fn fmt_time(ts: i64) -> String {
    chrono_like(ts)
}

fn chrono_like(ts: i64) -> String {
    let days = ts.div_euclid(86_400);
    let secs = ts.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{:04}-{:02}-{:02} {:02}:{:02} UTC", y, m, d, secs / 3600, secs % 3600 / 60)
}

fn changed(a: &BTreeMap<String, ObjectId>, b: &BTreeMap<String, ObjectId>, prefix: Option<&str>) -> Vec<(char, String)> {
    let keep = |p: &String| prefix.map_or(true, |x| p == x || p.starts_with(&format!("{}/", x.trim_end_matches('/'))));
    let mut out = Vec::new();
    for (p, id) in b {
        if keep(p) {
            match a.get(p) {
                None => out.push(('A', p.clone())),
                Some(old) if old != id => out.push(('M', p.clone())),
                _ => {}
            }
        }
    }
    for p in a.keys().filter(|p| !b.contains_key(*p) && keep(p)) {
        out.push(('D', p.clone()));
    }
    out.sort_by(|x, y| x.1.cmp(&y.1));
    out
}

fn call(name: &str, args: &Value) -> R<String> {
    let s = |k: &str| args.get(k).and_then(Value::as_str);
    match name {
        "orbit_status" => {
            let (empty, ch) = status::changes()?;
            if ch.is_empty() {
                return Ok(if empty { "Empty repository (nothing saved yet).".into() } else { "Working tree is clean.".into() });
            }
            Ok(ch.iter().map(|(p, st)| format!("{:?}: {}", st, p)).collect::<Vec<_>>().join("\n"))
        }
        "orbit_log" => {
            let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(20).clamp(1, 200) as usize;
            let mut out = Vec::new();
            let mut next = repo::head_commit()?;
            while let Some(id) = next.take() {
                if out.len() >= limit {
                    break;
                }
                let c = load_commit(&id)?;
                out.push(format!("{}  {}  {}  {}{}", &id[..12], fmt_time(c.timestamp), c.author, c.message.lines().next().unwrap_or(""), if c.parents.len() > 1 { "  (merge)" } else { "" }));
                next = c.parents.first().cloned();
            }
            Ok(if out.is_empty() { "No commits yet.".into() } else { out.join("\n") })
        }
        "orbit_show" => {
            let id = resolve(s("commit"))?;
            let c = load_commit(&id)?;
            let before = match c.parents.first() {
                Some(p) => files_at(p)?,
                None => BTreeMap::new(),
            };
            let files = changed(&before, &files_at(&id)?, None);
            let mut out = format!("commit {}\nAuthor: {}\nDate:   {}\nParents: {}\n\n    {}\n\n", id, c.author, fmt_time(c.timestamp), c.parents.join(", "), c.message.replace('\n', "\n    "));
            for (k, p) in files {
                out.push_str(&format!("{} {}\n", k, p));
            }
            Ok(clip(out))
        }
        "orbit_diff" => {
            let to_worktree = s("to") == Some("worktree");
            let to = if to_worktree { resolve(None)? } else { resolve(s("to"))? };
            let from = match s("from") {
                Some(f) => Some(resolve(Some(f))?),
                None if to_worktree => Some(to.clone()),
                None => load_commit(&to)?.parents.first().cloned(),
            };
            let a = match &from {
                Some(f) => files_at(f)?,
                None => BTreeMap::new(),
            };
            let read_new: Box<dyn Fn(&str, &ObjectId) -> R<Vec<u8>>> = if to_worktree {
                Box::new(|p: &str, _: &ObjectId| Ok(std::fs::read(p).unwrap_or_default()))
            } else {
                Box::new(|_: &str, id: &ObjectId| Ok(vos::read_file_object(id)?))
            };
            let b = if to_worktree {
                // Tracked files plus untracked ones, with their would-be ids.
                let mut m = BTreeMap::new();
                let mut cur = std::collections::HashMap::new();
                status::scan(std::path::Path::new("."), "", &crate::ignore::Ignore::load(), &mut cur)?;
                for p in cur.into_keys() {
                    if let Ok(id) = vos::file_id_for(std::path::Path::new(&p)) {
                        m.insert(p, id);
                    }
                }
                m
            } else {
                files_at(&to)?
            };
            let mut out = String::new();
            for (k, p) in changed(&a, &b, s("path")) {
                let old = match a.get(&p) {
                    Some(id) => vos::read_file_object(id)?,
                    None => vec![],
                };
                let new = match b.get(&p) {
                    Some(id) => read_new(&p, id)?,
                    None => vec![],
                };
                match (text_of(&old), text_of(&new)) {
                    (Some(o), Some(n)) => {
                        let patch = diffy::create_patch(&o, &n);
                        out.push_str(&format!("--- a/{}\n+++ b/{}\n", if k == 'A' { "/dev/null" } else { &p }, if k == 'D' { "/dev/null" } else { &p }));
                        let body = patch.to_string();
                        out.push_str(body.splitn(3, '\n').nth(2).unwrap_or(""));
                    }
                    _ => out.push_str(&format!("Binary file {} {}\n", p, match k { 'A' => "added", 'D' => "deleted", _ => "changed" })),
                }
                if out.len() > MAX_TEXT {
                    break;
                }
            }
            Ok(clip(if out.is_empty() { "No differences.".into() } else { out }))
        }
        "orbit_read_file" => {
            let path = s("path").ok_or("path is required")?.trim_start_matches("./");
            let id = resolve(s("commit"))?;
            let files = files_at(&id)?;
            let fid = files.get(path).ok_or_else(|| format!("{} is not in commit {}", path, &id[..12]))?;
            let bytes = vos::read_file_object(fid)?;
            Ok(clip(text_of(&bytes).unwrap_or_else(|| format!("(binary file, {} bytes)", bytes.len()))))
        }
        "orbit_search" => {
            let q = s("query").ok_or("query is required")?.to_lowercase();
            if q.is_empty() {
                return Err("query is empty".into());
            }
            let max = args.get("max_results").and_then(Value::as_u64).unwrap_or(100).clamp(1, 1000) as usize;
            let id = resolve(s("commit"))?;
            let mut out = Vec::new();
            'files: for (p, fid) in files_at(&id)? {
                let Some(text) = text_of(&vos::read_file_object(&fid)?) else { continue };
                for (n, line) in text.lines().enumerate() {
                    if line.to_lowercase().contains(&q) {
                        out.push(format!("{}:{}: {}", p, n + 1, line.trim().chars().take(240).collect::<String>()));
                        if out.len() >= max {
                            break 'files;
                        }
                    }
                }
            }
            Ok(if out.is_empty() { "No matches.".into() } else { out.join("\n") })
        }
        _ => Err(format!("unknown tool {}", name).into()),
    }
}

fn handle(req: &Value) -> Option<Value> {
    let id = req.get("id").cloned();
    let method = req.get("method").and_then(Value::as_str).unwrap_or("");
    let result: Result<Value, (i64, String)> = match method {
        "initialize" => {
            let v = req.pointer("/params/protocolVersion").and_then(Value::as_str).unwrap_or(PROTOCOL);
            Ok(json!({
                "protocolVersion": v,
                "capabilities": {"tools": {"listChanged": false}},
                "serverInfo": {"name": "orbit", "version": env!("CARGO_PKG_VERSION")},
                "instructions": "Read-only access to the Orbit repository in the server's working directory."
            }))
        }
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": tools()})),
        "tools/call" => {
            let name = req.pointer("/params/name").and_then(Value::as_str).unwrap_or("");
            let args = req.pointer("/params/arguments").cloned().unwrap_or(json!({}));
            Ok(match call(name, &args) {
                Ok(text) => json!({"content": [{"type": "text", "text": text}], "isError": false}),
                Err(e) => json!({"content": [{"type": "text", "text": e.to_string()}], "isError": true}),
            })
        }
        m if m.starts_with("notifications/") => return None,
        _ => Err((-32601, format!("method not found: {}", method))),
    };
    let id = id?; // notifications get no response
    Some(match result {
        Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
        Err((code, msg)) => json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": msg}}),
    })
}

pub fn serve() -> R<()> {
    if !std::path::Path::new(".orb").is_dir() {
        eprintln!("orb mcp: warning: {} is not an Orbit repository; tools will report errors", std::env::current_dir()?.display());
    }
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let resp = match serde_json::from_str::<Value>(&line) {
            Ok(req) => handle(&req),
            Err(e) => Some(json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": format!("parse error: {}", e)}})),
        };
        if let Some(r) = resp {
            writeln!(stdout, "{}", r)?;
            stdout.flush()?;
        }
    }
    Ok(())
}
