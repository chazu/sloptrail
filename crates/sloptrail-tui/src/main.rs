mod graphview;

use std::io;
use std::path::Path;

use anyhow::Result;
use crossterm::{
    event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{
    backend::CrosstermBackend,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    symbols::Marker,
    text::{Line, Span},
    widgets::{
        canvas::{Canvas, Line as CanvasLine},
        Block, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap,
    },
    Frame, Terminal,
};

use graphview::Column;

use sloptrail_core::highlight::{self, HighlightKind, HighlightSpan};
use sloptrail_core::model::*;
use sloptrail_core::query::QueryEngine;

const DEFAULT_DB: &str = ".sloptrail.db";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Panel {
    Search,
    Graph,
    Code,
    Insights,
}

impl Panel {
    fn next(self) -> Self {
        match self {
            Panel::Search => Panel::Graph,
            Panel::Graph => Panel::Code,
            Panel::Code => Panel::Insights,
            Panel::Insights => Panel::Search,
        }
    }

    fn prev(self) -> Self {
        match self {
            Panel::Search => Panel::Insights,
            Panel::Graph => Panel::Search,
            Panel::Code => Panel::Graph,
            Panel::Insights => Panel::Code,
        }
    }
}

/// A row in the insights launchpad: a section header or a jump target
/// (a top-referenced symbol, or a top file).
enum InsightRow {
    Header(String),
    Symbol { id: i64, label: String, loc: String, count: u32, max: u32 },
    File { path: String, count: u32, max: u32 },
}

/// A row in the graph panel: either a relationship header or a navigable entry.
enum GraphRow {
    Header(String),
    Entry { symbol: Symbol, file: String, line: u32 },
}

struct App {
    engine: QueryEngine,
    active_panel: Panel,
    search_input: String,
    search_results: Vec<Symbol>,
    search_list_state: ListState,
    selected_symbol: Option<Symbol>,
    graph_rows: Vec<GraphRow>,
    graph_list_state: ListState,
    /// Full depth-1 neighborhood for the visual (Canvas) graph view.
    graph_neigh: Option<GraphNeighborhood>,
    /// Toggle between the grouped list and the visual node-graph in the Graph panel.
    graph_visual: bool,
    /// Selected neighbor in the visual view: index into `incoming ++ outgoing`.
    graph_visual_sel: usize,
    code_lines: Vec<String>,
    code_highlights: Vec<Vec<HighlightSpan>>,
    code_scroll: u16,
    code_highlight_line: Option<u32>,
    code_cursor: u32,
    current_file: Option<String>,
    status: String,
    should_quit: bool,
    history: Vec<Symbol>,
    show_preview: bool,
    show_help: bool,
    insights_rows: Vec<InsightRow>,
    insights_list_state: ListState,
}

impl App {
    fn new(engine: QueryEngine) -> Self {
        Self {
            engine,
            active_panel: Panel::Search,
            search_input: String::new(),
            search_results: Vec::new(),
            search_list_state: ListState::default(),
            selected_symbol: None,
            graph_rows: Vec::new(),
            graph_list_state: ListState::default(),
            graph_neigh: None,
            graph_visual: false,
            graph_visual_sel: 0,
            code_lines: Vec::new(),
            code_highlights: Vec::new(),
            code_scroll: 0,
            code_highlight_line: None,
            code_cursor: 1,
            current_file: None,
            status: String::from("ready"),
            should_quit: false,
            history: Vec::new(),
            show_preview: false,
            show_help: false,
            insights_rows: Vec::new(),
            insights_list_state: ListState::default(),
        }
    }

    /// The symbol currently under focus, depending on the active panel:
    /// the highlighted search result, the highlighted graph entry, or the
    /// symbol being viewed in the code panel.
    fn focused_symbol(&self) -> Option<Symbol> {
        match self.active_panel {
            Panel::Search => self
                .search_list_state
                .selected()
                .and_then(|i| self.search_results.get(i))
                .cloned(),
            Panel::Graph => self.graph_list_state.selected().and_then(|i| match self.graph_rows.get(i) {
                Some(GraphRow::Entry { symbol, .. }) => Some(symbol.clone()),
                _ => None,
            }),
            Panel::Code => self.selected_symbol.clone(),
            Panel::Insights => match self.insights_list_state.selected().and_then(|i| self.insights_rows.get(i)) {
                Some(InsightRow::Symbol { id, .. }) => self.engine.get(*id).ok().flatten(),
                _ => None,
            },
        }
    }

    fn do_search(&mut self) {
        // With no query, show a browsable list of symbols so the panel is never empty.
        let result = if self.search_input.is_empty() {
            self.engine.list(500)
        } else {
            self.engine.find(&self.search_input, None, 50)
        };
        match result {
            Ok(results) => {
                self.search_results = results;
                self.search_list_state.select(if self.search_results.is_empty() { None } else { Some(0) });
                self.status = if self.search_input.is_empty() {
                    let ex = self.engine.excluded_count();
                    let suffix = if ex > 0 { format!(" · {} hidden", ex) } else { String::new() };
                    format!("{} symbols (type to filter){}", self.search_results.len(), suffix)
                } else {
                    format!("{} results", self.search_results.len())
                };
            }
            Err(e) => {
                self.status = format!("search error: {}", e);
            }
        }
    }

    fn select_symbol(&mut self, sym: Symbol) {
        // Load the full relationship neighborhood (all edge kinds, both directions).
        self.graph_rows.clear();
        self.graph_visual_sel = 0;
        let mut entry_count = 0;
        match self.engine.context(&sym.qualified, 1) {
            Ok(neigh) => {
                entry_count += self.append_graph_group(&neigh.incoming, true);
                entry_count += self.append_graph_group(&neigh.outgoing, false);
                self.graph_neigh = Some(neigh);
            }
            Err(_) => self.graph_neigh = None,
        }
        // Select the first navigable entry (skip the leading header, if any).
        let first_entry = self
            .graph_rows
            .iter()
            .position(|r| matches!(r, GraphRow::Entry { .. }));
        self.graph_list_state.select(first_entry);

        // Load source file
        self.load_file(&sym.file, sym.line);

        self.status = format!("{} relations | {}:{}", entry_count, sym.file, sym.line);
        self.selected_symbol = Some(sym);
    }

    /// Append grouped `[relationship]` header rows and their entries. Edges arrive
    /// pre-sorted by kind, so a header is emitted whenever the kind changes.
    /// Returns the number of navigable entries added.
    fn append_graph_group(&mut self, edges: &[CallEdge], incoming: bool) -> usize {
        let mut last_kind: Option<EdgeKind> = None;
        let mut count = 0;
        for ce in edges {
            if last_kind != Some(ce.edge.kind) {
                self.graph_rows
                    .push(GraphRow::Header(format!("[{}]", ce.edge.kind.relationship(incoming))));
                last_kind = Some(ce.edge.kind);
            }
            self.graph_rows.push(GraphRow::Entry {
                symbol: ce.symbol.clone(),
                file: ce.edge.file.clone(),
                line: ce.edge.line,
            });
            count += 1;
        }
        count
    }

    fn load_file(&mut self, file: &str, highlight_line: u32) {
        match std::fs::read_to_string(file) {
            Ok(content) => {
                let ext = Path::new(file)
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("");
                self.code_highlights = highlight::highlight_source(&content, ext);
                self.code_lines = content.lines().map(String::from).collect();
            }
            Err(_) => {
                self.code_lines = vec![format!("(could not read {})", file)];
                self.code_highlights = Vec::new();
            }
        };
        self.code_highlight_line = Some(highlight_line);
        self.code_cursor = highlight_line.max(1);
        self.code_scroll = highlight_line.saturating_sub(5) as u16;
        self.current_file = Some(file.to_string());
    }

    /// Move the code-panel cursor by `delta` lines, keeping the scroll roughly centered.
    fn move_code_cursor(&mut self, delta: i32) {
        let max = self.code_lines.len() as i32;
        if max == 0 {
            return;
        }
        let next = (self.code_cursor as i32 + delta).clamp(1, max);
        self.code_cursor = next as u32;
        // Keep the cursor comfortably within the scrolled viewport.
        self.code_scroll = self.code_cursor.saturating_sub(5) as u16;
    }

    /// Jump the graph focus to the innermost symbol whose span contains the code cursor.
    fn jump_to_symbol_at_cursor(&mut self) {
        let file = match &self.current_file {
            Some(f) => f.clone(),
            None => return,
        };
        let cursor = self.code_cursor;
        let symbols = self.engine.tree(&file).unwrap_or_default();
        // Innermost = smallest line span containing the cursor.
        let target = symbols
            .into_iter()
            .filter(|s| cursor >= s.line && cursor <= s.end_line)
            .min_by_key(|s| s.end_line - s.line);
        if let Some(sym) = target {
            if self.selected_symbol.as_ref().map(|c| c.id) != Some(sym.id) {
                if let Some(current) = &self.selected_symbol {
                    self.history.push(current.clone());
                }
                self.select_symbol(sym);
            }
        }
    }

    /// Move the graph selection by `delta`, landing only on navigable entries
    /// (headers are skipped). Wraps at the ends.
    fn move_graph_selection(&mut self, delta: isize) {
        let n = self.graph_rows.len();
        if n == 0 {
            return;
        }
        let entry_at = |i: usize| matches!(self.graph_rows.get(i), Some(GraphRow::Entry { .. }));
        let start = self.graph_list_state.selected().unwrap_or(0) as isize;
        for step in 1..=(n as isize) {
            let idx = (start + delta * step).rem_euclid(n as isize) as usize;
            if entry_at(idx) {
                self.graph_list_state.select(Some(idx));
                return;
            }
        }
    }

    fn navigate_to_graph_selection(&mut self) {
        let selected = match self.graph_list_state.selected() {
            Some(s) => s,
            None => return,
        };
        if let Some(GraphRow::Entry { symbol, .. }) = self.graph_rows.get(selected) {
            let sym = symbol.clone();
            if let Some(current) = &self.selected_symbol {
                self.history.push(current.clone());
            }
            self.select_symbol(sym);
        }
    }

    /// Number of navigable neighbors in the visual view (incoming + outgoing).
    fn graph_neighbor_count(&self) -> usize {
        self.graph_neigh
            .as_ref()
            .map(|n| n.incoming.len() + n.outgoing.len())
            .unwrap_or(0)
    }

    /// The neighbor symbol at flat index `i` (`incoming` first, then `outgoing`).
    fn graph_neighbor_symbol(&self, i: usize) -> Option<Symbol> {
        let neigh = self.graph_neigh.as_ref()?;
        if i < neigh.incoming.len() {
            Some(neigh.incoming[i].symbol.clone())
        } else {
            neigh.outgoing.get(i - neigh.incoming.len()).map(|ce| ce.symbol.clone())
        }
    }

    /// Move the visual-graph selection by `delta`, wrapping over the neighbor list.
    fn move_graph_visual(&mut self, delta: isize) {
        let n = self.graph_neighbor_count();
        if n == 0 {
            return;
        }
        self.graph_visual_sel = (self.graph_visual_sel as isize + delta).rem_euclid(n as isize) as usize;
    }

    fn navigate_graph_visual(&mut self) {
        if let Some(sym) = self.graph_neighbor_symbol(self.graph_visual_sel) {
            if let Some(current) = &self.selected_symbol {
                self.history.push(current.clone());
            }
            self.select_symbol(sym);
        }
    }

    fn go_back(&mut self) {
        if let Some(sym) = self.history.pop() {
            self.select_symbol(sym);
        }
    }

    /// Hook run whenever the active panel changes; refreshes the insights snapshot
    /// so it reflects the index each time you tab into it.
    fn on_enter_panel(&mut self) {
        if self.active_panel == Panel::Insights {
            self.load_insights();
        }
    }

    /// (Re)compute the insights launchpad: most-referenced symbols + top files.
    fn load_insights(&mut self) {
        self.insights_rows.clear();
        let stats = match self.engine.stats(25) {
            Ok(s) => s,
            Err(e) => {
                self.status = format!("stats error: {}", e);
                return;
            }
        };

        if !stats.top_referenced.is_empty() {
            let max = stats.top_referenced.iter().map(|r| r.count).max().unwrap_or(1).max(1);
            self.insights_rows.push(InsightRow::Header("[most referenced]".into()));
            for r in &stats.top_referenced {
                self.insights_rows.push(InsightRow::Symbol {
                    id: r.id,
                    label: r.qualified.clone(),
                    loc: format!("{}:{}", r.file, r.line),
                    count: r.count,
                    max,
                });
            }
        }
        if !stats.top_files.is_empty() {
            let max = stats.top_files.iter().map(|c| c.count).max().unwrap_or(1).max(1);
            self.insights_rows.push(InsightRow::Header("[top files]".into()));
            for c in &stats.top_files {
                self.insights_rows.push(InsightRow::File {
                    path: c.label.clone(),
                    count: c.count,
                    max,
                });
            }
        }

        let first_entry = self
            .insights_rows
            .iter()
            .position(|r| !matches!(r, InsightRow::Header(_)));
        self.insights_list_state.select(first_entry);
        let ex = self.engine.excluded_count();
        let suffix = if ex > 0 { format!(" · {} hidden", ex) } else { String::new() };
        self.status = format!(
            "{} symbols · {} edges · {} files{} — Enter to jump",
            stats.symbols, stats.edges, stats.files, suffix
        );
    }

    /// Move the insights selection by `delta`, skipping headers, wrapping at ends.
    fn move_insights_selection(&mut self, delta: isize) {
        let n = self.insights_rows.len();
        if n == 0 {
            return;
        }
        let is_entry = |i: usize| !matches!(self.insights_rows.get(i), Some(InsightRow::Header(_)) | None);
        let start = self.insights_list_state.selected().unwrap_or(0) as isize;
        for step in 1..=(n as isize) {
            let idx = (start + delta * step).rem_euclid(n as isize) as usize;
            if is_entry(idx) {
                self.insights_list_state.select(Some(idx));
                return;
            }
        }
    }

    /// Jump from the selected insights row into the navigator (Graph panel).
    fn navigate_to_insights_selection(&mut self) {
        let selected = match self.insights_list_state.selected() {
            Some(s) => s,
            None => return,
        };
        // Resolve the row to a concrete symbol, then reuse the normal navigation path.
        let sym = match self.insights_rows.get(selected) {
            Some(InsightRow::Symbol { id, .. }) => self.engine.get(*id).ok().flatten(),
            Some(InsightRow::File { path, .. }) => {
                // Jump to the first symbol defined in that file.
                self.engine.tree(path).ok().and_then(|mut v| {
                    v.sort_by_key(|s| s.line);
                    v.into_iter().next()
                })
            }
            _ => None,
        };
        if let Some(sym) = sym {
            if let Some(current) = &self.selected_symbol {
                self.history.push(current.clone());
            }
            self.select_symbol(sym);
            self.active_panel = Panel::Graph;
        }
    }

    /// Breadcrumb of the last few visited symbols ending at the current one,
    /// e.g. "greet › resolve_symbol › find". Empty when nothing is selected.
    fn breadcrumb(&self) -> String {
        let current = match &self.selected_symbol {
            Some(s) => s,
            None => return String::new(),
        };
        let mut names: Vec<&str> = self.history.iter().map(|s| s.name.as_str()).collect();
        names.push(current.name.as_str());
        // Keep the trail short; show the most recent hops.
        let start = names.len().saturating_sub(4);
        if start > 0 {
            format!("… › {}", names[start..].join(" › "))
        } else {
            names.join(" › ")
        }
    }
}

fn main() -> Result<()> {
    let cwd = std::env::current_dir()?;
    let db_path = match sloptrail_core::find_db(&cwd) {
        Some(p) => p,
        None => {
            eprintln!("No .sloptrail.db found. Run 'sloptrail index' first.");
            std::process::exit(2);
        }
    };

    let engine = QueryEngine::open(db_path.to_str().unwrap_or(DEFAULT_DB))?;
    let mut app = App::new(engine);
    // Populate the browse list so the search panel shows symbols before any typing.
    app.do_search();

    // Setup terminal
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    // Main loop
    loop {
        terminal.draw(|f| draw(f, &mut app))?;

        if let Event::Key(key) = event::read()? {
            if key.kind != KeyEventKind::Press {
                continue;
            }

            // Help overlay intercepts all input while open. `?` opens it outside the
            // search box (where it's a query char); F1 works everywhere.
            let toggle_help = key.code == KeyCode::F(1)
                || (key.code == KeyCode::Char('?') && app.active_panel != Panel::Search);
            if toggle_help {
                app.show_help = !app.show_help;
                continue;
            }
            if app.show_help {
                match key.code {
                    KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => break,
                    KeyCode::Esc | KeyCode::Char('q') => app.show_help = false,
                    _ => {}
                }
                continue;
            }

            // Open the focused symbol in $EDITOR. Excludes Search, where 'o' is typed
            // into the query; suspends the TUI while the editor runs.
            if key.code == KeyCode::Char('o') && app.active_panel != Panel::Search {
                if let Some(sym) = app.focused_symbol() {
                    edit_in_terminal(&mut terminal, &sym.file, sym.line)?;
                }
                continue;
            }

            // Global keys
            if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
                app.should_quit = true;
            }
            if key.code == KeyCode::Char('q') && app.active_panel != Panel::Search {
                app.should_quit = true;
            }

            if app.should_quit {
                break;
            }

            // Preview popup toggle — Ctrl-P so it works even while typing a search.
            if key.code == KeyCode::Char('p') && key.modifiers.contains(KeyModifiers::CONTROL) {
                app.show_preview = !app.show_preview;
                continue;
            }
            // Esc closes the popup first, before any panel-specific Esc handling.
            if app.show_preview && key.code == KeyCode::Esc {
                app.show_preview = false;
                continue;
            }

            match key.code {
                KeyCode::Tab => {
                    app.active_panel = app.active_panel.next();
                    app.on_enter_panel();
                }
                KeyCode::BackTab => {
                    app.active_panel = app.active_panel.prev();
                    app.on_enter_panel();
                }
                KeyCode::Char('/') if app.active_panel != Panel::Search => {
                    app.active_panel = Panel::Search;
                }
                KeyCode::Backspace if app.active_panel != Panel::Search => {
                    // Insights is a browse surface, not part of the nav history.
                    if app.active_panel == Panel::Insights {
                        app.active_panel = Panel::Search;
                    } else if app.history.is_empty() {
                        // Step back through history; once exhausted, return to search.
                        app.active_panel = Panel::Search;
                    } else {
                        app.go_back();
                    }
                }
                _ => match app.active_panel {
                    Panel::Search => handle_search_key(&mut app, key.code),
                    Panel::Graph => handle_graph_key(&mut app, key.code),
                    Panel::Code => handle_code_key(&mut app, key.code),
                    Panel::Insights => handle_insights_key(&mut app, key.code),
                },
            }
        }
    }

    // Restore terminal
    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;

    Ok(())
}

