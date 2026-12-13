//! Translation audit over the source tree (no app code runs).
//!
//! 1. Every `tr!` / `trf!` / `trn!` call has a non-empty Spanish and English text, and
//!    the English one is not the Spanish one copied (catches untranslated pairs).
//! 2. No Spanish-looking string literal reaches the interface without those macros.
//!    A literal counts as Spanish when it has Spanish letters (á, ñ, ¿…) or a common
//!    Spanish word. Skipped: comments, `#[cfg(test)]` items, log/panic/assert macros,
//!    and lines marked `i18n-ignore` (data such as parse tokens, stored values or AI
//!    prompts), on the line itself or the line above. A file whose Spanish is data can
//!    say so once with `i18n-ignore-file` in its module docs.
//!
//! Run `cargo test --test i18n_audit -- --nocapture` to list every finding.

use std::fs;
use std::path::{Path, PathBuf};

/// Macros whose literals never reach the interface.
const NON_UI_MACROS: [&str; 16] = [
    "eprintln",
    "println",
    "eprint",
    "print",
    "panic",
    "assert",
    "assert_eq",
    "assert_ne",
    "debug_assert",
    "debug_assert_eq",
    "unreachable",
    "todo",
    "unimplemented",
    "debug",
    "trace",
    "log",
];

/// Methods whose string argument is a panic message, not interface text.
const NON_UI_METHODS: [&str; 1] = ["expect"];

const TRANSLATION_MACROS: [&str; 3] = ["tr", "trf", "trn"];

/// Spanish function words: a literal with two or more words and one of these is Spanish.
const SPANISH_FUNCTION_WORDS: [&str; 25] = [
    "de", "la", "el", "los", "las", "que", "para", "con", "una", "un", "del", "por", "se", "es",
    "sin", "al", "lo", "su", "sus", "mientras", "y", "o", "en", "ya", "otra",
];

/// Spanish interface words that rarely appear in English: one is enough.
const SPANISH_UI_WORDS: [&str; 73] = [
    "grabar",
    "grabando",
    "grabaciones",
    "guardar",
    "abrir",
    "cerrar",
    "borrar",
    "cancelar",
    "ajustes",
    "modelo",
    "modelos",
    "tarea",
    "tareas",
    "resumen",
    "notas",
    "pregunta",
    "ayuda",
    "estado",
    "descargar",
    "elige",
    "ninguna",
    "ninguno",
    "nuevo",
    "nueva",
    "hoy",
    "ayer",
    "copiar",
    "exportar",
    "eliminar",
    "restaurar",
    "tema",
    "claro",
    "oscuro",
    "sistema",
    "papelera",
    "voces",
    "voz",
    "decisiones",
    "pendiente",
    "pendientes",
    "listo",
    "lista",
    "buscar",
    "volver",
    "siguiente",
    "anterior",
    "omitir",
    "pausar",
    "reanudar",
    "detener",
    "continuar",
    "aceptar",
    "probar",
    "cambiar",
    "quitar",
    "agregar",
    "editar",
    "renombrar",
    "favorito",
    "favoritos",
    "categoria",
    "carpeta",
    "archivo",
    "anteriores",
    "semana",
    "mezcla",
    "ocultar",
    "mostrar",
    "salir",
    "reintentar",
    "desactivado",
    "activado",
    "apagado",
];

#[derive(Debug)]
enum Token {
    Ident(String),
    Punct(char),
    Str { text: String, line: usize },
}

