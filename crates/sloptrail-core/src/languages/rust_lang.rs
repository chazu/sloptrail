use super::LanguageConfig;

pub fn config() -> LanguageConfig {
    LanguageConfig {
        name: "rust",
        extensions: &["rs"],
        language: tree_sitter_rust::LANGUAGE.into(),
        definition_query: DEFINITION_QUERY,
        reference_query: REFERENCE_QUERY,
    }
}

const DEFINITION_QUERY: &str = r#"
; Impl methods (must come before standalone functions)
(impl_item
  type: (_) @parent_name
  body: (declaration_list
    (function_item
      name: (identifier) @name) @definition))

; Standalone functions (top-level, inside mod, but NOT inside impl)
; tree-sitter matches both, so we deduplicate by (file, line) in extraction
(function_item
  name: (identifier) @name) @definition

; Structs
(struct_item
  name: (type_identifier) @name) @definition

; Enums
(enum_item
  name: (type_identifier) @name) @definition

; Traits
(trait_item
  name: (type_identifier) @name) @definition

; Impl blocks
(impl_item
  type: (_) @name) @definition

; Modules
(mod_item
  name: (identifier) @name) @definition

; Type aliases
(type_item
  name: (type_identifier) @name) @definition

; Constants
(const_item
  name: (identifier) @name) @definition

; Statics
(static_item
  name: (identifier) @name) @definition

; Macros
(macro_definition
  name: (identifier) @name) @definition

; Imports — the imported leaf name (@kind "use" classifies these as Import).
; `use a::b::Leaf;`
(use_declaration
  "use" @kind
  argument: (scoped_identifier name: (identifier) @name)) @definition
; `use a::{X, Y};`
(use_declaration
  "use" @kind
  argument: (scoped_use_list list: (use_list (identifier) @name))) @definition
; `use a::X as Y;` (the original name, not the alias)
(use_declaration
  "use" @kind
  argument: (use_as_clause path: (scoped_identifier name: (identifier) @name))) @definition
"#;

const REFERENCE_QUERY: &str = r#"
; Function calls
(call_expression
  function: (identifier) @call)

; Method calls (obj.method()) — only resolve to methods
(call_expression
  function: (field_expression
    field: (field_identifier) @method_call))

; Scoped function calls (e.g., Foo::bar()) — capture full path
(call_expression
  function: (scoped_identifier) @call)

; Macro invocations
(macro_invocation
  macro: (identifier) @call)

; Trait implementations: `impl Trait for Type` — the trait being implemented
(impl_item
  trait: (type_identifier) @implements)
(impl_item
  trait: (generic_type
    type: (type_identifier) @implements))
(impl_item
  trait: (scoped_type_identifier
    name: (type_identifier) @implements))

; Supertrait bounds: `trait Foo: Bar`
(trait_item
  bounds: (trait_bounds
    (type_identifier) @inherits))

; Type references: any named type used in signatures, fields, generics, etc.
; Self-edges (a type's own definition) are dropped during resolution.
(type_identifier) @type_ref

; Imports: the imported leaf resolves to its cross-file definition.
(use_declaration
  argument: (scoped_identifier name: (identifier) @import))
(use_declaration
  argument: (scoped_use_list list: (use_list (identifier) @import)))
(use_declaration
  argument: (use_as_clause path: (scoped_identifier name: (identifier) @import)))
"#;
