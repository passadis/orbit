//! Transfer pack: a zstd-compressed sequence of typed objects.
//!
//!   "ORBPACK1" | zstd( record* )
//!   record = kind:u8 | id:32 bytes | len:u32 BE | data[len]
//!
//! The type travels with each object because content alone is ambiguous (a
//! user's JSON file can look like a commit). Receivers verify every id
//! against the content hash and that structured objects parse as their kind.

use crate::object::{hash_data, is_valid_object_id, Commit, Directory, File, ObjectKind, MAX_OBJECT_BYTES};
use std::io::{Read, Write};

const MAGIC: &[u8; 8] = b"ORBPACK1";
pub const CONTENT_TYPE: &str = "application/x-orbit-pack";

#[derive(Debug, Clone)]
pub struct PackObject {
    pub kind: ObjectKind,
    pub id: String,
    pub data: Vec<u8>,
}

pub fn kind_byte(k: ObjectKind) -> u8 {
    match k {
        ObjectKind::Commit => 1,
        ObjectKind::Tree => 2,
        ObjectKind::File => 3,
        ObjectKind::Chunk => 4,
    }
}

pub fn byte_kind(b: u8) -> Option<ObjectKind> {
    Some(match b {
        1 => ObjectKind::Commit,
        2 => ObjectKind::Tree,
        3 => ObjectKind::File,
        4 => ObjectKind::Chunk,
        _ => return None,
    })
}

fn hex_to_bytes(id: &str) -> [u8; 32] {
    let mut out = [0u8; 32];
    for i in 0..32 {
        out[i] = u8::from_str_radix(&id[2 * i..2 * i + 2], 16).expect("validated id");
    }
    out
}

fn bytes_to_hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{:02x}", x)).collect()
}

/// Encode objects in the given order. Callers order children before parents.
pub fn encode(objects: &[PackObject]) -> std::io::Result<Vec<u8>> {
    let mut out = MAGIC.to_vec();
    let mut enc = zstd::stream::write::Encoder::new(&mut out, 3)?;
    for o in objects {
        if !is_valid_object_id(&o.id) {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid object id"));
        }
        enc.write_all(&[kind_byte(o.kind)])?;
        enc.write_all(&hex_to_bytes(&o.id))?;
        enc.write_all(&(o.data.len() as u32).to_be_bytes())?;
        enc.write_all(&o.data)?;
    }
    enc.finish()?;
    Ok(out)
}

/// Check that structured objects parse as the kind they claim.
pub fn kind_matches(kind: ObjectKind, data: &[u8]) -> bool {
    match kind {
        ObjectKind::Commit => serde_json::from_slice::<Commit>(data).is_ok(),
        ObjectKind::Tree => serde_json::from_slice::<Directory>(data).is_ok(),
        ObjectKind::File => serde_json::from_slice::<File>(data).is_ok(),
        ObjectKind::Chunk => true,
    }
}

/// Decode and verify a pack. `max_total` bounds the decompressed size so a
/// small compressed body cannot expand without limit.
pub fn decode(body: &[u8], max_total: usize) -> Result<Vec<PackObject>, String> {
    if body.len() < MAGIC.len() || &body[..MAGIC.len()] != MAGIC {
        return Err("not an Orbit pack".into());
    }
    let dec = zstd::stream::read::Decoder::new(&body[MAGIC.len()..]).map_err(|e| e.to_string())?;
    let mut r = dec.take(max_total as u64 + 1);
    let mut out = Vec::new();
    let mut total = 0usize;
    loop {
        let mut head = [0u8; 37];
        match read_exact_or_eof(&mut r, &mut head)? {
            false => break,
            true => {}
        }
        let kind = byte_kind(head[0]).ok_or("unknown object kind in pack")?;
        let id = bytes_to_hex(&head[1..33]);
        let len = u32::from_be_bytes([head[33], head[34], head[35], head[36]]) as usize;
        if len > MAX_OBJECT_BYTES {
            return Err(format!("object {} is larger than {} bytes", id, MAX_OBJECT_BYTES));
        }
        total += len + 37;
        if total > max_total {
            return Err(format!("pack expands beyond {} bytes", max_total));
        }
        let mut data = vec![0u8; len];
        r.read_exact(&mut data).map_err(|_| "truncated pack")?;
        let actual = hash_data(&data);
        if actual != id {
            return Err(format!("object {} hashes to {}", id, actual));
        }
        if !kind_matches(kind, &data) {
            return Err(format!("object {} is not a valid {}", id, kind.as_str()));
        }
        out.push(PackObject { kind, id, data });
    }
    Ok(out)
}

fn read_exact_or_eof<R: Read>(r: &mut R, buf: &mut [u8]) -> Result<bool, String> {
    let mut filled = 0;
    while filled < buf.len() {
        match r.read(&mut buf[filled..]) {
            Ok(0) if filled == 0 => return Ok(false),
            Ok(0) => return Err("truncated pack".into()),
            Ok(n) => filled += n,
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(true)
}

/// Order objects so every object comes after the objects it references
/// (within the set). Objects whose references are outside the set are
/// assumed satisfied by the receiver's store; the receiver checks.
pub fn order_children_first(objects: Vec<PackObject>) -> Vec<PackObject> {
    use std::collections::{HashMap, HashSet};
    let ids: HashSet<String> = objects.iter().map(|o| o.id.clone()).collect();
    let mut by_id: HashMap<String, PackObject> = HashMap::new();
    let mut order_in: Vec<String> = Vec::new();
    for o in objects {
        if !by_id.contains_key(&o.id) {
            order_in.push(o.id.clone());
            by_id.insert(o.id.clone(), o);
        }
    }
    let mut done: HashSet<String> = HashSet::new();
    let mut out = Vec::with_capacity(order_in.len());
    // Iterative DFS post-order.
    for root in order_in {
        let mut stack: Vec<(String, bool)> = vec![(root, false)];
        while let Some((id, expanded)) = stack.pop() {
            if done.contains(&id) {
                continue;
            }
            if expanded {
                done.insert(id.clone());
                if let Some(o) = by_id.remove(&id) {
                    out.push(o);
                }
                continue;
            }
            stack.push((id.clone(), true));
            if let Some(o) = by_id.get(&id) {
                for r in crate::object::all_refs(o.kind, &o.data) {
                    if ids.contains(&r) && !done.contains(&r) {
                        stack.push((r, false));
                    }
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_tamper() {
        let data = b"chunk".to_vec();
        let o = PackObject { kind: ObjectKind::Chunk, id: hash_data(&data), data };
        let p = encode(&[o.clone()]).unwrap();
        let back = decode(&p, 1 << 20).unwrap();
        assert_eq!(back[0].id, o.id);
        let bad = PackObject { kind: ObjectKind::Chunk, id: hash_data(b"other"), data: b"chunk".to_vec() };
        assert!(decode(&encode(&[bad]).unwrap(), 1 << 20).is_err());
        let fake_commit = PackObject { kind: ObjectKind::Commit, id: hash_data(b"x"), data: b"x".to_vec() };
        assert!(decode(&encode(&[fake_commit]).unwrap(), 1 << 20).is_err());
        assert!(decode(b"garbage!", 100).is_err());
    }

    #[test]
    fn bomb_is_bounded() {
        let data = vec![0u8; 4 * 1024 * 1024];
        let o = PackObject { kind: ObjectKind::Chunk, id: hash_data(&data), data };
        let p = encode(&[o]).unwrap();
        assert!(p.len() < 10_000);
        assert!(decode(&p, 1024 * 1024).is_err());
    }
}
