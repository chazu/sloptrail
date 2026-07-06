pub mod rust_lang;
pub mod python;
pub mod typescript;
pub mod javascript;
pub mod go_lang;
pub mod ruby;
pub mod c_lang;
pub mod cpp;
pub mod zig;

use streaming_iterator::StreamingIterator;

use crate::model::{EdgeKind, ExtractedSymbol, Reference, SymbolKind};

/// Configuration for a supported language.
pub struct LanguageConfig {
    pub name: &'static str,
    pub extensions: &'static [&'static str],
    pub language: tree_sitter::Language,
    pub definition_query: &'static str,
    pub reference_query: &'static str,
}

/// Result of extracting symbols and references from a file.
pub struct ExtractionResult {
    pub symbols: Vec<ExtractedSymbol>,
    pub references: Vec<Reference>,
}

/// Specificity of a symbol kind, used to resolve (line, name) collisions between
/// overlapping definition patterns: the more-specific kind wins. Methods outrank
/// plain functions; type/callable definitions outrank const/var/field/import.
fn kind_rank(kind: SymbolKind) -> u8 {
    match kind {
        SymbolKind::Method => 7,
        SymbolKind::Struct
        | SymbolKind::Enum
        | SymbolKind::Trait
        | SymbolKind::Class
        | SymbolKind::Interface
        | SymbolKind::Impl
        | SymbolKind::TypeAlias
        | SymbolKind::Macro
        | SymbolKind::Module => 6,
        SymbolKind::Function => 5,
        SymbolKind::Field => 4,
        SymbolKind::Constant => 3,
        SymbolKind::Variable => 2,
        SymbolKind::Import => 1,
    }
}

impl LanguageConfig {
    /// Extract symbols and references from parsed source.
    pub fn extract(&self, source: &[u8], file: &str) -> ExtractionResult {
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&self.language).expect("failed to set language");
        let tree = match parser.parse(source, None) {
            Some(t) => t,
            None => return ExtractionResult { symbols: vec![], references: vec![] },
        };

        let symbols = self.extract_symbols(source, &tree, file);
        let references = self.extract_references(source, &tree, file);

