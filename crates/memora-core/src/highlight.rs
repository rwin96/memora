//! Locating query matches in original text, for highlighting and snippets.
//!
//! Matching happens on the [`search_key`] form (case-folded, Persian
//! normalized, ZWNJ removed) exactly like the search index, and the matches
//! are mapped back to byte ranges of the original text.

use std::ops::Range;

use crate::normalize::search_key;
use crate::text;

const MAX_RANGES: usize = 64;

/// Query terms in normalized form (whitespace separated, empty ones dropped).
pub fn terms(query: &str) -> Vec<String> {
    query
        .split_whitespace()
        .map(search_key)
        .filter(|t| !t.is_empty())
        .collect()
}

/// Byte ranges of `text` matching any query term, sorted and merged.
pub fn match_ranges(text: &str, query: &str) -> Vec<Range<usize>> {
    let terms = terms(query);
    if terms.is_empty() {
        return Vec::new();
    }
    // Folded text plus, for every folded byte, the original char's byte span.
    let mut folded = String::with_capacity(text.len());
    let mut spans: Vec<(usize, usize)> = Vec::with_capacity(text.len());
    let mut buf = [0u8; 4];
    for (i, ch) in text.char_indices() {
        let key = search_key(ch.encode_utf8(&mut buf));
        let span = (i, i + ch.len_utf8());
        spans.extend(std::iter::repeat_n(span, key.len()));
        folded.push_str(&key);
    }
    let mut ranges: Vec<Range<usize>> = Vec::new();
    for term in &terms {
        for (pos, _) in folded.match_indices(term.as_str()).take(MAX_RANGES) {
            ranges.push(spans[pos].0..spans[pos + term.len() - 1].1);
        }
    }
    ranges.sort_by_key(|r| (r.start, r.end));
    let mut merged: Vec<Range<usize>> = Vec::with_capacity(ranges.len());
    for r in ranges {
        match merged.last_mut() {
            Some(last) if r.start <= last.end => last.end = last.end.max(r.end),
            _ => merged.push(r),
        }
    }
    merged.truncate(MAX_RANGES);
    merged
}

/// One-line preview of `text` that starts shortly before the first match of
/// `query`, so the match is visible. Falls back to the start of the text.
pub fn snippet(text: &str, query: &str, max_chars: usize) -> String {
    let Some(first) = match_ranges(text, query).first().map(|r| r.start) else {
        return text::preview(text, max_chars);
    };
    let lead = (max_chars / 5).max(1);
    let start = text[..first]
        .char_indices()
        .rev()
        .nth(lead - 1)
        .map_or(0, |(i, _)| i);
    if start == 0 {
        return text::preview(text, max_chars);
    }
    format!(
        "…{}",
        text::preview(&text[start..], max_chars.saturating_sub(1))
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matched<'a>(text: &'a str, query: &str) -> Vec<&'a str> {
        match_ranges(text, query)
            .into_iter()
            .map(|r| &text[r])
            .collect()
    }

    #[test]
    fn case_insensitive_ranges_map_to_original_text() {
        assert_eq!(
            matched("Hello hello HELLO", "hello"),
            ["Hello", "hello", "HELLO"]
        );
    }

    #[test]
    fn persian_match_spans_zwnj_and_arabic_letters() {
        assert_eq!(
            matched("من می\u{200C}خواهم", "میخواهم"),
            ["می\u{200C}خواهم"]
        );
        assert_eq!(matched("كتاب", "کتاب"), ["كتاب"]);
        assert_eq!(matched("سفارش ۱۲۳", "123"), ["۱۲۳"]);
    }

    #[test]
    fn multiple_terms_and_merging() {
        assert_eq!(
            matched("kubectl get pods", "get kubectl"),
            ["kubectl", "get"]
        );
        assert_eq!(matched("abcdef", "abc cde"), ["abcde"]);
    }

    #[test]
    fn empty_query_matches_nothing() {
        assert!(match_ranges("text", "   ").is_empty());
    }

    #[test]
    fn snippet_shows_late_match() {
        let text = format!("{} needle tail", "x ".repeat(500));
        let s = snippet(&text, "needle", 40);
        assert!(s.starts_with('…') && s.contains("needle"), "{s}");
        assert_eq!(snippet("short needle", "needle", 40), "short needle");
        assert_eq!(snippet("no match here", "zzz", 40), "no match here");
    }
}
