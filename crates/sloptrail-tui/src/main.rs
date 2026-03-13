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
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, ListState, Paragraph},
    Frame, Terminal,
};

use sloptrail_core::highlight::{self, HighlightKind, HighlightSpan};
use sloptrail_core::model::*;
use sloptrail_core::query::QueryEngine;

const DEFAULT_DB: &str = ".sloptrail.db";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Panel {
    Search,
    Graph,
    Code,
}

impl Panel {
    fn next(self) -> Self {
        match self {
            Panel::Search => Panel::Graph,
            Panel::Graph => Panel::Code,
            Panel::Code => Panel::Search,
        }
    }
}

struct App {
    engine: QueryEngine,
    active_panel: Panel,
    search_input: String,
    search_results: Vec<Symbol>,
    search_list_state: ListState,
    selected_symbol: Option<Symbol>,
    callers: Vec<(Symbol, Edge)>,
    callees: Vec<(Symbol, Edge)>,
    graph_list_state: ListState,
    code_lines: Vec<String>,
    code_highlights: Vec<Vec<HighlightSpan>>,
    code_scroll: u16,
    code_highlight_line: Option<u32>,
    status: String,
    should_quit: bool,
    history: Vec<Symbol>,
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
            callers: Vec::new(),
            callees: Vec::new(),
            graph_list_state: ListState::default(),
            code_lines: Vec::new(),
            code_highlights: Vec::new(),
            code_scroll: 0,
            code_highlight_line: None,
            status: String::from("ready"),
            should_quit: false,
            history: Vec::new(),
        }
    }

    fn do_search(&mut self) {
        if self.search_input.is_empty() {
            self.search_results.clear();
            return;
        }
        match self.engine.find(&self.search_input, None, 50) {
            Ok(results) => {
                self.search_results = results;
                self.search_list_state.select(if self.search_results.is_empty() { None } else { Some(0) });
                self.status = format!("{} results", self.search_results.len());
            }
            Err(e) => {
                self.status = format!("search error: {}", e);
            }
        }
    }

    fn select_symbol(&mut self, sym: Symbol) {
        // Load callers/callees
        let query = &sym.qualified;
        self.callers = self.engine.callers(query).unwrap_or_default();
        self.callees = self.engine.callees(query).unwrap_or_default();
        self.graph_list_state.select(if self.callers.is_empty() && self.callees.is_empty() {
            None
        } else {
            Some(0)
        });

        // Load source file
        self.load_file(&sym.file, sym.line);

        self.status = format!(
            "callers: {} | callees: {} | {}:{}",
            self.callers.len(),
            self.callees.len(),
            sym.file,
            sym.line
        );
        self.selected_symbol = Some(sym);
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
        self.code_scroll = highlight_line.saturating_sub(5) as u16;
    }

    fn graph_items(&self) -> Vec<(String, bool)> {
        let mut items = Vec::new();
        if !self.callers.is_empty() {
            items.push(("[callers]".to_string(), false));
            for (sym, edge) in &self.callers {
                items.push((format!("  {} {}:{}", sym.qualified, edge.file, edge.line), true));
            }
        }
        if !self.callees.is_empty() {
            items.push(("[callees]".to_string(), false));
            for (sym, edge) in &self.callees {
                items.push((format!("  {} {}:{}", sym.qualified, edge.file, edge.line), true));
            }
        }
        items
    }

    fn navigate_to_graph_selection(&mut self) {
        let items = self.graph_items();
        if let Some(selected) = self.graph_list_state.selected() {
            if selected < items.len() && items[selected].1 {
                // Count which caller/callee this corresponds to
                let mut caller_idx = 0;
                let mut callee_idx = 0;
                let mut in_callees = false;
                for (i, (text, selectable)) in items.iter().enumerate() {
                    if text == "[callees]" {
                        in_callees = true;
                        continue;
                    }
                    if !selectable {
                        continue;
                    }
                    if i == selected {
                        let sym = if in_callees {
                            &self.callees[callee_idx].0
                        } else {
                            &self.callers[caller_idx].0
                        };
                        if let Some(current) = &self.selected_symbol {
                            self.history.push(current.clone());
                        }
                        let sym = sym.clone();
                        self.select_symbol(sym);
                        return;
                    }
                    if in_callees {
                        callee_idx += 1;
                    } else {
                        caller_idx += 1;
                    }
                }
            }
        }
    }

    fn go_back(&mut self) {
        if let Some(sym) = self.history.pop() {
            self.select_symbol(sym);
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

            match key.code {
                KeyCode::Tab => {
                    app.active_panel = app.active_panel.next();
                }
                KeyCode::Char('/') if app.active_panel != Panel::Search => {
                    app.active_panel = Panel::Search;
                }
                KeyCode::Backspace if app.active_panel != Panel::Search => {
                    app.go_back();
                }
                _ => match app.active_panel {
                    Panel::Search => handle_search_key(&mut app, key.code),
                    Panel::Graph => handle_graph_key(&mut app, key.code),
                    Panel::Code => handle_code_key(&mut app, key.code),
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
            app.search_results.clear();
        }
        _ => {}
    }
}

fn handle_graph_key(app: &mut App, key: KeyCode) {
    let items = app.graph_items();
    let len = items.len();
    match key {
        KeyCode::Down | KeyCode::Char('j') => {
            if len > 0 {
                let i = app.graph_list_state.selected().map(|i| (i + 1) % len).unwrap_or(0);
                app.graph_list_state.select(Some(i));
            }
        }
        KeyCode::Up | KeyCode::Char('k') => {
            if len > 0 {
                let i = app
                    .graph_list_state
                    .selected()
                    .map(|i| if i == 0 { len - 1 } else { i - 1 })
                    .unwrap_or(0);
                app.graph_list_state.select(Some(i));
            }
        }
        KeyCode::Enter => {
            app.navigate_to_graph_selection();
        }
        _ => {}
    }
}

fn handle_code_key(app: &mut App, key: KeyCode) {
    match key {
        KeyCode::Down | KeyCode::Char('j') => {
            if (app.code_scroll as usize) < app.code_lines.len().saturating_sub(1) {
                app.code_scroll += 1;
            }
        }
        KeyCode::Up | KeyCode::Char('k') => {
            app.code_scroll = app.code_scroll.saturating_sub(1);
        }
        KeyCode::PageDown => {
            app.code_scroll = app.code_scroll.saturating_add(20);
        }
        KeyCode::PageUp => {
            app.code_scroll = app.code_scroll.saturating_sub(20);
        }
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

    // Header
    let header = Line::from(vec![
        Span::styled("sloptrail", Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)),
        Span::raw("  [/] search  [Tab] cycle  [q] quit  [Backspace] back"),
    ]);
    f.render_widget(Paragraph::new(header), chunks[0]);

    // Main panels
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

    // Status bar
    let status = Line::from(Span::styled(&app.status, Style::default().fg(Color::DarkGray)));
    f.render_widget(Paragraph::new(status), chunks[2]);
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
            ListItem::new(Line::from(vec![
                Span::styled(format!("{:>8} ", sym.kind), Style::default().fg(Color::DarkGray)),
                Span::raw(&sym.qualified),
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

    let graph_items = app.graph_items();
    let items: Vec<ListItem> = graph_items
        .iter()
        .map(|(text, selectable)| {
            if *selectable {
                ListItem::new(Span::raw(text.as_str()))
            } else {
                ListItem::new(Span::styled(text.as_str(), Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)))
            }
        })
        .collect();

    let list = List::new(items)
        .block(Block::default().borders(Borders::ALL).title(title).border_style(border_style))
        .highlight_style(Style::default().bg(Color::DarkGray));

    f.render_stateful_widget(list, area, &mut app.graph_list_state);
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
            let is_highlighted = app.code_highlight_line.map(|h| h as usize == line_num).unwrap_or(false);
            let bg = if is_highlighted { Some(Color::DarkGray) } else { None };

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
