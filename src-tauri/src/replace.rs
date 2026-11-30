//! Deterministic whole-word/phrase replacements applied right before pasting
//! (PARLA-112). Runs locally in microseconds with no LLM or network calls.
use crate::settings::Replacement;

/// Applies `replacements` in a single left-to-right pass (longest `from`
/// phrase first, case-insensitive, whole-word boundaries). Already-replaced
/// spans are never scanned again, so rules cannot loop or chain unexpectedly.
pub fn apply(text: &str, replacements: &[Replacement]) -> String {
    if text.is_empty() || replacements.is_empty() {
        return text.to_owned();
    }
    let mut rules: Vec<(Vec<char>, &str)> = replacements
        .iter()
        .filter_map(|rule| {
            let pattern = normalize_pattern(&rule.from);
            let to = rule.to.trim();
            (!pattern.is_empty() && !to.is_empty()).then_some((pattern, to))
        })
        .collect();
    if rules.is_empty() {
        return text.to_owned();
    }
    // Longest phrase first so "omarchy mac" beats "omarchy".
    rules.sort_by_key(|rule| std::cmp::Reverse(rule.0.len()));

    // Map each lowercased char back to its original byte span in `text`.
    let mut lowered: Vec<(usize, usize, char)> = Vec::with_capacity(text.len());
    for (byte_start, ch) in text.char_indices() {
        let byte_end = byte_start + ch.len_utf8();
        for lc in ch.to_lowercase() {
            lowered.push((byte_start, byte_end, lc));
        }
    }

    let mut out = String::with_capacity(text.len());
    let mut copied_until = 0usize;
    let mut pos = 0usize;
    while pos < lowered.len() {
        // Never start mid-character when Unicode lowercasing expanded one char.
        if pos > 0 && lowered[pos].0 == lowered[pos - 1].0 {
            pos += 1;
            continue;
        }
        let matched = rules
            .iter()
            .find_map(|(pattern, to)| match_at(&lowered, pos, pattern).map(|end| (end, *to)));
        if let Some((end, to)) = matched {
            let byte_start = lowered[pos].0;
            let byte_end = lowered[end - 1].1;
            out.push_str(&text[copied_until..byte_start]);
            out.push_str(to);
            copied_until = byte_end;
            pos = end;
        } else {
            pos += 1;
        }
    }
    if copied_until == 0 {
        return text.to_owned();
    }
    out.push_str(&text[copied_until..]);
    out
}

/// Lowercases `raw` and collapses internal whitespace runs to a single space.
fn normalize_pattern(raw: &str) -> Vec<char> {
    let mut pattern = Vec::new();
    let mut prev_space = false;
    for ch in raw.trim().chars() {
        if ch.is_whitespace() {
            if !prev_space {
                pattern.push(' ');
                prev_space = true;
            }
        } else {
            prev_space = false;
            pattern.extend(ch.to_lowercase());
        }
    }
    pattern
}

/// Returns the end index in `lowered` if `pattern` matches at `pos` with whole-
/// word boundaries on any alphanumeric edge.
fn match_at(lowered: &[(usize, usize, char)], pos: usize, pattern: &[char]) -> Option<usize> {
    let first = *pattern.first()?;
    if first.is_alphanumeric() && pos > 0 && lowered[pos - 1].2.is_alphanumeric() {
        return None;
    }
    let mut j = pos;
    for &expected in pattern {
        if expected == ' ' {
            if j >= lowered.len() || !lowered[j].2.is_whitespace() {
                return None;
            }
            while j < lowered.len() && lowered[j].2.is_whitespace() {
                j += 1;
            }
        } else {
            if j >= lowered.len() || lowered[j].2 != expected {
                return None;
            }
            j += 1;
        }
    }
    // Reject partial matches that stop mid-character after a multi-char lower.
    if j < lowered.len() && lowered[j].0 == lowered[j - 1].0 {
        return None;
    }
    let last = *pattern.last()?;
    if last.is_alphanumeric() && j < lowered.len() && lowered[j].2.is_alphanumeric() {
        return None;
    }
    Some(j)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(from: &str, to: &str) -> Replacement {
        Replacement {
            from: from.into(),
            to: to.into(),
        }
    }

    #[test]
    fn replaces_phrases_case_insensitively_with_word_boundaries() {
        let rules = vec![
            rule("j galileo", "jGalileo"),
            rule("j. galileo", "jGalileo"),
            rule("o-marky", "omarchy"),
            rule("traccia", "Traccia"),
            rule("cat", "CAT"),
        ];
        assert_eq!(
            apply("Apri J Galileo e J.  Galileo su traccia.", &rules),
            "Apri jGalileo e jGalileo su Traccia."
        );
        assert_eq!(
            apply("caterpillar and cat, plus o-marky!", &rules),
            "caterpillar and CAT, plus omarchy!"
        );
        assert_eq!(apply("l'o-marky è pronto", &rules), "l'omarchy è pronto");
    }

    #[test]
    fn prefers_longest_match_and_does_not_chain_replacements() {
        let rules = vec![
            rule("omarchy", "Omarchy"),
            rule("omarchy mac", "omarchy-mac"),
            rule("o-marky", "omarchy"),
        ];
        assert_eq!(
            apply("omarchy mac and omarchy and o-marky", &rules),
            "omarchy-mac and Omarchy and omarchy"
        );
    }

    #[test]
    fn handles_unicode_accents_and_empty_inputs() {
        let rules = vec![rule("perchè", "perché"), rule("ceccato", "Ceccato")];
        assert_eq!(apply("PERCHÈ ceccato?", &rules), "perché Ceccato?");
        assert_eq!(apply("", &rules), "");
        assert_eq!(apply("unchanged", &[]), "unchanged");
    }
}
