use std::path::Path;
use std::process;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use anyhow::Result;
use clap::{CommandFactory, Parser, Subcommand, ValueEnum};
use clap_complete::{generate, Shell};
use notify::{RecursiveMode, Watcher};

use sloptrail_core::indexer::Indexer;
use sloptrail_core::model::EdgeKind;
use sloptrail_core::query::QueryEngine;

const DEFAULT_DB: &str = ".sloptrail.db";

#[derive(Parser)]
#[command(name = "sloptrail", about = "Code navigator for humans and agents")]
struct Cli {
    /// Path to the database file
    #[arg(long, default_value = DEFAULT_DB)]
    db: String,

    /// Output format
    #[arg(long, default_value = "compact")]
    format: OutputFormat,

    #[command(subcommand)]
    command: Command,
}

#[derive(Clone, ValueEnum)]
enum OutputFormat {
    Compact,
    Json,
}

#[derive(Subcommand)]
enum Command {
    /// Index a directory
    Index {
        /// Path to index (defaults to current directory)
        #[arg(default_value = ".")]
        path: String,
        /// Re-index every file, ignoring unchanged-content hashes
        #[arg(long)]
        full: bool,
    },
    /// Delete the index database
    Clean,
    /// Fuzzy symbol search
    Find {
        /// Search query
        query: String,
        /// Filter by symbol kind
        #[arg(short = 'k', long)]
        kind: Option<String>,
        /// Max results
        #[arg(short = 'l', long, default_value = "20")]
        limit: u32,
    },
    /// All references to a symbol
    Refs {
        /// Symbol name or qualified name
        symbol: String,
        /// Filter by edge kind (calls, references, type_ref, inherits, implements, imports)
        #[arg(short = 'k', long)]
        kind: Option<String>,
    },
    /// Who calls this symbol
    Callers {
        /// Symbol name or qualified name
        symbol: String,
    },
    /// What does this symbol call
    Callees {
        /// Symbol name or qualified name
        symbol: String,
    },
    /// Symbol outline of a file
    Tree {
        /// File path
        file: String,
    },
    /// Call graph neighborhood
    Context {
        /// Symbol name or qualified name
        symbol: String,
        /// Depth of graph traversal
        #[arg(long, default_value = "1")]
        depth: u32,
    },
    /// File-level dependency graph
    Deps,
    /// Index-wide statistics ("code insights")
    Stats,
    /// Watch for changes and auto re-index
    Watch {
        /// Path to watch (defaults to current directory)
        #[arg(default_value = ".")]
        path: String,
    },
    /// Generate shell completions
    Completions {
        /// Shell to generate completions for
        shell: Shell,
    },
    /// Launch TUI
    Tui,
}

fn main() {
    let cli = Cli::parse();

    let result = match cli.command {
        Command::Index { path, full } => cmd_index(&cli.db, &path, full),
        Command::Clean => cmd_clean(&cli.db),
        Command::Find { query, kind, limit } => cmd_find(&cli.db, &cli.format, &query, kind.as_deref(), limit),
        Command::Refs { symbol, kind } => cmd_refs(&cli.db, &cli.format, &symbol, kind.as_deref()),
        Command::Callers { symbol } => cmd_callers(&cli.db, &cli.format, &symbol),
        Command::Callees { symbol } => cmd_callees(&cli.db, &cli.format, &symbol),
        Command::Tree { file } => cmd_tree(&cli.db, &cli.format, &file),
        Command::Context { symbol, depth } => cmd_context(&cli.db, &cli.format, &symbol, depth),
        Command::Deps => cmd_deps(&cli.db, &cli.format),
        Command::Stats => cmd_stats(&cli.db, &cli.format),
        Command::Watch { path } => cmd_watch(&cli.db, &path),
        Command::Completions { shell } => {
            generate(shell, &mut Cli::command(), "sloptrail", &mut std::io::stdout());
            Ok(0)
        }
        Command::Tui => cmd_tui(),
    };

    match result {
        Ok(code) => process::exit(code),
        Err(e) => {
            eprintln!("error: {:#}", e);
            process::exit(2);
        }
    }
}