/// Suspend the TUI, open `file` at `line` in $EDITOR, then restore the terminal.
fn edit_in_terminal(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    file: &str,
    line: u32,
) -> Result<()> {
    let editor = sloptrail_core::editor::editor_program();
    let (program, args) = sloptrail_core::editor::build_command(&editor, file, line);

    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    let _ = std::process::Command::new(&program).args(&args).status();
    enable_raw_mode()?;
    execute!(terminal.backend_mut(), EnterAlternateScreen)?;
    terminal.clear()?;
    Ok(())
}

fn handle_search_key(app: &mut App, key: KeyCode) {
    match key {
        KeyCode::Char(c) => {
            app.search_input.push(c);
            app.do_search();
        }
        KeyCode::Backspace => {
            app.search_input.pop();
            app.do_search();
        }
        KeyCode::Down => {
            let len = app.search_results.len();
            if len > 0 {
                let i = app.search_list_state.selected().map(|i| (i + 1) % len).unwrap_or(0);
                app.search_list_state.select(Some(i));
            }
        }
        KeyCode::Up => {
            let len = app.search_results.len();
            if len > 0 {
                let i = app
                    .search_list_state
                    .selected()
                    .map(|i| if i == 0 { len - 1 } else { i - 1 })
                    .unwrap_or(0);
                app.search_list_state.select(Some(i));
            }
        }
        KeyCode::Enter => {
            if let Some(selected) = app.search_list_state.selected() {
                if selected < app.search_results.len() {
                    let sym = app.search_results[selected].clone();
                    app.select_symbol(sym);
                    app.active_panel = Panel::Graph;
                }
            }
        }
        KeyCode::Esc => {
            app.search_input.clear();
            app.do_search();
        }
        _ => {}
    }
}

