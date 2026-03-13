use std::collections::HashMap;
use std::path::Path;

use anyhow::{Context, Result};
use ignore::WalkBuilder;

use crate::db::Database;
use crate::languages::{language_for_extension, ExtractionResult};
use crate::model::*;

pub struct Indexer {
    db: Database,
}

pub struct IndexStats {
    pub files_indexed: u32,
    pub files_skipped: u32,
    pub symbols_found: u32,
    pub edges_created: u32,
}

impl Indexer {
    pub fn new(db_path: &str) -> Result<Self> {
        let db = Database::open(db_path)?;
        db.initialize()?;
        Ok(Self { db })
    }

    pub fn index_directory(&self, root: &str) -> Result<IndexStats> {
        let mut stats = IndexStats {
            files_indexed: 0,
            files_skipped: 0,
            symbols_found: 0,
            edges_created: 0,
        };

        // Collect all files to index
        let root_path = Path::new(root).canonicalize().context("failed to resolve root path")?;
        let mut file_extractions: Vec<(String, String, ExtractionResult, &str, i64)> = Vec::new();

        for entry in WalkBuilder::new(&root_path)
            .hidden(true)
            .git_ignore(true)
            .build()
            .flatten()
        {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }

            let ext = match path.extension().and_then(|e| e.to_str()) {
                Some(e) => e,
                None => continue,
            };

            let lang_config = match language_for_extension(ext) {
                Some(c) => c,
                None => continue,
            };

            // Get relative path
            let abs_path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
            let rel_path = abs_path
                .strip_prefix(&root_path)
                .unwrap_or(&abs_path)
                .to_string_lossy()
                .to_string();

            // Check if file needs re-indexing
            let source = match std::fs::read(path) {
                Ok(s) => s,
                Err(_) => {
                    stats.files_skipped += 1;
                    continue;
                }
            };

            let hash = blake3::hash(&source).to_hex().to_string();

            if let Ok(Some(existing_hash)) = self.db.get_file_hash(&rel_path) {
                if existing_hash == hash {
                    stats.files_skipped += 1;
                    continue;
                }
            }

            // Extract symbols and references
            let extraction = lang_config.extract(&source, &rel_path);

            let mtime = std::fs::metadata(path)
                .and_then(|m| m.modified())
                .map(|t| t.duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs() as i64)
                .unwrap_or(0);

            // Store for batch processing
            file_extractions.push((rel_path.clone(), hash.clone(), extraction, lang_config.name, mtime));
            stats.files_indexed += 1;
        }

        // Batch insert in a transaction
        self.db.begin_transaction()?;

        // First pass: delete old data and insert symbols
        // Map of name -> [(file, id, kind)] for reference resolution
        let mut symbol_map: HashMap<String, Vec<(String, i64, SymbolKind)>> = HashMap::new();
        // Map of parent_name -> id for parent linking
        let mut parent_map: HashMap<(String, String), i64> = HashMap::new();

        for (file, hash, extraction, lang_name, mtime) in &file_extractions {
            // Delete old data for this file, then re-insert file record
            self.db.delete_file_data(file)?;
            self.db.upsert_file(file, lang_name, *mtime, hash)?;

            for sym in &extraction.symbols {
                let parent_id = sym.parent_name.as_ref().and_then(|pn| {
                    parent_map.get(&(file.clone(), pn.clone())).copied()
                });

                let id = self.db.insert_symbol(sym, parent_id)?;
                stats.symbols_found += 1;

                symbol_map.entry(sym.name.clone()).or_default().push((file.clone(), id, sym.kind));
                symbol_map.entry(sym.qualified.clone()).or_default().push((file.clone(), id, sym.kind));
                parent_map.insert((file.clone(), sym.name.clone()), id);
            }
        }

        // Second pass: resolve references and create edges
        for (file, _hash, extraction, _lang_name, _mtime) in &file_extractions {
            for reference in &extraction.references {
                // Find the containing symbol (caller) for this reference
                let caller_id = self.find_containing_symbol(&extraction.symbols, reference, file, &parent_map);

                // Resolve the target symbol
                let target_id = self.resolve_target(&reference.name, file, &symbol_map, reference.is_method_call);

                if let (Some(caller), Some(target)) = (caller_id, target_id) {
                    if caller != target {
                        self.db.insert_edge(caller, target, reference.kind, &reference.file, reference.line)?;
                        stats.edges_created += 1;
                    }
                }
            }
        }

        self.db.commit()?;

        Ok(stats)
    }

    /// Find the symbol that contains a reference (by line range).
    fn find_containing_symbol(
        &self,
        symbols: &[ExtractedSymbol],
        reference: &Reference,
        file: &str,
        parent_map: &HashMap<(String, String), i64>,
    ) -> Option<i64> {
        // Find the innermost symbol containing this reference line
        let mut best: Option<&ExtractedSymbol> = None;
        let mut best_span = u32::MAX;

        for sym in symbols {
            if sym.file != reference.file {
                continue;
            }
            if reference.line >= sym.line && reference.line <= sym.end_line {
                let span = sym.end_line - sym.line;
                if span < best_span {
                    best_span = span;
                    best = Some(sym);
                }
            }
        }

        best.and_then(|sym| parent_map.get(&(file.to_string(), sym.name.clone())).copied())
    }

    /// Resolve a reference name to a target symbol ID.
    /// If `is_method_call` is true, only resolve to method symbols.
    fn resolve_target(
        &self,
        name: &str,
        ref_file: &str,
        symbol_map: &HashMap<String, Vec<(String, i64, SymbolKind)>>,
        is_method_call: bool,
    ) -> Option<i64> {
        let candidates = symbol_map.get(name)?;

        // Filter candidates by kind
        let filtered: Vec<_> = if is_method_call {
            // Method calls should only resolve to methods
            candidates
                .iter()
                .filter(|(_, _, kind)| matches!(kind, SymbolKind::Method))
                .collect()
        } else {
            candidates.iter().collect()
        };

        if filtered.is_empty() {
            return None;
        }
        if filtered.len() == 1 {
            return Some(filtered[0].1);
        }

        // For method calls with multiple candidates, require same-file match.
        // Without type info, cross-file method resolution is unreliable
        // (e.g., `.find()` on an iterator vs `QueryEngine::find()`).
        let ref_dir = ref_file.rsplit_once('/').map(|(d, _)| d).unwrap_or("");

        let mut best_id = None;
        let mut best_score = 0i32;

        for (cand_file, cand_id, _cand_kind) in &filtered {
            let score: i32 = if *cand_file == ref_file {
                6
            } else if cand_file.rsplit_once('/').map(|(d, _)| d).unwrap_or("") == ref_dir {
                4
            } else {
                2
            };

            if score > best_score {
                best_score = score;
                best_id = Some(*cand_id);
            }
        }

        // For method calls, only accept same-file matches when ambiguous
        if is_method_call && filtered.len() > 1 && best_score < 6 {
            return None;
        }

        best_id
    }
}