fn cmd_index(db: &str, path: &str, full: bool) -> Result<i32> {
    let indexer = Indexer::new(db)?;
    let stats = indexer.index_directory_opts(path, full)?;
    if stats.extractor_upgraded {
        eprintln!("extractor updated since last index — re-extracting all files");
    }
    eprintln!(
        "indexed {} files ({} skipped, {} pruned), {} symbols, {} edges",
        stats.files_indexed, stats.files_skipped, stats.files_pruned, stats.symbols_found, stats.edges_created
    );
    Ok(0)
}

fn cmd_clean(db: &str) -> Result<i32> {
    // Resolve the same db the query commands would use, so `clean` removes the
    // active index rather than a stale relative path.
    let target = if Path::new(db).exists() {
        Some(std::path::PathBuf::from(db))
    } else {
        sloptrail_core::find_db(&std::env::current_dir()?)
    };
    match target {
        Some(path) => {
            let mut removed = 0;
            // Remove the db plus its WAL/SHM sidecar files.
            for suffix in ["", "-wal", "-shm"] {
                let p = format!("{}{}", path.display(), suffix);
                if Path::new(&p).exists() {
                    std::fs::remove_file(&p)?;
                    removed += 1;
                }
            }
            eprintln!("removed {} ({} files)", path.display(), removed);
            Ok(0)
        }
        None => {
            eprintln!("no database found to clean");
            Ok(1)
        }
    }
}

fn cmd_find(db: &str, format: &OutputFormat, query: &str, kind: Option<&str>, limit: u32) -> Result<i32> {
    let engine = open_engine(db)?;
    let results = engine.find(query, kind, limit)?;
    if results.is_empty() {
        return Ok(1);
    }
    match format {
        OutputFormat::Compact => {
            for sym in &results {
                println!("{:<30} {:>10}  {}:{}", sym.qualified, sym.kind, sym.file, sym.line);
            }
        }
        OutputFormat::Json => {
            println!("{}", serde_json::to_string_pretty(&results)?);
        }
    }
    Ok(0)
}

fn cmd_refs(db: &str, format: &OutputFormat, symbol: &str, kind: Option<&str>) -> Result<i32> {
    let engine = open_engine(db)?;
    let kind_filter = match kind {
        Some(k) => match EdgeKind::from_str(k) {
            Some(ek) => Some(ek),
            None => {
                eprintln!("error: unknown edge kind '{}'", k);
                return Ok(2);
            }
        },
        None => None,
    };
    let results = engine.refs(symbol, kind_filter)?;
    if results.is_empty() {
        return Ok(1);
    }
    match format {
        OutputFormat::Compact => {
            for (sym, edge) in &results {
                println!("{:<12} {}:{}  {}", edge.kind.to_string(), edge.file, edge.line, sym.qualified);
            }
        }
        OutputFormat::Json => {
            let json: Vec<_> = results.iter().map(|(s, e)| serde_json::json!({"symbol": s, "edge": e})).collect();
            println!("{}", serde_json::to_string_pretty(&json)?);
        }
    }
    Ok(0)
}

fn cmd_callers(db: &str, format: &OutputFormat, symbol: &str) -> Result<i32> {
    let engine = open_engine(db)?;
    let results = engine.callers(symbol)?;
    if results.is_empty() {
        return Ok(1);
    }
    match format {
        OutputFormat::Compact => {
            for (sym, edge) in &results {
                println!("{}:{}  {}", edge.file, edge.line, sym.qualified);
            }
        }
        OutputFormat::Json => {
            let json: Vec<_> = results.iter().map(|(s, e)| serde_json::json!({"symbol": s, "edge": e})).collect();
            println!("{}", serde_json::to_string_pretty(&json)?);
        }
    }
    Ok(0)
}

fn cmd_callees(db: &str, format: &OutputFormat, symbol: &str) -> Result<i32> {
    let engine = open_engine(db)?;
    let results = engine.callees(symbol)?;
    if results.is_empty() {
        return Ok(1);
    }
    match format {
        OutputFormat::Compact => {
            for (sym, edge) in &results {
                println!("{}:{}  {}", edge.file, edge.line, sym.qualified);
            }
        }
        OutputFormat::Json => {
            let json: Vec<_> = results.iter().map(|(s, e)| serde_json::json!({"symbol": s, "edge": e})).collect();
            println!("{}", serde_json::to_string_pretty(&json)?);
        }
    }
    Ok(0)
}