fn handle_graph_key(app: &mut App, key: KeyCode) {
    // `v` flips between the grouped list and the visual node-graph.
    if key == KeyCode::Char('v') {
        app.graph_visual = !app.graph_visual;
        return;
    }
    if app.graph_visual {
        match key {
            KeyCode::Down | KeyCode::Char('j') => app.move_graph_visual(1),
            KeyCode::Up | KeyCode::Char('k') => app.move_graph_visual(-1),
            KeyCode::Enter => app.navigate_graph_visual(),
            _ => {}
        }
    } else {
        match key {
            KeyCode::Down | KeyCode::Char('j') => app.move_graph_selection(1),
            KeyCode::Up | KeyCode::Char('k') => app.move_graph_selection(-1),
            KeyCode::Enter => app.navigate_to_graph_selection(),
            _ => {}
        }
    }
}

fn handle_code_key(app: &mut App, key: KeyCode) {
    match key {
        KeyCode::Down | KeyCode::Char('j') => app.move_code_cursor(1),
        KeyCode::Up | KeyCode::Char('k') => app.move_code_cursor(-1),
        KeyCode::PageDown => app.move_code_cursor(20),
        KeyCode::PageUp => app.move_code_cursor(-20),
        KeyCode::Enter => app.jump_to_symbol_at_cursor(),
        _ => {}
    }
}

