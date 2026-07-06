use std::collections::HashMap;
use std::path::Path;

use anyhow::{Context, Result};
use ignore::WalkBuilder;

use crate::db::Database;
use crate::languages::{language_for_extension, ExtractionResult};
use crate::model::*;

/// Version of the extraction/resolution logic. Incremental indexing skips files whose
/// *content* is unchanged, so a plain `index` after a binary upgrade would keep stale
/// data. Bump this on ANY change that alters extraction output — tree-sitter queries,
/// `resolve_target`/`resolve_symbol`, `kind_rank`, edge emission, the DB schema — and a
/// re-index will auto-force a full re-extract when the stamp doesn't match.
pub const EXTRACTOR_VERSION: u32 = 1;

const EXTRACTOR_VERSION_KEY: &str = "extractor_version";

pub struct Indexer {
    db: Database,
}

pub struct IndexStats {
    pub files_indexed: u32,
    pub files_skipped: u32,
    pub files_pruned: u32,
    pub symbols_found: u32,
    pub edges_created: u32,
    /// True when a stored extractor version differed from the current one and forced a
    /// full re-extract of an existing index (so the CLI can explain the re-index).
    pub extractor_upgraded: bool,
}

impl Indexer {
    pub fn new(db_path: &str) -> Result<Self> {
        let db = Database::open(db_path)?;
        db.initialize()?;
        Ok(Self { db })
    }

    pub fn index_directory(&self, root: &str) -> Result<IndexStats> {
        self.index_directory_opts(root, false)
    }

