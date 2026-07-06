use super::LanguageConfig;

pub fn config() -> LanguageConfig {
    LanguageConfig {
        name: "zig",
        extensions: &["zig"],
        language: tree_sitter_zig::LANGUAGE.into(),
        definition_query: DEFINITION_QUERY,
        reference_query: REFERENCE_QUERY,
    }
}

// In Zig, container types (struct/enum/union) are anonymous values bound to a
// `const`, so their name lives on the enclosing `variable_declaration`. Methods
// are functions nested inside a container. `const`/`var` differ only by an
// anonymous keyword token, which the query anchors on.
//
// Pattern order matters: container/method patterns must precede the generic
// function/const/var patterns so that `(line, name)` dedup in extraction keeps
// the more specific symbol. See `zig_pattern_kind` for the index → kind mapping.
const DEFINITION_QUERY: &str = r#"
; Methods: functions inside a container type, qualified by the container name
(variable_declaration
  (identifier) @parent_name
  [
    (struct_declaration (function_declaration name: (identifier) @name) @definition)
    (enum_declaration (function_declaration name: (identifier) @name) @definition)
    (union_declaration (function_declaration name: (identifier) @name) @definition)
  ])

; Standalone functions
(function_declaration
  name: (identifier) @name) @definition

; Structs: const Foo = struct { ... }
(variable_declaration
  (identifier) @name
  (struct_declaration)) @definition

; Enums
(variable_declaration
  (identifier) @name
  (enum_declaration)) @definition

; Unions
(variable_declaration
  (identifier) @name
  (union_declaration)) @definition

; Error sets
(variable_declaration
  (identifier) @name
  (error_set_declaration)) @definition

; Opaque types
(variable_declaration
  (identifier) @name
  (opaque_declaration)) @definition

; Constants at file or container scope (not function-body locals)
[
  (source_file (variable_declaration "const" (identifier) @name) @definition)
  (struct_declaration (variable_declaration "const" (identifier) @name) @definition)
  (enum_declaration (variable_declaration "const" (identifier) @name) @definition)
  (union_declaration (variable_declaration "const" (identifier) @name) @definition)
  (opaque_declaration (variable_declaration "const" (identifier) @name) @definition)
]

; Variables at file or container scope (not function-body locals)
[
  (source_file (variable_declaration "var" (identifier) @name) @definition)
  (struct_declaration (variable_declaration "var" (identifier) @name) @definition)
  (enum_declaration (variable_declaration "var" (identifier) @name) @definition)
  (union_declaration (variable_declaration "var" (identifier) @name) @definition)
  (opaque_declaration (variable_declaration "var" (identifier) @name) @definition)
]

; Tests (named by a string literal)
(test_declaration
  (string (string_content) @name)) @definition
"#;

const REFERENCE_QUERY: &str = r#"
; Function calls
(call_expression
  function: (identifier) @call)

; Method / namespaced calls: obj.method(), std.debug.print()
(call_expression
  function: (field_expression
    member: (identifier) @method_call))

; Type references in parameter, field, return, and binding positions.
; Zig has no distinct type-identifier node, so only these type slots are captured
; (a broad identifier capture would match every value reference).
(parameter
  type: (identifier) @type_ref)
(container_field
  type: (identifier) @type_ref)
(function_declaration
  type: (identifier) @type_ref)
(variable_declaration
  type: (identifier) @type_ref)
"#;
