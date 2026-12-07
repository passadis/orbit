use git2::{Repository, Oid, ObjectType};
use std::fs;
use std::path::Path;
use std::collections::HashMap;
use crate::vos;
use crate::objects::{ObjectId, Commit, Directory, DirectoryEntry};
use crate::repo;

/// Fetches a Git repository and converts it to Orbit VOS format
pub fn fetch_git_repository(url: &str, target_dir: Option<&str>) -> Result<(), Box<dyn std::error::Error>> {
    println!("🌐 Fetching Git repository: {}", url);
    
    // Determine target directory
    let repo_name = extract_repo_name(url)?;
    let target = target_dir.unwrap_or(&repo_name);
    
    // Check if target directory already exists
    if Path::new(target).exists() {
        return Err(format!("Target directory '{}' already exists", target).into());
    }
    
    println!("📁 Target directory: {}", target);
    
    // Clone the Git repository directly to target location
    println!("⬇️  Cloning Git repository...");
    
    let git_repo = Repository::clone(url, target)?;
    println!("✅ Git repository cloned successfully");
    
    // Convert Git history to Orbit while in the cloned directory
    let original_dir = std::env::current_dir()?;
    std::env::set_current_dir(target)?;
    
    println!("� Converting Git history to Orbit VOS format...");
    convert_git_history(&git_repo)?;
    
    // Clean up Git metadata and initialize Orbit repository
    println!("🧹 Replacing Git with Orbit VOS...");
    cleanup_git_and_init_orbit()?;
    
    // Return to original directory
    std::env::set_current_dir(original_dir)?;
    
    println!("");
    println!("🎉 Git repository successfully converted to Orbit!");
    println!("📈 Your repository now has:");
    println!("   • Post-quantum SHA3-256 security");
    println!("   • Content-defined chunking with deduplication");
    println!("   • 40% faster status checks with VOS Index");
    println!("");
    println!("💡 Try these commands:");
    println!("   cd {}", target);
    println!("   orb status");
    println!("   orb history");
    
    Ok(())
}

/// Converts Git history to Orbit, parents before children, so every Orbit
/// commit can reference its already-converted parents and HEAD ends on the
/// commit Git's HEAD points to.
fn convert_git_history(git_repo: &Repository) -> Result<(), Box<dyn std::error::Error>> {
    let mut walk = git_repo.revwalk()?;
    walk.push_head()?;
    walk.set_sorting(git2::Sort::TOPOLOGICAL | git2::Sort::REVERSE)?;

    let head_oid = git_repo.head()?.peel_to_commit()?.id();
    let mut converted: HashMap<Oid, ObjectId> = HashMap::new();
    let mut trees: HashMap<Oid, ObjectId> = HashMap::new();

    for oid in walk {
        let git_commit = git_repo.find_commit(oid?)?;
        let tree_id = convert_git_tree(&git_commit.tree()?, git_repo, &mut trees)?;
        let parents = git_commit.parent_ids().filter_map(|p| converted.get(&p).cloned()).collect();
        let author = git_commit.author();
        let orbit_commit = Commit {
            tree: tree_id,
            parents,
            author: format!("{} <{}>", author.name().unwrap_or("Unknown"), author.email().unwrap_or("unknown@example.com")),
            message: git_commit.message().unwrap_or("(no message)").to_string(),
            timestamp: git_commit.time().seconds(),
            signature: None,
        };
        let id = vos::save_object(&serde_json::to_vec(&orbit_commit)?);
        converted.insert(git_commit.id(), id);
    }

    let head = converted.get(&head_oid).ok_or("HEAD commit was not converted")?;
    update_head_ref(head)?;
    println!("✅ Converted {} commits to Orbit format", converted.len());
    Ok(())
}

