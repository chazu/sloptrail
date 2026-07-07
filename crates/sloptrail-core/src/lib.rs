pub mod model;
pub mod db;
pub mod query;
pub mod indexer;
pub mod languages;
pub mod highlight;
pub mod preview;
pub mod excludes;
pub mod editor;

use std::path::{Path, PathBuf};

/// Walk up from the given directory to find a `.sloptrail.db` file.
pub fn find_db(start: &Path) -> Option<PathBuf> {
    let mut dir = start.to_path_buf();
    loop {
        let candidate = dir.join(".sloptrail.db");
        if candidate.exists() {
            return Some(candidate);
        }
        if !dir.pop() {
            return None;
        }
    }
}
