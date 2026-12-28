//! Media-overlay synchronisation lookups: which audio clip plays at a time,
//! and the time at which a text position is read.

use crate::book::Book;
use crate::location::{BookPosition, CharOffset};

// ---------------------------------------------------------------- media overlay sync

/// Playback position inside a media overlay at a given time.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct OverlayPosition {
    /// Where the clip's text starts. When [`OverlayPosition::anchored`] is
    /// false, it is only the start of the chapter.
    pub position: BookPosition,
    /// Whether the text of the clip was found. It is false for a clip whose
    /// fragment the chapter does not have. A host that turns pages along with
    /// the audio should then stay on the page it is on, not go to
    /// [`OverlayPosition::position`].
    pub anchored: bool,
    /// Index of the active clip inside its overlay.
    pub clip_index: usize,
    /// Archive path of the audio resource.
    pub audio_href: String,
    /// Milliseconds into the active clip.
    pub clip_elapsed_ms: u64,
}

pub(crate) fn overlay_position_at(
    book: &Book,
    chapter_index: usize,
    time_ms: u64,
) -> Option<OverlayPosition> {
    let overlay = book
        .media_overlays
        .iter()
        .find(|o| o.chapter_index == Some(chapter_index))?;
    if overlay.clips.is_empty() {
        return None;
    }
    let mut chosen = overlay.clips.len() - 1;
    for (i, clip) in overlay.clips.iter().enumerate() {
        let end = clip
            .clip_end_ms
            .or_else(|| overlay.clips.get(i + 1).map(|c| c.clip_begin_ms))
            .or(overlay.duration_ms)
            .unwrap_or(u64::MAX);
        if time_ms < clip.clip_begin_ms {
            chosen = i;
            break;
        }
        if time_ms < end {
            chosen = i;
            break;
        }
    }
    let clip = &overlay.clips[chosen];
    Some(OverlayPosition {
        position: BookPosition::new(
            chapter_index,
            clip.char_offset.unwrap_or(CharOffset::new(0)),
        ),
        anchored: clip.char_offset.is_some(),
        clip_index: chosen,
        audio_href: clip.audio_href.clone(),
        clip_elapsed_ms: time_ms.saturating_sub(clip.clip_begin_ms),
    })
}

/// Inverse lookup for tap-to-play: the overlay time at which
/// the text at `position` starts being
/// spoken. The last clip anchored at or before the offset
/// wins; `None` when no clip covers it.
///
/// Not a `Result`: it only reads the media overlay tables built when the book
/// was opened.
pub fn overlay_time_for_offset(book: &Book, position: BookPosition) -> Option<u64> {
    let (chapter_index, char_offset) = (position.chapter_index, position.char_offset);
    let overlay = book
        .media_overlays
        .iter()
        .find(|o| o.chapter_index == Some(chapter_index))?;
    let mut best: Option<u64> = None;
    for clip in &overlay.clips {
        if let Some(offset) = clip.char_offset {
            if offset <= char_offset {
                best = Some(clip.clip_begin_ms);
            }
        }
    }
    best
}

/// Total overlay duration across the book, milliseconds
/// (sum of declared `media:duration`, falling back to the
/// last clip end per overlay).
///
/// Not a `Result`: it only reads the media overlay tables built when the book
/// was opened.
pub fn overlay_total_duration_ms(book: &Book) -> u64 {
    book.media_overlays
        .iter()
        .map(|o| {
            o.duration_ms.unwrap_or_else(|| {
                o.clips
                    .iter()
                    .filter_map(|c| c.clip_end_ms)
                    .max()
                    .unwrap_or(0)
            })
        })
        .sum()
}