fn cmd_tree(db: &str, format: &OutputFormat, file: &str) -> Result<i32> {
    let engine = open_engine(db)?;
    let results = engine.tree(file)?;
    if results.is_empty() {
        return Ok(1);
    }
    match format {
        OutputFormat::Compact => {
            let file_ids: std::collections::HashSet<i64> = results.iter().map(|s| s.id).collect();

            for sym in &results {
                let is_child = sym.parent_id.map(|p| file_ids.contains(&p)).unwrap_or(false);
                if is_child {
                    continue;
                }
                println!("{:<10} {:<30} :{}", sym.kind, sym.name, sym.line);
                let children: Vec<&sloptrail_core::model::Symbol> = results.iter()
                    .filter(|s| s.parent_id == Some(sym.id))
                    .collect();
                for (i, child) in children.iter().enumerate() {
                    let connector = if i == children.len() - 1 { "└─" } else { "├─" };
                    println!("  {} {:<8} {:<28} :{}", connector, child.kind, child.name, child.line);
                }
            }
        }
        OutputFormat::Json => {
            println!("{}", serde_json::to_string_pretty(&results)?);
        }
    }
    Ok(0)
}

fn cmd_context(db: &str, format: &OutputFormat, symbol: &str, depth: u32) -> Result<i32> {
    let engine = open_engine(db)?;
    let neighborhood = engine.context(symbol, depth)?;
    match format {
        OutputFormat::Compact => {
            if neighborhood.incoming.is_empty() && neighborhood.outgoing.is_empty() {
                return Ok(1);
            }
            // Group edges by relationship kind under an incoming/outgoing header.
            print_edge_groups("incoming", &neighborhood.incoming);
            print_edge_groups("outgoing", &neighborhood.outgoing);
        }
        OutputFormat::Json => {
            println!("{}", serde_json::to_string_pretty(&neighborhood)?);
        }
    }
    Ok(0)
}

/// Print CallEdges grouped by relationship kind under `[label]` headers.
fn print_edge_groups(direction: &str, edges: &[sloptrail_core::model::CallEdge]) {
    use std::collections::BTreeMap;
    let incoming = direction == "incoming";
    let mut by_kind: BTreeMap<&str, Vec<&sloptrail_core::model::CallEdge>> = BTreeMap::new();
    for ce in edges {
        by_kind.entry(ce.edge.kind.relationship(incoming)).or_default().push(ce);
    }
    for (label, group) in by_kind {
        println!("[{}]", label);
        for ce in group {
            println!("  {:<30} {}:{}", ce.symbol.qualified, ce.edge.file, ce.edge.line);
        }
    }
}

fn cmd_deps(db: &str, format: &OutputFormat) -> Result<i32> {
    let engine = open_engine(db)?;
    let deps = engine.deps()?;
    if deps.is_empty() {
        return Ok(1);
    }
    match format {
        OutputFormat::Compact => {
            for (from, to, count) in &deps {
                println!("{} -> {} ({})", from, to, count);
            }
        }
        OutputFormat::Json => {
            let json: Vec<_> = deps.iter().map(|(f, t, c)| {
                serde_json::json!({"from": f, "to": t, "count": c})
            }).collect();
            println!("{}", serde_json::to_string_pretty(&json)?);
        }
    }
    Ok(0)
}

fn cmd_stats(db: &str, format: &OutputFormat) -> Result<i32> {
    let engine = open_engine(db)?;
    let stats = engine.stats(10)?;
    match format {
        OutputFormat::Json => {
            println!("{}", serde_json::to_string_pretty(&stats)?);
            return Ok(0);
        }
        OutputFormat::Compact => {}
    }

    println!("symbols: {}   edges: {}   files: {}", stats.symbols, stats.edges, stats.files);

    print_bar_section("symbols by kind", &stats.symbols_by_kind, false);
    print_bar_section("edges by kind", &stats.edges_by_kind, false);
    print_bar_section("languages", &stats.languages, false);
    print_bar_section("top files (by symbol count)", &stats.top_files, true);

    if !stats.top_referenced.is_empty() {
        let max = stats.top_referenced.iter().map(|r| r.count).max().unwrap_or(1).max(1);
        println!("\ntop referenced (fan-in)");
        for r in &stats.top_referenced {
            println!(
                "  {:<22} {} {:>4}  {}:{}",
                truncate(&r.qualified, 22),
                bar(r.count, max, 16),
                r.count,
                r.file,
                r.line
            );
        }
    }

    let excluded = engine.excluded_count();
    if excluded > 0 {
        let noun = if excluded == 1 { "file" } else { "files" };
        println!("\n({} {} hidden via .sloptrailignore)", excluded, noun);
    }
    Ok(0)
}