fn source_files() -> Vec<PathBuf> {
    let mut files = Vec::new();
    collect(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("src").as_path(),
        &mut files,
    );
    files.sort();
    files
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// A small Rust lexer: identifiers, punctuation and string literals (comments dropped).
fn tokenize(src: &str) -> Vec<Token> {
    let chars: Vec<char> = src.chars().collect();
    let mut tokens = Vec::new();
    let mut i = 0;
    let mut line = 1;
    while i < chars.len() {
        let c = chars[i];
        if c == '\n' {
            line += 1;
            i += 1;
        } else if c.is_whitespace() {
            i += 1;
        } else if c == '/' && chars.get(i + 1) == Some(&'/') {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
        } else if c == '/' && chars.get(i + 1) == Some(&'*') {
            let mut depth = 0;
            while i < chars.len() {
                if chars[i] == '/' && chars.get(i + 1) == Some(&'*') {
                    depth += 1;
                    i += 2;
                } else if chars[i] == '*' && chars.get(i + 1) == Some(&'/') {
                    depth -= 1;
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    if chars[i] == '\n' {
                        line += 1;
                    }
                    i += 1;
                }
            }
        } else if c == '"' || ((c == 'b' || c == 'c') && chars.get(i + 1) == Some(&'"')) {
            let start_line = line;
            if c != '"' {
                i += 1;
            }
            i += 1;
            let mut text = String::new();
            while i < chars.len() && chars[i] != '"' {
                if chars[i] == '\\' {
                    // A line continuation swallows the newline and the indentation.
                    if chars.get(i + 1) == Some(&'\n') {
                        line += 1;
                        i += 2;
                        while i < chars.len() && chars[i].is_whitespace() {
                            if chars[i] == '\n' {
                                line += 1;
                            }
                            i += 1;
                        }
                        continue;
                    }
                    text.push(chars.get(i + 1).copied().unwrap_or(' '));
                    i += 2;
                    continue;
                }
                if chars[i] == '\n' {
                    line += 1;
                }
                text.push(chars[i]);
                i += 1;
            }
            i += 1;
            tokens.push(Token::Str {
                text,
                line: start_line,
            });
        } else if (c == 'r' || c == 'b')
            && matches!(chars.get(i + 1), Some('"') | Some('#') | Some('r'))
            && raw_string_start(&chars, i).is_some()
        {
            let (hashes, body_start) = raw_string_start(&chars, i).unwrap_or((0, i));
            let start_line = line;
            let mut j = body_start;
            let mut text = String::new();
            loop {
                if j >= chars.len() {
                    break;
                }
                if chars[j] == '"' && (0..hashes).all(|h| chars.get(j + 1 + h) == Some(&'#')) {
                    j += 1 + hashes;
                    break;
                }
                if chars[j] == '\n' {
                    line += 1;
                }
                text.push(chars[j]);
                j += 1;
            }
            i = j;
            tokens.push(Token::Str {
                text,
                line: start_line,
            });
        } else if c == '\'' {
            // Char literal ('a', '\n', '\'') or lifetime ('a).
            if chars.get(i + 1) == Some(&'\\') {
                i += 2;
                while i < chars.len() && chars[i] != '\'' {
                    i += 1;
                }
                i += 1;
            } else if chars.get(i + 2) == Some(&'\'') {
                i += 3;
            } else {
                i += 1;
            }
        } else if c.is_alphanumeric() || c == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            tokens.push(Token::Ident(chars[start..i].iter().collect()));
        } else {
            tokens.push(Token::Punct(c));
            i += 1;
        }
    }
    tokens
}

/// `(hash count, index of the first body char)` when `r"`, `r#"`, `br"`… starts at `i`.
fn raw_string_start(chars: &[char], i: usize) -> Option<(usize, usize)> {
    let mut j = i;
    if chars.get(j) == Some(&'b') {
        j += 1;
    }
    if chars.get(j) != Some(&'r') {
        return None;
    }
    j += 1;
    let mut hashes = 0;
    while chars.get(j) == Some(&'#') {
        hashes += 1;
        j += 1;
    }
    if chars.get(j) == Some(&'"') {
        Some((hashes, j + 1))
    } else {
        None
    }
}

/// Removes `#[cfg(test)]` items (the attribute and the item up to its `;` or block).
fn strip_test_items(tokens: Vec<Token>) -> Vec<Token> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        if is_cfg_test(&tokens, i) {
            i += 7;
            let mut depth = 0usize;
            while i < tokens.len() {
                match &tokens[i] {
                    Token::Punct('{') => depth += 1,
                    Token::Punct('}') => {
                        depth = depth.saturating_sub(1);
                        if depth == 0 {
                            i += 1;
                            break;
                        }
                    }
                    Token::Punct(';') if depth == 0 => {
                        i += 1;
                        break;
                    }
                    _ => {}
                }
                i += 1;
            }
            continue;
        }
        out.push(match &tokens[i] {
            Token::Ident(s) => Token::Ident(s.clone()),
            Token::Punct(c) => Token::Punct(*c),
            Token::Str { text, line } => Token::Str {
                text: text.clone(),
                line: *line,
            },
        });
        i += 1;
    }
    out
}

/// `# [ cfg ( test ) ]` at `i`.
fn is_cfg_test(tokens: &[Token], i: usize) -> bool {
    matches!(
        (
            tokens.get(i),
            tokens.get(i + 1),
            tokens.get(i + 2),
            tokens.get(i + 3),
            tokens.get(i + 4),
            tokens.get(i + 5),
            tokens.get(i + 6),
        ),
        (
            Some(Token::Punct('#')),
            Some(Token::Punct('[')),
            Some(Token::Ident(cfg)),
            Some(Token::Punct('(')),
            Some(Token::Ident(test)),
            Some(Token::Punct(')')),
            Some(Token::Punct(']')),
        ) if cfg == "cfg" && test == "test"
    )
}

#[derive(Clone, Copy, PartialEq)]
enum Context {
    Translation,
    NonUi,
    Other,
}

/// One translation call: its texts by language label (`es`/`en`) and line.
struct Call {
    line: usize,
    es: Vec<String>,
    en: Vec<String>,
}