    /// Index a directory. When `full` is true, every supported file is re-extracted
    /// regardless of whether its content hash is unchanged.
    pub fn index_directory_opts(&self, root: &str, full: bool) -> Result<IndexStats> {
        let mut stats = IndexStats {
            files_indexed: 0,
            files_skipped: 0,
            files_pruned: 0,
            symbols_found: 0,
            edges_created: 0,
            extractor_upgraded: false,
        };

        // If the extractor logic changed since this index was built, hash-based skipping
        // would leave stale data — so force a full re-extract. A missing stamp (old or new
        // db) counts as a mismatch. Only flag it as an "upgrade" when there was a prior
        // index to invalidate, so a fresh index stays quiet.
        let current_version = EXTRACTOR_VERSION.to_string();
        let stored_version = self.db.get_meta(EXTRACTOR_VERSION_KEY)?;
        let version_changed = stored_version.as_deref() != Some(current_version.as_str());
        let effective_full = full || version_changed;
        if version_changed && !full && self.db.file_count()? > 0 {
            stats.extractor_upgraded = true;
        }

        // Collect all files to index
        let root_path = Path::new(root).canonicalize().context("failed to resolve root path")?;
        let mut file_extractions: Vec<(String, String, ExtractionResult, &str, i64)> = Vec::new();
        // Every supported source file that currently exists on disk (indexed or skipped).
        // Used to prune DB records for files that have been deleted or moved away.
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();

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

            seen.insert(rel_path.clone());

            let hash = blake3::hash(&source).to_hex().to_string();

            if !effective_full {
                if let Ok(Some(existing_hash)) = self.db.get_file_hash(&rel_path) {
                    if existing_hash == hash {
                        stats.files_skipped += 1;
                        continue;
                    }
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

        // Prune records for files that no longer exist on disk (deleted or moved away).
        for path in self.db.list_file_paths()? {
            if !seen.contains(&path) {
                self.db.delete_file_data(&path)?;
                stats.files_pruned += 1;
            }
        }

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

                // Structural containment: a parent (class/impl/module) contains its
                // members. Derived directly from the parent link — no query needed.
                // Always intra-file, so delete_file_data cleans these on re-index.
                if let Some(pid) = parent_id {
                    self.db.insert_edge(pid, id, EdgeKind::Contains, file, sym.line)?;
                    stats.edges_created += 1;
                }

                symbol_map.entry(sym.name.clone()).or_default().push((file.clone(), id, sym.kind));
                symbol_map.entry(sym.qualified.clone()).or_default().push((file.clone(), id, sym.kind));
                parent_map.insert((file.clone(), sym.name.clone()), id);
            }
        }

        // Second pass: resolve references into concrete edges.
        let mut resolved: Vec<(i64, i64, EdgeKind, String, u32)> = Vec::new();
        // (source, target, file, line) covered by a structural edge (inherits/implements),
        // used to drop the redundant TypeRef the broad type query also emits on that line.
        let mut structural: std::collections::HashSet<(i64, i64, String, u32)> = std::collections::HashSet::new();
        for (file, _hash, extraction, _lang_name, _mtime) in &file_extractions {
            for reference in &extraction.references {
                let caller_id = self.find_containing_symbol(&extraction.symbols, reference, file, &parent_map);
                let target_id = self.resolve_target(&reference.name, file, &symbol_map, reference.kind, reference.is_method_call);

                if let (Some(caller), Some(target)) = (caller_id, target_id) {
                    if caller != target {
                        if matches!(reference.kind, EdgeKind::Inherits | EdgeKind::Implements) {
                            structural.insert((caller, target, reference.file.clone(), reference.line));
                        }
                        resolved.push((caller, target, reference.kind, reference.file.clone(), reference.line));
                    }
                }
            }
        }

        for (caller, target, kind, file, line) in &resolved {
            // A broad type/constant capture (@type_ref, @ref) often re-fires on the same
            // token a structural @inherits/@implements already matched; drop that redundant
            // edge so we keep only the specific relationship.
            if matches!(kind, EdgeKind::TypeRef | EdgeKind::References)
                && structural.contains(&(*caller, *target, file.clone(), *line))
            {
                continue;
            }
            self.db.insert_edge(*caller, *target, *kind, file, *line)?;
            stats.edges_created += 1;
        }

        self.db.commit()?;

        // Stamp the index with the extractor version that produced it, so the next run
        // can detect a logic upgrade.
        self.db.set_meta(EXTRACTOR_VERSION_KEY, &current_version)?;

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
    /// Candidate kinds are constrained by the reference kind: method calls resolve
    /// only to methods, and type references (TypeRef/Inherits/Implements) resolve
    /// only to type-like symbols — so a `.find()` iterator call and a `Symbol` type
    /// mention don't collide with unrelated same-named symbols.
    fn resolve_target(
        &self,
        name: &str,
        ref_file: &str,
        symbol_map: &HashMap<String, Vec<(String, i64, SymbolKind)>>,
        ref_kind: EdgeKind,
        is_method_call: bool,
    ) -> Option<i64> {
        let candidates = symbol_map.get(name)?;

        // Filter candidates by kind based on what this reference can legally point to.
        let is_type_ref = matches!(
            ref_kind,
            EdgeKind::TypeRef | EdgeKind::Inherits | EdgeKind::Implements
        );
        let filtered: Vec<_> = if is_method_call {
            // Method calls should only resolve to methods
            candidates
                .iter()
                .filter(|(_, _, kind)| matches!(kind, SymbolKind::Method))
                .collect()
        } else if is_type_ref {
            // Type references resolve only to type-defining symbols
            candidates
                .iter()
                .filter(|(_, _, kind)| {
                    matches!(
                        kind,
                        SymbolKind::Struct
                            | SymbolKind::Enum
                            | SymbolKind::Trait
                            | SymbolKind::Class
                            | SymbolKind::Interface
                            | SymbolKind::TypeAlias
                    )
                })
                .collect()
        } else {
            // Plain calls, references, and imports: any real symbol, but never an
            // import statement — imports are edge sources, never targets (so an
            // `import Foo` doesn't shadow the real `Foo` definition it points at).
            candidates
                .iter()
                .filter(|(_, _, kind)| !matches!(kind, SymbolKind::Import))
                .collect()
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
