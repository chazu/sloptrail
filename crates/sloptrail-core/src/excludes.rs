//! Load `.sloptrailignore` (gitignore syntax) and resolve which indexed file paths
//! it hides. Used to filter the browse list and insights — never search or drill-down,
//! so excluded code stays fully navigable.

use std::path::Path;

use ignore::gitignore::GitignoreBuilder;

pub const IGNORE_FILE: &str = ".sloptrailignore";

/// Given the directory holding the index (where `.sloptrailignore` lives) and the
/// set of indexed file paths (relative to that directory), return the subset that
/// the ignore file matches. Returns empty if there is no ignore file.
pub fn load_excludes(index_dir: &Path, file_paths: &[String]) -> Vec<String> {
    let ignore_path = index_dir.join(IGNORE_FILE);
    if !ignore_path.exists() {
        return Vec::new();
    }

    let mut builder = GitignoreBuilder::new(index_dir);
    builder.add(&ignore_path); // returns Some(err) on parse trouble; ignore it
    let matcher = match builder.build() {
        Ok(m) => m,
        Err(_) => return Vec::new(),
    };

    file_paths
        .iter()
        .filter(|p| {
            // Check the path and all parent dirs, so `vendor/` matches `vendor/a/b.rs`.
            matcher
                .matched_path_or_any_parents(Path::new(p), false)
                .is_ignore()
        })
        .cloned()
        .collect()
}
