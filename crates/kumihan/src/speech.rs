//! Read-aloud text: a chapter split into sentences (with offsets into the
//! chapter text, so a host can highlight while speaking) and SSML built
//! from those sentences.

use crate::book::{chapter_plain_text, Book};
use crate::CharOffset;

/// One sentence of chapter text for text-to-speech, with char
/// offsets into the chapter plain text so the host can
/// highlight while speaking.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct SpeechSegment {
    /// Chapter of the sentence.
    pub chapter_index: usize,
    /// Offset of the first character.
    pub char_start: CharOffset,
    /// Offset after the last character.
    pub char_end: CharOffset,
    /// The sentence.
    pub text: String,
}

/// Longest sentence handed to TTS before splitting at a clause
/// boundary.
const MAX_SPEECH_CHARS: usize = 120;

/// Split one chapter's plain text into sentences.
pub fn speech_segments(book: &Book, chapter_index: usize) -> Vec<SpeechSegment> {
    crate::book::guarded_default(|| {
        let Some(chapter) = book.chapters.get(chapter_index) else {
            return Vec::new();
        };
        speech_segments_text(&chapter_plain_text(chapter), chapter_index)
    })
}

/// Sentence-split plain text (Japanese and English
/// punctuation, closing quotes/brackets kept with their
/// sentence, decimals and ellipses not treated as ends,
/// paragraph breaks end sentences).
pub fn speech_segments_text(plain: &str, chapter_index: usize) -> Vec<SpeechSegment> {
    crate::book::guarded_default(|| {
        let chars: Vec<char> = plain.chars().collect();
        let mut segments = Vec::new();
        let mut start = 0usize;
        let mut i = 0usize;
        let push = |segments: &mut Vec<SpeechSegment>, from: usize, to: usize| {
            // Trim surrounding whitespace, adjusting offsets.
            let mut from = from;
            let mut to = to;
            while from < to && chars[from].is_whitespace() {
                from += 1;
            }
            while to > from && chars[to - 1].is_whitespace() {
                to -= 1;
            }
            if from < to {
                segments.push(SpeechSegment {
                    chapter_index,
                    char_start: CharOffset::new(from),
                    char_end: CharOffset::new(to),
                    text: chars[from..to].iter().collect(),
                });
            }
        };
        while i < chars.len() {
            let c = chars[i];
            if c == '\n' {
                push(&mut segments, start, i);
                start = i + 1;
                i += 1;
                continue;
            }
            let sentence_end = match c {
                '。' | '！' | '？' | '!' | '?' => true,
                '.' => {
                    // Not a decimal point or ellipsis.
                    let prev_digit = i > 0 && chars[i - 1].is_ascii_digit();
                    let next_digit = chars.get(i + 1).is_some_and(|n| n.is_ascii_digit());
                    let next_dot = chars.get(i + 1) == Some(&'.');
                    !(prev_digit && next_digit) && !next_dot
                }
                '…' => {
                    // Ellipsis ends a sentence only before a break
                    // or a closing quote followed by one.
                    matches!(chars.get(i + 1), None | Some('\n'))
                }
                _ => false,
            };
            if sentence_end {
                // Absorb closing quotes/brackets and repeated marks.
                let mut end = i + 1;
                while end < chars.len()
                    && matches!(
                        chars[end],
                        '」' | '』' | '）' | ')' | '】' | '"' | '\'' | '！' | '？' | '!' | '?'
                    )
                {
                    end += 1;
                }
                push(&mut segments, start, end);
                start = end;
                i = end;
                continue;
            }
            // Over-long sentence: split at the last clause boundary
            // within the limit.
            if i - start >= MAX_SPEECH_CHARS && matches!(c, '、' | '，' | ',' | '；' | ';') {
                push(&mut segments, start, i + 1);
                start = i + 1;
            }
            i += 1;
        }
        push(&mut segments, start, chars.len());
        segments
    })
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if (c as u32) < 0x20 && !matches!(c, '\n' | '\t') => {}
            c => out.push(c),
        }
    }
    out
}

