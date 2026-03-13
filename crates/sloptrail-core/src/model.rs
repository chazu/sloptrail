use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SymbolKind {
    Function,
    Method,
    Struct,
    Class,
    Enum,
    Interface,
    Trait,
    Module,
    Variable,
    Constant,
    Field,
    TypeAlias,
    Macro,
    Import,
    Impl,
}

impl SymbolKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Function => "function",
            Self::Method => "method",
            Self::Struct => "struct",
            Self::Class => "class",
            Self::Enum => "enum",
            Self::Interface => "interface",
            Self::Trait => "trait",
            Self::Module => "module",
            Self::Variable => "variable",
            Self::Constant => "constant",
            Self::Field => "field",
            Self::TypeAlias => "type_alias",
            Self::Macro => "macro",
            Self::Import => "import",
            Self::Impl => "impl",
        }
    }

    pub fn from_str(s: &str) -> Option<Self> {
        match s {
            "function" => Some(Self::Function),
            "method" => Some(Self::Method),
            "struct" => Some(Self::Struct),
            "class" => Some(Self::Class),
            "enum" => Some(Self::Enum),
            "interface" => Some(Self::Interface),
            "trait" => Some(Self::Trait),
            "module" => Some(Self::Module),
            "variable" => Some(Self::Variable),
            "constant" => Some(Self::Constant),
            "field" => Some(Self::Field),
            "type_alias" => Some(Self::TypeAlias),
            "macro" => Some(Self::Macro),
            "import" => Some(Self::Import),
            "impl" => Some(Self::Impl),
            _ => None,
        }
    }
}

impl std::fmt::Display for SymbolKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum EdgeKind {
    Calls,
    References,
    Imports,
    Contains,
    TypeRef,
    Inherits,
    Implements,
}

impl EdgeKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Calls => "calls",
            Self::References => "references",
            Self::Imports => "imports",
            Self::Contains => "contains",
            Self::TypeRef => "type_ref",
            Self::Inherits => "inherits",
            Self::Implements => "implements",
        }
    }

    pub fn from_str(s: &str) -> Option<Self> {
        match s {
            "calls" => Some(Self::Calls),
            "references" => Some(Self::References),
            "imports" => Some(Self::Imports),
            "contains" => Some(Self::Contains),
            "type_ref" => Some(Self::TypeRef),
            "inherits" => Some(Self::Inherits),
            "implements" => Some(Self::Implements),
            _ => None,
        }
    }
}

impl std::fmt::Display for EdgeKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Symbol {
    pub id: i64,
    pub name: String,
    pub qualified: String,
    pub kind: SymbolKind,
    pub file: String,
    pub line: u32,
    pub col: u32,
    pub end_line: u32,
    pub end_col: u32,
    pub language: String,
    pub parent_id: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Edge {
    pub id: i64,
    pub source_id: i64,
    pub target_id: i64,
    pub kind: EdgeKind,
    pub file: String,
    pub line: u32,
}

/// A reference found during parsing, before resolution to a symbol ID.
#[derive(Debug, Clone)]
pub struct Reference {
    pub name: String,
    pub kind: EdgeKind,
    pub file: String,
    pub line: u32,
    pub col: u32,
    /// If true, this is a method call (obj.method()) rather than a bare function call.
    /// Method calls should only resolve to method symbols, not standalone functions.
    pub is_method_call: bool,
}

/// A resolved caller/callee with symbol info.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CallEdge {
    pub symbol: Symbol,
    pub edge: Edge,
}

/// Neighborhood of a symbol in the call graph.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GraphNeighborhood {
    pub center: Symbol,
    pub callers: Vec<CallEdge>,
    pub callees: Vec<CallEdge>,
}

/// A symbol extracted during indexing, before DB insertion.
#[derive(Debug, Clone)]
pub struct ExtractedSymbol {
    pub name: String,
    pub qualified: String,
    pub kind: SymbolKind,
    pub file: String,
    pub line: u32,
    pub col: u32,
    pub end_line: u32,
    pub end_col: u32,
    pub language: String,
    pub parent_name: Option<String>,
}
