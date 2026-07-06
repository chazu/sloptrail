use super::LanguageConfig;

pub fn config_typescript() -> LanguageConfig {
    LanguageConfig {
        name: "typescript",
        extensions: &["ts"],
        language: tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        definition_query: DEFINITION_QUERY,
        reference_query: REFERENCE_QUERY,
    }
}

pub fn config_tsx() -> LanguageConfig {
    LanguageConfig {
        name: "tsx",
        extensions: &["tsx"],
        language: tree_sitter_typescript::LANGUAGE_TSX.into(),
        definition_query: DEFINITION_QUERY,
        reference_query: REFERENCE_QUERY,
    }
}

const DEFINITION_QUERY: &str = r#"
; Functions
(function_declaration
  name: (identifier) @name) @definition

; Arrow functions assigned to const/let/var
(lexical_declaration
  (variable_declarator
    name: (identifier) @name
    value: (arrow_function) @definition))

; Class declarations
(class_declaration
  name: (type_identifier) @name) @definition

; Method definitions inside class
(class_declaration
  name: (type_identifier) @parent_name
  body: (class_body
    (method_definition
      name: (property_identifier) @name) @definition))

; Interface declarations
(interface_declaration
  name: (type_identifier) @name) @definition

; Type alias declarations
(type_alias_declaration
  name: (type_identifier) @name) @definition

; Enum declarations
(enum_declaration
  name: (identifier) @name) @definition

; Exported function declarations
(export_statement
  (function_declaration
    name: (identifier) @name) @definition)

; Module/namespace declarations
(module
  name: (identifier) @name) @definition

; Const/let/var assignments (non-arrow)
(lexical_declaration
  (variable_declarator
    name: (identifier) @name
    value: (_) @definition))

; Imports — `import { Name } from '...'` (@kind "import" classifies as Import).
(import_statement
  "import" @kind
  (import_clause
    (named_imports
      (import_specifier name: (identifier) @name)))) @definition
; Default import `import Name from '...'`
(import_statement
  "import" @kind
  (import_clause (identifier) @name)) @definition
"#;

const REFERENCE_QUERY: &str = r#"
; Function calls
(call_expression
  function: (identifier) @call)

; Method calls (obj.method())
(call_expression
  function: (member_expression
    property: (property_identifier) @method_call))

; New expressions
(new_expression
  constructor: (identifier) @call)

; Tagged template expressions
(call_expression
  function: (member_expression
    object: (identifier) @ref))

; Class inheritance: `class X extends Y`
(class_heritage
  (extends_clause
    value: (identifier) @inherits))

; Class implements: `class X implements Z`
(class_heritage
  (implements_clause
    (type_identifier) @implements))

; Type references: named types in annotations, generics, extends, etc.
; Self-edges (a type's own declaration) are dropped during resolution.
(type_identifier) @type_ref

; Imports: named/default imports resolve to their cross-file definitions.
(import_statement
  (import_clause
    (named_imports
      (import_specifier name: (identifier) @import))))
(import_statement
  (import_clause (identifier) @import))
"#;