/// SSML 1.1 document for one chapter's read-aloud segments.
/// Each sentence is a `<s>` inside a `<p>`, with a short break
/// between sentences. The sentences come from the plain text of
/// the chapter, which keeps the base text of ruby and leaves the
/// readings out.
pub fn chapter_ssml(book: &Book, chapter_index: usize) -> String {
    crate::book::guarded_default(|| {
        let lang = book.metadata.language.as_deref().unwrap_or("ja");
        let mut out = String::new();
        out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        out.push_str(&format!(
        "<speak version=\"1.1\" xmlns=\"http://www.w3.org/2001/10/synthesis\" xml:lang=\"{}\">\n<p>\n",
        xml_escape(lang)
    ));
        for seg in speech_segments(book, chapter_index) {
            out.push_str(&format!(
                "<s>{}</s><break time=\"300ms\"/>\n",
                xml_escape(&seg.text)
            ));
        }
        out.push_str("</p>\n</speak>\n");
        out
    })
}

/// SSML for the whole book, one `<p>` per linear chapter.
pub fn book_ssml(book: &Book) -> String {
    crate::book::guarded_default(|| {
        let lang = book.metadata.language.as_deref().unwrap_or("ja");
        let mut out = String::new();
        out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        out.push_str(&format!(
        "<speak version=\"1.1\" xmlns=\"http://www.w3.org/2001/10/synthesis\" xml:lang=\"{}\">\n",
        xml_escape(lang)
    ));
        for (i, chapter) in book.chapters.iter().enumerate() {
            if !chapter.linear {
                continue;
            }
            out.push_str("<p>\n");
            for seg in speech_segments(book, i) {
                out.push_str(&format!(
                    "<s>{}</s><break time=\"300ms\"/>\n",
                    xml_escape(&seg.text)
                ));
            }
            out.push_str("</p>\n");
        }
        out.push_str("</speak>\n");
        out
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::Chapter;

    fn book_of(xhtml: &str) -> Book {
        Book {
            chapters: vec![Chapter {
                href: "OEBPS/chap1.xhtml".to_string(),
                xhtml: xhtml.to_string(),
                linear: true,
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    #[test]
    fn speech_sentence_splitting() {
        let segments = speech_segments_text(
            "海が見えた。「行こう！」と彼は言った。値は3.5倍である。次は…まだ続く。\n新しい段落です",
            0,
        );
        let texts: Vec<&str> = segments.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(
            texts,
            vec![
                "海が見えた。",
                "「行こう！」",
                "と彼は言った。",
                "値は3.5倍である。",
                "次は…まだ続く。",
                "新しい段落です",
            ]
        );
        // Offsets map back to the plain text.
        assert_eq!(segments[1].char_start, CharOffset::new(6));
    }

    #[test]
    fn ssml_wraps_each_sentence_and_keeps_the_base_text_of_ruby() {
        let book = book_of(
            "<html><body><p>朝が来た。鳥が鳴く！</p><p><ruby>漢字<rt>かんじ</rt></ruby>を書く。</p></body></html>",
        );
        let ssml = chapter_ssml(&book, 0);
        assert!(ssml.contains("xml:lang=\"ja\""));
        assert!(ssml.contains("<s>朝が来た。</s>"));
        assert!(ssml.contains("<s>鳥が鳴く！</s>"));
        assert!(ssml.contains("<s>漢字を書く。</s>"), "{ssml}");
        assert!(!ssml.contains("かんじ"));
        let whole = book_ssml(&book);
        assert!(whole.contains("<p>"));
        assert!(whole.contains("<s>朝が来た。</s>"));
        assert_eq!(chapter_ssml(&book, 9).matches("<s>").count(), 0);
    }

    #[test]
    fn ssml_escapes_markup_and_skips_chapters_outside_the_reading_flow() {
        let mut book = book_of("<html><body><p>A &amp; B &lt;c&gt;。</p></body></html>");
        book.metadata.language = Some("en\"x".to_string());
        book.chapters.push(Chapter {
            href: "OEBPS/chap2.xhtml".to_string(),
            xhtml: "<html><body><p>除く章。</p></body></html>".to_string(),
            linear: false,
            ..Default::default()
        });
        let whole = book_ssml(&book);
        assert!(whole.contains("<s>A &amp; B &lt;c&gt;。</s>"), "{whole}");
        assert!(whole.contains("xml:lang=\"en&quot;x\""), "{whole}");
        assert!(!whole.contains("除く章"));
    }
}
