//! On-disk repository store. Every path built from client input is built
//! here, after validation.
//!
//!   <root>/<owner>/<repo>/metadata.json
//!   <root>/<owner>/<repo>/objects/ab/<rest>.z    kind byte + zstd(data)   (v0.7+)
//!   <root>/<owner>/<repo>/objects/ab/<rest>      raw data                  (v0.5/v0.6, read-only)
//!   <root>/<owner>/<repo>/refs/heads/<branch>
//!
//! Closure invariant: an object is written only after every object it
//! references (and, for commits, every parent) is present. "Present"
//! therefore means "complete", which lets history walks stop early and makes
//! a branch update safe to accept once its commit is present.

use orbit_core::names::{is_valid_branch, is_valid_repo_name, SHARED_NAMESPACE};
use orbit_core::object::{all_refs, classify, commit_parents, is_valid_object_id, ObjectKind};
use orbit_core::pack::{byte_kind, kind_byte, order_children_first, PackObject};
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

const MAX_WALK: usize = 1_000_000;

pub fn atomic_write(path: &Path, data: &[u8]) -> io::Result<()> {
    let dir = path.parent().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no parent dir"))?;
    fs::create_dir_all(dir)?;
    let mut rnd = [0u8; 8];
    getrandom::getrandom(&mut rnd).map_err(|e| io::Error::new(io::ErrorKind::Other, e.to_string()))?;
    let tmp = dir.join(format!(".tmp-{}-{}", std::process::id(), rnd.iter().map(|b| format!("{:02x}", b)).collect::<String>()));
    {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        e
    })
}

#[derive(Clone)]
pub struct Store {
    root: PathBuf,
}

impl Store {
    pub fn new(root: PathBuf) -> io::Result<Self> {
        fs::create_dir_all(&root)?;
        Ok(Store { root })
    }

    fn repo_dir(&self, repo: &str) -> PathBuf {
        debug_assert!(is_valid_repo_name(repo));
        match repo.split_once('/') {
            Some((owner, name)) => self.root.join(owner).join(name),
            None => self.root.join(SHARED_NAMESPACE).join(repo),
        }
    }

    fn object_paths(&self, repo: &str, id: &str) -> (PathBuf, PathBuf) {
        debug_assert!(is_valid_object_id(id));
        let dir = self.repo_dir(repo).join("objects").join(&id[..2]);
        (dir.join(format!("{}.z", &id[2..])), dir.join(&id[2..]))
    }

    fn tip_path(&self, repo: &str, branch: &str) -> PathBuf {
        debug_assert!(is_valid_branch(branch));
        self.repo_dir(repo).join("refs").join("heads").join(branch)
    }

    pub fn repo_exists(&self, repo: &str) -> bool {
        is_valid_repo_name(repo) && self.repo_dir(repo).join("metadata.json").is_file()
            || is_valid_repo_name(repo) && self.repo_dir(repo).join("objects").is_dir()
    }

