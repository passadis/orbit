use std::collections::{HashSet, VecDeque};
use std::fs;
use std::io::Write;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};
use crate::ignore::Ignore;
use crate::index::VosIndex;
use crate::objects::{self, ObjectId};
use crate::vos;

const ORB_DIR: &str = ".orb";

pub fn init() -> Result<(), std::io::Error> {
    let root = Path::new(ORB_DIR);

    if root.exists() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "Orbit repository already initialized.",
        ));
    }

    fs::create_dir(root)?;
    fs::create_dir(root.join("objects"))?;
    fs::create_dir(root.join("refs"))?;

    let mut config_file = fs::File::create(root.join("config"))?;
    config_file.write_all(b"[core]\n")?;
    config_file.write_all(b"version = 0.1\n")?;
    // Object ids are Keccak-256 (pre-standard SHA-3), not FIPS-202 SHA3-256.
    config_file.write_all(b"hash_algorithm = keccak-256\n")?;

    let mut head_file = fs::File::create(root.join("HEAD"))?;
    head_file.write_all(b"ref: refs/heads/main\n")?;

    println!("✅ Initialized empty Orbit repository in {}", root.display());
    Ok(())
}

struct TreeBuilder<'a> {
    ignore: &'a Ignore,
    previous: &'a VosIndex,
    index: VosIndex,
    started_at: u64,
    rehashed: usize,
    reused: usize,
}

impl<'a> TreeBuilder<'a> {
    /// Recursively stores the working tree. Files whose size and mtime match
    /// the previous index (and whose objects exist) reuse the recorded id
    /// instead of being read and hashed again — this is what makes a commit
    /// after a one-file edit proportional to the edit, not the repository.
    fn build(&mut self, path: &Path, current_path: &str) -> Result<ObjectId, std::io::Error> {
        let mut entries = Vec::new();
        let mut dir_entries: Vec<_> = fs::read_dir(path)?.collect::<Result<_, _>>()?;
        dir_entries.sort_by_key(|e| e.file_name());

        for entry in dir_entries {
            let file_name = entry.file_name().to_string_lossy().to_string();
            let full_path = if current_path.is_empty() {
                file_name.clone()
            } else {
                format!("{}/{}", current_path, file_name)
            };

            // symlink_metadata: never follow links out of the repository (a
            // link to / would otherwise snapshot the whole filesystem).
            let metadata = entry.metadata()?; // lstat semantics; free on Windows
            if metadata.file_type().is_symlink() || self.ignore.is_ignored(&full_path, metadata.is_dir()) {
                continue;
            }

            let (mode, id) = if metadata.is_dir() {
                (0o040000, self.build(&entry.path(), &full_path)?)
            } else if metadata.is_file() {
                let mtime = metadata.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
                let size = metadata.len();
                // Racy-clean guard: a file modified in the same second as this
                // save could change again without its mtime moving, so only
                // trust metadata that is strictly older than the save.
                let reusable = self.previous.entries.get(&full_path).filter(|e| {
                    e.mtime == mtime && e.size == size && mtime < self.started_at && vos::object_exists(&e.file_id)
                });
                let file_id = match reusable {
                    Some(e) => {
                        self.reused += 1;
                        e.file_id.clone()
                    }
                    None => {
                        self.rehashed += 1;
                        vos::chunk_and_save_file(&entry.path())?.0
                    }
                };
                self.index.update_entry(full_path.clone(), mtime, size, file_id.clone());
                (0o100644, file_id)
            } else {
                continue;
            };

            entries.push(objects::DirectoryEntry { mode, name: file_name, id });
        }

        let directory_bytes = serde_json::to_vec(&objects::Directory { entries }).expect("Directory serializes");
        Ok(vos::save_object(&directory_bytes))
    }
}

/// `orb save`: snapshot the working tree as a child of the current HEAD (and,
/// while a merge is in progress, of `.orb/MERGE_HEAD`). Returns the new commit.
pub fn save_snapshot(message: &str) -> Result<Option<ObjectId>, std::io::Error> {
    let parent_id = head_commit()?;
    let merge_path = Path::new(ORB_DIR).join("MERGE_HEAD");
    let merge_parent = fs::read_to_string(&merge_path).ok().map(|s| s.trim().to_string()).filter(|s| vos::is_valid_object_id(s) && vos::object_exists(s));
    let previous = VosIndex::load().unwrap_or_else(|_| VosIndex::new());
    let ignore = Ignore::load();
    let started_at = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();

    let mut builder = TreeBuilder { ignore: &ignore, previous: &previous, index: VosIndex::new(), started_at, rehashed: 0, reused: 0 };
    let root_dir_id = builder.build(Path::new("."), "")?;

    if let Some(parent) = &parent_id {
        let parent_commit: objects::Commit = serde_json::from_slice(&vos::load_object(parent)?)?;
        if parent_commit.tree == root_dir_id && merge_parent.is_none() {
            builder.index.save().ok();
            println!("ℹ️  Nothing to save: working tree matches HEAD");
            return Ok(None);
        }
    }
    let conflicted = builder.index.entries.keys().filter(|_| merge_parent.is_some()).filter(|p| {
        fs::read(p).map_or(false, |d| d.len() < 8 * 1024 * 1024 && d.windows(8).any(|w| w == b"<<<<<<< ") && d.windows(8).any(|w| w == b">>>>>>> "))
    }).count();
    if merge_parent.is_some() && conflicted > 0 {
        return Err(std::io::Error::new(std::io::ErrorKind::Other, format!("{} file(s) still contain conflict markers (<<<<<<< / >>>>>>>); resolve them first", conflicted)));
    }

    if let Err(e) = builder.index.save() {
        eprintln!("Warning: Could not save VOS Index: {}", e);
    }

    let commit_obj = objects::Commit {
        tree: root_dir_id,
        parents: parent_id.into_iter().chain(merge_parent.clone()).collect(),
        author: author_identity(),
        timestamp: started_at as i64,
        message: message.to_string(),
        signature: None,
    };
    let commit_id = vos::save_object(&serde_json::to_vec(&commit_obj).expect("Commit serializes"));
    update_head(&commit_id)?;
    if merge_parent.is_some() {
        let _ = fs::remove_file(&merge_path);
    }

    println!(
        "✨ Saved {}commit {} to main: {} ({} files hashed, {} unchanged)",
        if merge_parent.is_some() { "merge " } else { "" },
        &commit_id[0..7],
        message,
        builder.rehashed,
        builder.reused
    );
    Ok(Some(commit_id))
}

