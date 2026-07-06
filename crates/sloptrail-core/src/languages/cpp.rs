use super::LanguageConfig;

pub fn config() -> LanguageConfig {
    LanguageConfig {
        name: "cpp",
        extensions: &["cpp", "cc", "cxx", "hpp", "hh", "hxx"],
        language: tree_sitter_cpp::LANGUAGE.into(),
        definition_query: DEFINITION_QUERY,
        reference_query: REFERENCE_QUERY,
    }
}

const DEFINITION_QUERY: &str = r#"
; Function definitions
(function_definition
  declarator: (function_declarator
    declarator: (identifier) @name)) @definition

; Method definitions (qualified name)
(function_definition
  declarator: (function_declarator
    declarator: (qualified_identifier
      scope: (namespace_identifier) @parent_name
      name: (identifier) @name))) @definition

; Class definitions
(class_specifier
  name: (type_identifier) @name) @definition

; Struct definitions
(struct_specifier
  name: (type_identifier) @name) @definition

; Enum definitions
(enum_specifier
  name: (type_identifier) @name) @definition

; Namespace definitions
(namespace_definition
  name: (namespace_identifier) @name) @definition

; Template function/class
(template_declaration
  (function_definition
    declarator: (function_declarator
      declarator: (identifier) @name)) @definition)

(template_declaration
  (class_specifier
    name: (type_identifier) @name) @definition)

; Type aliases
(type_definition
  declarator: (type_identifier) @name) @definition

; Using declarations
(alias_declaration
  name: (type_identifier) @name) @definition
"#;

const REFERENCE_QUERY: &str = r#"
; Function calls
(call_expression
  function: (identifier) @call)

; Method calls (obj.method() or obj->method())
(call_expression
  function: (field_expression
    field: (field_identifier) @method_call))

; Qualified calls (ns::func())
(call_expression
  function: (qualified_identifier) @call)

; New expressions
(new_expression
  type: (type_identifier) @call)

; Base classes: `class Dog : public Base` — the base being inherited
(base_class_clause
  (type_identifier) @inherits)

; Type references: named types in fields, params, returns, generics, etc.
; Self-edges (a type's own definition) are dropped during resolution.
(type_identifier) @type_ref
"#;
