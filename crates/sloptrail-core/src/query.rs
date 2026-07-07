use anyhow::{bail, Result};

use crate::db::Database;
use crate::model::*;

pub struct QueryEngine {
    db: Database,
    excluded_files: usize,
}

impl QueryEngine {
    pub fn open(db_path: &str) -> Result<Self> {
        let db = Database::open_readonly(db_path)?;
        // Apply .sloptrailignore (next to the db) to the browse/insights surfaces.
        let index_dir = std::path::Path::new(db_path)
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| std::path::Path::new("."));
        let files = db.list_file_paths().unwrap_or_default();
        let excluded = crate::excludes::load_excludes(index_dir, &files);
        let excluded_files = excluded.len();
        if excluded_files > 0 {
            db.set_excluded_files(&excluded)?;
        }
        Ok(Self { db, excluded_files })
    }

    pub fn from_db(db: Database) -> Self {
        Self { db, excluded_files: 0 }
    }

    /// How many indexed files are hidden from browse/insights via `.sloptrailignore`.
    pub fn excluded_count(&self) -> usize {
        self.excluded_files
    }

    /// Fuzzy search for symbols by name.
    pub fn find(&self, query: &str, kind: Option<&str>, limit: u32) -> Result<Vec<Symbol>> {
        self.db.find_symbols_fts(query, kind, limit)
    }

    /// List symbols for browsing when there's no search query.
    pub fn list(&self, limit: u32) -> Result<Vec<Symbol>> {
        self.db.list_symbols(limit)
    }

    /// High-level index statistics, with `top_n` rows for the "top" breakdowns.
    pub fn stats(&self, top_n: u32) -> Result<Stats> {
        self.db.stats(top_n)
    }

    /// Fetch a symbol by its id (e.g. to resolve a stats row into a navigable symbol).
    pub fn get(&self, id: i64) -> Result<Option<Symbol>> {
        self.db.get_symbol(id)
    }

    /// Resolve a symbol query string to a single symbol.
    /// Accepts "Name" or "Qualified::Name" patterns.
    fn resolve_symbol(&self, query: &str) -> Result<Symbol> {
        Ok(self.resolve(query)?.chosen)
    }

    /// Like `resolve_symbol`, but also reports the other same-name definitions that
    /// were viable candidates. Lets callers (e.g. the CLI) tell the user *which*
    /// symbol they got when a bare name was ambiguous.
    pub fn resolve(&self, query: &str) -> Result<Resolution> {
        let symbols = self.db.find_symbol_by_name(query)?;
        if symbols.is_empty() {
            // Try FTS as fallback
            let fts_results = self.db.find_symbols_fts(query, None, 1)?;
            if let Some(sym) = fts_results.into_iter().next() {
                return Ok(Resolution { chosen: sym, alternatives: Vec::new() });
            }
            bail!("no symbol found matching '{}'", query);
        }
        // Prefer a real definition over an import statement of the same name, so
        // `refs Foo` resolves to Foo's definition, not a `use`/`import Foo` line.
        let real: Vec<&Symbol> = symbols.iter().filter(|s| s.kind != SymbolKind::Import).collect();
        let pool: Vec<&Symbol> = if real.is_empty() { symbols.iter().collect() } else { real };

        // Within the pool, prefer exact qualified match, then exact name match, then first.
        let chosen = if let Some(sym) = pool.iter().find(|s| s.qualified == query) {
            (*sym).clone()
        } else if let Some(sym) = pool.iter().find(|s| s.name == query) {
            (*sym).clone()
        } else {
            pool[0].clone()
        };
        let alternatives = pool
            .iter()
            .filter(|s| s.id != chosen.id)
            .map(|s| (*s).clone())
            .collect();
        Ok(Resolution { chosen, alternatives })
    }

    /// Definitions with no incoming edges (zero fan-in) — a heuristic list of
    /// potentially-dead code. `contains` edges are ignored (every method has a
    /// structural parent), and name+proximity resolution means this can miss uses;
    /// treat it as a lead, not proof.
    pub fn unused(&self, limit: u32) -> Result<Vec<Symbol>> {
        self.db.unused_symbols(limit)
    }

    /// Get all references to a symbol (incoming edges of every kind), optionally
    /// filtered to a single edge kind. Each result is (source symbol, edge).
    pub fn refs(&self, query: &str, kind: Option<EdgeKind>) -> Result<Vec<(Symbol, Edge)>> {
        let symbol = self.resolve_symbol(query)?;
        self.db.get_edges_to(symbol.id, kind)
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

    /// Get the graph neighborhood of a symbol across all edge kinds.
    /// At depth 1 this is every direct edge (calls, implements, type_ref, ...).
    /// Deeper traversal follows call edges only, so the call graph expands without
    /// type-reference edges causing a blowup.
    pub fn context(&self, query: &str, depth: u32) -> Result<GraphNeighborhood> {
        let center = self.resolve_symbol(query)?;
        let incoming = self.collect_edges(center.id, depth, Direction::Incoming, false)?;
        let outgoing = self.collect_edges(center.id, depth, Direction::Outgoing, false)?;
        Ok(GraphNeighborhood {
            center,
            incoming,
            outgoing,
        })
    }

    /// Collect edges in one direction. The first hop (`calls_only == false`) returns
    /// every edge kind; deeper hops set `calls_only` so only the call graph expands.
    fn collect_edges(&self, symbol_id: i64, depth: u32, dir: Direction, calls_only: bool) -> Result<Vec<CallEdge>> {
        if depth == 0 {
            return Ok(Vec::new());
        }
        let filter = if calls_only { Some(EdgeKind::Calls) } else { None };
        let direct = match dir {
            Direction::Incoming => self.db.get_edges_to(symbol_id, filter)?,
            Direction::Outgoing => self.db.get_edges_from(symbol_id, filter)?,
        };
        let mut results = Vec::new();
        for (sym, edge) in direct {
            let id = sym.id;
            let is_call = edge.kind == EdgeKind::Calls;
            results.push(CallEdge { symbol: sym, edge });
            if depth > 1 && is_call {
                results.extend(self.collect_edges(id, depth - 1, dir, true)?);
            }
        }
        Ok(results)
    }
}

#[derive(Clone, Copy)]
enum Direction {
    Incoming,
    Outgoing,
}

/// The outcome of resolving a symbol query: the chosen symbol plus any other
/// same-name definitions that were also candidates (empty when unambiguous).
#[derive(Debug, Clone)]
pub struct Resolution {
    pub chosen: Symbol,
    pub alternatives: Vec<Symbol>,
}
