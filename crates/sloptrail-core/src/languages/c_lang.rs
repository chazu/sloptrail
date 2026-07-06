use super::LanguageConfig;

pub fn config() -> LanguageConfig {
    LanguageConfig {
        name: "c",
        extensions: &["c", "h"],
        language: tree_sitter_c::LANGUAGE.into(),
        definition_query: DEFINITION_QUERY,
        reference_query: REFERENCE_QUERY,
    }
}

const DEFINITION_QUERY: &str = r#"
; Function definitions
(function_definition
  declarator: (function_declarator
    declarator: (identifier) @name)) @definition

; Function declarations (prototypes)
(declaration
  declarator: (function_declarator
    declarator: (identifier) @name)) @definition

; Struct definitions
(struct_specifier
  name: (type_identifier) @name) @definition

; Enum definitions
(enum_specifier
  name: (type_identifier) @name) @definition

; Type definitions
(type_definition
  declarator: (type_identifier) @name) @definition

; Macro definitions
(preproc_function_def
  name: (identifier) @name) @definition

(preproc_def
  name: (identifier) @name) @definition
"#;

const REFERENCE_QUERY: &str = r#"
; Function calls
(call_expression
  function: (identifier) @call)

; Field access function calls (ptr->func())
(call_expression
  function: (field_expression
    field: (field_identifier) @method_call))

; Type references: named types in fields, params, returns, casts, etc.
; Self-edges (a type's own definition) are dropped during resolution.
(type_identifier) @type_ref
"#;