/// Author for new commits: ORBIT_AUTHOR_NAME / ORBIT_AUTHOR_EMAIL, falling
/// back to the OS user. Previously every commit was attributed to a fixed
/// placeholder identity.
fn author_identity() -> String {
    let name = std::env::var("ORBIT_AUTHOR_NAME")
        .or_else(|_| std::env::var("USER"))
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_else(|_| "unknown".to_string());
    let email = std::env::var("ORBIT_AUTHOR_EMAIL").unwrap_or_else(|_| format!("{}@localhost", name));
    format!("{} <{}>", name, email)
}

/// The commit HEAD points to, or None in an empty repository.
pub fn head_commit() -> Result<Option<ObjectId>, std::io::Error> {
    let ref_path = Path::new(ORB_DIR).join("refs").join("heads").join("main");
    match fs::read_to_string(ref_path) {
        Ok(s) => {
            let id = s.trim().to_string();
            Ok(if vos::is_valid_object_id(&id) { Some(id) } else { None })
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn update_head(commit_id: &ObjectId) -> Result<(), std::io::Error> {
    let ref_path = Path::new(ORB_DIR).join("refs").join("heads").join("main");
    fs::create_dir_all(ref_path.parent().unwrap())?;
    fs::write(ref_path, commit_id.as_bytes())
}

/// Used by sync/clone to move HEAD to a commit that is already stored locally.
pub fn update_head_to(commit_id: &ObjectId) -> Result<(), std::io::Error> {
    if !vos::is_valid_object_id(commit_id) {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "invalid commit id"));
    }
    update_head(commit_id)
}

pub fn commit_parents(id: &str) -> Vec<ObjectId> {
    vos::load_object(id)
        .ok()
        .and_then(|d| serde_json::from_slice::<objects::Commit>(&d).ok())
        .map(|c| c.parents)
        .unwrap_or_default()
}

/// Every commit reachable from HEAD, HEAD first. Sent to the server as the
/// HAVE set so it only offers commits we lack.
pub fn get_local_commits() -> Result<Vec<ObjectId>, std::io::Error> {
    let mut out = Vec::new();
    let Some(head) = head_commit()? else { return Ok(out) };
    let mut seen = HashSet::new();
    let mut queue = VecDeque::from([head]);
    while let Some(id) = queue.pop_front() {
        if !seen.insert(id.clone()) || !vos::object_exists(&id) {
            continue;
        }
        queue.extend(commit_parents(&id));
        out.push(id);
    }
    Ok(out)
}

/// True when `ancestor` is reachable from `descendant` using local objects.
pub fn is_ancestor(ancestor: &str, descendant: &str) -> bool {
    let mut seen = HashSet::new();
    let mut queue = VecDeque::from([descendant.to_string()]);
    while let Some(id) = queue.pop_front() {
        if id == ancestor {
            return true;
        }
        if seen.insert(id.clone()) {
            queue.extend(commit_parents(&id));
        }
    }
    false
}

pub fn get_current_branch() -> Result<String, std::io::Error> {
    let head_path = Path::new(ORB_DIR).join("HEAD");
    if !head_path.exists() {
        return Ok("main".to_string());
    }
    let head_content = fs::read_to_string(head_path)?;
    Ok(head_content
        .trim()
        .strip_prefix("ref: refs/heads/")
        .unwrap_or("main")
        .to_string())
}

/// The most recent `limit` commits along the first-parent chain.
pub fn get_recent_commits(limit: usize) -> Result<Vec<crate::ai::CommitInfo>, std::io::Error> {
    let mut result = Vec::new();
    let mut next = head_commit()?;
    while let Some(id) = next.take() {
        if result.len() >= limit {
            break;
        }
        let Ok(data) = vos::load_object(&id) else { break };
        let Ok(commit) = serde_json::from_slice::<objects::Commit>(&data) else { break };
        result.push(crate::ai::CommitInfo {
            hash: id[..8].to_string(),
            message: commit.message.lines().next().unwrap_or("").to_string(),
            author: commit.author.clone(),
            timestamp: commit.timestamp,
        });
        next = commit.parents.first().cloned();
    }
    Ok(result)
}