struct Scan {
    calls: Vec<Call>,
    /// Literals outside translation and non-UI contexts: `(line, text)`.
    loose: Vec<(usize, String)>,
}

fn scan(tokens: &[Token]) -> Scan {
    let mut calls = Vec::new();
    let mut loose = Vec::new();
    // Stack of (context, paren depth at which it ends).
    let mut stack: Vec<(Context, usize)> = Vec::new();
    let mut depth = 0usize;
    let mut current: Option<Call> = None;
    let mut label: Option<String> = None;
    let mut i = 0;
    while i < tokens.len() {
        match &tokens[i] {
            Token::Ident(name) => {
                let bang = matches!(tokens.get(i + 1), Some(Token::Punct('!')));
                let open = matches!(
                    tokens.get(i + 2),
                    Some(Token::Punct('(')) | Some(Token::Punct('[')) | Some(Token::Punct('{'))
                );
                let method_call = i > 0
                    && matches!(tokens[i - 1], Token::Punct('.'))
                    && matches!(tokens.get(i + 1), Some(Token::Punct('(')));
                if bang && open && TRANSLATION_MACROS.contains(&name.as_str()) {
                    if stack.iter().all(|(c, _)| *c != Context::Translation) {
                        current = Some(Call {
                            line: line_of(tokens, i),
                            es: Vec::new(),
                            en: Vec::new(),
                        });
                    }
                    stack.push((Context::Translation, depth));
                    i += 2;
                    continue;
                }
                if bang && open && NON_UI_MACROS.contains(&name.as_str()) {
                    stack.push((Context::NonUi, depth));
                    i += 2;
                    continue;
                }
                if method_call && NON_UI_METHODS.contains(&name.as_str()) {
                    stack.push((Context::NonUi, depth));
                    i += 1;
                    continue;
                }
                if (name == "es" || name == "en")
                    && matches!(tokens.get(i + 1), Some(Token::Punct(':')))
                    && stack
                        .last()
                        .is_some_and(|(c, _)| *c == Context::Translation)
                {
                    label = Some(name.clone());
                }
            }
            Token::Punct('(') | Token::Punct('[') | Token::Punct('{') => depth += 1,
            Token::Punct(')') | Token::Punct(']') | Token::Punct('}') => {
                depth = depth.saturating_sub(1);
                while let Some((context, start)) = stack.last().copied() {
                    if depth <= start {
                        stack.pop();
                        if context == Context::Translation
                            && stack.iter().all(|(c, _)| *c != Context::Translation)
                        {
                            calls.extend(current.take());
                            label = None;
                        }
                    } else {
                        break;
                    }
                }
            }
            Token::Punct(',')
                if stack
                    .last()
                    .is_some_and(|(c, s)| *c == Context::Translation && depth == s + 1) =>
            {
                // A top-level comma ends the `es:` / `en:` part (format args follow).
                if label.as_deref() == Some("en") {
                    label = Some(String::from("args"));
                }
            }
            Token::Str { text, line } => {
                let context = stack.last().map_or(Context::Other, |(c, _)| *c);
                match context {
                    Context::Translation => {
                        if let Some(call) = current.as_mut() {
                            match label.as_deref() {
                                Some("es") => call.es.push(text.clone()),
                                Some("en") => call.en.push(text.clone()),
                                _ => {}
                            }
                        }
                    }
                    Context::NonUi => {}
                    Context::Other => loose.push((*line, text.clone())),
                }
            }
            _ => {}
        }
        i += 1;
    }
    Scan { calls, loose }
}

fn line_of(tokens: &[Token], from: usize) -> usize {
    tokens[from..]
        .iter()
        .find_map(|t| match t {
            Token::Str { line, .. } => Some(*line),
            _ => None,
        })
        .unwrap_or(0)
}

