//! `orb sync`, `orb clone`, `orb checkout` and `orb list-repos` over the HTTPS API.
//!
//! Fetch walks level by level (commits, then trees, files, chunks), asking only
//! for ids it lacks. Chunks are written as they arrive (they reference
//! nothing); commits, trees and files are kept in memory and written children
//! first at the end, so an interrupted fetch never leaves an object whose
//! references are missing. "Present" therefore means "complete", on both sides.
//!
//! Push asks the server which objects it lacks, level by level, uploads them in
//! packs children first, then moves the branch with a compare-and-swap.
//!
//! Reconciling `main`: fast-forward updates the working tree; diverged histories
//! are merged three-way (conflicts get markers and `.orb/MERGE_HEAD`; resolve,
//! `orb save`, `orb sync`); `--force` overwrites the remote.

use crate::history::tree_file_map;
use crate::index::VosIndex;
use crate::objects::{Commit, Directory, ObjectId, MODE_DIR, MODE_FILE};
use crate::remote::{status_of, Client, RepoUrl};
use crate::{repo, vos};
use orbit_core::api::*;
use orbit_core::object::{content_refs, ObjectKind};
use orbit_core::pack::{self, PackObject};
use reqwest::Method;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::path::Path;

type R<T> = Result<T, Box<dyn std::error::Error>>;

const BRANCH: &str = "main";
const IDS_PER_REQUEST: usize = 5_000;
const PACK_DECODE_LIMIT: usize = 256 * 1024 * 1024;
const UPLOAD_BATCH_BYTES: usize = 24 * 1024 * 1024;

// ---------- remote config ----------

fn remote_file() -> std::path::PathBuf {
    Path::new(".orb").join("remote")
}

