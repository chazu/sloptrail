use super::LanguageConfig;

pub fn config() -> LanguageConfig {
    LanguageConfig {
        name: "ruby",
        extensions: &["rb"],
        language: tree_sitter_ruby::LANGUAGE.into(),
        definition_query: DEFINITION_QUERY,
        reference_query: REFERENCE_QUERY,
    }
}

const DEFINITION_QUERY: &str = r#"
; Methods
(method
  name: (identifier) @name) @definition

; Singleton methods (self.method)
(singleton_method
  name: (identifier) @name) @definition

; Classes
(class
  name: (constant) @name) @definition

; Modules
(module
  name: (constant) @name) @definition

; Constants
(assignment
  left: (constant) @name) @definition

; Class methods defined inside class
(class
  name: (constant) @parent_name
  (body_statement
    (method
      name: (identifier) @name) @definition))
"#;

const REFERENCE_QUERY: &str = r#"
; Method calls (obj.method())
(call
  method: (identifier) @method_call)

; Function calls (bare identifier with args)
(call
  method: (identifier) @call
  !receiver)

; Superclass: `class Dog < Animal` — the class being inherited from
(class
  superclass: (superclass (constant) @inherits))

; Constant references
(constant) @ref
"#;
