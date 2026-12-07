use std::collections::HashMap;
use std::fs;
use std::path::Path;
use crate::ignore::Ignore;
use crate::index::VosIndex;
use crate::vos;

/// Represents the status of a file in the working directory
#[derive(Debug, PartialEq)]
pub enum FileStatus {
    Modified,
    Untracked,
    Deleted,
}

/// `orb check`: compare the working tree to the index written by the last
/// `orb save`. Read-only: files whose metadata changed are hashed in memory
/// to confirm a real change, but nothing is written to the object store.
pub fn check_status() -> Result<(), Box<dyn std::error::Error>> {
    let (empty, changes) = changes()?;
    if empty && changes.is_empty() {
        println!("📝 Repository is empty (no commits yet)");
        println!("\nTo create your first commit, use: orb save -m \"Initial commit\"");
        return Ok(());
    }
    display_status_results(&changes);
    Ok(())
}

/// Working-tree changes against the index; the flag is true when nothing is tracked.
pub fn changes() -> Result<(bool, Vec<(String, FileStatus)>), Box<dyn std::error::Error>> {
    if !Path::new(".orb").is_dir() {
        return Err("not an Orbit repository (run `orb init`)".into());
    }
    let index = VosIndex::load()?;
    let ignore = Ignore::load();

    // path -> (mtime, size), gathered during the directory walk itself.
    let mut current = HashMap::new();
    scan(Path::new("."), "", &ignore, &mut current)?;

    let mut changes = Vec::new();
    for (path, entry) in &index.entries {
        let file_path = Path::new(path);
        let Some(&(mtime, size)) = current.get(path) else {
            changes.push((path.clone(), FileStatus::Deleted));
            continue;
        };
        if (mtime != entry.mtime || size != entry.size) && vos::file_id_for(file_path)? != entry.file_id
        {
            changes.push((path.clone(), FileStatus::Modified));
        }
    }
    for path in current.keys() {
        if !index.entries.contains_key(path) {
            changes.push((path.clone(), FileStatus::Untracked));
        }
    }
    changes.sort_by(|a, b| a.0.cmp(&b.0));
    Ok((index.entries.is_empty(), changes))
}

/// Collect tracked-candidate paths (no hashing), honouring .orbignore and
/// skipping symlinks exactly as `orb save` does.
pub fn scan(path: &Path, current_path: &str, ignore: &Ignore, out: &mut HashMap<String, (u64, u64)>) -> Result<(), Box<dyn std::error::Error>> {
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let file_name = entry.file_name().to_string_lossy().to_string();
        let full_path = if current_path.is_empty() { file_name } else { format!("{}/{}", current_path, file_name) };
        // DirEntry::metadata does not follow symlinks and, on Windows, comes
        // from the directory listing itself (no extra syscall per file).
        let metadata = entry.metadata()?;
        if metadata.file_type().is_symlink() || ignore.is_ignored(&full_path, metadata.is_dir()) {
            continue;
        }
        if metadata.is_dir() {
            scan(&entry.path(), &full_path, ignore, out)?;
        } else if metadata.is_file() {
            let mtime = metadata.modified()?.duration_since(std::time::UNIX_EPOCH)?.as_secs();
            out.insert(full_path, (mtime, metadata.len()));
        }
    }
    Ok(())
}

fn display_status_results(changes: &[(String, FileStatus)]) {
    if changes.is_empty() {
        println!("✅ Working directory is clean");
        return;
    }
    for (label, status) in [("📝 Modified", FileStatus::Modified), ("❓ Untracked", FileStatus::Untracked), ("🗑️  Deleted", FileStatus::Deleted)] {
        let paths: Vec<_> = changes.iter().filter(|(_, s)| *s == status).map(|(p, _)| p).collect();
        if !paths.is_empty() {
            println!("{} files:", label);
            for p in paths {
                println!("   {}", p);
            }
            println!();
        }
    }
    println!("To save these changes, use: orb save -m \"<commit message>\"");
}
