use anyhow::{bail, Result};

use crate::db::Database;
use crate::model::*;

pub struct QueryEngine {
    db: Database,
}

impl QueryEngine {
    pub fn open(db_path: &str) -> Result<Self> {
        let db = Database::open_readonly(db_path)?;
        Ok(Self { db })
    }

    pub fn from_db(db: Database) -> Self {
        Self { db }
    }

    /// Fuzzy search for symbols by name.
    pub fn find(&self, query: &str, kind: Option<&str>, limit: u32) -> Result<Vec<Symbol>> {
        self.db.find_symbols_fts(query, kind, limit)
    }

    /// Resolve a symbol query string to a single symbol.
    /// Accepts "Name" or "Qualified::Name" patterns.
    fn resolve_symbol(&self, query: &str) -> Result<Symbol> {
        let symbols = self.db.find_symbol_by_name(query)?;
        if symbols.is_empty() {
            // Try FTS as fallback
            let fts_results = self.db.find_symbols_fts(query, None, 1)?;
            if let Some(sym) = fts_results.into_iter().next() {
                return Ok(sym);
            }
            bail!("no symbol found matching '{}'", query);
        }
        // Prefer exact qualified match, then exact name match, then first
        if let Some(sym) = symbols.iter().find(|s| s.qualified == query) {
            return Ok(sym.clone());
        }
        if let Some(sym) = symbols.iter().find(|s| s.name == query) {
            return Ok(sym.clone());
        }
        Ok(symbols.into_iter().next().unwrap())
    }

    /// Get all references to a symbol.
    pub fn refs(&self, query: &str) -> Result<Vec<(Symbol, Edge)>> {
        let symbol = self.resolve_symbol(query)?;
        let edges = self.db.get_references(symbol.id)?;
        let mut results = Vec::new();
        for edge in edges {
            if let Some(source) = self.db.get_symbol(edge.source_id)? {
                results.push((source, edge));
            }
        }
        Ok(results)
    }

    /// Get all callers of a symbol.
    pub fn callers(&self, query: &str) -> Result<Vec<(Symbol, Edge)>> {
        let symbol = self.resolve_symbol(query)?;
        self.db.get_callers(symbol.id)
    }

    /// Get all callees of a symbol.
    pub fn callees(&self, query: &str) -> Result<Vec<(Symbol, Edge)>> {
        let symbol = self.resolve_symbol(query)?;
        self.db.get_callees(symbol.id)
    }

    /// Get symbol outline for a file, filtered and nested.
    pub fn tree(&self, file: &str) -> Result<Vec<Symbol>> {
        let mut symbols = self.db.get_symbols_in_file(file)?;
        // Filter out noisy kinds (local variables, imports)
        symbols.retain(|s| !matches!(s.kind, SymbolKind::Variable | SymbolKind::Import));
        Ok(symbols)
    }

    /// Get file-level dependency graph.
    /// Returns (from_file, to_file, edge_count) triples.
    pub fn deps(&self) -> Result<Vec<(String, String, u32)>> {
        self.db.get_file_deps()
    }

    /// Get call graph neighborhood of a symbol.
    pub fn context(&self, query: &str, depth: u32) -> Result<GraphNeighborhood> {
        let center = self.resolve_symbol(query)?;
        let callers = self.collect_callers(center.id, depth)?;
        let callees = self.collect_callees(center.id, depth)?;
        Ok(GraphNeighborhood {
            center,
            callers,
            callees,
        })
    }

    fn collect_callers(&self, symbol_id: i64, depth: u32) -> Result<Vec<CallEdge>> {
        if depth == 0 {
            return Ok(Vec::new());
        }
        let direct = self.db.get_callers(symbol_id)?;
        let mut results = Vec::new();
        for (sym, edge) in direct {
            let id = sym.id;
            results.push(CallEdge {
                symbol: sym,
                edge,
            });
            if depth > 1 {
                results.extend(self.collect_callers(id, depth - 1)?);
            }
        }
        Ok(results)
    }

    fn collect_callees(&self, symbol_id: i64, depth: u32) -> Result<Vec<CallEdge>> {
        if depth == 0 {
            return Ok(Vec::new());
        }
        let direct = self.db.get_callees(symbol_id)?;
        let mut results = Vec::new();
        for (sym, edge) in direct {
            let id = sym.id;
            results.push(CallEdge {
                symbol: sym,
                edge,
            });
            if depth > 1 {
                results.extend(self.collect_callees(id, depth - 1)?);
            }
        }
        Ok(results)
    }
}
