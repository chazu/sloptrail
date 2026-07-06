use super::LanguageConfig;

pub fn config() -> LanguageConfig {
    LanguageConfig {
        name: "go",
        extensions: &["go"],
        language: tree_sitter_go::LANGUAGE.into(),
        definition_query: DEFINITION_QUERY,
        reference_query: REFERENCE_QUERY,
    }
}

const DEFINITION_QUERY: &str = r#"
; Functions
(function_declaration
  name: (identifier) @name) @definition

; Methods (func (r ReceiverType) Name(...))
(method_declaration
  receiver: (parameter_list
    (parameter_declaration
      type: (_) @parent_name))
  name: (field_identifier) @name) @definition

; Type declarations (struct, interface, etc.)
(type_declaration
  (type_spec
    name: (type_identifier) @name) @definition)

; Const declarations
(const_declaration
  (const_spec
    name: (identifier) @name) @definition)

; Var declarations
(var_declaration
  (var_spec
    name: (identifier) @name) @definition)

; Package declaration
(package_clause
  (package_identifier) @name) @definition
"#;

const REFERENCE_QUERY: &str = r#"
; Function calls
(call_expression
  function: (identifier) @call)

; Method calls (obj.Method())
(call_expression
  function: (selector_expression
    field: (field_identifier) @method_call))

; Qualified calls (pkg.Func())
(call_expression
  function: (selector_expression) @call)

; Type references: named types in fields, params, returns, var decls, etc.
; (Go has structural typing, so there is no explicit implements/inherits.)
; Self-edges (a type's own declaration) are dropped during resolution.
(type_identifier) @type_ref
"#;
