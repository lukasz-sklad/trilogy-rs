//! A folder on disk, such as an installed copy (`TRILOGY/`) or a copied CD. Names are matched without regard to
//! case, as DOS did.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::{Source, normalize, not_found};

pub struct DirSource {
    root: PathBuf,
    files: BTreeMap<String, PathBuf>,
}

impl DirSource {
    pub fn open(root: &Path) -> io::Result<Self> {
        let mut files = BTreeMap::new();
        let mut pending = vec![root.to_path_buf()];
        while let Some(folder) = pending.pop() {
            for entry in fs::read_dir(&folder)? {
                let entry = entry?;
                let path = entry.path();
                let kind = entry.file_type()?;
                if kind.is_dir() {
                    pending.push(path);
                } else if kind.is_file() {
                    let relative = path.strip_prefix(root).expect("walked from root");
                    files.insert(normalize(&relative.to_string_lossy()), path);
                }
            }
        }
        Ok(Self {
            root: root.to_path_buf(),
            files,
        })
    }
}

impl Source for DirSource {
    fn files(&self) -> Vec<String> {
        self.files.keys().cloned().collect()
    }

    fn read(&mut self, path: &str) -> io::Result<Vec<u8>> {
        let file = self
            .files
            .get(&normalize(path))
            .ok_or_else(|| not_found(path, &self.describe()))?;
        fs::read(file)
    }

    fn describe(&self) -> String {
        self.root.display().to_string()
    }
}