fn handle_insights_key(app: &mut App, key: KeyCode) {
    match key {
        KeyCode::Down | KeyCode::Char('j') => app.move_insights_selection(1),
        KeyCode::Up | KeyCode::Char('k') => app.move_insights_selection(-1),
        KeyCode::Enter => app.navigate_to_insights_selection(),
        _ => {}
    }
}

fn draw(f: &mut Frame, app: &mut App) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1), // header
            Constraint::Min(0),   // main
            Constraint::Length(1), // status
        ])
        .split(f.area());

    // Header: app name + breadcrumb of the navigation history.
    let mut header_spans = vec![
        Span::styled("sloptrail", Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)),
        Span::raw("  "),
    ];
    let breadcrumb = app.breadcrumb();
    if breadcrumb.is_empty() {
        header_spans.push(Span::styled(
            "[/] search  [Tab] cycle  [q] quit",
            Style::default().fg(Color::DarkGray),
        ));
    } else {
        header_spans.push(Span::styled(breadcrumb, Style::default().fg(Color::Green)));
    }
    f.render_widget(Paragraph::new(Line::from(header_spans)), chunks[0]);

    // Main area: the Insights launchpad takes the whole width; otherwise 3 columns.
    if app.active_panel == Panel::Insights {
        draw_insights(f, app, chunks[1]);
    } else {
        let main_chunks = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Percentage(25),
                Constraint::Percentage(35),
                Constraint::Percentage(40),
            ])
            .split(chunks[1]);

        draw_search_panel(f, app, main_chunks[0]);
        draw_graph_panel(f, app, main_chunks[1]);
        draw_code_panel(f, app, main_chunks[2]);
    }

    // Status bar: message + context-sensitive key hints for the active panel.
    let hints = match app.active_panel {
        Panel::Search => "[↑↓] pick  [Enter] open  [Esc] clear",
        Panel::Graph => "[j/k] move  [Enter] follow  [v] list/visual  [o] edit  [Backspace] back",
        Panel::Code => "[j/k] cursor  [Enter] jump  [o] edit  [Tab] panels",
        Panel::Insights => "[j/k] move  [Enter] jump  [o] edit  [Backspace] search",
    };
    let status = Line::from(vec![
        Span::styled(&app.status, Style::default().fg(Color::Gray)),
        Span::raw("   "),
        Span::styled(hints, Style::default().fg(Color::DarkGray)),
        Span::styled("  [?] help", Style::default().fg(Color::DarkGray)),
    ]);
    f.render_widget(Paragraph::new(status), chunks[2]);

    // Preview popup renders on top of everything.
    if app.show_preview {
        draw_preview_popup(f, app, chunks[1]);
    }

    // Help overlay renders above even the preview.
    if app.show_help {
        draw_help_popup(f, chunks[1]);
    }
}

