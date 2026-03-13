use std::path::Path;
use std::process;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use anyhow::Result;
use clap::{CommandFactory, Parser, Subcommand, ValueEnum};
use clap_complete::{generate, Shell};
use notify::{RecursiveMode, Watcher};

use sloptrail_core::indexer::Indexer;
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
    },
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
        Command::Index { path } => cmd_index(&cli.db, &path),
        Command::Find { query, kind, limit } => cmd_find(&cli.db, &cli.format, &query, kind.as_deref(), limit),
        Command::Refs { symbol } => cmd_refs(&cli.db, &cli.format, &symbol),
        Command::Callers { symbol } => cmd_callers(&cli.db, &cli.format, &symbol),
        Command::Callees { symbol } => cmd_callees(&cli.db, &cli.format, &symbol),
        Command::Tree { file } => cmd_tree(&cli.db, &cli.format, &file),
        Command::Context { symbol, depth } => cmd_context(&cli.db, &cli.format, &symbol, depth),
        Command::Deps => cmd_deps(&cli.db, &cli.format),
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

fn cmd_index(db: &str, path: &str) -> Result<i32> {
    let indexer = Indexer::new(db)?;
    let stats = indexer.index_directory(path)?;
    eprintln!(
        "indexed {} files ({} skipped), {} symbols, {} edges",
        stats.files_indexed, stats.files_skipped, stats.symbols_found, stats.edges_created
    );
    Ok(0)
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

fn cmd_refs(db: &str, format: &OutputFormat, symbol: &str) -> Result<i32> {
    let engine = open_engine(db)?;
    let results = engine.refs(symbol)?;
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
            if !neighborhood.callers.is_empty() {
                println!("[callers]");
                for ce in &neighborhood.callers {
                    println!("  {:<30} {}:{}", ce.symbol.qualified, ce.edge.file, ce.edge.line);
                }
            }
            if !neighborhood.callees.is_empty() {
                println!("[callees]");
                for ce in &neighborhood.callees {
                    println!("  {:<30} {}:{}", ce.symbol.qualified, ce.edge.file, ce.edge.line);
                }
            }
            if neighborhood.callers.is_empty() && neighborhood.callees.is_empty() {
                return Ok(1);
            }
        }
        OutputFormat::Json => {
            println!("{}", serde_json::to_string_pretty(&neighborhood)?);
        }
    }
    Ok(0)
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
                        if stats.files_indexed > 0 {
                            eprintln!(
                                "  updated {} files, {} symbols, {} edges",
                                stats.files_indexed, stats.symbols_found, stats.edges_created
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
