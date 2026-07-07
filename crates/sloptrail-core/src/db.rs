use anyhow::{Context, Result};
use rusqlite::{params, Connection, OptionalExtension};

use crate::model::*;

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS symbols (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    qualified TEXT NOT NULL,
    kind TEXT NOT NULL,
    file TEXT NOT NULL,
    line INTEGER NOT NULL,
    col INTEGER NOT NULL,
    end_line INTEGER NOT NULL,
    end_col INTEGER NOT NULL,
    language TEXT NOT NULL,
    parent_id INTEGER REFERENCES symbols(id)
);

CREATE TABLE IF NOT EXISTS edges (
    id INTEGER PRIMARY KEY,
    source_id INTEGER NOT NULL REFERENCES symbols(id),
    target_id INTEGER NOT NULL REFERENCES symbols(id),
    kind TEXT NOT NULL,
    file TEXT NOT NULL,
    line INTEGER NOT NULL,
    UNIQUE(source_id, target_id, kind, file, line)
);

CREATE TABLE IF NOT EXISTS files (
    path TEXT PRIMARY KEY,
    language TEXT NOT NULL,
    mtime INTEGER NOT NULL,
    hash TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_symbols_name ON symbols(name);
CREATE INDEX IF NOT EXISTS idx_symbols_qualified ON symbols(qualified);
CREATE INDEX IF NOT EXISTS idx_symbols_file ON symbols(file);
CREATE INDEX IF NOT EXISTS idx_symbols_kind ON symbols(kind);
CREATE INDEX IF NOT EXISTS idx_edges_source ON edges(source_id);
CREATE INDEX IF NOT EXISTS idx_edges_target ON edges(target_id);
CREATE INDEX IF NOT EXISTS idx_edges_kind ON edges(kind);
"#;

const FTS_SCHEMA: &str = r#"
CREATE VIRTUAL TABLE IF NOT EXISTS symbols_fts USING fts5(
    name, qualified, content='symbols', content_rowid='id'
);

CREATE TRIGGER IF NOT EXISTS symbols_ai AFTER INSERT ON symbols BEGIN
    INSERT INTO symbols_fts(rowid, name, qualified) VALUES (new.id, new.name, new.qualified);
END;

CREATE TRIGGER IF NOT EXISTS symbols_ad AFTER DELETE ON symbols BEGIN
    INSERT INTO symbols_fts(symbols_fts, rowid, name, qualified) VALUES('delete', old.id, old.name, old.qualified);
END;

CREATE TRIGGER IF NOT EXISTS symbols_au AFTER UPDATE ON symbols BEGIN
    INSERT INTO symbols_fts(symbols_fts, rowid, name, qualified) VALUES('delete', old.id, old.name, old.qualified);
    INSERT INTO symbols_fts(rowid, name, qualified) VALUES (new.id, new.name, new.qualified);
END;
"#;

pub struct Database {
    conn: Connection,
}

impl Database {
    pub fn open(path: &str) -> Result<Self> {
        let conn = Connection::open(path).context("failed to open database")?;
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON;")
            .context("failed to set pragmas")?;
        let db = Self { conn };
        db.ensure_excluded_table()?;
        Ok(db)
    }

    pub fn open_readonly(path: &str) -> Result<Self> {
        let conn = Connection::open_with_flags(
            path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .context("failed to open database")?;
        let db = Self { conn };
        // Temp tables live in the always-writable temp database, so this works even
        // on a read-only main connection.
        db.ensure_excluded_table()?;
        Ok(db)
    }

    /// A per-connection temp table of paths hidden from browse/insights surfaces.
    /// Empty by default, so exclusion clauses are no-ops until `set_excluded_files`.
    fn ensure_excluded_table(&self) -> Result<()> {
        self.conn
            .execute_batch("CREATE TEMP TABLE IF NOT EXISTS excluded (path TEXT PRIMARY KEY NOT NULL)")
            .context("failed to create excluded temp table")?;
        Ok(())
    }

    /// Replace the set of excluded (hidden) file paths for this connection.
    /// Affects only `list_symbols` and `stats`; never search or drill-down.
    pub fn set_excluded_files(&self, paths: &[String]) -> Result<()> {
        self.conn.execute_batch("DELETE FROM excluded")?;
        let mut stmt = self.conn.prepare("INSERT OR IGNORE INTO excluded (path) VALUES (?1)")?;
        for p in paths {
            stmt.execute(params![p])?;
        }
        Ok(())
    }

    pub fn initialize(&self) -> Result<()> {
        self.conn.execute_batch(SCHEMA).context("failed to create schema")?;
        self.conn.execute_batch(FTS_SCHEMA).context("failed to create FTS")?;
        Ok(())
    }

    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    // -- File tracking --

    pub fn get_file_hash(&self, path: &str) -> Result<Option<String>> {
        self.conn
            .query_row("SELECT hash FROM files WHERE path = ?1", params![path], |row| {
                row.get(0)
            })
            .optional()
            .context("failed to query file hash")
    }

    pub fn list_file_paths(&self) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare("SELECT path FROM files")?;
        let paths = stmt
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(paths)
    }

    /// Number of files currently recorded in the index (0 for a fresh db).
    pub fn file_count(&self) -> Result<u32> {
        Ok(self.conn.query_row("SELECT COUNT(*) FROM files", [], |r| r.get(0))?)
    }

    // -- Key/value metadata (e.g. the extractor version stamp) --

    pub fn get_meta(&self, key: &str) -> Result<Option<String>> {
        self.conn
            .query_row("SELECT value FROM meta WHERE key = ?1", params![key], |r| r.get(0))
            .optional()
            .context("failed to query meta")
    }

    pub fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn upsert_file(&self, path: &str, language: &str, mtime: i64, hash: &str) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO files (path, language, mtime, hash) VALUES (?1, ?2, ?3, ?4)",
            params![path, language, mtime, hash],
        )?;
        Ok(())
    }

    pub fn delete_file_data(&self, path: &str) -> Result<()> {
        // Delete edges referencing symbols in this file
        self.conn.execute(
            "DELETE FROM edges WHERE source_id IN (SELECT id FROM symbols WHERE file = ?1)
             OR target_id IN (SELECT id FROM symbols WHERE file = ?1)",
            params![path],
        )?;
        // Delete symbols in this file
        self.conn.execute("DELETE FROM symbols WHERE file = ?1", params![path])?;
        // Delete file record
        self.conn.execute("DELETE FROM files WHERE path = ?1", params![path])?;
        Ok(())
    }

    // -- Symbol insertion --

    pub fn insert_symbol(&self, sym: &ExtractedSymbol, parent_id: Option<i64>) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO symbols (name, qualified, kind, file, line, col, end_line, end_col, language, parent_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                sym.name,
                sym.qualified,
                sym.kind.as_str(),
                sym.file,
                sym.line,
                sym.col,
                sym.end_line,
                sym.end_col,
                sym.language,
                parent_id,
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn insert_edge(&self, source_id: i64, target_id: i64, kind: EdgeKind, file: &str, line: u32) -> Result<()> {
        self.conn.execute(
            "INSERT OR IGNORE INTO edges (source_id, target_id, kind, file, line)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![source_id, target_id, kind.as_str(), file, line],
        )?;
        Ok(())
    }

    pub fn begin_transaction(&self) -> Result<()> {
        self.conn.execute_batch("BEGIN TRANSACTION")?;
        Ok(())
    }

    pub fn commit(&self) -> Result<()> {
        self.conn.execute_batch("COMMIT")?;
        Ok(())
    }

    // -- Queries --

    fn row_to_symbol(row: &rusqlite::Row) -> rusqlite::Result<Symbol> {
        Ok(Symbol {
            id: row.get(0)?,
            name: row.get(1)?,
            qualified: row.get(2)?,
            kind: SymbolKind::from_str(row.get::<_, String>(3)?.as_str()).unwrap_or(SymbolKind::Function),
            file: row.get(4)?,
            line: row.get(5)?,
            col: row.get(6)?,
            end_line: row.get(7)?,
            end_col: row.get(8)?,
            language: row.get(9)?,
            parent_id: row.get(10)?,
        })
    }

    const SYMBOL_COLS: &str = "id, name, qualified, kind, file, line, col, end_line, end_col, language, parent_id";

    pub fn find_symbols_fts(&self, query: &str, kind: Option<&str>, limit: u32) -> Result<Vec<Symbol>> {
        // Split on FTS5-significant punctuation (notably `:`, which FTS5 reads as a
        // `column:term` filter) so a qualified query like `Foo::bar` becomes prefix
        // tokens `Foo* bar*` (implicit AND) instead of erroring on a missing column.
        // Underscores are kept, matching the prior single-token behavior for names
        // like `resolve_symbol`.
        let tokens: Vec<String> = query
            .split(|c: char| !c.is_alphanumeric() && c != '_')
            .filter(|t| !t.is_empty())
            .map(|t| format!("{}*", t))
            .collect();
        if tokens.is_empty() {
            return Ok(Vec::new());
        }
        let fts_query = tokens.join(" ");
        let sql = if kind.is_some() {
            format!(
                "SELECT {} FROM symbols WHERE id IN (SELECT rowid FROM symbols_fts WHERE symbols_fts MATCH ?1) AND kind = ?2 LIMIT ?3",
                Self::SYMBOL_COLS
            )
        } else {
            // Exclude import statements from unfiltered search so they don't bury the
            // real definition; `refs --kind imports` is the way to see import sites.
            // An explicit `kind='import'` still returns them (the branch above).
            format!(
                "SELECT {} FROM symbols WHERE id IN (SELECT rowid FROM symbols_fts WHERE symbols_fts MATCH ?1) AND kind != 'import' LIMIT ?2",
                Self::SYMBOL_COLS
            )
        };

        let mut stmt = self.conn.prepare(&sql)?;
        let results = if let Some(k) = kind {
            stmt.query_map(params![fts_query, k, limit], Self::row_to_symbol)?
                .collect::<rusqlite::Result<Vec<_>>>()?
        } else {
            stmt.query_map(params![fts_query, limit], Self::row_to_symbol)?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        Ok(results)
    }

    /// List symbols for browsing (no search query), skipping noisy kinds
    /// (imports, local variables), ordered by file then line.
    pub fn list_symbols(&self, limit: u32) -> Result<Vec<Symbol>> {
        let sql = format!(
            "SELECT {} FROM symbols
             WHERE kind NOT IN ('import', 'variable')
               AND file NOT IN (SELECT path FROM excluded)
             ORDER BY file, line LIMIT ?1",
            Self::SYMBOL_COLS
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let results = stmt
            .query_map(params![limit], Self::row_to_symbol)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(results)
    }

    /// Definitions with zero fan-in: no incoming edge of any kind except `contains`
    /// (which every nested symbol has from its parent). Skips noisy/entry kinds and
    /// `main`, and honors the excluded-files filter. A heuristic for dead code.
    pub fn unused_symbols(&self, limit: u32) -> Result<Vec<Symbol>> {
        let sql = format!(
            "SELECT {} FROM symbols s
             WHERE s.kind IN ('function','method','struct','class','enum','interface','trait','type_alias','constant','macro')
               AND s.name != 'main'
               AND s.file NOT IN (SELECT path FROM excluded)
               AND NOT EXISTS (
                   SELECT 1 FROM edges e WHERE e.target_id = s.id AND e.kind != 'contains'
               )
             ORDER BY s.file, s.line
             LIMIT ?1",
            Self::SYMBOL_COLS
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let results = stmt
            .query_map(params![limit], Self::row_to_symbol)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(results)
    }

    pub fn find_symbol_by_name(&self, name: &str) -> Result<Vec<Symbol>> {
        let sql = format!(
            "SELECT {} FROM symbols WHERE name = ?1 OR qualified = ?1 OR qualified LIKE ?2",
            Self::SYMBOL_COLS
        );
        let like_pattern = format!("%::{}", name);
        let mut stmt = self.conn.prepare(&sql)?;
        let results = stmt
            .query_map(params![name, like_pattern], Self::row_to_symbol)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(results)
    }

    pub fn get_symbol(&self, id: i64) -> Result<Option<Symbol>> {
        let sql = format!("SELECT {} FROM symbols WHERE id = ?1", Self::SYMBOL_COLS);
        self.conn
            .query_row(&sql, params![id], Self::row_to_symbol)
            .optional()
            .context("failed to get symbol")
    }

    pub fn get_symbols_in_file(&self, file: &str) -> Result<Vec<Symbol>> {
        let sql = format!(
            "SELECT {} FROM symbols WHERE file = ?1 ORDER BY line",
            Self::SYMBOL_COLS
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let results = stmt
            .query_map(params![file], Self::row_to_symbol)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(results)
    }

    pub fn get_references(&self, symbol_id: i64) -> Result<Vec<Edge>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, source_id, target_id, kind, file, line FROM edges WHERE target_id = ?1",
        )?;
        let results = stmt
            .query_map(params![symbol_id], |row| {
                Ok(Edge {
                    id: row.get(0)?,
                    source_id: row.get(1)?,
                    target_id: row.get(2)?,
                    kind: EdgeKind::from_str(row.get::<_, String>(3)?.as_str()).unwrap_or(EdgeKind::References),
                    file: row.get(4)?,
                    line: row.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(results)
    }

    fn row_to_symbol_edge(row: &rusqlite::Row) -> rusqlite::Result<(Symbol, Edge)> {
        let sym = Symbol {
            id: row.get(0)?,
            name: row.get(1)?,
            qualified: row.get(2)?,
            kind: SymbolKind::from_str(row.get::<_, String>(3)?.as_str()).unwrap_or(SymbolKind::Function),
            file: row.get(4)?,
            line: row.get(5)?,
            col: row.get(6)?,
            end_line: row.get(7)?,
            end_col: row.get(8)?,
            language: row.get(9)?,
            parent_id: row.get(10)?,
        };
        let edge = Edge {
            id: row.get(11)?,
            source_id: row.get(12)?,
            target_id: row.get(13)?,
            kind: EdgeKind::from_str(row.get::<_, String>(14)?.as_str()).unwrap_or(EdgeKind::References),
            file: row.get(15)?,
            line: row.get(16)?,
        };
        Ok((sym, edge))
    }

    const EDGE_JOIN_COLS: &str = "s.id, s.name, s.qualified, s.kind, s.file, s.line, s.col, s.end_line, s.end_col, s.language, s.parent_id, e.id, e.source_id, e.target_id, e.kind, e.file, e.line";

    /// Edges pointing *at* `target_id` (incoming); the joined symbol is the edge source.
    /// Optionally filtered to a single edge kind. Covers all kinds, not just calls.
    pub fn get_edges_to(&self, target_id: i64, kind: Option<EdgeKind>) -> Result<Vec<(Symbol, Edge)>> {
        let base = format!(
            "SELECT {} FROM edges e JOIN symbols s ON e.source_id = s.id WHERE e.target_id = ?1",
            Self::EDGE_JOIN_COLS
        );
        self.query_edges(&base, target_id, kind)
    }

    /// Edges originating *from* `source_id` (outgoing); the joined symbol is the edge target.
    /// Optionally filtered to a single edge kind. Covers all kinds, not just calls.
    pub fn get_edges_from(&self, source_id: i64, kind: Option<EdgeKind>) -> Result<Vec<(Symbol, Edge)>> {
        let base = format!(
            "SELECT {} FROM edges e JOIN symbols s ON e.target_id = s.id WHERE e.source_id = ?1",
            Self::EDGE_JOIN_COLS
        );
        self.query_edges(&base, source_id, kind)
    }

    fn query_edges(&self, base: &str, id: i64, kind: Option<EdgeKind>) -> Result<Vec<(Symbol, Edge)>> {
        let results = match kind {
            Some(k) => {
                let sql = format!("{} AND e.kind = ?2 ORDER BY e.kind, s.qualified", base);
                let mut stmt = self.conn.prepare(&sql)?;
                let rows = stmt
                    .query_map(params![id, k.as_str()], Self::row_to_symbol_edge)?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                rows
            }
            None => {
                let sql = format!("{} ORDER BY e.kind, s.qualified", base);
                let mut stmt = self.conn.prepare(&sql)?;
                let rows = stmt
                    .query_map(params![id], Self::row_to_symbol_edge)?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                rows
            }
        };
        Ok(results)
    }

    pub fn get_callers(&self, symbol_id: i64) -> Result<Vec<(Symbol, Edge)>> {
        let sql = "SELECT s.id, s.name, s.qualified, s.kind, s.file, s.line, s.col, s.end_line, s.end_col, s.language, s.parent_id, e.id, e.source_id, e.target_id, e.kind, e.file, e.line
             FROM edges e JOIN symbols s ON e.source_id = s.id
             WHERE e.target_id = ?1 AND e.kind = 'calls'";
        let mut stmt = self.conn.prepare(sql)?;
        let results = stmt
            .query_map(params![symbol_id], |row| {
                let sym = Symbol {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    qualified: row.get(2)?,
                    kind: SymbolKind::from_str(row.get::<_, String>(3)?.as_str()).unwrap_or(SymbolKind::Function),
                    file: row.get(4)?,
                    line: row.get(5)?,
                    col: row.get(6)?,
                    end_line: row.get(7)?,
                    end_col: row.get(8)?,
                    language: row.get(9)?,
                    parent_id: row.get(10)?,
                };
                let edge = Edge {
                    id: row.get(11)?,
                    source_id: row.get(12)?,
                    target_id: row.get(13)?,
                    kind: EdgeKind::from_str(row.get::<_, String>(14)?.as_str()).unwrap_or(EdgeKind::Calls),
                    file: row.get(15)?,
                    line: row.get(16)?,
                };
                Ok((sym, edge))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(results)
    }

    pub fn get_callees(&self, symbol_id: i64) -> Result<Vec<(Symbol, Edge)>> {
        let sql = "SELECT s.id, s.name, s.qualified, s.kind, s.file, s.line, s.col, s.end_line, s.end_col, s.language, s.parent_id, e.id, e.source_id, e.target_id, e.kind, e.file, e.line
             FROM edges e JOIN symbols s ON e.target_id = s.id
             WHERE e.source_id = ?1 AND e.kind = 'calls'";
        let mut stmt = self.conn.prepare(sql)?;
        let results = stmt
            .query_map(params![symbol_id], |row| {
                let sym = Symbol {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    qualified: row.get(2)?,
                    kind: SymbolKind::from_str(row.get::<_, String>(3)?.as_str()).unwrap_or(SymbolKind::Function),
                    file: row.get(4)?,
                    line: row.get(5)?,
                    col: row.get(6)?,
                    end_line: row.get(7)?,
                    end_col: row.get(8)?,
                    language: row.get(9)?,
                    parent_id: row.get(10)?,
                };
                let edge = Edge {
                    id: row.get(11)?,
                    source_id: row.get(12)?,
                    target_id: row.get(13)?,
                    kind: EdgeKind::from_str(row.get::<_, String>(14)?.as_str()).unwrap_or(EdgeKind::Calls),
                    file: row.get(15)?,
                    line: row.get(16)?,
                };
                Ok((sym, edge))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(results)
    }

    /// Get file-level dependency graph: which files reference symbols in other files.
    pub fn get_file_deps(&self) -> Result<Vec<(String, String, u32)>> {
        let sql = "SELECT s1.file AS from_file, s2.file AS to_file, COUNT(*) AS cnt
             FROM edges e
             JOIN symbols s1 ON e.source_id = s1.id
             JOIN symbols s2 ON e.target_id = s2.id
             WHERE s1.file != s2.file
             GROUP BY s1.file, s2.file
             ORDER BY s1.file, cnt DESC";
        let mut stmt = self.conn.prepare(sql)?;
        let results = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, u32>(2)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(results)
    }

    /// Compute high-level index statistics ("code insights").
    pub fn stats(&self, top_n: u32) -> Result<Stats> {
        let scalar = |sql: &str| -> Result<u32> {
            Ok(self.conn.query_row(sql, [], |r| r.get(0))?)
        };
        let counts = |sql: &str| -> Result<Vec<Count>> {
            let mut stmt = self.conn.prepare(sql)?;
            let rows = stmt
                .query_map([], |r| Ok(Count { label: r.get(0)?, count: r.get(1)? }))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        };

        // `excluded` (empty unless a .sloptrailignore is loaded) hides vendored/generated
        // paths from these aggregate insights; drill-down queries never consult it.
        const NOT_EX: &str = "file NOT IN (SELECT path FROM excluded)";
        let symbols = scalar(&format!("SELECT COUNT(*) FROM symbols WHERE {NOT_EX}"))?;
        let edges = scalar(&format!("SELECT COUNT(*) FROM edges WHERE {NOT_EX}"))?;
        let files = scalar(&format!("SELECT COUNT(*) FROM files WHERE path NOT IN (SELECT path FROM excluded)"))?;
        let symbols_by_kind = counts(&format!(
            "SELECT kind, COUNT(*) c FROM symbols WHERE {NOT_EX} GROUP BY kind ORDER BY c DESC"
        ))?;
        let edges_by_kind = counts(&format!(
            "SELECT kind, COUNT(*) c FROM edges WHERE {NOT_EX} GROUP BY kind ORDER BY c DESC"
        ))?;
        let languages = counts(&format!(
            "SELECT language, COUNT(*) c FROM symbols WHERE {NOT_EX} GROUP BY language ORDER BY c DESC"
        ))?;
        let top_files = counts(&format!(
            "SELECT file, COUNT(*) c FROM symbols WHERE {NOT_EX} GROUP BY file ORDER BY c DESC LIMIT {top_n}"
        ))?;

        let mut stmt = self.conn.prepare(&format!(
            "SELECT s.id, s.qualified, s.file, s.line, s.kind, t.c
             FROM (SELECT target_id, COUNT(*) c FROM edges WHERE {NOT_EX} AND kind != 'contains' GROUP BY target_id ORDER BY c DESC LIMIT {top_n}) t
             JOIN symbols s ON s.id = t.target_id
             WHERE s.file NOT IN (SELECT path FROM excluded)
             ORDER BY t.c DESC",
        ))?;
        let top_referenced = stmt
            .query_map([], |r| {
                Ok(RefCount {
                    id: r.get(0)?,
                    qualified: r.get(1)?,
                    file: r.get(2)?,
                    line: r.get(3)?,
                    kind: r.get(4)?,
                    count: r.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        Ok(Stats {
            symbols,
            edges,
            files,
            symbols_by_kind,
            edges_by_kind,
            languages,
            top_referenced,
            top_files,
        })
    }

    /// Resolve a reference name to the best matching symbol ID.
    /// Uses proximity heuristic: prefer symbols in same file, then same directory.
    pub fn resolve_reference(&self, name: &str, ref_file: &str) -> Result<Option<i64>> {
        let symbols = self.find_symbol_by_name(name)?;
        if symbols.is_empty() {
            return Ok(None);
        }
        if symbols.len() == 1 {
            return Ok(Some(symbols[0].id));
        }

        // Proximity heuristic: same file > same dir > other
        let ref_dir = ref_file.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
        let mut best = &symbols[0];
        let mut best_score = 0u32;
        for sym in &symbols {
            let score = if sym.file == ref_file {
                3
            } else if sym.file.rsplit_once('/').map(|(d, _)| d).unwrap_or("") == ref_dir {
                2
            } else {
                1
            };
            if score > best_score {
                best_score = score;
                best = sym;
            }
        }
        Ok(Some(best.id))
    }
}
