//! Files held in memory: what the browser build gets from the files the player picks, and what tests use.

use std::collections::BTreeMap;
use std::io;

use crate::{Source, normalize, not_found};

#[derive(Debug, Default, Clone)]
pub struct MemorySource {
    files: BTreeMap<String, Vec<u8>>,
}

impl MemorySource {
    pub fn insert(&mut self, path: &str, data: Vec<u8>) {
        self.files.insert(normalize(path), data);
    }
}

impl Source for MemorySource {
    fn files(&self) -> Vec<String> {
        self.files.keys().cloned().collect()
    }

    fn read(&mut self, path: &str) -> io::Result<Vec<u8>> {
        self.files
            .get(&normalize(path))
            .cloned()
            .ok_or_else(|| not_found(path, "memory"))
    }

    fn describe(&self) -> String {
        format!("{} files in memory", self.files.len())
    }
}