/// A centered modal listing every keybinding, grouped by panel.
fn draw_help_popup(f: &mut Frame, area: Rect) {
    let head = |s: &str| Line::from(Span::styled(
        s.to_string(),
        Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD),
    ));
    let key = |k: &str, desc: &str| {
        Line::from(vec![
            Span::styled(format!("  {:<14}", k), Style::default().fg(Color::Cyan)),
            Span::styled(desc.to_string(), Style::default().fg(Color::Gray)),
        ])
    };

    let lines = vec![
        head("Global"),
        key("Tab / S-Tab", "cycle panels"),
        key("/", "focus search"),
        key("Backspace", "navigate back"),
        key("o", "open in $EDITOR"),
        key("^P", "toggle preview"),
        key("? / F1", "toggle this help"),
        key("q / ^C", "quit"),
        Line::raw(""),
        head("Search"),
        key("type", "filter symbols"),
        key("↑ / ↓", "select"),
        key("Enter", "open in graph"),
        key("Esc", "clear query"),
        Line::raw(""),
        head("Graph"),
        key("j / k", "move selection"),
        key("Enter", "follow relation"),
        key("v", "list / visual view"),
        Line::raw(""),
        head("Code"),
        key("j / k", "move cursor"),
        key("PgUp / PgDn", "page"),
        key("Enter", "jump to symbol"),
    ];

    let height = (lines.len() as u16 + 2).min(area.height);
    let rect = centered_rect(area, 60, height);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Cyan))
        .title(" help — Esc to close ");
    let para = Paragraph::new(lines).block(block);
    f.render_widget(Clear, rect);
    f.render_widget(para, rect);
}

/// A centered rectangle `pct_x`% × up to `max_h` rows within `area`.
fn centered_rect(area: Rect, pct_x: u16, height: u16) -> Rect {
    let w = area.width.saturating_mul(pct_x) / 100;
    let x = area.x + (area.width.saturating_sub(w)) / 2;
    let h = height.min(area.height);
    let y = area.y + (area.height.saturating_sub(h)) / 2;
    Rect { x, y, width: w, height: h }
}