/// Print a labelled group as horizontal bars scaled to the group's max.
/// `keep_tail` truncates from the left (for paths, keeping the filename).
fn print_bar_section(title: &str, items: &[sloptrail_core::model::Count], keep_tail: bool) {
    if items.is_empty() {
        return;
    }
    let max = items.iter().map(|c| c.count).max().unwrap_or(1).max(1);
    println!("\n{}", title);
    for c in items {
        let label = if keep_tail { truncate_tail(&c.label, 30) } else { truncate(&c.label, 22) };
        let label_w = if keep_tail { 30 } else { 22 };
        println!("  {:<width$} {} {:>4}", label, bar(c.count, max, 24), c.count, width = label_w);
    }
}

/// A proportional bar of Unicode block characters, `width` cells at full scale.
fn bar(value: u32, max: u32, width: usize) -> String {
    let filled = ((value as f64 / max as f64) * width as f64).round() as usize;
    "█".repeat(filled.max(if value > 0 { 1 } else { 0 }))
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let cut: String = s.chars().take(max.saturating_sub(1)).collect();
        format!("{}…", cut)
    }
}

/// Truncate keeping the tail (e.g. a path's filename), with a leading ellipsis.
fn truncate_tail(s: &str, max: usize) -> String {
    let n = s.chars().count();
    if n <= max {
        s.to_string()
    } else {
        let skip = n - (max - 1);
        let tail: String = s.chars().skip(skip).collect();
        format!("…{}", tail)
    }
}

fn cmd_watch(db: &str, path: &str) -> Result<i32> {
    // Initial index
    eprintln!("initial index...");
    let indexer = Indexer::new(db)?;
    let stats = indexer.index_directory(path)?;
    eprintln!(
        "indexed {} files, {} symbols, {} edges",
        stats.files_indexed, stats.symbols_found, stats.edges_created
    );
    eprintln!("watching {} for changes (Ctrl-C to stop)...", path);

    let (tx, rx) = mpsc::channel();
    let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        if let Ok(event) = res {
            let _ = tx.send(event);
        }
    })?;
    watcher.watch(Path::new(path), RecursiveMode::Recursive)?;

    let debounce = Duration::from_millis(500);
    let mut last_index = Instant::now();

    loop {
        match rx.recv_timeout(Duration::from_secs(1)) {
            Ok(_event) => {
                // Debounce: collect events for 500ms then re-index
                if last_index.elapsed() < debounce {
                    continue;
                }
                // Drain any pending events
                while rx.try_recv().is_ok() {}

                eprintln!("change detected, re-indexing...");
                let indexer = Indexer::new(db)?;
                match indexer.index_directory(path) {
                    Ok(stats) => {
                        if stats.files_indexed > 0 || stats.files_pruned > 0 {
                            eprintln!(
                                "  updated {} files ({} pruned), {} symbols, {} edges",
                                stats.files_indexed, stats.files_pruned, stats.symbols_found, stats.edges_created
                            );
                        }
                    }
                    Err(e) => eprintln!("  index error: {}", e),
                }
                last_index = Instant::now();
            }
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }

    Ok(0)
}

fn cmd_tui() -> Result<i32> {
    // Try to find the TUI binary next to our own binary first
    let self_path = std::env::current_exe().ok();
    let tui_name = "sloptrail-tui";

    let tui_path = self_path
        .as_ref()
        .and_then(|p| p.parent())
        .map(|dir| dir.join(tui_name))
        .filter(|p| p.exists())
        .unwrap_or_else(|| tui_name.into());

    let status = std::process::Command::new(&tui_path)
        .status()
        .map_err(|e| anyhow::anyhow!("failed to launch TUI ({}): {}", tui_path.display(), e))?;
    Ok(status.code().unwrap_or(1))
}

fn open_engine(db: &str) -> Result<QueryEngine> {
    if Path::new(db).exists() {
        return QueryEngine::open(db);
    }
    // Walk up to find .sloptrail.db
    if let Some(found) = sloptrail_core::find_db(&std::env::current_dir()?) {
        return QueryEngine::open(found.to_str().unwrap_or(db));
    }
    eprintln!("error: no database found. Run 'sloptrail index' first.");
    process::exit(2);
}
