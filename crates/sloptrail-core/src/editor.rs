//! Building a "$EDITOR jump to file:line" command in a way that works across the
//! common editors. Kept in core so the CLI (`sloptrail edit`) and the TUI (`o`)
//! open files identically.

use std::path::Path;

/// The user's preferred editor command, honoring `$VISUAL` then `$EDITOR`,
/// falling back to `vi`. May contain arguments (e.g. `"code --wait"`).
pub fn editor_program() -> String {
    std::env::var("VISUAL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| std::env::var("EDITOR").ok().filter(|s| !s.trim().is_empty()))
        .unwrap_or_else(|| "vi".to_string())
}

/// Split an editor command string into (program, args) that open `file` at `line`.
///
/// Editors disagree on how to receive a line number:
///   - VS Code family wants `--goto file:line`.
///   - Sublime / Helix / Atom-likes accept `file:line` directly.
///   - Everything else (vi/vim/nvim/nano/emacs/kak/gedit/…) takes `+line file`.
pub fn build_command(editor: &str, file: &str, line: u32) -> (String, Vec<String>) {
    let mut parts = editor.split_whitespace();
    let program = parts.next().unwrap_or("vi").to_string();
    let mut args: Vec<String> = parts.map(String::from).collect();

    let base = Path::new(&program)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("");

    match base {
        "code" | "codium" | "code-insiders" | "cursor" => {
            args.push("--goto".into());
            args.push(format!("{}:{}", file, line));
        }
        "subl" | "sublime_text" | "hx" | "helix" | "atom" | "micro" => {
            args.push(format!("{}:{}", file, line));
        }
        _ => {
            args.push(format!("+{}", line));
            args.push(file.to_string());
        }
    }
    (program, args)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vi_style_uses_plus_line() {
        assert_eq!(build_command("vim", "src/x.rs", 42), ("vim".into(), vec!["+42".into(), "src/x.rs".into()]));
    }

    #[test]
    fn vscode_uses_goto() {
        let (p, a) = build_command("code --wait", "src/x.rs", 42);
        assert_eq!(p, "code");
        assert_eq!(a, vec!["--wait".to_string(), "--goto".into(), "src/x.rs:42".into()]);
    }

    #[test]
    fn helix_uses_colon_line() {
        assert_eq!(build_command("hx", "a.rs", 7), ("hx".into(), vec!["a.rs:7".into()]));
    }
}