fn draw_preview_popup(f: &mut Frame, app: &App, area: Rect) {
    let sym = match app.focused_symbol() {
        Some(s) => s,
        None => return,
    };

    let mut lines: Vec<Line> = Vec::new();
    match std::fs::read_to_string(&sym.file) {
        Ok(content) => {
            let preview = sloptrail_core::preview::extract_preview(&content, &sym);
            for d in &preview.doc {
                lines.push(Line::from(Span::styled(
                    d.clone(),
                    Style::default().fg(Color::DarkGray).add_modifier(Modifier::ITALIC),
                )));
            }
            for s in &preview.signature {
                lines.push(Line::from(Span::styled(
                    s.clone(),
                    Style::default().fg(Color::White).add_modifier(Modifier::BOLD),
                )));
            }
        }
        Err(_) => lines.push(Line::from(Span::styled(
            format!("(could not read {})", sym.file),
            Style::default().fg(Color::Red),
        ))),
    }
    if lines.is_empty() {
        lines.push(Line::from(Span::raw("(no preview)")));
    }

    let title = format!(" {} {}  {}:{} ", sym.kind, sym.qualified, sym.file, sym.line);
    let height = (lines.len() as u16) + 2; // + borders
    let rect = centered_rect(area, 70, height.min(area.height.saturating_sub(2)).max(3));

    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Yellow))
        .title(title);
    let para = Paragraph::new(lines).block(block).wrap(Wrap { trim: false });

    f.render_widget(Clear, rect);
    f.render_widget(para, rect);
}

fn draw_search_panel(f: &mut Frame, app: &mut App, area: Rect) {
    let border_style = if app.active_panel == Panel::Search {
        Style::default().fg(Color::Cyan)
    } else {
        Style::default().fg(Color::DarkGray)
    };

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(3), Constraint::Min(0)])
        .split(area);

    // Search input
    let input = Paragraph::new(format!("> {}", app.search_input))
        .block(Block::default().borders(Borders::ALL).title("SEARCH").border_style(border_style));
    f.render_widget(input, chunks[0]);

    // Results list
    let items: Vec<ListItem> = app
        .search_results
        .iter()
        .map(|sym| {
            // Basename:line keeps the location readable inside the narrow search column.
            let base = sym.file.rsplit('/').next().unwrap_or(&sym.file);
            ListItem::new(Line::from(vec![
                Span::styled(format!("{:>8} ", sym.kind), Style::default().fg(Color::DarkGray)),
                Span::raw(&sym.qualified),
                Span::styled(format!("  {}:{}", base, sym.line), Style::default().fg(Color::DarkGray)),
            ]))
        })
        .collect();

    let list = List::new(items)
        .block(Block::default().borders(Borders::ALL).border_style(border_style))
        .highlight_style(Style::default().bg(Color::DarkGray).add_modifier(Modifier::BOLD));

    f.render_stateful_widget(list, chunks[1], &mut app.search_list_state);
}

fn draw_graph_panel(f: &mut Frame, app: &mut App, area: Rect) {
    let border_style = if app.active_panel == Panel::Graph {
        Style::default().fg(Color::Cyan)
    } else {
        Style::default().fg(Color::DarkGray)
    };

    let title = match &app.selected_symbol {
        Some(sym) => format!("GRAPH: {}", sym.qualified),
        None => "GRAPH".to_string(),
    };

    if app.graph_visual {
        draw_graph_canvas(f, app, area, border_style, title);
        return;
    }

    let items: Vec<ListItem> = app
        .graph_rows
        .iter()
        .map(|row| match row {
            GraphRow::Header(text) => ListItem::new(Span::styled(
                text.as_str(),
                Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD),
            )),
            GraphRow::Entry { symbol, file, line } => ListItem::new(Line::from(vec![
                Span::styled(format!("  {:>9} ", symbol.kind), Style::default().fg(Color::DarkGray)),
                Span::raw(symbol.qualified.clone()),
                Span::styled(format!("  {}:{}", file, line), Style::default().fg(Color::DarkGray)),
            ])),
        })
        .collect();

    let list = List::new(items)
        .block(Block::default().borders(Borders::ALL).title(title).border_style(border_style))
        .highlight_style(Style::default().bg(Color::DarkGray));

    f.render_stateful_widget(list, area, &mut app.graph_list_state);
}

/// Node label color by symbol kind: types warm, callables cyan, the rest muted.
fn kind_color(kind: SymbolKind) -> Color {
    match kind {
        SymbolKind::Struct | SymbolKind::Class | SymbolKind::Enum | SymbolKind::Interface => Color::Yellow,
        SymbolKind::Trait | SymbolKind::Impl | SymbolKind::TypeAlias => Color::Magenta,
        SymbolKind::Function | SymbolKind::Method => Color::Cyan,
        SymbolKind::Module => Color::Green,
        SymbolKind::Macro => Color::Red,
        SymbolKind::Field | SymbolKind::Constant | SymbolKind::Variable => Color::Gray,
        SymbolKind::Import => Color::DarkGray,
    }
}

/// A distinct color per relationship kind, shared by edges and the legend.
fn edge_color(kind: EdgeKind) -> Color {
    match kind {
        EdgeKind::Calls => Color::Cyan,
        EdgeKind::Imports => Color::Blue,
        EdgeKind::Inherits => Color::Magenta,
        EdgeKind::Implements => Color::Green,
        EdgeKind::TypeRef => Color::Yellow,
        EdgeKind::Contains => Color::DarkGray,
        EdgeKind::References => Color::Gray,
    }
}