        ExtractionResult { symbols, references }
    }

    fn extract_symbols(&self, source: &[u8], tree: &tree_sitter::Tree, file: &str) -> Vec<ExtractedSymbol> {
        let query = match tree_sitter::Query::new(&self.language, self.definition_query) {
            Ok(q) => q,
            Err(e) => {
                eprintln!("warning: failed to compile definition query for {}: {}", self.name, e);
                return vec![];
            }
        };

        let mut cursor = tree_sitter::QueryCursor::new();
        let mut matches = cursor.matches(&query, tree.root_node(), source);

        let name_idx = query.capture_index_for_name("name");
        let kind_idx = query.capture_index_for_name("kind");
        let def_idx = query.capture_index_for_name("definition");
        let parent_idx = query.capture_index_for_name("parent_name");

        let mut symbols: Vec<ExtractedSymbol> = Vec::new();
        // Deduplicate symbols matched by overlapping patterns at the same (line, name)
        // — e.g. a Rust impl method also matching the standalone-fn pattern, or a Zig
        // `const Foo = struct {}` matching both the struct and const patterns. Map the
        // key to the symbol's index so a more-specific kind can replace a generic one
        // regardless of tree-sitter's match order (which is by start byte, not pattern).
        let mut seen: std::collections::HashMap<(u32, String), usize> = std::collections::HashMap::new();

        // Collect match data before processing to avoid borrow issues
        let mut match_data: Vec<(Option<tree_sitter::Node>, Option<tree_sitter::Node>, Option<tree_sitter::Node>, Option<tree_sitter::Node>, usize)> = Vec::new();
        loop {
            matches.advance();
            let m = match matches.get() {
                Some(m) => m,
                None => break,
            };
            let name_node = name_idx.and_then(|i| m.captures.iter().find(|c| c.index == i).map(|c| c.node));
            let kind_node = kind_idx.and_then(|i| m.captures.iter().find(|c| c.index == i).map(|c| c.node));
            let def_node = def_idx.and_then(|i| m.captures.iter().find(|c| c.index == i).map(|c| c.node));
            let parent_node = parent_idx.and_then(|i| m.captures.iter().find(|c| c.index == i).map(|c| c.node));
            match_data.push((name_node, kind_node, def_node, parent_node, m.pattern_index));
        }

        for (name_node, kind_node, def_node, parent_node, pattern_index) in match_data {
            let name = match name_node {
                Some(n) => n.utf8_text(source).unwrap_or("").to_string(),
                None => continue,
            };

            if name.is_empty() {
                continue;
            }

            let kind_str = kind_node
                .map(|n| n.utf8_text(source).unwrap_or(""))
                .unwrap_or("");

            let kind = self.classify_kind(kind_str, &name, pattern_index);
            let span_node = def_node.or(name_node).unwrap();

            let parent_name = parent_node.and_then(|n| {
                let text = n.utf8_text(source).unwrap_or("").to_string();
                if text.is_empty() { None } else { Some(text) }
            });

            let qualified = match &parent_name {
                Some(p) => format!("{}::{}", p, name),
                None => name.clone(),
            };

            let line = span_node.start_position().row as u32 + 1;

            let sym = ExtractedSymbol {
                name: name.clone(),
                qualified,
                kind,
                file: file.to_string(),
                line,
                col: span_node.start_position().column as u32,
                end_line: span_node.end_position().row as u32 + 1,
                end_col: span_node.end_position().column as u32,
                language: self.name.to_string(),
                parent_name,
            };

            // On a (line, name) collision, keep the more-specific kind (higher rank);
            // ties keep the first seen.
            match seen.get(&(line, name.clone())) {
                Some(&idx) => {
                    if kind_rank(sym.kind) > kind_rank(symbols[idx].kind) {
                        symbols[idx] = sym;
                    }
                }
                None => {
                    seen.insert((line, name), symbols.len());
                    symbols.push(sym);
                }
            }
        }

        symbols
    }

    fn extract_references(&self, source: &[u8], tree: &tree_sitter::Tree, file: &str) -> Vec<Reference> {
        let query = match tree_sitter::Query::new(&self.language, self.reference_query) {
            Ok(q) => q,
            Err(e) => {
                eprintln!("warning: failed to compile reference query for {}: {}", self.name, e);
                return vec![];
            }
        };

        let mut cursor = tree_sitter::QueryCursor::new();
        let mut matches = cursor.matches(&query, tree.root_node(), source);

        // Adding an edge kind is a query-only change: name a capture after the
        // relationship (e.g. @implements) and it maps to the matching EdgeKind here.
        let capture_names = query.capture_names();

        // Collect node data first to avoid borrow issues
        struct RefData { name_range: std::ops::Range<usize>, row: u32, col: u32, kind: EdgeKind, is_method_call: bool }
        let mut ref_data = Vec::new();
        loop {
            matches.advance();
            let m = match matches.get() {
                Some(m) => m,
                None => break,
            };
            for cap in m.captures.iter() {
                let cap_name = capture_names.get(cap.index as usize).copied().unwrap_or("");
                let (kind, is_method_call) = match cap_name {
                    "call" => (EdgeKind::Calls, false),
                    "method_call" => (EdgeKind::Calls, true),
                    "ref" => (EdgeKind::References, false),
                    "type_ref" => (EdgeKind::TypeRef, false),
                    "inherits" => (EdgeKind::Inherits, false),
                    "implements" => (EdgeKind::Implements, false),
                    "import" => (EdgeKind::Imports, false),
                    _ => continue,
                };
                ref_data.push(RefData {
                    name_range: cap.node.byte_range(),
                    row: cap.node.start_position().row as u32 + 1,
                    col: cap.node.start_position().column as u32,
                    kind,
                    is_method_call,
                });
            }
        }

        let mut references = Vec::new();
        for rd in ref_data {
            let name = std::str::from_utf8(&source[rd.name_range]).unwrap_or("").to_string();
            if !name.is_empty() {
                references.push(Reference {
                    name,
                    kind: rd.kind,
                    file: file.to_string(),
                    line: rd.row,
                    col: rd.col,
                    is_method_call: rd.is_method_call,
                });
            }
        }

        references
    }

    fn classify_kind(&self, kind_str: &str, _name: &str, pattern_index: usize) -> SymbolKind {
        // Try to match from the kind string captured or pattern index
        match kind_str {
            "fn" | "def" | "async" => SymbolKind::Function,
            "struct" => SymbolKind::Struct,
            "class" => SymbolKind::Class,
            "enum" => SymbolKind::Enum,
            "trait" => SymbolKind::Trait,
            "mod" | "module" => SymbolKind::Module,
            "impl" => SymbolKind::Impl,
            "const" | "static" => SymbolKind::Constant,
            "type" => SymbolKind::TypeAlias,
            "macro_rules!" => SymbolKind::Macro,
            "use" | "import" => SymbolKind::Import,
            _ => {
                // Fall back to pattern index for language-specific mapping
                match self.name {
                    "rust" => self.rust_pattern_kind(pattern_index),
                    "python" => self.python_pattern_kind(pattern_index),
                    "typescript" | "tsx" => self.typescript_pattern_kind(pattern_index),
                    "javascript" => self.javascript_pattern_kind(pattern_index),
                    "go" => self.go_pattern_kind(pattern_index),
                    "ruby" => self.ruby_pattern_kind(pattern_index),
                    "c" => self.c_pattern_kind(pattern_index),
                    "cpp" => self.cpp_pattern_kind(pattern_index),
                    "zig" => self.zig_pattern_kind(pattern_index),
                    _ => SymbolKind::Function,
                }
            }
        }
    }

    fn rust_pattern_kind(&self, pattern_index: usize) -> SymbolKind {
        match pattern_index {
            0 => SymbolKind::Method,     // impl method
            1 => SymbolKind::Function,   // standalone fn
            2 => SymbolKind::Struct,     // struct
            3 => SymbolKind::Enum,       // enum
            4 => SymbolKind::Trait,      // trait
            5 => SymbolKind::Impl,       // impl block
            6 => SymbolKind::Module,     // mod
            7 => SymbolKind::TypeAlias,  // type alias
            8 => SymbolKind::Constant,   // const
            9 => SymbolKind::Constant,   // static
            10 => SymbolKind::Macro,     // macro
            _ => SymbolKind::Function,
        }
    }

    fn python_pattern_kind(&self, pattern_index: usize) -> SymbolKind {
        match pattern_index {
            0 => SymbolKind::Function,   // def
            1 => SymbolKind::Function,   // async def
            2 => SymbolKind::Class,      // class
            3 => SymbolKind::Method,     // method
            4 => SymbolKind::Variable,   // assignment
            _ => SymbolKind::Function,
        }
    }

    fn typescript_pattern_kind(&self, pattern_index: usize) -> SymbolKind {
        match pattern_index {
            0 => SymbolKind::Function,    // function declaration
            1 => SymbolKind::Function,    // arrow function assignment
            2 => SymbolKind::Class,       // class
            3 => SymbolKind::Method,      // class method
            4 => SymbolKind::Interface,   // interface
            5 => SymbolKind::TypeAlias,   // type alias
            6 => SymbolKind::Enum,        // enum
            7 => SymbolKind::Function,    // exported function
            8 => SymbolKind::Module,      // module/namespace
            9 => SymbolKind::Variable,    // const/let/var assignment
            _ => SymbolKind::Function,
        }
    }

    fn javascript_pattern_kind(&self, pattern_index: usize) -> SymbolKind {
        match pattern_index {
            0 => SymbolKind::Function,    // function declaration
            1 => SymbolKind::Function,    // arrow function (let/const)
            2 => SymbolKind::Function,    // arrow function (var)
            3 => SymbolKind::Class,       // class
            4 => SymbolKind::Method,      // class method
            5 => SymbolKind::Function,    // exported function
            6 => SymbolKind::Variable,    // let/const assignment
            7 => SymbolKind::Variable,    // var assignment
            _ => SymbolKind::Function,
        }
    }

    fn go_pattern_kind(&self, pattern_index: usize) -> SymbolKind {
        match pattern_index {
            0 => SymbolKind::Function,    // func
            1 => SymbolKind::Method,      // method (func with receiver)
            2 => SymbolKind::Struct,      // type declaration (struct/interface/etc)
            3 => SymbolKind::Constant,    // const
            4 => SymbolKind::Variable,    // var
            5 => SymbolKind::Module,      // package
            _ => SymbolKind::Function,
        }
    }

    fn ruby_pattern_kind(&self, pattern_index: usize) -> SymbolKind {
        match pattern_index {
            0 => SymbolKind::Method,      // method
            1 => SymbolKind::Method,      // singleton method
            2 => SymbolKind::Class,       // class
            3 => SymbolKind::Module,      // module
            4 => SymbolKind::Constant,    // constant assignment
            5 => SymbolKind::Method,      // class method (nested)
            _ => SymbolKind::Function,
        }
    }

    fn c_pattern_kind(&self, pattern_index: usize) -> SymbolKind {
        match pattern_index {
            0 => SymbolKind::Function,    // function definition
            1 => SymbolKind::Function,    // function declaration
            2 => SymbolKind::Struct,      // struct
            3 => SymbolKind::Enum,        // enum
            4 => SymbolKind::TypeAlias,   // typedef
            5 => SymbolKind::Macro,       // preproc function def
            6 => SymbolKind::Macro,       // preproc def
            _ => SymbolKind::Function,
        }
    }

    fn zig_pattern_kind(&self, pattern_index: usize) -> SymbolKind {
        match pattern_index {
            0 => SymbolKind::Method,     // method in a container type
            1 => SymbolKind::Function,   // standalone function
            2 => SymbolKind::Struct,     // struct
            3 => SymbolKind::Enum,       // enum
            4 => SymbolKind::Struct,     // union (no dedicated Union kind)
            5 => SymbolKind::Enum,       // error set
            6 => SymbolKind::Struct,     // opaque
            7 => SymbolKind::Constant,   // const
            8 => SymbolKind::Variable,   // var
            9 => SymbolKind::Function,   // test
            _ => SymbolKind::Function,
        }
    }

    fn cpp_pattern_kind(&self, pattern_index: usize) -> SymbolKind {
        match pattern_index {
            0 => SymbolKind::Function,    // function definition
            1 => SymbolKind::Method,      // method definition (qualified)
            2 => SymbolKind::Class,       // class
            3 => SymbolKind::Struct,      // struct
            4 => SymbolKind::Enum,        // enum
            5 => SymbolKind::Module,      // namespace
            6 => SymbolKind::Function,    // template function
            7 => SymbolKind::Class,       // template class
            8 => SymbolKind::TypeAlias,   // typedef
            9 => SymbolKind::TypeAlias,   // using alias
            _ => SymbolKind::Function,
        }
    }
}

/// Get the language config for a file extension.
pub fn language_for_extension(ext: &str) -> Option<LanguageConfig> {
    match ext {
        "rs" => Some(rust_lang::config()),
        "py" => Some(python::config()),
        "ts" => Some(typescript::config_typescript()),
        "tsx" => Some(typescript::config_tsx()),
        "js" | "jsx" | "mjs" | "cjs" => Some(javascript::config()),
        "go" => Some(go_lang::config()),
        "rb" => Some(ruby::config()),
        "c" | "h" => Some(c_lang::config()),
        "cpp" | "cc" | "cxx" | "hpp" | "hh" | "hxx" => Some(cpp::config()),
        "zig" => Some(zig::config()),
        _ => None,
    }
}
