use std::collections::HashMap;
use std::fs;
use std::path::Path;
use serde::{Deserialize, Serialize};
use crate::objects::ObjectId;

/// Represents a single file entry in the VOS Index
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IndexEntry {
    pub path: String,
    pub mtime: u64,        // Modified time in seconds since UNIX epoch
    pub size: u64,         // File size in bytes
    pub file_id: ObjectId, // The File object ID from VOS
}

/// The VOS Index - tracks metadata of all files in the last saved snapshot
#[derive(Debug, Serialize, Deserialize)]
pub struct VosIndex {
    pub version: u32,
    pub entries: HashMap<String, IndexEntry>,
}

impl VosIndex {
    /// Creates a new empty VOS Index
    pub fn new() -> Self {
        Self {
            version: 1,
            entries: HashMap::new(),
        }
    }

    /// Loads the VOS Index from disk, or creates a new one if it doesn't exist
    pub fn load() -> Result<Self, Box<dyn std::error::Error>> {
        let index_path = Path::new(".orb").join("index");
        
        if !index_path.exists() {
            return Ok(Self::new());
        }

        let data = fs::read_to_string(index_path)?;
        let index: VosIndex = serde_json::from_str(&data)?;
        Ok(index)
    }

    /// Saves the VOS Index to disk
    pub fn save(&self) -> Result<(), Box<dyn std::error::Error>> {
        let index_path = Path::new(".orb").join("index");
        let data = serde_json::to_string_pretty(self)?;
        fs::write(index_path, data)?;
        Ok(())
    }

    /// Updates or adds an entry in the index
    pub fn update_entry(&mut self, path: String, mtime: u64, size: u64, file_id: ObjectId) {
        let entry = IndexEntry {
            path: path.clone(),
            mtime,
            size,
            file_id,
        };
        self.entries.insert(path, entry);
    }

    /// Removes an entry from the index
    #[allow(dead_code)]
    pub fn remove_entry(&mut self, path: &str) {
        self.entries.remove(path);
    }

    /// Gets all tracked file paths
    #[allow(dead_code)]
    pub fn get_tracked_paths(&self) -> Vec<String> {
        self.entries.keys().cloned().collect()
    }
}