/// Words of a literal, ignoring `{placeholders}` and `%x` format specifiers.
fn words(text: &str) -> Vec<String> {
    let mut plain = String::new();
    let mut chars = text.chars();
    let mut in_braces = false;
    while let Some(c) = chars.next() {
        match c {
            '{' => in_braces = true,
            '}' => in_braces = false,
            '%' => {
                chars.next();
            }
            _ if !in_braces => plain.push(c),
            _ => {}
        }
        if c == '%' {
            plain.push(' ');
        }
    }
    plain
        .split(|c: char| !c.is_alphabetic())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// Spanish letters, inverted punctuation or a common Spanish word.
fn looks_spanish(text: &str) -> bool {
    if text.chars().any(|c| "áéíóúñÁÉÍÓÚÑ¿¡".contains(c)) {
        return true;
    }
    let words = words(text);
    if words.iter().any(|w| SPANISH_UI_WORDS.contains(&w.as_str())) {
        return true;
    }
    // A single technical token ("es", "no") is not a sentence.
    words.len() >= 2
        && words
            .iter()
            .any(|w| SPANISH_FUNCTION_WORDS.contains(&w.as_str()))
}

fn ignored(lines: &[&str], line: usize) -> bool {
    let at = |n: usize| n >= 1 && lines.get(n - 1).is_some_and(|l| l.contains("i18n-ignore"));
    at(line) || at(line.saturating_sub(1))
}

fn relative(path: &Path) -> String {
    path.strip_prefix(env!("CARGO_MANIFEST_DIR"))
        .unwrap_or(path)
        .display()
        .to_string()
}

#[test]
fn every_translation_has_both_languages() {
    let mut problems = Vec::new();
    let mut total = 0;
    for path in source_files() {
        let Ok(src) = fs::read_to_string(&path) else {
            continue;
        };
        if path.ends_with("i18n.rs") {
            continue; // macro definitions and their own tests
        }
        let scan = scan(&tokenize(&src));
        for call in scan.calls {
            total += 1;
            let at = format!("{}:{}", relative(&path), call.line);
            if call.es.is_empty() || call.en.is_empty() || call.es.len() != call.en.len() {
                problems.push(format!("{at}: needs the same number of es and en texts"));
                continue;
            }
            for (es, en) in call.es.iter().zip(&call.en) {
                if es.trim().is_empty() || en.trim().is_empty() {
                    problems.push(format!("{at}: empty text"));
                } else if es == en && looks_spanish(en) {
                    problems.push(format!("{at}: English copies the Spanish \"{en}\""));
                } else if en != es && looks_spanish_only(en) {
                    problems.push(format!("{at}: English text looks Spanish \"{en}\""));
                }
            }
        }
    }
    println!("{total} translation calls checked");
    assert!(
        problems.is_empty(),
        "{} translation problems:\n{}",
        problems.len(),
        problems.join("\n")
    );
}

/// Spanish letters in an English text (names like "Español" are allowed by the caller).
fn looks_spanish_only(text: &str) -> bool {
    text.chars().any(|c| "ñ¿¡".contains(c))
}

#[test]
fn no_spanish_literal_bypasses_the_translation_macros() {
    let mut problems = Vec::new();
    for path in source_files() {
        let Ok(src) = fs::read_to_string(&path) else {
            continue;
        };
        if src.contains("i18n-ignore-file") || path.ends_with("i18n.rs") {
            continue;
        }
        let lines: Vec<&str> = src.lines().collect();
        let tokens = strip_test_items(tokenize(&src));
        for (line, text) in scan(&tokens).loose {
            if looks_spanish(&text) && !ignored(&lines, line) {
                let short: String = text.chars().take(70).collect();
                problems.push(format!("{}:{line}: \"{short}\"", relative(&path)));
            }
        }
    }
    assert!(
        problems.is_empty(),
        "{} Spanish literals outside tr!/trf!/trn! (wrap them, or mark data with \
         `i18n-ignore`):\n{}",
        problems.len(),
        problems.join("\n")
    );
}

#[test]
fn the_lexer_and_scanner_understand_the_macros() {
    let src = r##"
        fn a() { let x = tr!(es: "Guardar", en: "Save"); eprintln!("sin traducir"); }
        fn b(n: usize) -> String { trn!(n, es: ["{n} tarea", "{n} tareas"], en: ["{n} task", "{n} tasks"]) }
        fn c() -> String { trf!(es: "Hola {}", en: "Hi {}", "de la casa") }
        fn d() -> &'static str { "texto de la interfaz" }
        fn e() -> &'static str { r#"otra línea"# }
        #[cfg(test)]
        mod tests { fn t() { let _ = "prueba de la app"; } }
    "##;
    let scan = scan(&strip_test_items(tokenize(src)));
    assert_eq!(scan.calls.len(), 3);
    assert_eq!(scan.calls[0].es, ["Guardar"]);
    assert_eq!(scan.calls[0].en, ["Save"]);
    assert_eq!(scan.calls[1].es, ["{n} tarea", "{n} tareas"]);
    assert_eq!(scan.calls[1].en, ["{n} task", "{n} tasks"]);
    assert_eq!(
        scan.calls[2].en,
        ["Hi {}"],
        "format arguments are not texts"
    );
    let loose: Vec<&str> = scan.loose.iter().map(|(_, t)| t.as_str()).collect();
    assert_eq!(loose, ["texto de la interfaz", "otra línea"]);
    assert!(looks_spanish("texto de la interfaz"));
    assert!(looks_spanish("Grabación"));
    assert!(!looks_spanish("Save the file"));
    assert!(!looks_spanish("es"));
    assert!(!looks_spanish("%Y-%m-%d %H:%M"));
    assert!(!looks_spanish("{a} {y}"));
}
