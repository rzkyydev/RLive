//! Makes chat text easier to understand when read aloud.
//!
//! Speech engines read what they are given literally: emoji and symbols are spelled out or skipped
//! unpredictably, `amy_123` becomes "amy underscore 123", links are read character by character,
//! and "yaaaaaaah" or "wkwkwkwkwkwk" take forever. This keeps the words and drops the noise.

/// Longest run of one character that is kept ("yaaaah" -> "yaah").
const MAX_SAME_CHAR: usize = 2;
/// How many times a short repeating chunk is kept ("wkwkwkwk" -> "wkwkwk").
const MAX_CHUNK_REPEATS: usize = 3;

fn is_link(word: &str) -> bool {
    let w = word.to_ascii_lowercase();
    w.starts_with("http://") || w.starts_with("https://") || w.starts_with("www.")
}

fn keep(c: char) -> bool {
    c.is_alphanumeric() || c.is_whitespace() || matches!(c, '.' | ',' | '!' | '?' | ':' | ';' | '\'' | '-' | '%')
}

/// Collapses a repeating chunk of 2-4 characters that occurs more than `MAX_CHUNK_REPEATS` times in a row.
fn shorten_chunks(chars: &[char]) -> Vec<char> {
    let mut out: Vec<char> = Vec::with_capacity(chars.len());
    let mut i = 0;
    while i < chars.len() {
        let mut collapsed = false;
        for len in 2..=4 {
            if i + len * (MAX_CHUNK_REPEATS + 1) > chars.len() {
                break;
            }
            let chunk = &chars[i..i + len];
            let mut repeats = 1;
            while i + (repeats + 1) * len <= chars.len() && &chars[i + repeats * len..i + (repeats + 1) * len] == chunk {
                repeats += 1;
            }
            if repeats > MAX_CHUNK_REPEATS {
                for _ in 0..MAX_CHUNK_REPEATS {
                    out.extend_from_slice(chunk);
                }
                i += repeats * len;
                collapsed = true;
                break;
            }
        }
        if !collapsed {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

pub fn prepare_for_speech(text: &str) -> String {
    // Links first, while they are still intact.
    let without_links: Vec<&str> = text.split_whitespace().map(|w| if is_link(w) { "link" } else { w }).collect();
    let mut cleaned = String::with_capacity(text.len());
    for c in without_links.join(" ").chars() {
        match c {
            '_' | '/' | '\\' | '|' | '~' | '*' | '=' | '+' | '<' | '>' | '[' | ']' | '{' | '}' | '"' | '#' | '@' | '&' | '^' => {
                cleaned.push(' ')
            }
            c if keep(c) => cleaned.push(c),
            // Emoji, symbols and other pictographs: dropped, but they still separate words.
            _ => cleaned.push(' '),
        }
    }

    let mut limited = String::with_capacity(cleaned.len());
    let (mut last, mut run) = (None, 0usize);
    for c in cleaned.chars() {
        run = if Some(c) == last { run + 1 } else { 1 };
        last = Some(c);
        if run <= MAX_SAME_CHAR || c.is_ascii_digit() {
            limited.push(c);
        }
    }

    let shortened: String = shorten_chunks(&limited.chars().collect::<Vec<_>>()).into_iter().collect();
    shortened.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emoji_symbols_and_extra_space_are_dropped() {
        assert_eq!(prepare_for_speech("keren banget 😍🔥🔥  sumpah!!!"), "keren banget sumpah!!");
        assert_eq!(prepare_for_speech("  *** halo ***  "), "halo");
        assert_eq!(prepare_for_speech("😀😀😀"), "");
    }

    #[test]
    fn usernames_and_links_become_speakable() {
        assert_eq!(prepare_for_speech("thanks amy_123_xx"), "thanks amy 123 xx");
        assert_eq!(prepare_for_speech("cek https://example.com/a?b=c dong"), "cek link dong");
        assert_eq!(prepare_for_speech("WWW.site.com bagus"), "link bagus");
        assert_eq!(prepare_for_speech("@amy #fyp"), "amy fyp");
    }

    #[test]
    fn stretched_words_and_repeating_laughter_are_shortened() {
        assert_eq!(prepare_for_speech("yaaaaaaah kokkkkk"), "yaah kokk");
        assert_eq!(prepare_for_speech("wkwkwkwkwkwkwkwk lucu"), "wkwkwk lucu");
        assert_eq!(prepare_for_speech("hahahahahahaha"), "hahaha");
        assert_eq!(prepare_for_speech("halo halo halo halo halo"), "halo halo halo halo halo", "whole words are left alone");
    }

    #[test]
    fn letters_digits_and_sentence_punctuation_survive() {
        assert_eq!(prepare_for_speech("Terima kasih, Budi! Total: 1000 koin (50% off)?"), "Terima kasih, Budi! Total: 1000 koin 50% off ?");
        assert_eq!(prepare_for_speech("café ñandú 日本語"), "café ñandú 日本語");
        assert_eq!(prepare_for_speech("3000000"), "3000000", "long numbers are not shortened");
    }
}