    pub fn create_repo(&self, repo: &str) -> Result<(), String> {
        if !is_valid_repo_name(repo) {
            return Err("invalid repository name".into());
        }
        let dir = self.repo_dir(repo);
        fs::create_dir_all(dir.join("objects")).map_err(|e| format!("cannot create repository: {}", e))?;
        let metadata = serde_json::json!({ "name": repo, "created_at": chrono::Utc::now().to_rfc3339(), "format": 2 });
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(dir.join("metadata.json"))
            .map_err(|e| if e.kind() == io::ErrorKind::AlreadyExists { "exists".to_string() } else { e.to_string() })?;
        f.write_all(serde_json::to_string_pretty(&metadata).unwrap().as_bytes()).map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn has_object(&self, repo: &str, id: &str) -> bool {
        if !is_valid_object_id(id) {
            return false;
        }
        let (new, legacy) = self.object_paths(repo, id);
        new.is_file() || legacy.is_file()
    }

    pub fn read_object(&self, repo: &str, id: &str) -> io::Result<Option<(ObjectKind, Vec<u8>)>> {
        if !is_valid_object_id(id) {
            return Ok(None);
        }
        let (new, legacy) = self.object_paths(repo, id);
        match fs::read(&new) {
            Ok(raw) if !raw.is_empty() => {
                let kind = byte_kind(raw[0]).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "bad object header"))?;
                let data = zstd::stream::decode_all(&raw[1..])?;
                return Ok(Some((kind, data)));
            }
            Ok(_) => return Err(io::Error::new(io::ErrorKind::InvalidData, "empty object file")),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        match fs::read(&legacy) {
            Ok(data) => Ok(Some((classify(&data), data))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn write_object(&self, repo: &str, o: &PackObject) -> io::Result<()> {
        let (new, _) = self.object_paths(repo, &o.id);
        let mut buf = vec![kind_byte(o.kind)];
        buf.extend(zstd::stream::encode_all(o.data.as_slice(), 3)?);
        atomic_write(&new, &buf)
    }

    /// Store verified pack objects (ids and kinds were checked by
    /// `pack::decode`). Enforces the closure invariant across store + pack.
    pub fn store_pack(&self, repo: &str, objects: Vec<PackObject>) -> Result<(usize, usize), String> {
        let in_pack: HashSet<String> = objects.iter().map(|o| o.id.clone()).collect();
        let mut missing = Vec::new();
        for o in &objects {
            for r in all_refs(o.kind, &o.data) {
                if !in_pack.contains(&r) && !self.has_object(repo, &r) {
                    missing.push(r);
                }
            }
        }
        if !missing.is_empty() {
            missing.sort();
            missing.dedup();
            missing.truncate(20);
            return Err(format!("objects reference ids that are neither in the pack nor on the server: {}", missing.join(", ")));
        }
        let (mut stored, mut present) = (0, 0);
        for o in order_children_first(objects) {
            if self.has_object(repo, &o.id) {
                present += 1;
                continue;
            }
            self.write_object(repo, &o).map_err(|e| format!("cannot persist object {}: {}", o.id, e))?;
            stored += 1;
        }
        Ok((stored, present))
    }

    pub fn read_tip(&self, repo: &str, branch: &str) -> Option<String> {
        if !is_valid_branch(branch) {
            return None;
        }
        fs::read_to_string(self.tip_path(repo, branch)).ok().map(|s| s.trim().to_string()).filter(|s| is_valid_object_id(s))
    }

    pub fn write_tip(&self, repo: &str, branch: &str, commit: &str) -> io::Result<()> {
        atomic_write(&self.tip_path(repo, branch), commit.as_bytes())
    }

    pub fn branches(&self, repo: &str) -> BTreeMap<String, String> {
        let heads = self.repo_dir(repo).join("refs").join("heads");
        let Ok(entries) = fs::read_dir(heads) else { return BTreeMap::new() };
        entries
            .flatten()
            .filter_map(|e| e.file_name().to_str().map(str::to_string))
            .filter(|b| is_valid_branch(b))
            .filter_map(|b| self.read_tip(repo, &b).map(|t| (b, t)))
            .collect()
    }

    fn parents_of(&self, repo: &str, id: &str) -> Vec<String> {
        match self.read_object(repo, id) {
            Ok(Some((ObjectKind::Commit, data))) => commit_parents(&data),
            _ => Vec::new(),
        }
    }

    pub fn is_commit(&self, repo: &str, id: &str) -> bool {
        matches!(self.read_object(repo, id), Ok(Some((ObjectKind::Commit, _))))
    }

    /// Commits reachable from `tip` that are not reachable from `haves`
    /// (walk stops at any commit in `haves`), oldest first.
    pub fn missing_commits(&self, repo: &str, tip: &str, haves: &HashSet<String>) -> Vec<String> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        let mut queue = VecDeque::from([tip.to_string()]);
        while let Some(id) = queue.pop_front() {
            if seen.len() >= MAX_WALK || !seen.insert(id.clone()) || haves.contains(&id) || !self.has_object(repo, &id) {
                continue;
            }
            queue.extend(self.parents_of(repo, &id));
            out.push(id);
        }
        // BFS from the tip visits newer commits first; reverse for oldest first.
        // For merges this is a valid parents-first order only if we sort by
        // dependency, so do a final topological pass.
        out.reverse();
        topo_parents_first(out, |id| self.parents_of(repo, id))
    }

    pub fn is_ancestor(&self, repo: &str, ancestor: &str, descendant: &str) -> bool {
        let mut seen = HashSet::new();
        let mut queue = VecDeque::from([descendant.to_string()]);
        while let Some(id) = queue.pop_front() {
            if id == ancestor {
                return true;
            }
            if seen.len() >= MAX_WALK || !seen.insert(id.clone()) {
                continue;
            }
            queue.extend(self.parents_of(repo, &id));
        }
        false
    }

    pub fn list_repos(&self) -> Vec<String> {
        let mut out = Vec::new();
        let Ok(owners) = fs::read_dir(&self.root) else { return out };
        for owner in owners.flatten() {
            if !owner.path().is_dir() {
                continue;
            }
            let Some(owner_name) = owner.file_name().to_str().map(str::to_string) else { continue };
            let Ok(repos) = fs::read_dir(owner.path()) else { continue };
            for repo in repos.flatten() {
                let Some(repo_name) = repo.file_name().to_str().map(str::to_string) else { continue };
                let full = if owner_name == SHARED_NAMESPACE { repo_name } else { format!("{}/{}", owner_name, repo_name) };
                if is_valid_repo_name(&full) && self.repo_exists(&full) {
                    out.push(full);
                }
            }
        }
        out.sort();
        out
    }
}

/// Order commits so every commit comes after its parents that are in the set.
fn topo_parents_first(ids: Vec<String>, parents: impl Fn(&str) -> Vec<String>) -> Vec<String> {
    let set: HashSet<String> = ids.iter().cloned().collect();
    let mut done = HashSet::new();
    let mut out = Vec::with_capacity(ids.len());
    for root in ids {
        let mut stack = vec![(root, false)];
        while let Some((id, expanded)) = stack.pop() {
            if done.contains(&id) {
                continue;
            }
            if expanded {
                done.insert(id.clone());
                out.push(id);
                continue;
            }
            stack.push((id.clone(), true));
            for p in parents(&id) {
                if set.contains(&p) && !done.contains(&p) {
                    stack.push((p, false));
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use orbit_core::object::{hash_data, Commit, Directory};

    fn tmp() -> Store {
        let mut r = [0u8; 8];
        getrandom::getrandom(&mut r).unwrap();
        Store::new(std::env::temp_dir().join(format!("orb-store-{:x}", u64::from_le_bytes(r)))).unwrap()
    }

    fn obj(kind: ObjectKind, data: Vec<u8>) -> PackObject {
        PackObject { kind, id: hash_data(&data), data }
    }

    fn commit(tree: &str, parents: &[&str]) -> PackObject {
        obj(ObjectKind::Commit, serde_json::to_vec(&Commit { tree: tree.into(), parents: parents.iter().map(|s| s.to_string()).collect(), author: "a".into(), timestamp: 0, message: "m".into(), signature: None }).unwrap())
    }

    #[test]
    fn closure_is_enforced_and_objects_are_scoped() {
        let s = tmp();
        s.create_repo("alice/r").unwrap();
        s.create_repo("bob/r").unwrap();
        let tree = obj(ObjectKind::Tree, serde_json::to_vec(&Directory { entries: vec![] }).unwrap());
        let c1 = commit(&tree.id, &[]);
        // Commit without its tree is refused.
        assert!(s.store_pack("alice/r", vec![c1.clone()]).is_err());
        assert_eq!(s.store_pack("alice/r", vec![c1.clone(), tree.clone()]).unwrap(), (2, 0));
        assert!(s.has_object("alice/r", &c1.id));
        assert!(!s.has_object("bob/r", &c1.id));
        let (k, d) = s.read_object("alice/r", &tree.id).unwrap().unwrap();
        assert_eq!(k, ObjectKind::Tree);
        assert_eq!(hash_data(&d), tree.id);
        let c2 = commit(&tree.id, &[&c1.id]);
        s.store_pack("alice/r", vec![c2.clone()]).unwrap();
        assert_eq!(s.missing_commits("alice/r", &c2.id, &HashSet::new()), vec![c1.id.clone(), c2.id.clone()]);
        assert_eq!(s.missing_commits("alice/r", &c2.id, &HashSet::from([c1.id.clone()])), vec![c2.id.clone()]);
        assert!(s.is_ancestor("alice/r", &c1.id, &c2.id));
        // Commit parents must be present too.
        let orphan = commit(&tree.id, &[&"a".repeat(64)]);
        assert!(s.store_pack("alice/r", vec![orphan]).is_err());
    }

    #[test]
    fn create_repo_is_exclusive() {
        let s = tmp();
        s.create_repo("alice/r").unwrap();
        assert!(s.create_repo("alice/r").is_err());
        assert!(s.create_repo("../x").is_err());
    }
}