/// The URL `orb sync` uses when none is given (set by clone or the first sync).
pub fn saved_remote() -> Option<String> {
    std::fs::read_to_string(remote_file()).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn save_remote(url: &str) -> R<()> {
    std::fs::write(remote_file(), format!("{}\n", url))?;
    Ok(())
}

fn short(id: &str) -> &str {
    &id[..12.min(id.len())]
}

fn repo_path(repo: &str) -> String {
    format!("/v1/repos/{}", repo)
}

// ---------- fetch ----------

/// Objects by id from the server, in as many requests as the response cap
/// needs. Every returned object must be one we asked for, of the expected kind
/// (chunks may be classified as anything by older servers, so any kind is
/// accepted where a chunk is expected; the hash still binds the bytes).
async fn get_objects(c: &Client, repo: &str, ids: &[ObjectId], expect: ObjectKind) -> R<Vec<PackObject>> {
    let mut out = Vec::with_capacity(ids.len());
    let mut pending: VecDeque<ObjectId> = ids.iter().cloned().collect();
    while !pending.is_empty() {
        let batch: Vec<ObjectId> = pending.iter().take(IDS_PER_REQUEST).cloned().collect();
        let body = serde_json::to_vec(&IdList { ids: batch.clone() })?;
        let resp = c.bytes(Method::POST, &format!("{}/objects/get", repo_path(repo)), body, "application/json").await?;
        let objs = pack::decode(&resp, PACK_DECODE_LIMIT).map_err(|e| format!("bad pack from server: {}", e))?;
        if objs.is_empty() {
            return Err("server returned no objects".into());
        }
        let wanted: HashSet<&ObjectId> = batch.iter().collect();
        let mut got = HashSet::new();
        for o in objs {
            if !wanted.contains(&o.id) {
                return Err(format!("server sent object {} that was not requested", o.id).into());
            }
            if expect != ObjectKind::Chunk && o.kind != expect {
                return Err(format!("expected a {} for {}, server sent a {}", expect.as_str(), o.id, o.kind.as_str()).into());
            }
            got.insert(o.id.clone());
            out.push(o);
        }
        pending.retain(|id| !got.contains(id));
    }
    Ok(out)
}

pub struct Fetched {
    pub tip: Option<ObjectId>,
    pub commits: usize,
    pub objects: usize,
}

pub async fn fetch(c: &Client, repo: &str) -> R<Fetched> {
    let haves = repo::get_local_commits()?;
    let resp: CommitsResponse = c.json(Method::POST, &format!("{}/commits", repo_path(repo)), Some(&CommitsRequest { branch: BRANCH.into(), haves })).await?;
    if let Some(t) = &resp.tip {
        if !vos::is_valid_object_id(t) {
            return Err("server sent an invalid tip".into());
        }
    }
    let commit_ids: Vec<ObjectId> = resp.commits.into_iter().filter(|id| !vos::object_exists(id)).collect();
    if commit_ids.is_empty() {
        if let Some(t) = &resp.tip {
            if !vos::object_exists(t) {
                return Err(format!("server tip {} is not among the commits it sent", short(t)).into());
            }
        }
        return Ok(Fetched { tip: resp.tip, commits: 0, objects: 0 });
    }

    // Structured objects stay in memory until everything below them is stored.
    let mut held: Vec<PackObject> = Vec::new();
    let mut seen: HashSet<ObjectId> = HashSet::new();
    let mut chunks_written = 0usize;

    let commits = get_objects(c, repo, &commit_ids, ObjectKind::Commit).await?;
    let mut trees: Vec<ObjectId> = Vec::new();
    for o in &commits {
        let commit: Commit = serde_json::from_slice(&o.data)?;
        if !vos::object_exists(&commit.tree) && seen.insert(commit.tree.clone()) {
            trees.push(commit.tree);
        }
    }
    held.extend(commits);

    let mut files: Vec<ObjectId> = Vec::new();
    while !trees.is_empty() {
        let level = get_objects(c, repo, &trees, ObjectKind::Tree).await?;
        trees = Vec::new();
        for o in &level {
            let dir: Directory = serde_json::from_slice(&o.data)?;
            for e in dir.entries {
                if !vos::is_safe_entry_name(&e.name) {
                    return Err(format!("refusing unsafe path {:?} in tree {}", e.name, o.id).into());
                }
                if !vos::is_valid_object_id(&e.id) || vos::object_exists(&e.id) || !seen.insert(e.id.clone()) {
                    continue;
                }
                match e.mode {
                    MODE_DIR => trees.push(e.id),
                    MODE_FILE => files.push(e.id),
                    m => return Err(format!("unsupported entry mode {:o} in tree {}", m, o.id).into()),
                }
            }
        }
        held.extend(level);
    }

    let mut chunks: Vec<ObjectId> = Vec::new();
    if !files.is_empty() {
        let fobjs = get_objects(c, repo, &files, ObjectKind::File).await?;
        for o in &fobjs {
            for id in content_refs(ObjectKind::File, &o.data) {
                if !vos::object_exists(&id) && seen.insert(id.clone()) {
                    chunks.push(id);
                }
            }
        }
        held.extend(fobjs);
    }
    // Chunks in modest batches so memory stays bounded by one response.
    for batch in chunks.chunks(64) {
        for o in get_objects(c, repo, batch, ObjectKind::Chunk).await? {
            vos::store_object_with_id(&o.id, &o.data)?;
            chunks_written += 1;
        }
    }

    let n_commits = commit_ids.len();
    let total = held.len() + chunks_written;
    for o in pack::order_children_first(held) {
        vos::store_object_with_id(&o.id, &o.data)?;
    }
    if let Some(t) = &resp.tip {
        if !vos::object_exists(t) {
            return Err(format!("server tip {} was not received", short(t)).into());
        }
    }
    Ok(Fetched { tip: resp.tip, commits: n_commits, objects: total })
}

// ---------- push ----------

fn load_kind(id: &str, kind: ObjectKind) -> R<PackObject> {
    Ok(PackObject { kind, id: id.to_string(), data: vos::load_object(id)? })
}

async fn missing_on_server(c: &Client, repo: &str, ids: &[ObjectId]) -> R<HashSet<ObjectId>> {
    let mut out = HashSet::new();
    for batch in ids.chunks(IDS_PER_REQUEST) {
        let r: IdList = c.json(Method::POST, &format!("{}/objects/missing", repo_path(repo)), Some(&IdList { ids: batch.to_vec() })).await?;
        out.extend(r.ids);
    }
    Ok(out)
}

async fn upload(c: &Client, repo: &str, objs: Vec<PackObject>) -> R<usize> {
    let mut stored = 0;
    let mut batch: Vec<PackObject> = Vec::new();
    let mut size = 0;
    let send = |batch: Vec<PackObject>| async move {
        let body = pack::encode(&batch)?;
        let r: StoreResponse = serde_json::from_slice(&c.bytes(Method::POST, &format!("{}/objects", repo_path(repo)), body, pack::CONTENT_TYPE).await?)?;
        Ok::<usize, Box<dyn std::error::Error>>(r.stored)
    };
    for o in objs {
        if size + o.data.len() > UPLOAD_BATCH_BYTES && !batch.is_empty() {
            stored += send(std::mem::take(&mut batch)).await?;
            size = 0;
        }
        size += o.data.len();
        batch.push(o);
    }
    if !batch.is_empty() {
        stored += send(batch).await?;
    }
    Ok(stored)
}

/// Upload every object reachable from `head` that the server lacks. Returns
/// the number of objects stored.
async fn push_objects(c: &Client, repo: &str, head: &str, remote_tip: Option<&str>) -> R<usize> {
    // Commits the server lacks: walk back from head, stopping at the remote tip's history.
    let mut remote_history: HashSet<ObjectId> = HashSet::new();
    if let Some(t) = remote_tip {
        let mut q = VecDeque::from([t.to_string()]);
        while let Some(id) = q.pop_front() {
            if remote_history.insert(id.clone()) {
                q.extend(repo::commit_parents(&id));
            }
        }
    }
    let mut candidates = Vec::new();
    let mut q = VecDeque::from([head.to_string()]);
    let mut seen = HashSet::new();
    while let Some(id) = q.pop_front() {
        if remote_history.contains(&id) || !seen.insert(id.clone()) {
            continue;
        }
        q.extend(repo::commit_parents(&id));
        candidates.push(id);
    }
    let missing_commits = missing_on_server(c, repo, &candidates).await?;
    let mut structured: Vec<PackObject> = Vec::new();
    let mut chunk_ids: Vec<ObjectId> = Vec::new();
    let mut level: Vec<(ObjectId, ObjectKind)> = Vec::new();
    let mut queued: HashSet<ObjectId> = HashSet::new();
    for id in &candidates {
        if missing_commits.contains(id) {
            let o = load_kind(id, ObjectKind::Commit)?;
            let commit: Commit = serde_json::from_slice(&o.data)?;
            if queued.insert(commit.tree.clone()) {
                level.push((commit.tree, ObjectKind::Tree));
            }
            structured.push(o);
        }
    }
    // Level by level: an object the server has is complete there, so only
    // missing objects are expanded.
    while !level.is_empty() {
        let ids: Vec<ObjectId> = level.iter().map(|(i, _)| i.clone()).collect();
        let missing = missing_on_server(c, repo, &ids).await?;
        let mut next = Vec::new();
        for (id, kind) in level {
            if !missing.contains(&id) {
                continue;
            }
            match kind {
                ObjectKind::Chunk => chunk_ids.push(id),
                ObjectKind::Tree => {
                    let o = load_kind(&id, kind)?;
                    let dir: Directory = serde_json::from_slice(&o.data)?;
                    for e in dir.entries {
                        if queued.insert(e.id.clone()) {
                            next.push((e.id, if e.mode == MODE_DIR { ObjectKind::Tree } else { ObjectKind::File }));
                        }
                    }
                    structured.push(o);
                }
                ObjectKind::File => {
                    let o = load_kind(&id, kind)?;
                    for cid in content_refs(ObjectKind::File, &o.data) {
                        if queued.insert(cid.clone()) {
                            next.push((cid, ObjectKind::Chunk));
                        }
                    }
                    structured.push(o);
                }
                ObjectKind::Commit => unreachable!(),
            }
        }
        level = next;
    }

    let mut stored = 0;
    // Chunks first (they reference nothing), a batch at a time from disk.
    let mut batch = Vec::new();
    let mut size = 0;
    for id in chunk_ids {
        let o = load_kind(&id, ObjectKind::Chunk)?;
        size += o.data.len();
        batch.push(o);
        if size >= UPLOAD_BATCH_BYTES {
            stored += upload(c, repo, std::mem::take(&mut batch)).await?;
            size = 0;
        }
    }
    if !batch.is_empty() {
        stored += upload(c, repo, batch).await?;
    }
    stored += upload(c, repo, pack::order_children_first(structured)).await?;
    Ok(stored)
}

async fn update_ref(c: &Client, repo: &str, old: Option<&str>, new: &str, force: bool) -> R<()> {
    let _: RefResponse = c
        .json(
            Method::PUT,
            &format!("{}/refs/{}", repo_path(repo), BRANCH),
            Some(&UpdateRef { old: old.map(str::to_string), new: new.to_string(), force }),
        )
        .await?;
    Ok(())
}

// ---------- working tree ----------

fn file_meta(path: &Path) -> Option<(u64, u64)> {
    let m = std::fs::symlink_metadata(path).ok()?;
    let mtime = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    Some((mtime, m.len()))
}

/// Tracked files whose content differs from the index (modified or deleted).
fn dirty_tracked(index: &VosIndex) -> R<Vec<String>> {
    let mut out = Vec::new();
    for (path, e) in &index.entries {
        match file_meta(Path::new(path)) {
            None => out.push(path.clone()),
            Some((mtime, size)) if mtime != e.mtime || size != e.size => {
                if vos::file_id_for(Path::new(path))? != e.file_id {
                    out.push(path.clone());
                }
            }
            _ => {}
        }
    }
    out.sort();
    Ok(out)
}

fn untracked(index: &VosIndex) -> R<Vec<String>> {
    let mut current = HashMap::new();
    crate::status::scan(Path::new("."), "", &crate::ignore::Ignore::load(), &mut current)?;
    let mut out: Vec<String> = current.into_keys().filter(|p| !index.entries.contains_key(p)).collect();
    out.sort();
    Ok(out)
}

fn write_worktree_file(path: &str, file_id: &str) -> R<()> {
    let p = Path::new(path);
    if let Some(parent) = p.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let content = vos::read_file_object(file_id)?;
    let tmp = p.with_file_name(format!(".{}.orbtmp", p.file_name().unwrap().to_string_lossy()));
    std::fs::write(&tmp, content)?;
    std::fs::rename(&tmp, p).or_else(|_| {
        let _ = std::fs::remove_file(p);
        std::fs::rename(&tmp, p)
    })?;
    Ok(())
}

fn remove_worktree_file(path: &str) {
    let p = Path::new(path);
    let _ = std::fs::remove_file(p);
    let mut dir = p.parent();
    while let Some(d) = dir {
        if d.as_os_str().is_empty() || std::fs::remove_dir(d).is_err() {
            break;
        }
        dir = d.parent();
    }
}

fn commit_tree(id: &str) -> R<ObjectId> {
    Ok(serde_json::from_slice::<Commit>(&vos::load_object(id)?)?.tree)
}

fn files_of(commit: Option<&str>) -> R<BTreeMap<String, ObjectId>> {
    match commit {
        Some(c) => tree_file_map(&commit_tree(c)?),
        None => Ok(BTreeMap::new()),
    }
}

/// Move the working tree from `from` to `to`: write changed files, delete
/// removed ones, and record the written files in the index so `orb check`
/// stays clean. Refuses to overwrite local changes or untracked files.
fn switch_worktree(from: Option<&str>, to: &str) -> R<usize> {
    let old = files_of(from)?;
    let new = files_of(Some(to))?;
    let mut index = VosIndex::load().unwrap_or_else(|_| VosIndex::new());
    let dirty: HashSet<String> = dirty_tracked(&index)?.into_iter().collect();
    let touched: Vec<&String> = new.iter().filter(|(p, id)| old.get(*p) != Some(id)).map(|(p, _)| p).chain(old.keys().filter(|p| !new.contains_key(*p))).collect();
    let blocked: Vec<&String> = touched.iter().copied().filter(|p| dirty.contains(*p)).collect();
    if !blocked.is_empty() {
        return Err(format!("your unsaved changes would be overwritten: {}\n💡 Save them first: orb save -m \"...\"", blocked.iter().take(10).map(|s| s.as_str()).collect::<Vec<_>>().join(", ")).into());
    }
    for (p, id) in &new {
        if !old.contains_key(p) && !index.entries.contains_key(p) && Path::new(p).exists() && vos::file_id_for(Path::new(p)).ok().as_ref() != Some(id) {
            return Err(format!("untracked file {} would be overwritten; move it away or save it first", p).into());
        }
    }
    let mut written = 0;
    for p in old.keys().filter(|p| !new.contains_key(*p)) {
        remove_worktree_file(p);
        index.entries.remove(p);
    }
    for (p, id) in &new {
        let unchanged = old.get(p) == Some(id) && index.entries.get(p).map_or(false, |e| &e.file_id == id) && Path::new(p).exists();
        if unchanged {
            continue;
        }
        write_worktree_file(p, id)?;
        written += 1;
        if let Some((mtime, size)) = file_meta(Path::new(p)) {
            index.update_entry(p.clone(), mtime, size, id.clone());
        }
    }
    index.save()?;
    Ok(written)
}

/// `orb checkout [commit]`: write a commit's files into the working tree
/// (HEAD does not move).
pub fn checkout(commit_id: Option<&str>) -> R<()> {
    let head = repo::head_commit()?;
    let target = match commit_id {
        Some(id) => id.to_string(),
        None => head.clone().ok_or("no commits yet")?,
    };
    if !vos::is_valid_object_id(&target) || !vos::object_exists(&target) {
        return Err(format!("unknown commit {}", target).into());
    }
    let commit: Commit = serde_json::from_slice(&vos::load_object(&target)?)?;
    println!("📍 Checking out {}: {}", short(&target), commit.message.lines().next().unwrap_or(""));
    // Restore against an empty base so missing files are recreated too.
    let n = switch_worktree(head.as_deref().filter(|h| *h != target), &target)?;
    println!("✅ Checked out {} files", n);
    Ok(())
}

// ---------- merge ----------

fn ancestors(id: &str) -> HashSet<ObjectId> {
    let mut seen = HashSet::new();
    let mut q = VecDeque::from([id.to_string()]);
    while let Some(c) = q.pop_front() {
        if seen.insert(c.clone()) {
            q.extend(repo::commit_parents(&c));
        }
    }
    seen
}

fn merge_base(a: &str, b: &str) -> Option<ObjectId> {
    let of_a = ancestors(a);
    let mut seen = HashSet::new();
    let mut q = VecDeque::from([b.to_string()]);
    while let Some(c) = q.pop_front() {
        if of_a.contains(&c) {
            return Some(c);
        }
        if seen.insert(c.clone()) {
            q.extend(repo::commit_parents(&c));
        }
    }
    None
}

pub fn merge_head_file() -> std::path::PathBuf {
    Path::new(".orb").join("MERGE_HEAD")
}

/// Three-way merge of `theirs` into the working tree (which must equal `ours`).
/// Returns the conflicting paths; on success the caller commits the result.
fn merge_into_worktree(ours: &str, theirs: &str) -> R<Vec<String>> {
    let base = merge_base(ours, theirs);
    let b = files_of(base.as_deref())?;
    let o = files_of(Some(ours))?;
    let t = files_of(Some(theirs))?;
    let paths: BTreeSet<&String> = b.keys().chain(o.keys()).chain(t.keys()).collect();
    let mut conflicts = Vec::new();
    for p in paths {
        let (bi, oi, ti) = (b.get(p), o.get(p), t.get(p));
        if oi == ti || bi == ti {
            continue; // nothing new from theirs
        }
        if bi == oi {
            match ti {
                Some(id) => write_worktree_file(p, id)?,
                None => remove_worktree_file(p),
            }
            continue;
        }
        // Both sides changed the file.
        let read = |id: Option<&ObjectId>| -> R<Option<Vec<u8>>> { Ok(match id { Some(i) => Some(vos::read_file_object(i)?), None => None }) };
        let (bb, ob, tb) = (read(bi)?, read(oi)?, read(ti)?);
        match (ob, tb) {
            (Some(ob), Some(tb)) => {
                let texts = (std::str::from_utf8(bb.as_deref().unwrap_or(b"")), std::str::from_utf8(&ob), std::str::from_utf8(&tb));
                match texts {
                    (Ok(bs), Ok(os), Ok(ts)) if !ob.contains(&0) && !tb.contains(&0) => match diffy::merge(bs, os, ts) {
                        Ok(merged) => std::fs::write(p, merged)?,
                        Err(marked) => {
                            std::fs::write(p, marked)?;
                            conflicts.push(p.clone());
                        }
                    },
                    _ => {
                        // Binary: keep ours, put theirs next to it.
                        std::fs::write(format!("{}.theirs", p), tb)?;
                        conflicts.push(format!("{} (binary; theirs saved as {}.theirs)", p, p));
                    }
                }
            }
            (Some(_), None) => conflicts.push(format!("{} (deleted on the server, changed here)", p)),
            (None, Some(_)) => {
                write_worktree_file(p, ti.unwrap())?;
                conflicts.push(format!("{} (deleted here, changed on the server)", p));
            }
            (None, None) => {}
        }
    }
    Ok(conflicts)
}

// ---------- commands ----------

pub struct SyncArgs {
    pub url: Option<String>,
    pub force: bool,
    pub insecure: bool,
}

async fn ensure_repo(c: &Client, repo: &str) -> R<()> {
    match c.json::<(), Refs>(Method::GET, &format!("{}/refs", repo_path(repo)), None).await {
        Ok(_) => Ok(()),
        Err(e) if status_of(&e) == Some(404) => {
            let _: RepoInfo = c.json(Method::POST, "/v1/repos", Some(&CreateRepo { name: repo.to_string() })).await.map_err(|e2| format!("{} (and it could not be created: {})", e, e2))?;
            println!("📂 Created repository {} on {}", repo, c.origin);
            Ok(())
        }
        Err(e) => Err(e),
    }
}

pub async fn sync(a: SyncArgs) -> R<()> {
    if !Path::new(".orb").is_dir() {
        return Err("not an Orbit repository (run `orb init` or `orb clone`)".into());
    }
    if merge_head_file().exists() {
        return Err("a merge is in progress: resolve the conflicts, `orb save -m \"merge\"`, then `orb sync`".into());
    }
    let url_s = match (&a.url, saved_remote()) {
        (Some(u), _) => u.clone(),
        (None, Some(r)) => r,
        (None, None) => return Err("no remote yet: orb sync https://<server>/<namespace>/<repo>".into()),
    };
    let url = RepoUrl::parse(&url_s)?;
    let repo = url.require_repo()?.to_string();
    let c = Client::new(&url.origin, a.insecure)?;
    ensure_repo(&c, &repo).await?;
    let canonical = format!("{}/{}", url.origin, repo);
    if saved_remote().as_deref() != Some(canonical.as_str()) {
        save_remote(&canonical)?;
        println!("🔗 Remote set to {}", canonical);
    }

    let f = fetch(&c, &repo).await?;
    if f.commits > 0 {
        println!("📥 Received {} commits ({} objects)", f.commits, f.objects);
    }
    let local = repo::head_commit()?;
    match (local.as_deref(), f.tip.as_deref()) {
        (None, None) => println!("ℹ️  Both sides are empty; `orb save` something first"),
        (None, Some(t)) => {
            let n = switch_worktree(None, t)?;
            repo::update_head_to(&t.to_string())?;
            println!("⬇️  HEAD → {} ({} files written)", short(t), n);
        }
        (Some(l), Some(t)) if l == t => println!("✅ Already up to date ({})", short(l)),
        (Some(l), Some(t)) if repo::is_ancestor(l, t) => {
            let n = switch_worktree(Some(l), t)?;
            repo::update_head_to(&t.to_string())?;
            println!("⏩ Fast-forwarded {} → {} ({} files updated)", short(l), short(t), n);
        }
        (Some(l), t) if t.map_or(true, |t| repo::is_ancestor(t, l)) => {
            let n = push_objects(&c, &repo, l, t).await?;
            update_ref(&c, &repo, t, l, false).await?;
            println!("📤 Pushed {} objects; {}:{} → {}", n, repo, BRANCH, short(l));
        }
        (Some(l), Some(t)) if a.force => {
            let n = push_objects(&c, &repo, l, Some(t)).await?;
            update_ref(&c, &repo, Some(t), l, true).await?;
            println!("⚠️  Force-pushed {} objects; remote {} replaced by {}", n, short(t), short(l));
        }
        (Some(l), Some(t)) => {
            let index = VosIndex::load().unwrap_or_else(|_| VosIndex::new());
            let mut unsaved = dirty_tracked(&index)?;
            unsaved.extend(untracked(&index)?);
            if !unsaved.is_empty() {
                return Err(format!("local and remote histories diverged and you have unsaved changes ({}); `orb save` them, then sync again", unsaved.iter().take(5).cloned().collect::<Vec<_>>().join(", ")).into());
            }
            println!("🔀 Histories diverged (local {}, remote {}); merging", short(l), short(t));
            let conflicts = merge_into_worktree(l, t)?;
            std::fs::write(merge_head_file(), t)?;
            if !conflicts.is_empty() {
                println!("⚠️  {} conflict(s):", conflicts.len());
                for p in &conflicts {
                    println!("   {}", p);
                }
                println!("💡 Fix the files (look for <<<<<<< markers), then: orb save -m \"Merge\" && orb sync");
                return Ok(());
            }
            let merged = repo::save_snapshot(&format!("Merge {} from {}", BRANCH, canonical))?.ok_or("merge produced no commit")?;
            let n = push_objects(&c, &repo, &merged, Some(t)).await?;
            update_ref(&c, &repo, Some(t), &merged, false).await?;
            println!("📤 Merged and pushed {} objects; {}:{} → {}", n, repo, BRANCH, short(&merged));
        }
        (Some(_), None) => unreachable!("an empty remote is handled by the push arm"),
    }
    println!("✅ Synchronization complete");
    Ok(())
}

pub async fn clone(url_s: &str, directory: Option<&str>, insecure: bool, no_checkout: bool) -> R<()> {
    let url = RepoUrl::parse(url_s)?;
    let repo = url.require_repo()?.to_string();
    let local_dir = directory.map(str::to_string).unwrap_or_else(|| repo.rsplit('/').next().unwrap().to_string());
    if Path::new(&local_dir).join(".orb").exists() {
        return Err(format!("'{}' is already an Orbit repository", local_dir).into());
    }
    let c = Client::new(&url.origin, insecure)?;
    // Check access before touching the filesystem.
    ensure_repo(&c, &repo).await?;
    std::fs::create_dir_all(&local_dir)?;
    std::env::set_current_dir(&local_dir)?;
    repo::init()?;
    save_remote(&format!("{}/{}", url.origin, repo))?;
    let f = fetch(&c, &repo).await?;
    match f.tip {
        None => println!("ℹ️  Cloned an empty repository into {}", local_dir),
        Some(t) => {
            if no_checkout {
                repo::update_head_to(&t)?;
                println!("⏭️  Skipping checkout (--no-checkout)");
            } else {
                let n = switch_worktree(None, &t)?;
                repo::update_head_to(&t)?;
                println!("📥 {} commits, {} objects, {} files", f.commits, f.objects, n);
            }
            println!("✅ Cloned {} into {}", repo, local_dir);
        }
    }
    Ok(())
}

pub async fn list_repos(server: Option<&str>, insecure: bool) -> R<()> {
    let origin = crate::remote::default_origin(server)?;
    let c = Client::new(&origin, insecure)?;
    let list: RepoList = c.json::<(), _>(Method::GET, "/v1/repos", None).await?;
    if list.repositories.is_empty() {
        println!("📂 No repositories you can access on {} yet", origin);
        return Ok(());
    }
    println!("📂 Repositories on {} ({}):", origin, list.repositories.len());
    for r in list.repositories {
        let main = r.branches.get(BRANCH).map(|t| short(t).to_string()).unwrap_or_else(|| "empty".into());
        println!("  {}/{}  main {}", origin, r.name, main);
    }
    Ok(())
}