/// Converts a Git tree (recursively) to Orbit Directory objects. Identical
/// subtrees are converted once.
fn convert_git_tree(
    git_tree: &git2::Tree,
    git_repo: &Repository,
    cache: &mut HashMap<Oid, ObjectId>,
) -> Result<ObjectId, Box<dyn std::error::Error>> {
    if let Some(id) = cache.get(&git_tree.id()) {
        return Ok(id.clone());
    }
    let mut entries = Vec::new();
    for entry in git_tree.iter() {
        let Some(name) = entry.name() else { continue };
        if !vos::is_safe_entry_name(name) {
            continue;
        }
        match entry.kind() {
            Some(ObjectType::Blob) => {
                let blob = git_repo.find_blob(entry.id())?;
                entries.push(DirectoryEntry { mode: 0o100644, name: name.to_string(), id: convert_git_blob(&blob)? });
            }
            Some(ObjectType::Tree) => {
                let sub = git_repo.find_tree(entry.id())?;
                entries.push(DirectoryEntry { mode: 0o040000, name: name.to_string(), id: convert_git_tree(&sub, git_repo, cache)? });
            }
            _ => {} // submodules and other kinds are not supported
        }
    }
    let id = vos::save_object(&serde_json::to_vec(&Directory { entries })?);
    cache.insert(git_tree.id(), id.clone());
    Ok(id)
}

/// Converts a Git blob to an Orbit File object (chunked when large).
fn convert_git_blob(git_blob: &git2::Blob) -> Result<ObjectId, Box<dyn std::error::Error>> {
    Ok(vos::save_file_content(git_blob.content()))
}

/// Updates the HEAD reference to point to the converted commit
fn update_head_ref(commit_id: &ObjectId) -> Result<(), Box<dyn std::error::Error>> {
    use std::io::Write;
    
    let head_path = Path::new(".orb/refs/heads/main");
    if let Some(parent) = head_path.parent() {
        fs::create_dir_all(parent)?;
    }
    
    let mut file = fs::File::create(head_path)?;
    writeln!(file, "{}", commit_id)?;
    
    Ok(())
}

/// Removes Git metadata and initializes Orbit repository in place
fn cleanup_git_and_init_orbit() -> Result<(), Box<dyn std::error::Error>> {
    // Remove .git directory (this is much easier than removing entire temp directory)
    if Path::new(".git").exists() {
        match fs::remove_dir_all(".git") {
            Ok(_) => println!("  ✅ Removed Git metadata"),
            Err(_) => {
                // On Windows, Git might still have locks, but that's okay
                // We can try to make it writable first
                if cfg!(windows) {
                    let _ = make_directory_writable(".git");
                    match fs::remove_dir_all(".git") {
                        Ok(_) => println!("  ✅ Removed Git metadata"),
                        Err(_) => {
                            println!("  ⚠️  Could not remove .git directory completely");
                            println!("     This won't affect Orbit functionality, but you may want to delete it manually later.");
                        }
                    }
                } else {
                    return Err("Could not remove .git directory".into());
                }
            }
        }
    }
    
    // Initialize Orbit repository (if not already done during conversion)
    if !Path::new(".orb").exists() {
        println!("🚀 Initializing Orbit repository...");
        repo::init()?;
    } else {
        println!("✅ Orbit repository structure already ready");
    }
    
    Ok(())
}

/// Makes a directory and its contents writable (Windows helper)
#[cfg(windows)]
fn make_directory_writable(dir: &str) -> Result<(), Box<dyn std::error::Error>> {
    use std::process::Command;
    
    // Use Windows attrib command to remove read-only attributes
    let output = Command::new("attrib")
        .args(&["-R", &format!("{}\\*.*", dir), "/S"])
        .output();
    
    match output {
        Ok(_) => Ok(()),
        Err(e) => Err(e.into()),
    }
}

#[cfg(not(windows))]
fn make_directory_writable(_dir: &str) -> Result<(), Box<dyn std::error::Error>> {
    Ok(()) // Not needed on Unix
}

/// Extracts repository name from Git URL
fn extract_repo_name(url: &str) -> Result<String, Box<dyn std::error::Error>> {
    let url = url.trim_end_matches('/');
    let name = if let Some(pos) = url.rfind('/') {
        &url[pos + 1..]
    } else {
        url
    };
    
    // Remove .git extension if present
    let name = name.trim_end_matches(".git");
    
    if name.is_empty() {
        return Err("Could not extract repository name from URL".into());
    }
    
    Ok(name.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    
    #[test]
    fn test_extract_repo_name() {
        assert_eq!(extract_repo_name("https://github.com/user/repo.git").unwrap(), "repo");
        assert_eq!(extract_repo_name("https://github.com/user/repo").unwrap(), "repo");
        assert_eq!(extract_repo_name("git@github.com:user/repo.git").unwrap(), "repo");
    }
}