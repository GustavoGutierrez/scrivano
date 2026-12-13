//! Text helpers shared by validation and search: accent/case folding for quote checks,
//! FTS5 query building from free text, stable hashes and snippets.

use crate::library_index::fold_char;

/// Lowercase, accent-free, punctuation-free text with single spaces. Used to check that
/// a quote really appears in the referenced segments (spec §7) whatever the model did
/// with commas, capitals or accents.
pub fn normalize_for_match(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut pending_space = false;
    for c in text.chars().flat_map(char::to_lowercase).map(fold_char) {
        if c.is_alphanumeric() {
            if pending_space && !out.is_empty() {
                out.push(' ');
            }
            pending_space = false;
            out.push(c);
        } else {
            pending_space = true;
        }
    }
    out
}

/// `true` when `quote` appears in `haystack` after normalizing both. Blank quotes never
/// match.
pub fn quote_appears_in(quote: &str, haystack: &str) -> bool {
    let needle = normalize_for_match(quote);
    if needle.is_empty() {
        return false;
    }
    // Pad with spaces so a quote matches whole words only ("ana" is not in "mañana").
    let hay = format!(" {} ", normalize_for_match(haystack));
    hay.contains(&format!(" {needle} "))
}

/// Very common Spanish (and a few English) words that only add noise to a search.
const STOPWORDS: &[&str] = &[
    "a",
    "al",
    "algo",
    "como",
    "con",
    "cual",
    "cuando",
    "de",
    "del",
    "donde",
    "el",
    "ella",
    "en",
    "es",
    "esa",
    "ese",
    "eso",
    "esta",
    "este",
    "esto",
    "fue",
    "ha",
    "hay",
    "la",
    "las",
    "le",
    "les",
    "lo",
    "los",
    "me",
    "mi",
    "no",
    "nos",
    "o",
    "para",
    "pero",
    "por",
    "que",
    "quien",
    "se",
    "si",
    "sin",
    "sobre",
    "su",
    "sus",
    "te",
    "tu",
    "un",
    "una",
    "uno",
    "y",
    "ya",
    "yo",
    "dijo",
    "dijeron",
    "hablo",
    "hablamos",
    "the",
    "of",
    "and",
    "what",
    "who",
    "reunion",
    "reuniones",
];

/// Search words of a free-text query: folded, without stopwords, deduplicated.
pub fn query_terms(query: &str) -> Vec<String> {
    let mut terms: Vec<String> = Vec::new();
    for word in normalize_for_match(query).split(' ') {
        if word.chars().count() < 2 || STOPWORDS.contains(&word) {
            continue;
        }
        if !terms.iter().any(|t| t == word) {
            terms.push(word.to_string());
        }
    }
    terms
}

/// FTS5 `MATCH` expression for a free-text query: every term quoted (so no FTS syntax
/// typed by the user is interpreted) and joined with `OR`; bm25 then ranks segments
/// with more and rarer terms first. `None` when nothing searchable is left.
pub fn fts_match_expression(query: &str) -> Option<String> {
    let terms = query_terms(query);
    if terms.is_empty() {
        return None;
    }
    Some(
        terms
            .iter()
            .map(|t| fts_term(t))
            .collect::<Vec<_>>()
            .join(" OR "),
    )
}

/// One quoted FTS5 term. Words of five letters or more match as a prefix, without a
/// final "s", so "presupuestos" finds "presupuesto" and "reunion" finds "reuniones".
fn fts_term(term: &str) -> String {
    let quoted = |t: &str| format!("\"{}\"", t.replace('"', "\"\""));
    if term.chars().count() < 5 {
        return quoted(term);
    }
    let stem = term.strip_suffix('s').unwrap_or(term);
    format!("{}*", quoted(stem))
}

/// Stable 64-bit FNV-1a hash in hex (input hashes of jobs; not cryptographic).
pub fn stable_hash(parts: &[&str]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for part in parts {
        for byte in part.as_bytes().iter().chain(std::iter::once(&0u8)) {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    }
    format!("{hash:016x}")
}

/// At most `max_chars` characters around the first match of any term, with "…" where
/// text was cut. Falls back to the start of the text.
pub fn snippet(text: &str, terms: &[String], max_chars: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max_chars {
        return text.to_string();
    }
    let folded: Vec<char> = chars
        .iter()
        .map(|c| c.to_lowercase().next().map(fold_char).unwrap_or(*c))
        .collect();
    let folded_text: String = folded.iter().collect();
    let first_match = terms
        .iter()
        .filter_map(|t| folded_text.find(t.as_str()))
        .min()
        .map(|byte| folded_text[..byte].chars().count())
        .unwrap_or(0);
    let start = first_match.saturating_sub(max_chars / 3);
    let end = (start + max_chars).min(chars.len());
    let start = end.saturating_sub(max_chars);
    let mut out = String::new();
    if start > 0 {
        out.push('…');
    }
    out.extend(&chars[start..end]);
    if end < chars.len() {
        out.push('…');
    }
    out
}

/// Characters of `text` up to `max_chars`, never splitting a character.
pub fn truncate_chars(text: &str, max_chars: usize) -> &str {
    match text.char_indices().nth(max_chars) {
        Some((byte, _)) => &text[..byte],
        None => text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalization_ignores_case_accents_punctuation_and_spacing() {
        assert_eq!(
            normalize_for_match("  Acordamos, ¡PUBLICAR   el Viernes!  "),
            "acordamos publicar el viernes"
        );
        assert_eq!(normalize_for_match("Ñandú\ty  acción"), "nandu y accion");
        assert_eq!(normalize_for_match("¿?"), "");
    }

    #[test]
    fn quotes_match_whole_words_after_normalization() {
        let segment = "Acordamos publicar el viernes, y Laura prepara la etiqueta.";
        assert!(quote_appears_in("laura PREPARA la etiqueta", segment));
        assert!(quote_appears_in("publicar el viernes y laura", segment));
        assert!(!quote_appears_in("Carlos prepara la etiqueta", segment));
        assert!(
            !quote_appears_in("ana", "mañana lo vemos"),
            "no partial words"
        );
        assert!(!quote_appears_in("  ", segment));
    }

    #[test]
    fn fts_expressions_quote_terms_and_drop_noise() {
        assert_eq!(
            fts_match_expression("¿Qué dijo Laura sobre la versión 1.4?").as_deref(),
            Some("\"laura\"* OR \"version\"*")
        );
        // FTS syntax typed by the user is never interpreted.
        assert_eq!(
            fts_match_expression("presupuesto\" OR NEAR(x").as_deref(),
            Some("\"presupuesto\"* OR \"or\" OR \"near\"")
        );
        assert_eq!(fts_match_expression("¿y que?"), None);
    }

    #[test]
    fn hashes_are_stable_and_separate_parts() {
        assert_eq!(stable_hash(&["a", "b"]), stable_hash(&["a", "b"]));
        assert_ne!(stable_hash(&["ab", ""]), stable_hash(&["a", "b"]));
        assert_eq!(stable_hash(&[]).len(), 16);
    }

    #[test]
    fn snippets_center_on_the_match_without_splitting_characters() {
        let text = format!(
            "{} presupuesto aprobado {}",
            "á".repeat(100),
            "é".repeat(100)
        );
        let s = snippet(&text, &["presupuesto".to_string()], 40);
        assert!(s.contains("presupuesto"));
        assert!(s.starts_with('…') && s.ends_with('…'));
        assert_eq!(snippet("corto", &[], 40), "corto");
        assert_eq!(truncate_chars("ñandú", 2), "ña");
    }
}
