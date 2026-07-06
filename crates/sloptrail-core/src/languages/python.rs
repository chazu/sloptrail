use super::LanguageConfig;

pub fn config() -> LanguageConfig {
    LanguageConfig {
        name: "python",
        extensions: &["py"],
        language: tree_sitter_python::LANGUAGE.into(),
        definition_query: DEFINITION_QUERY,
        reference_query: REFERENCE_QUERY,
    }
}

const DEFINITION_QUERY: &str = r#"
; Functions
(function_definition
  name: (identifier) @name) @definition

; Async functions
(function_definition
  name: (identifier) @name) @definition

; Classes
(class_definition
  name: (identifier) @name) @definition

; Methods (functions inside class)
(class_definition
  name: (identifier) @parent_name
  body: (block
    (function_definition
      name: (identifier) @name) @definition))

; Module-level assignments (constants/variables)
(expression_statement
  (assignment
    left: (identifier) @name)) @definition

; Imports — `from mod import Name` (@kind "import" classifies as Import).
(import_from_statement
  "import" @kind
  name: (dotted_name (identifier) @name)) @definition
; `from mod import Name as Alias` (the original name)
(import_from_statement
  "import" @kind
  name: (aliased_import
    name: (dotted_name (identifier) @name))) @definition
"#;

const REFERENCE_QUERY: &str = r#"
; Function calls
(call
  function: (identifier) @call)

; Attribute calls (obj.method()) — only resolve to methods
(call
  function: (attribute
    attribute: (identifier) @method_call))

; Subscript calls like Type[...]
(call
  function: (subscript
    value: (identifier) @call))

; Base classes: `class X(Base)`
(class_definition
  superclasses: (argument_list
    (identifier) @inherits))

; Type annotations on params, returns, and variables (annotation-only positions)
(type
  (identifier) @type_ref)

; Imports: `from mod import Name` resolves to Name's cross-file definition.
(import_from_statement
  name: (dotted_name (identifier) @import))
(import_from_statement
  name: (aliased_import
    name: (dotted_name (identifier) @import)))
"#;
