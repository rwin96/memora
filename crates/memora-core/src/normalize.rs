//! Search normalization for English and Persian text.
//!
//! Combined with an FTS5 `trigram` index, this handles the Persian/English
//! cases that the `unicode61` tokenizer misses. Apply it identically to indexed text and to queries.

const ZWNJ: char = '\u{200C}';

/// Returns the normalized form used for search indexing and matching:
/// Arabic yeh/alef-maksura/kaf → Persian yeh/kaf, Persian and Arabic-Indic
/// digits → ASCII, ZWNJ (half-space) removed, then lowercased.
pub fn search_key(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        let mapped = match ch {
            ZWNJ => continue,
            '\u{064A}' | '\u{0649}' => '\u{06CC}', // ي ى → ی
            '\u{0643}' => '\u{06A9}',              // ك → ک
            '\u{06F0}'..='\u{06F9}' => char::from(b'0' + (ch as u32 - 0x06F0) as u8),
            '\u{0660}'..='\u{0669}' => char::from(b'0' + (ch as u32 - 0x0660) as u8),
            _ => ch,
        };
        out.extend(mapped.to_lowercase());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persian_word_matches_with_or_without_zwnj() {
        assert_eq!(search_key("می\u{200C}خواهم"), search_key("میخواهم"));
    }

    #[test]
    fn arabic_letters_fold_to_persian() {
        assert_eq!(search_key("كتاب يك"), search_key("کتاب یک"));
    }

    #[test]
    fn persian_and_arabic_digits_fold_to_ascii() {
        assert_eq!(search_key("سفارش ۱۲۳۴۵"), "سفارش 12345");
        assert_eq!(search_key("٤٢"), "42");
    }

    #[test]
    fn case_insensitive_english() {
        assert_eq!(search_key("KUBECTL Get"), "kubectl get");
    }

    #[test]
    fn mixed_direction_text_is_preserved_otherwise() {
        assert_eq!(search_key("سلام World"), "سلام world");
    }
}