/// The visual node-graph: the focused symbol centered, callers to the left and
/// callees to the right, edges drawn as Braille lines colored by relationship.
fn draw_graph_canvas(f: &mut Frame, app: &App, area: Rect, border_style: Style, title: String) {
    use graphview::NodeSpec;

    let neigh = match &app.graph_neigh {
        Some(n) => n,
        None => {
            let hint = Paragraph::new("(no symbol selected — search and press Enter)")
                .style(Style::default().fg(Color::DarkGray))
                .block(Block::default().borders(Borders::ALL).title(title).border_style(border_style));
            f.render_widget(hint, area);
            return;
        }
    };

    // Usable interior in cells (minus the border); Canvas units map ~1:1 to cells.
    let w = area.width.saturating_sub(2).max(1) as f64;
    let h = area.height.saturating_sub(2).max(1) as f64;

    let to_specs = |edges: &[CallEdge]| -> Vec<NodeSpec> {
        edges
            .iter()
            .map(|ce| NodeSpec { label: ce.symbol.name.clone(), kind: ce.symbol.kind, edge: ce.edge.kind })
            .collect()
    };
    let incoming = to_specs(&neigh.incoming);
    let outgoing = to_specs(&neigh.outgoing);

    let layout = graphview::layout(
        &neigh.center.name,
        neigh.center.kind,
        &incoming,
        &outgoing,
        w,
        h,
        Some(app.graph_visual_sel),
    );

    let mut full_title = title;
    if layout.hidden_in > 0 || layout.hidden_out > 0 {
        full_title.push_str(&format!("  (+{} in, +{} out hidden)", layout.hidden_in, layout.hidden_out));
    }

    let canvas = Canvas::default()
        .block(Block::default().borders(Borders::ALL).title(full_title).border_style(border_style))
        .marker(Marker::Braille)
        .x_bounds([0.0, w])
        .y_bounds([0.0, h])
        .paint(move |ctx| {
            // Edges first; labels are always printed on top of the Braille grid.
            for e in &layout.edges {
                let a = &layout.nodes[e.from];
                let b = &layout.nodes[e.to];
                ctx.draw(&CanvasLine::new(a.x, a.y, b.x, b.y, edge_color(e.kind)));
            }
            for n in &layout.nodes {
                let style = if n.selected {
                    Style::default().bg(Color::Cyan).fg(Color::Black).add_modifier(Modifier::BOLD)
                } else if n.column == Column::Center {
                    Style::default().fg(Color::White).add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(kind_color(n.kind))
                };
                let len = n.label.chars().count() as f64;
                // Anchor is the node's connection point; grow the label away from center.
                let px = match n.column {
                    Column::Left => (n.x - len).max(0.0),
                    Column::Right => n.x + 1.0,
                    Column::Center => (n.x - len / 2.0).max(0.0),
                };
                ctx.print(px, n.y, Line::from(Span::styled(n.label.clone(), style)));
            }
        });
    f.render_widget(canvas, area);
}

/// A fixed-width proportional bar: `width` cells, filled with █ and padded with ░.
fn bar_cells(value: u32, max: u32, width: usize) -> String {
    let filled = ((value as f64 / max.max(1) as f64) * width as f64).round() as usize;
    let filled = filled.clamp(if value > 0 { 1 } else { 0 }, width);
    let mut s = "█".repeat(filled);
    s.push_str(&"░".repeat(width - filled));
    s
}

fn draw_insights(f: &mut Frame, app: &mut App, area: Rect) {
    let mut items: Vec<ListItem> = app
        .insights_rows
        .iter()
        .map(|row| match row {
            InsightRow::Header(text) => ListItem::new(Span::styled(
                text.as_str(),
                Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD),
            )),
            InsightRow::Symbol { label, loc, count, max, .. } => ListItem::new(Line::from(vec![
                Span::raw("  "),
                Span::styled(bar_cells(*count, *max, 12), Style::default().fg(Color::Cyan)),
                Span::styled(format!(" {:>4}  ", count), Style::default().fg(Color::DarkGray)),
                Span::raw(label.clone()),
                Span::styled(format!("   {}", loc), Style::default().fg(Color::DarkGray)),
            ])),
            InsightRow::File { path, count, max } => ListItem::new(Line::from(vec![
                Span::raw("  "),
                Span::styled(bar_cells(*count, *max, 12), Style::default().fg(Color::Blue)),
                Span::styled(format!(" {:>4}  ", count), Style::default().fg(Color::DarkGray)),
                Span::raw(path.clone()),
            ])),
        })
        .collect();

    if items.is_empty() {
        items.push(ListItem::new(Span::styled(
            "no data — run 'sloptrail index' first",
            Style::default().fg(Color::DarkGray),
        )));
    }

    let list = List::new(items)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title("INSIGHTS — launchpad  (most referenced · top files)")
                .border_style(Style::default().fg(Color::Cyan)),
        )
        .highlight_style(Style::default().bg(Color::DarkGray).add_modifier(Modifier::BOLD));

    f.render_stateful_widget(list, area, &mut app.insights_list_state);
}

fn highlight_color(kind: HighlightKind) -> Color {
    match kind {
        HighlightKind::Keyword => Color::Magenta,
        HighlightKind::Type => Color::Yellow,
        HighlightKind::Function => Color::Blue,
        HighlightKind::String => Color::Green,
        HighlightKind::Number => Color::Cyan,
        HighlightKind::Comment => Color::DarkGray,
        HighlightKind::Operator => Color::Red,
        HighlightKind::Punctuation => Color::Gray,
        HighlightKind::Variable => Color::White,
        HighlightKind::Constant => Color::Cyan,
        HighlightKind::Attribute => Color::Yellow,
        HighlightKind::Normal => Color::White,
    }
}

