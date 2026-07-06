//! Pure layout for the visual graph panel: a centered depth-1 neighborhood.
//!
//! The focused symbol sits in the middle; its incoming edges (callers/refs) stack in
//! a left column and its outgoing edges (callees/refs) in a right column. This fixed
//! three-layer layout is all a depth-1 neighborhood needs — no general Sugiyama — and
//! mirrors Sourcetrail's core "one symbol and its immediate relations" view.
//!
//! Coordinates use the Canvas convention: origin at bottom-left, `y` increases upward,
//! one unit ≈ one terminal cell. The layout is deliberately free of any ratatui types
//! so it can be unit-tested without a terminal.

use sloptrail_core::model::{EdgeKind, SymbolKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Column {
    Left,
    Center,
    Right,
}

/// One neighbor to lay out (a caller/callee/ref of the center symbol).
pub struct NodeSpec {
    pub label: String,
    pub kind: SymbolKind,
    pub edge: EdgeKind,
}

/// A placed node. `x`/`y` is the node's *anchor* (its connection point, where edges
/// meet it): the right side for a left node, the left side for a right node, the
/// middle for the center. Labels are printed outward from the anchor.
#[derive(Debug, Clone)]
pub struct LaidNode {
    pub label: String,
    pub kind: SymbolKind,
    pub column: Column,
    pub x: f64,
    pub y: f64,
    pub selected: bool,
}

/// An edge always touches the center node (index 0): `to == 0` means it points at the
/// center (an incoming/caller edge); `from == 0` means it leaves it (outgoing/callee).
#[derive(Debug, Clone)]
pub struct LaidEdge {
    pub from: usize,
    pub to: usize,
    pub kind: EdgeKind,
}

#[derive(Debug, Clone)]
pub struct GraphLayout {
    pub nodes: Vec<LaidNode>,
    pub edges: Vec<LaidEdge>,
    /// Neighbors that didn't fit the vertical space (reported to the user, never silently dropped).
    pub hidden_in: usize,
    pub hidden_out: usize,
}

/// Longest label we render, scaled to the panel width and clamped to sane bounds.
pub fn max_label_chars(width: f64) -> usize {
    ((width * 0.30) as usize).clamp(4, 30)
}

fn truncate(label: &str, max: usize) -> String {
    let n = label.chars().count();
    if n <= max {
        return label.to_string();
    }
    if max <= 1 {
        return "…".to_string();
    }
    let keep: String = label.chars().take(max - 1).collect();
    format!("{keep}…")
}

/// How many rows fit in one column given the height (node centers are spaced ~2 cells).
fn rows_for_height(height: f64) -> usize {
    ((height / 2.0).floor() as usize).max(1)
}

/// Evenly-spaced y for node `i` of `n`, index 0 at the top (high y), all in `(0, height)`.
fn column_y(i: usize, n: usize, height: f64) -> f64 {
    height * (n - i) as f64 / (n as f64 + 1.0)
}

pub fn layout(
    center_label: &str,
    center_kind: SymbolKind,
    incoming: &[NodeSpec],
    outgoing: &[NodeSpec],
    width: f64,
    height: f64,
    selected: Option<usize>,
) -> GraphLayout {
    let max_rows = rows_for_height(height);
    let max_label = max_label_chars(width);

    let shown_in = incoming.len().min(max_rows);
    let shown_out = outgoing.len().min(max_rows);

    let left_x = width * 0.14;
    let center_x = width * 0.5;
    let right_x = width * 0.86;

    let mut nodes: Vec<LaidNode> = Vec::with_capacity(1 + shown_in + shown_out);
    let mut edges: Vec<LaidEdge> = Vec::with_capacity(shown_in + shown_out);

    // Center node is always index 0.
    nodes.push(LaidNode {
        label: truncate(center_label, max_label),
        kind: center_kind,
        column: Column::Center,
        x: center_x,
        y: height / 2.0,
        selected: false,
    });

    for (i, spec) in incoming.iter().take(shown_in).enumerate() {
        let idx = nodes.len();
        nodes.push(LaidNode {
            label: truncate(&spec.label, max_label),
            kind: spec.kind,
            column: Column::Left,
            x: left_x,
            y: column_y(i, shown_in, height),
            selected: selected == Some(i),
        });
        edges.push(LaidEdge { from: idx, to: 0, kind: spec.edge });
    }

    for (k, spec) in outgoing.iter().take(shown_out).enumerate() {
        let entry = incoming.len() + k;
        let idx = nodes.len();
        nodes.push(LaidNode {
            label: truncate(&spec.label, max_label),
            kind: spec.kind,
            column: Column::Right,
            x: right_x,
            y: column_y(k, shown_out, height),
            selected: selected == Some(entry),
        });
        edges.push(LaidEdge { from: 0, to: idx, kind: spec.edge });
    }

    GraphLayout {
        nodes,
        edges,
        hidden_in: incoming.len() - shown_in,
        hidden_out: outgoing.len() - shown_out,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(label: &str) -> NodeSpec {
        NodeSpec { label: label.to_string(), kind: SymbolKind::Function, edge: EdgeKind::Calls }
    }

    fn specs(n: usize) -> Vec<NodeSpec> {
        (0..n).map(|i| spec(&format!("n{i}"))).collect()
    }

    #[test]
    fn center_is_first_and_centered() {
        let l = layout("mid", SymbolKind::Struct, &specs(2), &specs(3), 100.0, 40.0, None);
        assert_eq!(l.nodes[0].column, Column::Center);
        assert!((l.nodes[0].x - 50.0).abs() < 1e-6);
        assert!((l.nodes[0].y - 20.0).abs() < 1e-6);
    }

    #[test]
    fn columns_are_left_and_right_of_center() {
        let l = layout("mid", SymbolKind::Struct, &specs(2), &specs(2), 100.0, 40.0, None);
        let cx = l.nodes[0].x;
        for n in &l.nodes[1..] {
            match n.column {
                Column::Left => assert!(n.x < cx, "left node x={} not < center {}", n.x, cx),
                Column::Right => assert!(n.x > cx, "right node x={} not > center {}", n.x, cx),
                Column::Center => panic!("only one center node expected"),
            }
        }
    }

    #[test]
    fn node_and_edge_counts_match_shown() {
        let l = layout("mid", SymbolKind::Struct, &specs(3), &specs(4), 100.0, 40.0, None);
        assert_eq!(l.nodes.len(), 1 + 3 + 4);
        assert_eq!(l.edges.len(), 3 + 4);
        // Every edge touches the center (index 0): callers point at it, callees leave it.
        assert!(l.edges.iter().all(|e| e.from == 0 || e.to == 0));
        assert_eq!(l.edges.iter().filter(|e| e.to == 0).count(), 3); // 3 incoming
        assert_eq!(l.edges.iter().filter(|e| e.from == 0).count(), 4); // 4 outgoing
    }

    #[test]
    fn all_nodes_within_vertical_bounds() {
        let l = layout("mid", SymbolKind::Struct, &specs(5), &specs(6), 80.0, 30.0, None);
        for n in &l.nodes {
            assert!(n.y > 0.0 && n.y < 30.0, "y={} out of bounds", n.y);
        }
    }

    #[test]
    fn overflow_is_capped_and_reported_not_dropped_silently() {
        // 30-tall panel fits ~15 rows/column; ask for 20 each.
        let l = layout("mid", SymbolKind::Struct, &specs(20), &specs(20), 100.0, 30.0, None);
        let max_rows = rows_for_height(30.0);
        let shown = l.nodes.len() - 1;
        assert_eq!(shown, 2 * max_rows);
        assert_eq!(l.hidden_in, 20 - max_rows);
        assert_eq!(l.hidden_out, 20 - max_rows);
    }

    #[test]
    fn selection_marks_the_right_node() {
        // Flat entry index: incoming 0..2, outgoing 2..5. Select first outgoing (entry 2).
        let l = layout("mid", SymbolKind::Struct, &specs(2), &specs(3), 100.0, 40.0, Some(2));
        let sel: Vec<_> = l.nodes.iter().filter(|n| n.selected).collect();
        assert_eq!(sel.len(), 1);
        // Entry 2 = first outgoing (2 incoming precede it), so it lands in the right column.
        assert_eq!(sel[0].column, Column::Right);
    }

    #[test]
    fn long_labels_are_truncated_with_ellipsis() {
        let long = "a_very_long_symbol_name_that_will_not_fit_in_the_panel";
        let l = layout(long, SymbolKind::Struct, &[], &[], 40.0, 20.0, None);
        let label = &l.nodes[0].label;
        assert!(label.chars().count() <= max_label_chars(40.0));
        assert!(label.ends_with('…'));
    }

    #[test]
    fn isolated_symbol_has_only_center() {
        let l = layout("lonely", SymbolKind::Function, &[], &[], 60.0, 20.0, None);
        assert_eq!(l.nodes.len(), 1);
        assert!(l.edges.is_empty());
    }
}
