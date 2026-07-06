//! Extract a compact "hover" preview for a symbol: its leading doc comment plus
//! its signature line(s). Heuristic and language-agnostic — good enough for a peek.

use crate::model::Symbol;

pub struct Preview {
    /// Doc/comment lines immediately above the definition, in source order.
    pub doc: Vec<String>,
    /// The definition's signature line(s), trimmed at the opening body brace.
    pub signature: Vec<String>,
}

const MAX_DOC_LINES: usize = 8;
const MAX_SIG_LINES: usize = 5;

/// Build a preview for `sym` from the full `source` of its file.
pub fn extract_preview(source: &str, sym: &Symbol) -> Preview {
    let lines: Vec<&str> = source.lines().collect();
    // Symbol lines are 1-based; the definition starts at index `sym.line - 1`.
    let def_idx = (sym.line as usize).saturating_sub(1);

    Preview {
        doc: extract_doc(&lines, def_idx),
        signature: extract_signature(&lines, def_idx),
    }
}

/// Walk upward from the definition collecting contiguous comment/attribute lines.
fn extract_doc(lines: &[&str], def_idx: usize) -> Vec<String> {
    let mut doc = Vec::new();
    let mut i = def_idx;
    while i > 0 {
        i -= 1;
        let trimmed = lines[i].trim();
        if is_doc_line(trimmed) {
            doc.push(lines[i].trim_end().to_string());
            if doc.len() >= MAX_DOC_LINES {
                break;
            }
        } else {
            break;
        }
    }
    doc.reverse();
    doc
}

fn is_doc_line(trimmed: &str) -> bool {
    trimmed.starts_with("///")
        || trimmed.starts_with("//!")
        || trimmed.starts_with("//")
        || trimmed.starts_with('#') // python/ruby comments, rust attributes (#[...])
        || trimmed.starts_with("/*")
        || trimmed.starts_with('*') // continuation of a block comment
        || trimmed.starts_with("*/")
}

/// Take the signature lines starting at the definition, stopping once the body
/// opens (`{`) or the statement ends (`:`/`;`). The opening-brace line is trimmed.
fn extract_signature(lines: &[&str], def_idx: usize) -> Vec<String> {
    let mut sig = Vec::new();
    for offset in 0..MAX_SIG_LINES {
        let idx = def_idx + offset;
        if idx >= lines.len() {
            break;
        }
        let line = lines[idx];
        if let Some(brace) = line.find('{') {
            let head = line[..brace].trim_end();
            if !head.is_empty() {
                sig.push(head.to_string());
            }
            break;
        }
        sig.push(line.trim_end().to_string());
        let trimmed = line.trim_end();
        if trimmed.ends_with(':') || trimmed.ends_with(';') {
            break;
        }
    }
    sig
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::SymbolKind;

    fn sym(line: u32) -> Symbol {
        Symbol {
            id: 1,
            name: "greet".into(),
            qualified: "greet".into(),
            kind: SymbolKind::Function,
            file: "x.rs".into(),
            line,
            col: 0,
            end_line: line,
            end_col: 0,
            language: "rust".into(),
            parent_id: None,
        }
    }

    #[test]
    fn extracts_doc_and_signature() {
        let src = "\
mod x {
    /// Greets the world.
    /// Second line.
    pub fn greet(name: &str) -> String {
        format!(\"hi {name}\")
    }
}
";
        // `pub fn greet` is on line 4 (1-based).
        let p = extract_preview(src, &sym(4));
        assert_eq!(p.doc, vec!["    /// Greets the world.", "    /// Second line."]);
        assert_eq!(p.signature, vec!["    pub fn greet(name: &str) -> String"]);
    }

    #[test]
    fn signature_without_doc_or_brace() {
        // Python-style def ending in ':' and no doc comment above.
        let src = "def bark() -> str:\n    return \"woof\"\n";
        let p = extract_preview(src, &sym(1));
        assert!(p.doc.is_empty());
        assert_eq!(p.signature, vec!["def bark() -> str:"]);
    }
}
