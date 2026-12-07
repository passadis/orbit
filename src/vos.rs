//! Local object store (`.orb/objects`).
//!
//!   .orb/objects/ab/<rest>.z   zstd-compressed object (v0.7+)
//!   .orb/objects/ab/<rest>     uncompressed object (older repositories; still read)
//!
//! Object ids are the Keccak-256 of the *uncompressed* bytes, so compression
//! never changes an id. Files above `CHUNK_THRESHOLD` are split with
//! content-defined chunking (FastCDC): an edit in the middle of a large file
//! stores and transfers only the chunks around the edit.

use crate::objects::{self, ObjectId};
pub use orbit_core::object::{hash_data, is_safe_entry_name, is_valid_object_id, CHUNK_THRESHOLD, MAX_OBJECT_BYTES};
use serde::Serialize;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub fn hash_object<T: Serialize>(object: &T) -> Result<ObjectId, serde_json::Error> {
    Ok(hash_data(&serde_json::to_vec(object)?))
}

fn paths(id: &str) -> io::Result<(PathBuf, PathBuf)> {
    if !is_valid_object_id(id) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, format!("invalid object id: {:?}", id)));
    }
    let dir = Path::new(".orb").join("objects").join(&id[..2]);
    Ok((dir.join(format!("{}.z", &id[2..])), dir.join(&id[2..])))
}

pub fn object_exists(id: &str) -> bool {
    paths(id).map_or(false, |(z, raw)| z.is_file() || raw.is_file())
}

pub fn load_object(id: &str) -> io::Result<Vec<u8>> {
    let (z, raw) = paths(id)?;
    match fs::read(&z) {
        Ok(c) => zstd::stream::decode_all(c.as_slice()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => fs::read(raw),
        Err(e) => Err(e),
    }
}

/// Saves data under its own hash (compressed); returns the id.
pub fn save_object(data: &[u8]) -> ObjectId {
    let id = hash_data(data);
    if let Err(e) = write_new(&id, data) {
        eprintln!("Warning: could not save object {}: {}", id, e);
    }
    id
}

fn write_new(id: &str, data: &[u8]) -> io::Result<()> {
    if object_exists(id) {
        return Ok(());
    }
    let (z, _) = paths(id)?;
    write_atomic(&z, &zstd::stream::encode_all(data, 3)?)
}

/// Stores an object received from a server after checking its hash.
/// Existing objects are never overwritten.
pub fn store_object_with_id(id: &str, data: &[u8]) -> io::Result<()> {
    let actual = hash_data(data);
    if actual != id {
        return Err(io::Error::new(io::ErrorKind::InvalidData, format!("integrity check failed: object {} hashes to {}", id, actual)));
    }
    write_new(id, data)
}

/// The File object for `content`, plus the chunks that hold the bytes.
pub fn build_file(content: &[u8]) -> (objects::File, Vec<(ObjectId, Vec<u8>)>) {
    if content.len() <= CHUNK_THRESHOLD {
        let id = hash_data(content);
        return (objects::File { root_chunk_id: id.clone(), size: content.len(), chunks: vec![] }, vec![(id, content.to_vec())]);
    }
    let cdc = fastcdc::v2020::FastCDC::new(content, 1024 * 1024, 2 * 1024 * 1024, MAX_OBJECT_BYTES as u32);
    let chunks: Vec<(ObjectId, Vec<u8>)> = cdc
        .map(|c| {
            let bytes = content[c.offset..c.offset + c.length].to_vec();
            (hash_data(&bytes), bytes)
        })
        .collect();
    let file = objects::File { root_chunk_id: hash_data(content), size: content.len(), chunks: chunks.iter().map(|c| c.0.clone()).collect() };
    (file, chunks)
}

/// The File object id a working-tree file *would* get, without writing.
pub fn file_id_for(path: &Path) -> io::Result<ObjectId> {
    let content = fs::read(path)?;
    let (file, _) = build_file(&content);
    Ok(hash_object(&file).expect("File serializes"))
}

/// Stores a file's content (chunks, then the File object); returns the File id.
pub fn save_file_content(content: &[u8]) -> ObjectId {
    let (file, chunks) = build_file(content);
    for (_, bytes) in &chunks {
        save_object(bytes);
    }
    save_object(&serde_json::to_vec(&file).expect("File serializes"))
}

pub fn chunk_and_save_file(path: &Path) -> io::Result<(ObjectId, usize)> {
    let content = fs::read(path)?;
    Ok((save_file_content(&content), content.len()))
}

/// The bytes of a stored File object.
pub fn read_file_content(file: &objects::File) -> io::Result<Vec<u8>> {
    if file.chunks.is_empty() {
        return load_object(&file.root_chunk_id);
    }
    let mut out = Vec::with_capacity(file.size);
    for c in &file.chunks {
        out.extend(load_object(c)?);
    }
    if hash_data(&out) != file.root_chunk_id {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "reassembled file does not match its recorded hash"));
    }
    Ok(out)
}

pub fn read_file_object(file_id: &str) -> io::Result<Vec<u8>> {
    let file: objects::File = serde_json::from_slice(&load_object(file_id)?).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    read_file_content(&file)
}

fn write_atomic(path: &Path, data: &[u8]) -> io::Result<()> {
    let dir = path.parent().expect("object paths have a parent");
    fs::create_dir_all(dir)?;
    let mut r = [0u8; 6];
    let _ = getrandom::getrandom(&mut r);
    let tmp = dir.join(format!(".tmp-{}-{}", std::process::id(), r.iter().map(|b| format!("{:02x}", b)).collect::<String>()));
    fs::write(&tmp, data)?;
    fs::rename(&tmp, path).or_else(|e| {
        let _ = fs::remove_file(&tmp);
        if path.exists() { Ok(()) } else { Err(e) }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_files_keep_their_v06_ids() {
        // Same File JSON as v0.6 (no `chunks` key), so existing ids are stable.
        let (file, chunks) = build_file(b"hello");
        assert_eq!(chunks.len(), 1);
        let json = String::from_utf8(serde_json::to_vec(&file).unwrap()).unwrap();
        assert_eq!(json, format!(r#"{{"root_chunk_id":"{}","size":5}}"#, hash_data(b"hello")));
    }

    #[test]
    fn large_files_chunk_and_an_edit_reuses_most_chunks() {
        let mut x: u64 = 0x9E3779B97F4A7C15;
        let mut data: Vec<u8> = (0..20 * 1024 * 1024u32)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                (x >> 24) as u8
            })
            .collect();
        let (f1, c1) = build_file(&data);
        assert!(c1.len() > 3, "chunked into {}", c1.len());
        assert!(c1.iter().all(|(_, b)| b.len() <= MAX_OBJECT_BYTES));
        data[10 * 1024 * 1024] ^= 0xff;
        let (f2, c2) = build_file(&data);
        let shared = c2.iter().filter(|(id, _)| f1.chunks.contains(id)).count();
        assert!(shared + 2 >= c2.len(), "only the edited chunk should change: {} of {} shared", shared, c2.len());
        assert_ne!(f1.root_chunk_id, f2.root_chunk_id);
    }
}