fn apply_highlights<'a>(line: &'a str, highlights: &[HighlightSpan], bg: Option<Color>) -> Vec<Span<'a>> {
    let mut spans = Vec::new();
    let line_len = line.len();

    // Sort highlights by start_col
    let mut sorted: Vec<&HighlightSpan> = highlights.iter().collect();
    sorted.sort_by_key(|h| h.start_col);

    let mut pos = 0; // byte position
    for hl in &sorted {
        let start = hl.start_col.min(line_len);
        let end = hl.end_col.min(line_len);
        if start >= end || start < pos {
            continue;
        }
        // Normal text before this highlight
        if pos < start {
            let mut style = Style::default().fg(Color::White);
            if let Some(bg) = bg { style = style.bg(bg); }
            spans.push(Span::styled(&line[pos..start], style));
        }
        // Highlighted text
        let mut style = Style::default().fg(highlight_color(hl.kind));
        if let Some(bg) = bg { style = style.bg(bg); }
        spans.push(Span::styled(&line[start..end], style));
        pos = end;
    }
    // Remaining text
    if pos < line_len {
        let mut style = Style::default().fg(Color::White);
        if let Some(bg) = bg { style = style.bg(bg); }
        spans.push(Span::styled(&line[pos..], style));
    }
    if spans.is_empty() {
        let mut style = Style::default().fg(Color::White);
        if let Some(bg) = bg { style = style.bg(bg); }
        spans.push(Span::styled(line, style));
    }
    spans
}

fn draw_code_panel(f: &mut Frame, app: &mut App, area: Rect) {
    let border_style = if app.active_panel == Panel::Code {
        Style::default().fg(Color::Cyan)
    } else {
        Style::default().fg(Color::DarkGray)
    };

    let title = match &app.selected_symbol {
        Some(sym) => format!("CODE: {}:{}", sym.file, sym.line),
        None => "CODE".to_string(),
    };

    let visible_height = area.height.saturating_sub(2) as usize;
    let scroll = app.code_scroll as usize;

    let lines: Vec<Line> = app
        .code_lines
        .iter()
        .enumerate()
        .skip(scroll)
        .take(visible_height)
        .map(|(i, line)| {
            let line_num = i + 1;
            let is_cursor = app.active_panel == Panel::Code && app.code_cursor as usize == line_num;
            let is_def = app.code_highlight_line.map(|h| h as usize == line_num).unwrap_or(false);
            let bg = if is_cursor {
                Some(Color::Blue)
            } else if is_def {
                Some(Color::DarkGray)
            } else {
                None
            };

            let mut spans = vec![
                Span::styled(format!("{:4} ", line_num), Style::default().fg(Color::DarkGray)),
            ];

            let highlights = app.code_highlights.get(i);
            if let Some(hl_spans) = highlights {
                spans.extend(apply_highlights(line, hl_spans, bg));
            } else {
                let mut style = Style::default();
                if let Some(bg) = bg { style = style.bg(bg); }
                spans.push(Span::styled(line.as_str(), style));
            }

            Line::from(spans)
        })
        .collect();

    let code = Paragraph::new(lines)
        .block(Block::default().borders(Borders::ALL).title(title).border_style(border_style));

    f.render_widget(code, area);
}

#[cfg(test)]
mod render_tests {
    use super::*;
    use ratatui::backend::TestBackend;
    use sloptrail_core::indexer::Indexer;

    /// Index a tiny two-function repo (caller -> helper) into a temp db and open an App.
    /// `tag` keeps each test's temp dir isolated so parallel runs don't collide.
    fn app_over_fixture(tag: &str) -> App {
        let dir = std::env::temp_dir().join(format!("sloptrail-tui-render-{}-{}", std::process::id(), tag));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("a.rs"),
            "pub fn helper() -> u32 { 1 }\npub fn caller() -> u32 { helper() }\n",
        )
        .unwrap();
        let db = dir.join("idx.db").to_string_lossy().to_string();
        Indexer::new(&db).unwrap().index_directory(dir.to_str().unwrap()).unwrap();
        App::new(QueryEngine::open(&db).unwrap())
    }

    fn buffer_text(app: &App) -> String {
        let backend = TestBackend::new(60, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|f| draw_graph_canvas(f, app, f.area(), Style::default(), "GRAPH".to_string()))
            .unwrap();
        terminal.backend().buffer().content().iter().map(|c| c.symbol()).collect()
    }

    #[test]
    fn visual_graph_renders_center_and_neighbor_labels() {
        let mut app = app_over_fixture("labels");
        let helper = app.engine.find("helper", None, 5).unwrap().into_iter().next().unwrap();
        app.select_symbol(helper);
        app.graph_visual = true;

        // helper is the center; caller is its incoming (left-column) neighbor.
        let text = buffer_text(&app);
        assert!(text.contains("helper"), "center label missing; buffer was:\n{text}");
        assert!(text.contains("caller"), "neighbor label missing; buffer was:\n{text}");
    }

    #[test]
    fn help_overlay_renders_without_panicking() {
        let mut app = app_over_fixture("help");
        app.show_help = true;
        let backend = TestBackend::new(80, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| draw(f, &mut app)).unwrap();
        let text: String = terminal.backend().buffer().content().iter().map(|c| c.symbol()).collect();
        assert!(text.contains("help"), "help title missing; buffer was:\n{text}");
        assert!(text.contains("EDITOR"), "editor binding missing; buffer was:\n{text}");
    }

    #[test]
    fn search_results_show_location() {
        let mut app = app_over_fixture("loc");
        app.do_search();
        let backend = TestBackend::new(100, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| draw(f, &mut app)).unwrap();
        let text: String = terminal.backend().buffer().content().iter().map(|c| c.symbol()).collect();
        // a.rs is the fixture file; results should carry a basename:line suffix.
        assert!(text.contains("a.rs:"), "search result location missing; buffer was:\n{text}");
    }

    #[test]
    fn visual_graph_handles_no_selection_without_panicking() {
        let app = app_over_fixture("empty");
        // No symbol selected -> graph_neigh is None; must render the hint, not panic.
        let text = buffer_text(&app);
        assert!(text.contains("no symbol selected"), "expected empty-state hint, got:\n{text}");
    }
}