impl<'a> crate::book::Chapter<'a> {
    /// Where playback is at `time_ms` in the overlay attached to the chapter:
    /// the clip whose [begin, end) contains the time (a clip without an explicit
    /// end runs to the next clip's begin or the overlay duration). Times before
    /// the first clip resolve to the first clip; times past the end resolve to
    /// the last clip. `None` when the chapter has no overlay or the overlay has
    /// no clips.
    ///
    /// Not a `Result`: it only reads the media overlay tables built when the
    /// book was opened.
    pub fn overlay_position_at(self, time_ms: u64) -> Option<OverlayPosition> {
        overlay_position_at(self.book, self.index, time_ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::{BookParts, ChapterPart};
    use crate::book::{MediaOverlay, OverlayClip, TocEntry};

    fn chapter(href: &str, body: &str) -> ChapterPart {
        ChapterPart {
            href: href.to_string(),
            xhtml: format!("<html><body>{body}</body></html>"),
            linear: true,
            spine_index: 0,
            idref: None,
            semantic_types: Vec::new(),
            continued: false,
            itemref_id: None,
        }
    }

    fn sample_book() -> Book {
        let mut book = BookParts {
            title: "t".to_string(),
            chapters: vec![
                chapter(
                    "c1.xhtml",
                    "<h1 id=\"a\">一章</h1><p>本文<a href=\"c2.xhtml#x\">次へ</a>と<a href=\"https://example.com/\">外</a></p><p><img src=\"i.png\" alt=\"挿絵\"/></p>",
                ),
                chapter("c2.xhtml", "<h1 id=\"x\">二章</h1><p>続き</p>"),
                chapter("c3.xhtml", "<p><img src=\"only.png\" alt=\"\"/></p>"),
            ],
            toc: vec![
                TocEntry {
                    label: "一章".into(),
                    chapter_index: Some(0),
                    char_offset: Some(CharOffset::new(0)),
                    level: 0,
                    ..Default::default()
                },
                TocEntry {
                    label: "二章".into(),
                    chapter_index: Some(1),
                    char_offset: Some(CharOffset::new(0)),
                    level: 0,
                    ..Default::default()
                },
            ],
            ..BookParts::default()
        };
        book.media_overlays.push(MediaOverlay {
            chapter_index: Some(0),
            smil_href: "o.smil".into(),
            duration_ms: Some(10_000),
            clips: vec![
                OverlayClip {
                    fragment: Some("a".into()),
                    char_offset: Some(CharOffset::new(0)),
                    audio_href: "a.mp3".into(),
                    clip_begin_ms: 0,
                    clip_end_ms: Some(4_000),
                },
                OverlayClip {
                    fragment: None,
                    char_offset: Some(CharOffset::new(10)),
                    audio_href: "a.mp3".into(),
                    clip_begin_ms: 4_000,
                    clip_end_ms: None,
                },
            ],
        });
        book.into_book()
    }

    #[test]
    fn overlay_sync_both_ways() {
        let book = sample_book();
        let pos = overlay_position_at(&book, 0, 5_000).unwrap();
        assert_eq!(pos.clip_index, 1);
        assert_eq!(pos.clip_elapsed_ms, 1_000);
        assert_eq!(overlay_position_at(&book, 0, 0).unwrap().clip_index, 0);
        assert_eq!(
            overlay_time_for_offset(&book, BookPosition::new(0, CharOffset::new(12))),
            Some(4_000)
        );
        assert_eq!(overlay_total_duration_ms(&book), 10_000);
        assert!(overlay_position_at(&book, 1, 0).is_none());
    }

    #[test]
    fn a_clip_without_a_place_in_the_text_says_so() {
        let mut book = sample_book();
        let clip = |begin, char_offset| OverlayClip {
            fragment: None,
            char_offset,
            audio_href: "a.mp3".into(),
            clip_begin_ms: begin,
            clip_end_ms: None,
        };
        book.media_overlays = vec![MediaOverlay {
            chapter_index: Some(1),
            smil_href: "c2.smil".into(),
            duration_ms: None,
            clips: vec![clip(0, Some(CharOffset::new(0))), clip(1000, None)],
        }];
        let found = overlay_position_at(&book, 1, 0).unwrap();
        assert!(found.anchored);
        let lost = overlay_position_at(&book, 1, 1000).unwrap();
        assert!(!lost.anchored);
        assert_eq!(lost.position, BookPosition::new(1, CharOffset::new(0)));
    }
}
