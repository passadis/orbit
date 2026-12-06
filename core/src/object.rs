//! The object model. Every object is addressed by the Keccak-256 hash of its
//! bytes (the pre-standard SHA-3 padding; kept so existing ids stay valid).
//!
//!   Commit -> Directory (tree) -> Directory | File -> chunk(s)
//!
//! Closure invariant: a server or client only stores an object once every
//! object it references is already stored. "Present" therefore always means
//! "complete", and history walks may stop at the first object they have.

use serde::{Deserialize, Serialize};
use sha3::{Digest, Keccak256};

pub type ObjectId = String;

/// Files larger than this are split into content-defined chunks so an edit
/// in a large file only stores (and transfers) the chunks that changed.
pub const CHUNK_THRESHOLD: usize = 8 * 1024 * 1024;
/// Hard upper bound for any single object; also bounds chunk size.
pub const MAX_OBJECT_BYTES: usize = 8 * 1024 * 1024;

pub fn hash_data(data: &[u8]) -> ObjectId {
    let mut h = Keccak256::new();
    h.update(data);
    format!("{:x}", h.finalize())
}

/// Object ids are 64 lowercase hex characters, nothing else.
pub fn is_valid_object_id(id: &str) -> bool {
    id.len() == 64 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// A file's content. Small files: `root_chunk_id` is the single chunk holding
/// the bytes. Large files: `chunks` lists the content-defined chunks in order
/// and `root_chunk_id` is the hash of the whole content (identity only; no
/// object is stored under it).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct File {
    pub root_chunk_id: ObjectId,
    pub size: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub chunks: Vec<ObjectId>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DirectoryEntry {
    /// 0o040000 directory, 0o100644 file
    pub mode: u32,
    pub name: String,
    pub id: ObjectId,
}

pub const MODE_DIR: u32 = 0o040000;
pub const MODE_FILE: u32 = 0o100644;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Directory {
    pub entries: Vec<DirectoryEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Commit {
    pub tree: ObjectId,
    /// 0 for the first commit, 1 normally, 2 for a merge.
    pub parents: Vec<ObjectId>,
    pub author: String,
    pub timestamp: i64,
    pub message: String,
    pub signature: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObjectKind {
    Commit,
    Tree,
    File,
    Chunk,
}

impl ObjectKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ObjectKind::Commit => "commit",
            ObjectKind::Tree => "tree",
            ObjectKind::File => "file",
            ObjectKind::Chunk => "chunk",
        }
    }
}

/// Objects carry no type tag; structured objects are JSON with known fields,
/// everything else is a chunk of file content.
pub fn classify(data: &[u8]) -> ObjectKind {
    if data.first() != Some(&b'{') {
        return ObjectKind::Chunk;
    }
    match serde_json::from_slice::<serde_json::Value>(data) {
        Ok(j) if j.get("tree").is_some() && j.get("author").is_some() && j.get("parents").is_some() => ObjectKind::Commit,
        Ok(j) if j.get("entries").map_or(false, |e| e.is_array()) => ObjectKind::Tree,
        Ok(j) if j.get("root_chunk_id").is_some() && j.get("size").is_some() => ObjectKind::File,
        _ => ObjectKind::Chunk,
    }
}

/// Ids this object references (excluding commit parents, which are history,
/// not content). Invalid ids are dropped.
pub fn content_refs(kind: ObjectKind, data: &[u8]) -> Vec<ObjectId> {
    let mut out = match kind {
        ObjectKind::Commit => serde_json::from_slice::<Commit>(data).map(|c| vec![c.tree]).unwrap_or_default(),
        ObjectKind::Tree => serde_json::from_slice::<Directory>(data)
            .map(|d| d.entries.into_iter().map(|e| e.id).collect())
            .unwrap_or_default(),
        ObjectKind::File => serde_json::from_slice::<File>(data)
            .map(|f| if f.chunks.is_empty() { vec![f.root_chunk_id] } else { f.chunks })
            .unwrap_or_default(),
        ObjectKind::Chunk => Vec::new(),
    };
    out.retain(|id| is_valid_object_id(id));
    out
}

pub fn commit_parents(data: &[u8]) -> Vec<ObjectId> {
    serde_json::from_slice::<Commit>(data)
        .map(|c| c.parents.into_iter().filter(|p| is_valid_object_id(p)).collect())
        .unwrap_or_default()
}

/// Everything an object needs to be present before it may be stored:
/// content references plus, for commits, the parents.
pub fn all_refs(kind: ObjectKind, data: &[u8]) -> Vec<ObjectId> {
    let mut r = content_refs(kind, data);
    if kind == ObjectKind::Commit {
        r.extend(commit_parents(data));
    }
    r
}

/// Tree entry names must be a single ordinary path component.
pub fn is_safe_entry_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && name != ".orb"
        && name != ".git"
        && !name.contains(['/', '\\', '\0', ':'])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_and_refs() {
        let chunk = b"hello";
        let cid = hash_data(chunk);
        let file = serde_json::to_vec(&File { root_chunk_id: cid.clone(), size: 5, chunks: vec![] }).unwrap();
        assert_eq!(classify(&file), ObjectKind::File);
        assert_eq!(content_refs(ObjectKind::File, &file), vec![cid.clone()]);
        // Legacy files (no `chunks` key) keep their ids.
        assert!(!String::from_utf8_lossy(&file).contains("chunks"));
        let fid = hash_data(&file);
        let tree = serde_json::to_vec(&Directory { entries: vec![DirectoryEntry { mode: MODE_FILE, name: "a".into(), id: fid.clone() }] }).unwrap();
        assert_eq!(classify(&tree), ObjectKind::Tree);
        let commit = serde_json::to_vec(&Commit { tree: hash_data(&tree), parents: vec![], author: "a".into(), timestamp: 0, message: "m".into(), signature: None }).unwrap();
        assert_eq!(classify(&commit), ObjectKind::Commit);
        assert_eq!(classify(b"{not json"), ObjectKind::Chunk);
        assert_eq!(classify(br#"{"entries": 3}"#), ObjectKind::Chunk);
    }
}
