use crate::languages::language_for_extension;

/// A syntax highlight category for coloring.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HighlightKind {
    Keyword,
    Type,
    Function,
    String,
    Number,
    Comment,
    Operator,
    Punctuation,
    Variable,
    Constant,
    Attribute,
    Normal,
}

/// A span of highlighted text within a single line.
#[derive(Debug, Clone)]
pub struct HighlightSpan {
    pub start_col: usize,
    pub end_col: usize,
    pub kind: HighlightKind,
}

/// Highlight a source file, returning per-line highlight spans.
/// The returned Vec is indexed by line number (0-based).
pub fn highlight_source(source: &str, extension: &str) -> Vec<Vec<HighlightSpan>> {
    let line_count = source.lines().count().max(1);
    let mut result: Vec<Vec<HighlightSpan>> = vec![Vec::new(); line_count];

    let config = match language_for_extension(extension) {
        Some(c) => c,
        None => return result,
    };

    let mut parser = tree_sitter::Parser::new();
    parser.set_language(&config.language).ok();
    let tree = match parser.parse(source.as_bytes(), None) {
        Some(t) => t,
        None => return result,
    };

    // Walk all leaf nodes and classify them
    let mut cursor = tree.walk();
    walk_leaves(&mut cursor, source.as_bytes(), &mut result);

    result
}

fn walk_leaves(
    cursor: &mut tree_sitter::TreeCursor,
    _source: &[u8],
    result: &mut [Vec<HighlightSpan>],
) {
    loop {
        let node = cursor.node();

        if node.child_count() == 0 {
            // Leaf node — classify it
            let kind = classify_node(node.kind(), node.parent().map(|p| p.kind()));
            if kind != HighlightKind::Normal {
                let start = node.start_position();
                let end = node.end_position();
                // Handle single-line spans (multi-line like block comments get first line only for simplicity)
                if start.row == end.row {
                    if start.row < result.len() {
                        result[start.row].push(HighlightSpan {
                            start_col: start.column,
                            end_col: end.column,
                            kind,
                        });
                    }
                } else {
                    // Multi-line: mark each line
                    for row in start.row..=end.row.min(result.len().saturating_sub(1)) {
                        if row < result.len() {
                            let sc = if row == start.row { start.column } else { 0 };
                            // end_col for middle/last lines: use a large value, will be clamped at render
                            let ec = if row == end.row { end.column } else { usize::MAX };
                            result[row].push(HighlightSpan {
                                start_col: sc,
                                end_col: ec,
                                kind,
                            });
                        }
                    }
                }
            }
        }

        // Depth-first traversal
        if cursor.goto_first_child() {
            continue;
        }
        loop {
            if cursor.goto_next_sibling() {
                break;
            }
            if !cursor.goto_parent() {
                return;
            }
        }
    }
}

fn classify_node(kind: &str, parent_kind: Option<&str>) -> HighlightKind {
    match kind {
        // Comments
        "line_comment" | "block_comment" | "comment" => HighlightKind::Comment,

        // Strings
        "string_literal" | "string_content" | "string" | "raw_string_literal"
        | "char_literal" | "template_string" | "interpreted_string_literal"
        | "string_fragment" | "escape_sequence" => HighlightKind::String,

        // String delimiters
        "\"" | "'" | "`" => HighlightKind::String,

        // Numbers
        "integer_literal" | "float_literal" | "number" | "int_literal"
        | "imaginary_literal" | "rune_literal" => HighlightKind::Number,

        // Keywords
        "fn" | "let" | "mut" | "const" | "static" | "pub" | "use" | "mod"
        | "struct" | "enum" | "trait" | "impl" | "type" | "where" | "for"
        | "loop" | "while" | "if" | "else" | "match" | "return" | "break"
        | "continue" | "async" | "await" | "move" | "ref" | "self" | "super"
        | "crate" | "as" | "in" | "unsafe" | "extern" | "dyn"
        // Python
        | "def" | "class" | "import" | "from" | "with" | "try" | "except"
        | "finally" | "raise" | "yield" | "lambda" | "pass" | "del" | "global"
        | "nonlocal" | "assert" | "and" | "or" | "not" | "is" | "None"
        | "True" | "False"
        // JS/TS
        | "var" | "function" | "new" | "delete" | "typeof" | "instanceof"
        | "void" | "this" | "throw" | "catch" | "switch" | "case" | "default"
        | "export" | "extends" | "implements" | "interface" | "abstract"
        | "readonly" | "private" | "protected" | "public" | "declare"
        | "namespace" | "keyof" | "infer"
        // Go
        | "func" | "package" | "go" | "chan" | "select" | "defer" | "range"
        | "fallthrough" | "goto" | "map"
        // Ruby
        | "do" | "end" | "begin" | "rescue" | "ensure" | "elsif" | "unless"
        | "until" | "when" | "then" | "defined?" | "require" | "include"
        | "attr_reader" | "attr_writer" | "attr_accessor"
        // C/C++
        | "auto" | "register" | "volatile" | "signed" | "unsigned"
        | "sizeof" | "typedef" | "union" | "inline" | "restrict"
        | "virtual" | "override" | "final" | "constexpr" | "noexcept"
        | "template" | "typename" | "using" | "explicit" | "friend"
        | "mutable" | "consteval" | "constinit" | "co_await" | "co_yield"
        | "co_return" | "concept" | "requires"
        // Common
        | "true" | "false" | "null" | "nil" | "nullptr" | "NULL" => HighlightKind::Keyword,

        // Type identifiers
        "type_identifier" | "primitive_type" | "builtin_type" => HighlightKind::Type,

        // Function/method names in call context
        "identifier" | "field_identifier" | "property_identifier" => {
            match parent_kind {
                Some("function_item" | "function_declaration" | "method_declaration"
                    | "function_definition") => HighlightKind::Function,
                Some("call_expression") => HighlightKind::Function,
                Some("type_spec" | "type_alias_declaration" | "interface_declaration"
                    | "struct_item" | "enum_item" | "class_declaration") => HighlightKind::Type,
                _ => HighlightKind::Normal,
            }
        }

        // Operators
        "+" | "-" | "*" | "/" | "%" | "=" | "==" | "!=" | "<" | ">" | "<="
        | ">=" | "&&" | "||" | "!" | "&" | "|" | "^" | "~" | "<<" | ">>"
        | "+=" | "-=" | "*=" | "/=" | "=>" | "->" | "::" | ".." | "..=" => {
            HighlightKind::Operator
        }

        // Punctuation
        "(" | ")" | "[" | "]" | "{" | "}" | ";" | "," | "." | ":" => {
            HighlightKind::Punctuation
        }

        // Attributes / decorators
        "attribute_item" | "decorator" | "#" => HighlightKind::Attribute,

        _ => HighlightKind::Normal,
    }
}
