use super::LanguageConfig;

pub fn config() -> LanguageConfig {
    LanguageConfig {
        name: "javascript",
        extensions: &["js", "jsx", "mjs", "cjs"],
        language: tree_sitter_javascript::LANGUAGE.into(),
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

; Var function assignments
(variable_declaration
  (variable_declarator
    name: (identifier) @name
    value: (arrow_function) @definition))

; Class declarations
(class_declaration
  name: (identifier) @name) @definition

; Method definitions inside class
(class_declaration
  name: (identifier) @parent_name
  body: (class_body
    (method_definition
      name: (property_identifier) @name) @definition))

; Exported function declarations
(export_statement
  (function_declaration
    name: (identifier) @name) @definition)

; Const/let/var assignments (non-arrow)
(lexical_declaration
  (variable_declarator
    name: (identifier) @name
    value: (_) @definition))

; Var assignments (non-arrow)
(variable_declaration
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

; Class inheritance: `class Dog extends Animal`
(class_declaration
  (class_heritage (identifier) @inherits))

; Imports: named/default imports resolve to their cross-file definitions.
(import_statement
  (import_clause
    (named_imports
      (import_specifier name: (identifier) @import))))
(import_statement
  (import_clause (identifier) @import))
"#;
