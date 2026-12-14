//! Reading-experience helpers built on the core types:
//! spread (two-page) placement, reading progress, page-number
//! labels, theme presets, speech (TTS) sentence segmentation
//! and dictionary-lookup context. All pure functions over
//! [`Book`] / [`Page`], so hosts can call them without the
//! layout engine.

use crate::display::Page;
use crate::epub::{chapter_plain_text, Book, NonLinear};
use crate::{CharOffset, Color, LayoutSettings, WritingMode};

// ---------------------------------------------------------------- spread

/// Which way spreads open. Vertical Japanese books open
/// right-to-left (first page on the right); horizontal books
/// open left-to-right.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SpreadDirection {
    /// The first page is on the right.
    RightToLeft,
    /// The first page is on the left.
    LeftToRight,
}

impl SpreadDirection {
    /// Direction implied by a writing mode.
    pub fn for_writing_mode(mode: WritingMode) -> Self {
        match mode {
            WritingMode::Vertical => SpreadDirection::RightToLeft,
            WritingMode::Horizontal => SpreadDirection::LeftToRight,
        }
    }
}

/// Parameters for [`spread_layout`].
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct SpreadOptions {
    /// Width of one page.
    pub page_width: f32,
    /// Height of one page.
    pub page_height: f32,
    /// Gap between the two pages at the gutter.
    pub gutter: f32,
    /// Show the first page (cover) alone before pairing starts.
    pub cover_alone: bool,
    /// Which side the first page is on.
    pub direction: SpreadDirection,
}

impl Default for SpreadOptions {
    fn default() -> Self {
        Self {
            page_width: 1200.0,
            page_height: 1600.0,
            gutter: 0.0,
            cover_alone: true,
            direction: SpreadDirection::RightToLeft,
        }
    }
}

/// One page placed inside a spread (spread-space coordinates,
/// origin top-left, total width `2 * page_width + gutter`).
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct SpreadPlacement {
    /// Index of the page in the laid-out page list.
    pub page_index: usize,
    /// True when the page sits on the left half.
    pub left: bool,
    /// Left edge in spread coordinates.
    pub x: f32,
    /// Top edge in spread coordinates.
    pub y: f32,
    /// Width.
    pub w: f32,
    /// Height.
    pub h: f32,
}

/// One spread: up to two facing pages.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Spread {
    /// Index of the spread, counted from 0.
    pub index: usize,
    /// Page shown on the left, if any.
    pub left_page: Option<usize>,
    /// Page shown on the right, if any.
    pub right_page: Option<usize>,
    /// The pages of the spread with their positions.
    pub placements: Vec<SpreadPlacement>,
}

/// Pair `page_count` pages into spreads. With `cover_alone`,
/// page 0 stands alone on the opening side (right for
/// right-to-left books, left otherwise) and pairing starts at
/// page 1; the final spread may hold a single page.
pub fn spread_layout(page_count: usize, options: &SpreadOptions) -> Vec<Spread> {
    let rtl = options.direction == SpreadDirection::RightToLeft;
    let placement = |page_index: usize, left: bool| SpreadPlacement {
        page_index,
        left,
        x: if left {
            0.0
        } else {
            options.page_width + options.gutter
        },
        y: 0.0,
        w: options.page_width,
        h: options.page_height,
    };
    let mut spreads = Vec::new();
    let mut next = 0usize;
    if options.cover_alone && page_count > 0 {
        // Cover alone on the opening side.
        let left = !rtl;
        spreads.push(Spread {
            index: 0,
            left_page: if left { Some(0) } else { None },
            right_page: if left { None } else { Some(0) },
            placements: vec![placement(0, left)],
        });
        next = 1;
    }
    while next < page_count {
        let first = next;
        let second = (next + 1 < page_count).then_some(next + 1);
        // In reading order the first page of a pair sits on the
        // opening side: right for RTL, left for LTR.
        let (left_page, right_page) = if rtl {
            (second, Some(first))
        } else {
            (Some(first), second)
        };
        let mut placements = vec![placement(first, !rtl)];
        if let Some(second) = second {
            placements.push(placement(second, rtl));
        }
        spreads.push(Spread {
            index: spreads.len(),
            left_page,
            right_page,
            placements,
        });
        next += 2;
    }
    spreads
}

/// Index of the spread containing `page_index`, if any.
pub fn spread_for_page(spreads: &[Spread], page_index: usize) -> Option<usize> {
    spreads
        .iter()
        .position(|s| s.left_page == Some(page_index) || s.right_page == Some(page_index))
}

// ---------------------------------------------------------------- progress

/// Reading position expressed as fractions and remaining counts.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct ReadingProgress {
    /// Chapter of the position.
    pub chapter_index: usize,
    /// Character offset of the position in the chapter.
    pub char_offset: CharOffset,
    /// 0.0..=1.0 within the chapter.
    pub chapter_fraction: f32,
    /// 0.0..=1.0 across the whole book (the chapters in the
    /// reading flow, see [`NonLinear`]).
    pub book_fraction: f32,
    /// Characters before the position in reading order.
    pub chars_before: usize,
    /// Total characters in the chapters of the reading flow.
    pub total_chars: usize,
    /// Characters after the position in the reading flow.
    pub remaining_chars: usize,
    /// Page containing the position, when pages were supplied.
    pub page_index: Option<usize>,
    /// Pages in the book, when pages were supplied.
    pub total_pages: Option<usize>,
    /// Pages after the current one.
    pub remaining_pages: Option<usize>,
}

/// Progress at (`chapter_index`, `char_offset`). Character
/// counts use chapter plain text (ruby readings excluded),
/// matching every other offset in this crate. Non-linear
/// chapters do not count toward the book total; use
/// [`reading_progress_with`] with [`NonLinear::InFlow`] to count
/// them.
pub fn reading_progress(
    book: &Book,
    chapter_index: usize,
    char_offset: CharOffset,
    pages: Option<&[Page]>,
) -> ReadingProgress {
    reading_progress_with(
        book,
        chapter_index,
        char_offset,
        pages,
        NonLinear::OutOfFlow,
    )
}

/// [`reading_progress`] with a choice of how `linear="no"`
/// chapters are counted. Pass the value used for
/// [`crate::LayoutSettings::non_linear`] when `pages` were laid
/// out, so the character totals and the page counts describe the
/// same chapters. With [`NonLinear::InFlow`] every chapter counts
/// toward the totals, and a position inside a non-linear chapter
/// adds its offset to `chars_before` like any other.
pub fn reading_progress_with(
    book: &Book,
    chapter_index: usize,
    char_offset: CharOffset,
    pages: Option<&[Page]>,
    non_linear: NonLinear,
) -> ReadingProgress {
    let chapter_len = book
        .chapters
        .get(chapter_index)
        .map(|c| chapter_plain_text(c).chars().count())
        .unwrap_or(0);
    let char_offset = char_offset.min(CharOffset(chapter_len));
    let mut chars_before = 0usize;
    let mut total_chars = 0usize;
    for (i, chapter) in book.chapters.iter().enumerate() {
        if !non_linear.includes(chapter) {
            continue;
        }
        let len = chapter_plain_text(chapter).chars().count();
        total_chars += len;
        if i < chapter_index {
            chars_before += len;
        }
    }
    let current_linear = book
        .chapters
        .get(chapter_index)
        .map(|c| non_linear.includes(c))
        .unwrap_or(false);
    if current_linear {
        chars_before += char_offset.get();
    }
    let (page_index, total_pages, remaining_pages) = match pages {
        Some(pages) if !pages.is_empty() => {
            let found = pages
                .iter()
                .position(|p| {
                    p.chapter_index == chapter_index
                        && char_offset >= p.char_start
                        && (char_offset < p.char_end || p.char_end == p.char_start)
                })
                .or_else(|| pages.iter().rposition(|p| p.chapter_index == chapter_index));
            let remaining = found.map(|i| pages.len() - 1 - i);
            (found, Some(pages.len()), remaining)
        }
        _ => (None, None, None),
    };
    ReadingProgress {
        chapter_index,
        char_offset,
        chapter_fraction: if chapter_len > 0 {
            char_offset.get() as f32 / chapter_len as f32
        } else {
            0.0
        },
        book_fraction: if total_chars > 0 {
            chars_before as f32 / total_chars as f32
        } else {
            0.0
        },
        chars_before,
        total_chars,
        remaining_chars: total_chars.saturating_sub(chars_before),
        page_index,
        total_pages,
        remaining_pages,
    }
}

// ---------------------------------------------------------------- page labels

/// Where a page label came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum PageLabelSource {
    /// Print page number from the EPUB page-list (incremented
    /// numerically between listed breaks when possible).
    Print,
    /// Sequential number (1-based) because no print number
    /// applies.
    Sequential,
}

/// Display label for one laid-out page.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct PageLabel {
    /// Index of the page in the laid-out page list.
    pub page_index: usize,
    /// The label to show.
    pub label: String,
    /// The page-list label this derives from, when any.
    pub print_label: Option<String>,
    /// Where the label came from.
    pub source: PageLabelSource,
}

/// Labels for `pages`: print page numbers from the book's
/// page-list where declared (numeric labels increment across
/// unlisted pages), sequential numbers elsewhere.
pub fn page_labels(book: &Book, pages: &[Page]) -> Vec<PageLabel> {
    crate::epub::guarded_default(|| {
        // (chapter, offset, label) in document order.
        let mut breaks: Vec<(usize, CharOffset, String)> = book
            .page_list
            .iter()
            .filter_map(|entry| {
                Some((
                    entry.chapter_index?,
                    entry.char_offset.unwrap_or(CharOffset(0)),
                    entry.label.clone(),
                ))
            })
            .collect();
        breaks.sort_by_key(|(chapter, offset, _)| (*chapter, *offset));

        pages
            .iter()
            .enumerate()
            .map(|(page_index, page)| {
                // Latest break at or before this page's last char.
                let page_end = page.char_end.saturating_sub(1).max(page.char_start);
                let applicable = breaks
                    .iter()
                    .enumerate()
                    .rfind(|(_, (chapter, offset, _))| {
                        (*chapter, *offset) <= (page.chapter_index, page_end)
                    });
                match applicable {
                    Some((break_index, (_, _, print))) => {
                        // Pages since the break's own page increment
                        // a trailing number in the print label.
                        let break_page = pages.iter().position(|p| {
                            let (chapter, offset, _) = &breaks[break_index];
                            p.chapter_index == *chapter
                                && *offset >= p.char_start
                                && (*offset < p.char_end || p.char_end == p.char_start)
                        });
                        let delta = break_page.map(|bp| page_index.saturating_sub(bp));
                        let label = match delta {
                            Some(0) | None => print.clone(),
                            Some(delta) => increment_label(print, delta)
                                .unwrap_or_else(|| (page_index + 1).to_string()),
                        };
                        PageLabel {
                            page_index,
                            label,
                            print_label: Some(print.clone()),
                            source: PageLabelSource::Print,
                        }
                    }
                    None => PageLabel {
                        page_index,
                        label: (page_index + 1).to_string(),
                        print_label: None,
                        source: PageLabelSource::Sequential,
                    },
                }
            })
            .collect()
    })
}

/// Add `delta` to a trailing integer in a label (`12` -> `14`,
/// `A-12` -> `A-14`); `None` when there is no trailing number.
fn increment_label(label: &str, delta: usize) -> Option<String> {
    let digits_start = label
        .char_indices()
        .rev()
        .take_while(|(_, c)| c.is_ascii_digit())
        .last()
        .map(|(i, _)| i)?;
    let number: usize = label[digits_start..].parse().ok()?;
    Some(format!("{}{}", &label[..digits_start], number + delta))
}

// ---------------------------------------------------------------- themes

/// Built-in colour themes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ThemePreset {
    /// Dark text on white.
    White,
    /// Brown text on a warm paper colour.
    Sepia,
    /// Light text on a dark grey.
    Dark,
    /// Grey text on black.
    Black,
}

/// A colour set for the reading surface. `text`/`background`
/// apply to [`LayoutSettings`]; `link`/`highlight` are for the
/// host's own chrome and marker colours.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Theme {
    /// Name of the theme, for display.
    pub name: &'static str,
    /// Text colour.
    pub text: Color,
    /// Page background colour.
    pub background: Color,
    /// Link colour.
    pub link: Color,
    /// Highlight (marker) colour.
    pub highlight: Color,
}

impl ThemePreset {
    /// The colours of this preset.
    pub fn theme(self) -> Theme {
        match self {
            ThemePreset::White => Theme {
                name: "white",
                text: Color::rgba(26, 26, 26, 255),
                background: Color::rgba(255, 255, 255, 255),
                link: Color::rgba(6, 69, 173, 255),
                highlight: Color::rgba(255, 235, 120, 255),
            },
            ThemePreset::Sepia => Theme {
                name: "sepia",
                text: Color::rgba(62, 47, 35, 255),
                background: Color::rgba(244, 236, 216, 255),
                link: Color::rgba(122, 74, 33, 255),
                highlight: Color::rgba(240, 210, 140, 255),
            },
            ThemePreset::Dark => Theme {
                name: "dark",
                text: Color::rgba(232, 232, 232, 255),
                background: Color::rgba(26, 26, 30, 255),
                link: Color::rgba(138, 180, 248, 255),
                highlight: Color::rgba(120, 100, 40, 255),
            },
            ThemePreset::Black => Theme {
                name: "black",
                text: Color::rgba(204, 204, 204, 255),
                background: Color::rgba(0, 0, 0, 255),
                link: Color::rgba(120, 160, 230, 255),
                highlight: Color::rgba(90, 76, 30, 255),
            },
        }
    }

    /// Every preset, in the order a picker would list them.
    pub fn all() -> [ThemePreset; 4] {
        [
            ThemePreset::White,
            ThemePreset::Sepia,
            ThemePreset::Dark,
            ThemePreset::Black,
        ]
    }

    /// Parse a preset name (`white`/`sepia`/`dark`/`black`).
    pub fn from_name(name: &str) -> Option<Self> {
        Self::all()
            .into_iter()
            .find(|preset| preset.theme().name == name.to_ascii_lowercase())
    }
}

impl Theme {
    /// A custom theme. Colours are RGBA.
    pub fn new(
        name: &'static str,
        text: Color,
        background: Color,
        link: Color,
        highlight: Color,
    ) -> Self {
        Self {
            name,
            text,
            background,
            link,
            highlight,
        }
    }

    /// Apply text/background colours to layout settings,
    /// overriding book CSS colours so the theme is coherent.
    pub fn apply(&self, settings: &mut LayoutSettings) {
        settings.text_color = Some(self.text.to_array().into());
        settings.background_color = Some(self.background.to_array().into());
        settings.override_css_color = true;
    }
}

// ---------------------------------------------------------------- typography

/// Built-in type-size presets: font size, line pitch and margin
/// as one set, so a host's "small / standard / large" picker
/// stays coherent instead of scaling one value alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum TypographyPreset {
    /// The smallest size.
    Small,
    /// The default size.
    Standard,
    /// A larger size.
    Large,
    /// The largest size.
    ExtraLarge,
}

/// One typography set. Lengths are page-space pixels at the
/// reference page size (1200x1600); `apply` scales them with
/// the actual page width so the same preset reads the same on
/// a phone-sized page and a desktop-sized one.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct Typography {
    /// Name of the set, for display.
    pub name: &'static str,
    /// Font size at the reference page size.
    pub font_size: f32,
    /// Line pitch as a multiple of the font size.
    pub line_pitch_ratio: f32,
    /// Page margin at the reference page size.
    pub margin: f32,
}

impl TypographyPreset {
    /// The size, line pitch and margin of this preset.
    pub fn typography(self) -> Typography {
        match self {
            TypographyPreset::Small => Typography {
                name: "small",
                font_size: 34.0,
                line_pitch_ratio: 1.8,
                margin: 72.0,
            },
            TypographyPreset::Standard => Typography {
                name: "standard",
                font_size: 42.0,
                line_pitch_ratio: 1.9,
                margin: 90.0,
            },
            TypographyPreset::Large => Typography {
                name: "large",
                font_size: 52.0,
                line_pitch_ratio: 1.9,
                margin: 96.0,
            },
            TypographyPreset::ExtraLarge => Typography {
                name: "extra-large",
                font_size: 64.0,
                line_pitch_ratio: 2.0,
                margin: 108.0,
            },
        }
    }

    /// Every preset, in the order a picker would list them.
    pub fn all() -> [TypographyPreset; 4] {
        [
            TypographyPreset::Small,
            TypographyPreset::Standard,
            TypographyPreset::Large,
            TypographyPreset::ExtraLarge,
        ]
    }

    /// Parse a preset name (`small`/`standard`/`large`/
    /// `extra-large`).
    pub fn from_name(name: &str) -> Option<Self> {
        Self::all()
            .into_iter()
            .find(|preset| preset.typography().name == name.to_ascii_lowercase())
    }
}

impl Typography {
    /// A custom typography set (see the field docs for the units).
    pub fn new(name: &'static str, font_size: f32, line_pitch_ratio: f32, margin: f32) -> Self {
        Self {
            name,
            font_size,
            line_pitch_ratio,
            margin,
        }
    }

    /// Apply font size, line pitch and margin to layout
    /// settings, scaled by page width against the 1200px
    /// reference. Page size, writing mode, theme colours and
    /// highlights are left untouched.
    pub fn apply(&self, settings: &mut LayoutSettings) {
        let scale = (settings.page_width / 1200.0).clamp(0.25, 4.0);
        settings.font_size = self.font_size * scale;
        settings.line_pitch = Some(settings.font_size * self.line_pitch_ratio);
        settings.margin = self.margin * scale;
    }
}

// ---------------------------------------------------------------- speech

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
    crate::epub::guarded_default(|| {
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
    crate::epub::guarded_default(|| {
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
                    char_start: CharOffset(from),
                    char_end: CharOffset(to),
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

// ---------------------------------------------------------------- dictionary

/// Selection plus surrounding context for dictionary lookup.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct DictionaryContext {
    /// Chapter of the selection.
    pub chapter_index: usize,
    /// Offset of the first selected character.
    pub selection_start: CharOffset,
    /// Offset after the last selected character.
    pub selection_end: CharOffset,
    /// The selected text.
    pub selected: String,
    /// Text just before the selection (within the context window).
    pub before: String,
    /// Text just after the selection (within the context window).
    pub after: String,
    /// `before + selected + after`.
    pub context: String,
    /// Offset of the first character of `context`.
    pub context_start: CharOffset,
    /// Offset after the last character of `context`.
    pub context_end: CharOffset,
}

/// Context around a selection (`char_start..char_end` in one
/// chapter), `context_chars` on each side, clamped to the
/// chapter. A caret (empty selection) returns the surrounding
/// text with an empty `selected`.
pub fn dictionary_context(
    book: &Book,
    chapter_index: usize,
    char_start: CharOffset,
    char_end: CharOffset,
    context_chars: usize,
) -> Option<DictionaryContext> {
    crate::epub::guarded_default(|| {
        let chapter = book.chapters.get(chapter_index)?;
        let plain: Vec<char> = chapter_plain_text(chapter).chars().collect();
        let (lo, hi) = (
            char_start.min(char_end).get().min(plain.len()),
            char_start.max(char_end).get().min(plain.len()),
        );
        let context_start = lo.saturating_sub(context_chars);
        let context_end = hi.saturating_add(context_chars).min(plain.len());
        let selected: String = plain[lo..hi].iter().collect();
        let before: String = plain[context_start..lo].iter().collect();
        let after: String = plain[hi..context_end].iter().collect();
        Some(DictionaryContext {
            chapter_index,
            selection_start: CharOffset(lo),
            selection_end: CharOffset(hi),
            context: format!("{before}{selected}{after}"),
            selected,
            before,
            after,
            context_start: CharOffset(context_start),
            context_end: CharOffset(context_end),
        })
    })
}

// ---------------------------------------------------------------- pace

/// Reading speed learned from page turns, for remaining-time
/// estimates. The rules are Hayate Reader's, so estimates agree: speed is characters per
/// minute (page size varies with font size, so pages are not
/// a unit), learned only from pages that stayed on screen
/// long enough to read but not so long the reader was away,
/// and only at plausible speeds.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct ReadingPace {
    /// Characters read per minute.
    pub chars_per_minute: f32,
    /// Average characters per page turn.
    pub chars_per_page: f32,
    /// How many page turns the pace is learned from.
    pub samples: u64,
}

/// Speed assumed until the reader's own pace is learned.
pub const DEFAULT_PACE_CHARS_PER_MINUTE: f32 = 500.0;
/// Page size assumed when the screen page has no counted text.
pub const DEFAULT_PACE_CHARS_PER_PAGE: f32 = 400.0;
/// Pages learned before the pace counts as the reader's own.
pub const PACE_PAGES_TO_LEARN: u64 = 5;

const MIN_PAGE_MS: u64 = 2_000;
const MAX_PAGE_MS: u64 = 10 * 60_000;
const MIN_CHARS_PER_MINUTE: f32 = 60.0;
const MAX_CHARS_PER_MINUTE: f32 = 3_000.0;

impl Default for ReadingPace {
    fn default() -> Self {
        Self {
            chars_per_minute: DEFAULT_PACE_CHARS_PER_MINUTE,
            chars_per_page: DEFAULT_PACE_CHARS_PER_PAGE,
            samples: 0,
        }
    }
}

/// Whether a page of `chars` characters shown for `ms`
/// milliseconds counts as read: too brief is a skip, too
/// long is time away, and an implausible speed is skimming
/// or a stopped clock. The same test gates both pace
/// learning and read-character counting in the host.
pub fn is_read_page(chars: usize, ms: u64) -> bool {
    if chars == 0 || !(MIN_PAGE_MS..=MAX_PAGE_MS).contains(&ms) {
        return false;
    }
    let speed = chars as f32 / (ms as f32 / 60_000.0);
    (MIN_CHARS_PER_MINUTE..=MAX_CHARS_PER_MINUTE).contains(&speed)
}

impl ReadingPace {
    /// Restore a saved pace, falling back to the default when
    /// any value is outside the plausible range.
    pub fn from_saved(chars_per_minute: f32, chars_per_page: f32, samples: u64) -> Self {
        let valid = chars_per_minute.is_finite()
            && (MIN_CHARS_PER_MINUTE..=MAX_CHARS_PER_MINUTE).contains(&chars_per_minute)
            && chars_per_page.is_finite()
            && (1.0..=100_000.0).contains(&chars_per_page);
        if valid {
            Self {
                chars_per_minute,
                chars_per_page,
                samples,
            }
        } else {
            Self::default()
        }
    }

    /// Learn from a page that was just turned away from.
    /// Returns whether the page counted (see [`is_read_page`]).
    /// Early pages move the average most, so the estimate
    /// leaves the default quickly; later pages smooth over
    /// roughly ten pages.
    pub fn learn_from_page(&mut self, chars: usize, ms: u64) -> bool {
        if !is_read_page(chars, ms) {
            return false;
        }
        let speed = chars as f32 / (ms as f32 / 60_000.0);
        let weight = (1.0 / (self.samples as f32 + 1.0)).max(0.1);
        self.chars_per_minute += (speed - self.chars_per_minute) * weight;
        self.chars_per_page += (chars as f32 - self.chars_per_page) * weight;
        self.samples += 1;
        true
    }

    /// Whether the pace is learned from the reader's own page turns, not the assumed default.
    pub fn is_learned(&self) -> bool {
        self.samples >= PACE_PAGES_TO_LEARN
    }

    /// Minutes to read `pages` more pages, rounded up to whole
    /// minutes (at least one when any page remains).
    /// `chars_on_screen` is the current page's character count
    /// when known: the remaining pages are counted in the
    /// current layout, so its density is the right one.
    pub fn minutes_left(&self, pages: usize, chars_on_screen: Option<usize>) -> u64 {
        if pages == 0 {
            return 0;
        }
        let per_page = match chars_on_screen {
            Some(chars) if chars > 0 => chars as f32,
            _ => self.chars_per_page,
        };
        let minutes = (pages as f32 * per_page / self.chars_per_minute).ceil();
        if minutes.is_finite() && minutes >= 1.0 {
            minutes as u64
        } else {
            1
        }
    }
}

/// Pages after the ones on screen within a chapter
/// (`pane_count` is 2 in spread display, else 1).
pub fn pages_left_in_chapter(
    page_in_chapter: usize,
    pane_count: usize,
    total_pages_in_chapter: usize,
) -> usize {
    total_pages_in_chapter.saturating_sub(page_in_chapter + pane_count.max(1))
}

/// Pages after the ones on screen within the whole book.
pub fn pages_left_in_book(current_page: usize, pane_count: usize, total_pages: usize) -> usize {
    total_pages.saturating_sub(current_page + pane_count.max(1))
}

/// Split a minute count into (hours, minutes) for display.
pub fn split_minutes(minutes: u64) -> (u64, u64) {
    (minutes / 60, minutes % 60)
}

// ---------------------------------------------------------------- contrast

/// WCAG AA contrast floor for body text.
pub const MIN_READABLE_CONTRAST: f32 = 4.5;
/// WCAG AA contrast floor for UI components (borders, icons).
pub const MIN_COMPONENT_CONTRAST: f32 = 3.0;
/// Text contrast floor under a more-contrast preference (AAA).
pub const MORE_READABLE_CONTRAST: f32 = 7.0;
/// Component contrast floor under a more-contrast preference.
pub const MORE_COMPONENT_CONTRAST: f32 = 4.5;

/// WCAG relative luminance of an RGBA colour, 0 (black) to
/// 1 (white). Alpha is ignored: theme colours are opaque.
pub fn relative_luminance(color: Color) -> f32 {
    let channel = |value: u8| {
        let s = value as f32 / 255.0;
        if s <= 0.03928 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(color.r) + 0.7152 * channel(color.g) + 0.0722 * channel(color.b)
}

/// WCAG contrast ratio between two colours, 1 to 21.
pub fn contrast_ratio(a: Color, b: Color) -> f32 {
    let (light, dark) = {
        let (x, y) = (relative_luminance(a), relative_luminance(b));
        if x >= y {
            (x, y)
        } else {
            (y, x)
        }
    };
    (light + 0.05) / (dark + 0.05)
}

/// Whether light text and dark native controls suit this
/// background.
pub fn is_dark_background(color: Color) -> bool {
    relative_luminance(color) < 0.4
}

impl Theme {
    /// Contrast of body text against the background.
    pub fn text_contrast(&self) -> f32 {
        contrast_ratio(self.background, self.text)
    }

    /// Contrast of link colour against the background.
    pub fn link_contrast(&self) -> f32 {
        contrast_ratio(self.background, self.link)
    }

    /// Whether text and links both meet `minimum` contrast
    /// (the custom-theme editor warns below
    /// [`MIN_READABLE_CONTRAST`] but keeps the chosen colours).
    pub fn is_readable(&self, minimum: f32) -> bool {
        self.text_contrast() >= minimum && self.link_contrast() >= minimum
    }
}

// ---------------------------------------------------------------- display presets

/// How the page width is chosen, as in the host's display
/// settings. The host turns this into a concrete
/// `page_width`; the core only carries the choice in presets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum PageWidthMode {
    /// The book's own shape.
    Book,
    /// The window's width (line length still capped).
    Window,
}

/// The display values a named preset captures: font, size,
/// line height, letter spacing, margins, page width, spread
/// and ruby visibility. Theme, writing mode and spread shift
/// are deliberately excluded, as in Hayate Reader, so
/// switching presets never changes brightness or per-book
/// choices. Lengths are in the host's display units.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct DisplayValues {
    /// Font family name.
    pub font_family: String,
    /// Installed-font family chosen on this device; wins over
    /// `font_family` when non-empty.
    pub custom_font: String,
    /// Font size.
    pub font_size: f32,
    /// Line height as a multiple of the font size.
    pub line_height: f32,
    /// Extra letter spacing in em.
    pub letter_spacing_em: f32,
    /// Page margin.
    pub margin: f32,
    /// Gutter between the two pages of a spread.
    pub gutter: f32,
    /// How wide a page is.
    pub page_width: PageWidthMode,
    /// Whether to show two pages side by side.
    pub spread: bool,
    /// Whether ruby readings are shown.
    pub show_ruby: bool,
}

impl Default for DisplayValues {
    /// Hayate Reader's initial display values: the book's own
    /// font, 18 px text at line height 1.8, 32 px margins, no
    /// gutter, the book's page width, single pages, ruby shown.
    fn default() -> Self {
        Self {
            font_family: String::new(),
            custom_font: String::new(),
            font_size: 18.0,
            line_height: 1.8,
            letter_spacing_em: 0.0,
            margin: 32.0,
            gutter: 0.0,
            page_width: PageWidthMode::Book,
            spread: false,
            show_ruby: true,
        }
    }
}

impl DisplayPreset {
    /// A named preset. Use [`normalize_display_preset_name`] on
    /// `name` first when it comes from user input.
    pub fn new(id: impl Into<String>, name: impl Into<String>, values: DisplayValues) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            values,
        }
    }
}

impl DisplayValues {
    /// Write the typesetting values into layout settings.
    /// Page-width mode and spread are host geometry and are
    /// not written. Non-finite or non-positive sizes are
    /// ignored rather than typeset.
    pub fn apply(&self, settings: &mut LayoutSettings) {
        if !self.custom_font.is_empty() {
            settings.font_family = self.custom_font.clone();
        } else if !self.font_family.is_empty() {
            settings.font_family = self.font_family.clone();
        }
        if self.font_size.is_finite() && self.font_size > 0.0 {
            settings.font_size = self.font_size;
        }
        if self.line_height.is_finite() && self.line_height > 0.0 {
            settings.line_pitch = Some(settings.font_size * self.line_height);
        }
        if self.letter_spacing_em.is_finite() {
            settings.letter_spacing = settings.font_size * self.letter_spacing_em;
        }
        if self.margin.is_finite() && self.margin >= 0.0 {
            settings.margin = self.margin;
        }
        if self.gutter.is_finite() && self.gutter >= 0.0 {
            settings.gutter = self.gutter;
        }
        settings.ruby_visible = self.show_ruby;
    }
}

/// A named set of display values ("novel": serif, spread,
/// narrow margins; "technical": sans, single page, wide
/// line height).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct DisplayPreset {
    /// Stable identifier of the preset.
    pub id: String,
    /// Name to show.
    pub name: String,
    /// The values the preset sets.
    pub values: DisplayValues,
}

/// Most named display presets kept, as in the host.
pub const MAX_DISPLAY_PRESETS: usize = 20;
/// Longest preset name kept, in characters.
pub const MAX_DISPLAY_PRESET_NAME_CHARS: usize = 40;

/// Trim, collapse whitespace and cap a preset name.
pub fn normalize_display_preset_name(name: &str) -> String {
    name.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(MAX_DISPLAY_PRESET_NAME_CHARS)
        .collect()
}

/// Append a preset; returns false (keeping the list) when it
/// is full or the name cleans to empty.
pub fn add_display_preset(
    presets: &mut Vec<DisplayPreset>,
    id: String,
    name: &str,
    values: DisplayValues,
) -> bool {
    let name = normalize_display_preset_name(name);
    if presets.len() >= MAX_DISPLAY_PRESETS || name.is_empty() {
        return false;
    }
    presets.push(DisplayPreset { id, name, values });
    true
}

/// Rename a preset; an empty cleaned name keeps the old one.
pub fn rename_display_preset(presets: &mut [DisplayPreset], id: &str, name: &str) -> bool {
    let name = normalize_display_preset_name(name);
    if name.is_empty() {
        return false;
    }
    match presets.iter_mut().find(|preset| preset.id == id) {
        Some(preset) => {
            preset.name = name;
            true
        }
        None => false,
    }
}

/// Replace a preset's values, keeping its name.
pub fn overwrite_display_preset(
    presets: &mut [DisplayPreset],
    id: &str,
    values: DisplayValues,
) -> bool {
    match presets.iter_mut().find(|preset| preset.id == id) {
        Some(preset) => {
            preset.values = values;
            true
        }
        None => false,
    }
}

/// Remove the preset with `id`. Returns whether one was removed.
pub fn delete_display_preset(presets: &mut Vec<DisplayPreset>, id: &str) -> bool {
    let before = presets.len();
    presets.retain(|preset| preset.id != id);
    presets.len() != before
}

/// The first preset whose values equal the current display,
/// for showing which preset is in use.
pub fn matching_display_preset<'a>(
    presets: &'a [DisplayPreset],
    current: &DisplayValues,
) -> Option<&'a DisplayPreset> {
    presets.iter().find(|preset| &preset.values == current)
}

// ---------------------------------------------------------------- excerpt

/// Characters kept in a bookmark excerpt.
pub const MAX_EXCERPT_CHARS: usize = 60;

/// One line of excerpt text: whitespace runs collapsed, ends
/// trimmed, capped at `max_chars` with an ellipsis.
pub fn tidy_excerpt(text: &str, max_chars: usize) -> String {
    let tidied = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if tidied.chars().count() > max_chars {
        let kept: String = tidied.chars().take(max_chars).collect();
        format!("{kept}…")
    } else {
        tidied
    }
}

/// The words a page starts with, from a character offset in
/// its chapter, for telling bookmarks apart in a list.
/// Ruby readings are excluded, as in every offset here.
pub fn page_excerpt(book: &Book, chapter_index: usize, char_offset: CharOffset) -> String {
    crate::epub::guarded_default(|| {
        let Some(chapter) = book.chapters.get(chapter_index) else {
            return String::new();
        };
        let plain = chapter_plain_text(chapter);
        let rest: String = plain.chars().skip(char_offset.get()).collect();
        tidy_excerpt(&rest, MAX_EXCERPT_CHARS)
    })
}

/// Whether a heading only numbers its section (「五」,
/// "Chapter 3") and names nothing a reader would recognise.
pub fn is_weak_heading_label(label: &str) -> bool {
    let mut rest = label.to_string();
    for word in ["part", "chapter", "section", "book", "volume", "vol", "no"] {
        // Whole-word removal only, so titles like "Rain" stay.
        let lower = rest.to_ascii_lowercase();
        let mut cleaned = String::new();
        let mut at = 0usize;
        while let Some(found) = lower[at..].find(word) {
            let start = at + found;
            let end = start + word.len();
            let before_ok = start == 0
                || !lower[..start]
                    .chars()
                    .next_back()
                    .is_some_and(|c| c.is_alphanumeric());
            let after_ok = end >= lower.len()
                || !lower[end..]
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_alphanumeric());
            if before_ok && after_ok {
                cleaned.push_str(&rest[at..start]);
                at = end;
            } else {
                cleaned.push_str(&rest[at..end]);
                at = end;
            }
        }
        cleaned.push_str(&rest[at..]);
        rest = cleaned;
    }
    rest.chars().all(|c| {
        c.is_whitespace()
            || c.is_ascii_digit()
            || "０１２３４５６７８９一二三四五六七八九十百千万零壱弐参第章話節巻篇編部回幕其之の.．,、・:：;；()（）「」『』［］[]{}<>-‐―ー〜~"
                .contains(c)
    })
}

/// Heading for a bookmark list entry: the governing table of
/// contents label, with its parent prepended when the label
/// only numbers the section (「上 › 五」), capped like the
/// host's bookmark labels.
pub fn bookmark_heading(
    book: &Book,
    chapter_index: usize,
    char_offset: CharOffset,
) -> Option<String> {
    crate::epub::guarded_default(|| {
        let path = crate::catalog::toc_path_at(book, chapter_index, char_offset);
        let label = path.last()?.label.trim().to_string();
        if label.is_empty() {
            return None;
        }
        let heading = if is_weak_heading_label(&label) && path.len() >= 2 {
            let parent = path[path.len() - 2].label.trim();
            if parent.is_empty() {
                label
            } else {
                format!("{parent} › {label}")
            }
        } else {
            label
        };
        Some(heading.chars().take(48).collect())
    })
}

/// Longest selection turned into a search query, in
/// characters. Longer selections are not truncated: searching
/// for half the selected sentence would answer a different
/// question than the reader asked.
pub const MAX_SELECTION_QUERY_CHARS: usize = 100;

/// Search query from selected text: ends trimmed, interior
/// line breaks (with surrounding spaces) collapsed to one
/// space for the one-line search field. `None` when empty
/// or over [`MAX_SELECTION_QUERY_CHARS`]. The selection is
/// expected to exclude ruby readings already, as
/// `Engine::selected_text` does.
pub fn query_from_selection(text: &str) -> Option<String> {
    let trimmed = text.trim();
    let mut query = String::new();
    let mut chars = trimmed.chars().peekable();
    while let Some(c) = chars.next() {
        if matches!(c, '\r' | '\n' | '\u{2028}' | '\u{2029}') {
            while chars.peek().is_some_and(|next| {
                matches!(
                    next,
                    ' ' | '\t' | '\u{3000}' | '\r' | '\n' | '\u{2028}' | '\u{2029}'
                )
            }) {
                chars.next();
            }
            // Spaces before the break were already copied;
            // collapse the run to a single space.
            while query.ends_with([' ', '\t', '\u{3000}']) {
                query.pop();
            }
            query.push(' ');
        } else {
            query.push(c);
        }
    }
    let query = query.trim().to_string();
    if query.is_empty() || query.chars().count() > MAX_SELECTION_QUERY_CHARS {
        None
    } else {
        Some(query)
    }
}

// ---------------------------------------------------------------- pane geometry

/// Narrowest book-shaped pane, in host display units. A low
/// window would otherwise make the page too thin to read;
/// the pane widens to this, never past the container.
pub const MIN_BOOK_PANE_WIDTH: f32 = 360.0;
/// Longest horizontal line, in characters, at window width.
pub const MAX_LINE_CHARS: f32 = 40.0;
/// Narrowest spread gutter for horizontal text, in
/// characters, so facing lines do not read as one line.
pub const MIN_HORIZONTAL_GUTTER_CHARS: f32 = 2.0;

const REFLOW_PAGE_ASPECT: f32 = 0.7;

/// Width of one reflow pane inside a container: the book's
/// shape (aspect 0.7, at least [`MIN_BOOK_PANE_WIDTH`]) or
/// the window's width capped at `max_width`, always within
/// the container share of `pane_count` panes.
pub fn reflow_pane_width(
    container_width: f32,
    container_height: f32,
    pane_count: usize,
    mode: PageWidthMode,
    max_width: Option<f32>,
) -> f32 {
    if !container_width.is_finite() || container_width <= 0.0 {
        return 0.0;
    }
    let share = container_width / pane_count.max(1) as f32;
    match mode {
        PageWidthMode::Book => {
            let shaped = (container_height.max(0.0) * REFLOW_PAGE_ASPECT).max(MIN_BOOK_PANE_WIDTH);
            share.min(shaped)
        }
        PageWidthMode::Window => match max_width {
            Some(max) if max.is_finite() && max > 0.0 => share.min(max),
            _ => share,
        },
    }
}

/// Widest pane at window width: horizontal lines cap at
/// [`MAX_LINE_CHARS`] characters plus the side margins;
/// vertical text needs no cap (a wider page only holds more
/// columns). `None` means uncapped.
pub fn max_pane_width(
    mode: WritingMode,
    font_size: f32,
    letter_spacing_em: f32,
    left_margin: f32,
    right_margin: f32,
) -> Option<f32> {
    match mode {
        WritingMode::Vertical => None,
        WritingMode::Horizontal => Some(
            MAX_LINE_CHARS * font_size * (1.0 + letter_spacing_em) + left_margin + right_margin,
        ),
    }
}

/// Effective spread gutter: horizontal text keeps at least
/// [`MIN_HORIZONTAL_GUTTER_CHARS`] characters between facing
/// pages even when the setting is 0.
pub fn spread_gutter(mode: WritingMode, gutter: f32, font_size: f32) -> f32 {
    match mode {
        WritingMode::Horizontal => gutter.max(MIN_HORIZONTAL_GUTTER_CHARS * font_size),
        WritingMode::Vertical => gutter,
    }
}

/// Whether a spread is typeset as one continuous page:
/// vertical text with a zero gutter.
pub fn joins_spread(mode: WritingMode, gutter: f32) -> bool {
    mode == WritingMode::Vertical && gutter == 0.0
}

// ---------------------------------------------------------------- book position

/// Whole-book page position for a position slider, while
/// some chapters are not laid out yet: measured chapters use
/// their real page count, the rest an estimate (the mean of
/// the measured chapters), so the total settles as layout
/// catches up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct PageProgress {
    /// Page in the whole book, 0-based, clamped into range.
    pub current_page: usize,
    /// Pages in the whole book (measured, or estimated while `is_page_count_complete` is false).
    pub total_pages: usize,
    /// False while any chapter count is still an estimate.
    pub is_page_count_complete: bool,
}

/// Estimated pages for an unmeasured chapter: the rounded
/// mean of the measured chapters, at least one.
pub fn estimate_pages_per_chapter(counts: &[Option<usize>]) -> usize {
    let measured: Vec<usize> = counts.iter().flatten().copied().collect();
    if measured.is_empty() {
        return 1;
    }
    let mean = measured.iter().sum::<usize>() as f32 / measured.len() as f32;
    (mean.round() as usize).max(1)
}

/// Where a chapter page sits in the whole book. `counts` is
/// parallel to chapters; `None` (or a short slice) means not
/// laid out yet. Every chapter below `total_chapters` is
/// counted, so the caller decides how `linear="no"` chapters
/// take part: pass counts laid out with the same
/// [`crate::LayoutSettings::non_linear`] it uses elsewhere
/// (with the default, give the non-linear chapters no pages and
/// skip them in the numbering).
pub fn compute_book_position(
    counts: &[Option<usize>],
    total_chapters: usize,
    chapter_index: usize,
    page_in_chapter: usize,
) -> PageProgress {
    let estimate = estimate_pages_per_chapter(counts);
    let mut total_pages = 0usize;
    let mut current_page = page_in_chapter;
    let mut measured_chapters = 0usize;
    for i in 0..total_chapters {
        let measured = counts.get(i).copied().flatten();
        if measured.is_some() {
            measured_chapters += 1;
        }
        let count = measured.unwrap_or(estimate);
        if i < chapter_index {
            current_page += count;
        }
        total_pages += count;
    }
    PageProgress {
        current_page: current_page.min(total_pages.saturating_sub(1)),
        total_pages,
        is_page_count_complete: total_chapters > 0 && measured_chapters == total_chapters,
    }
}

/// Inverse of [`compute_book_position`]: the chapter and
/// page-in-chapter a whole-book page falls in, with the same
/// estimates. Past the end resolves to the last chapter with
/// page `usize::MAX` (its last page, count unknown here);
/// `None` only when the book has no chapters.
pub fn locate_book_page(
    counts: &[Option<usize>],
    total_chapters: usize,
    global_page: usize,
) -> Option<(usize, usize)> {
    if total_chapters == 0 {
        return None;
    }
    let estimate = estimate_pages_per_chapter(counts);
    let mut remaining = global_page;
    for i in 0..total_chapters {
        let count = counts.get(i).copied().flatten().unwrap_or(estimate);
        if remaining < count {
            return Some((i, remaining));
        }
        remaining -= count;
    }
    Some((total_chapters - 1, usize::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::epub::{Chapter, TocEntry};
    use crate::BookPosition;

    fn book_with_chapters(texts: &[&str]) -> Book {
        Book {
            title: "作例".to_string(),
            chapters: texts
                .iter()
                .enumerate()
                .map(|(i, text)| Chapter {
                    href: format!("chap{i}.xhtml"),
                    xhtml: format!("<html><body><p>{text}</p></body></html>"),
                    linear: true,
                    spine_index: i,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }
    }

    fn page(chapter_index: usize, char_start: usize, char_end: usize) -> Page {
        Page {
            width: 1200.0,
            height: 1600.0,
            items: Vec::new(),
            links: Vec::new(),
            chapter_index,
            char_start: CharOffset(char_start),
            char_end: CharOffset(char_end),
            vertical: true,
            background: None,
        }
    }

    #[test]
    fn spread_right_to_left_with_cover() {
        let options = SpreadOptions {
            page_width: 100.0,
            page_height: 150.0,
            gutter: 10.0,
            cover_alone: true,
            direction: SpreadDirection::RightToLeft,
        };
        let spreads = spread_layout(6, &options);
        assert_eq!(spreads.len(), 4);
        // Cover alone on the right.
        assert_eq!(spreads[0].right_page, Some(0));
        assert_eq!(spreads[0].left_page, None);
        // Then pairs: earlier page right, later page left.
        assert_eq!(
            (spreads[1].right_page, spreads[1].left_page),
            (Some(1), Some(2))
        );
        assert_eq!(
            (spreads[2].right_page, spreads[2].left_page),
            (Some(3), Some(4))
        );
        assert_eq!(
            (spreads[3].right_page, spreads[3].left_page),
            (Some(5), None)
        );
        let placement = spreads[1]
            .placements
            .iter()
            .find(|p| p.page_index == 1)
            .unwrap();
        assert_eq!(placement.x, 110.0);
        assert_eq!(spread_for_page(&spreads, 4), Some(2));
    }

    #[test]
    fn spread_left_to_right_without_cover() {
        let options = SpreadOptions {
            cover_alone: false,
            direction: SpreadDirection::LeftToRight,
            ..Default::default()
        };
        let spreads = spread_layout(3, &options);
        assert_eq!(spreads.len(), 2);
        assert_eq!(
            (spreads[0].left_page, spreads[0].right_page),
            (Some(0), Some(1))
        );
        assert_eq!(
            (spreads[1].left_page, spreads[1].right_page),
            (Some(2), None)
        );
        assert!(spread_layout(0, &options).is_empty());
    }

    #[test]
    fn progress_fractions_and_remaining() {
        let book = book_with_chapters(&["あいうえお", "かきくけこさしすせそ"]);
        let pages = vec![page(0, 0, 5), page(1, 0, 5), page(1, 5, 10)];
        let progress = reading_progress(&book, 1, CharOffset(5), Some(&pages));
        assert_eq!(progress.total_chars, 15);
        assert_eq!(progress.chars_before, 10);
        assert_eq!(progress.remaining_chars, 5);
        assert!((progress.chapter_fraction - 0.5).abs() < 0.001);
        assert!((progress.book_fraction - 10.0 / 15.0).abs() < 0.001);
        assert_eq!(progress.page_index, Some(2));
        assert_eq!(progress.remaining_pages, Some(0));
    }

    #[test]
    fn page_labels_print_and_sequential() {
        let mut book = book_with_chapters(&["あいうえおかきくけこ"]);
        let pages = vec![page(0, 0, 3), page(0, 3, 6), page(0, 6, 10)];
        // No page-list: sequential.
        let labels = page_labels(&book, &pages);
        assert_eq!(labels[1].label, "2");
        assert_eq!(labels[1].source, PageLabelSource::Sequential);
        // Print break "12" on the second page increments.
        book.page_list = vec![TocEntry {
            label: "12".to_string(),
            href: "chap0.xhtml".to_string(),
            chapter_index: Some(0),
            char_offset: Some(CharOffset(3)),
            ..Default::default()
        }];
        let labels = page_labels(&book, &pages);
        assert_eq!(labels[0].label, "1");
        assert_eq!(labels[0].source, PageLabelSource::Sequential);
        assert_eq!(labels[1].label, "12");
        assert_eq!(labels[2].label, "13");
        assert_eq!(labels[2].print_label.as_deref(), Some("12"));
        assert_eq!(labels[2].source, PageLabelSource::Print);
    }

    #[test]
    fn theme_presets_apply() {
        let mut settings = LayoutSettings::default();
        ThemePreset::Sepia.theme().apply(&mut settings);
        assert_eq!(
            settings.background_color,
            Some(Color::rgba(244, 236, 216, 255))
        );
        assert!(settings.override_css_color);
        assert_eq!(ThemePreset::from_name("dark"), Some(ThemePreset::Dark));
        assert_eq!(ThemePreset::from_name("nope"), None);
        assert_eq!(ThemePreset::all().len(), 4);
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
        assert_eq!(segments[1].char_start, CharOffset(6));
    }

    #[test]
    fn dictionary_context_clamps() {
        let book = book_with_chapters(&["朝の光が窓辺に差し込む"]);
        let ctx = dictionary_context(&book, 0, CharOffset(4), CharOffset(6), 3).expect("context");
        assert_eq!(ctx.selected, "窓辺");
        assert_eq!(ctx.before, "の光が");
        assert_eq!(ctx.after, "に差し");
        assert_eq!(ctx.context, "の光が窓辺に差し");
        let caret = dictionary_context(&book, 0, CharOffset(0), CharOffset(0), 2).expect("caret");
        assert_eq!(caret.selected, "");
        assert_eq!(caret.after, "朝の");
        assert!(dictionary_context(&book, 9, CharOffset(0), CharOffset(1), 2).is_none());
    }

    #[test]
    fn dictionary_context_with_a_huge_window_is_cut_at_the_chapter() {
        let book = book_with_chapters(&["朝の光"]);
        let ctx = dictionary_context(&book, 0, CharOffset(1), CharOffset(2), usize::MAX)
            .expect("context");
        assert_eq!(ctx.context, "朝の光");
        assert_eq!(ctx.context_start, CharOffset(0));
        assert_eq!(ctx.context_end, CharOffset(3));
        let far = dictionary_context(&book, 0, CharOffset(usize::MAX), CharOffset(usize::MAX), 5)
            .expect("context");
        assert_eq!(far.selected, "");
        assert_eq!(far.context, "朝の光");
    }

    #[test]
    fn typography_presets_apply_scaled() {
        let mut settings = LayoutSettings::default();
        TypographyPreset::Large.typography().apply(&mut settings);
        assert_eq!(settings.font_size, 52.0);
        assert_eq!(settings.line_pitch, Some(52.0 * 1.9));
        assert_eq!(settings.margin, 96.0);
        // Half-width page: everything scales down together.
        let mut small_page = LayoutSettings {
            page_width: 600.0,
            page_height: 800.0,
            ..LayoutSettings::default()
        };
        TypographyPreset::Standard
            .typography()
            .apply(&mut small_page);
        assert_eq!(small_page.font_size, 21.0);
        assert_eq!(small_page.margin, 45.0);
        assert_eq!(
            TypographyPreset::from_name("extra-large"),
            Some(TypographyPreset::ExtraLarge)
        );
        assert_eq!(TypographyPreset::from_name("huge"), None);
    }

    #[test]
    fn reading_anchor_survives_relayout() {
        let pages = vec![page(0, 0, 100), page(0, 100, 200), page(1, 0, 50)];
        let anchor = BookPosition::at_page(&pages, 1).expect("anchor");
        assert_eq!(anchor, BookPosition::new(0, CharOffset(100)));
        // A denser layout packs the same text into fewer pages.
        let relaid = vec![page(0, 0, 200), page(1, 0, 50)];
        assert_eq!(anchor.page_in(&relaid), Some(0));
        assert_eq!(anchor.page_in(&pages), Some(1));
        assert!(BookPosition::at_page(&pages, 9).is_none());
        assert_eq!(BookPosition::new(7, CharOffset(0)).page_in(&pages), None);
    }

    #[test]
    fn pace_learns_only_from_read_pages() {
        assert!(is_read_page(400, 48_000)); // 500 chars/min
        assert!(!is_read_page(400, 1_000)); // skipped
        assert!(!is_read_page(400, 11 * 60_000)); // away
        assert!(!is_read_page(10, 60_000)); // implausibly slow
        assert!(!is_read_page(0, 60_000));
        let mut pace = ReadingPace::default();
        assert!(!pace.learn_from_page(400, 1_000));
        assert_eq!(pace.samples, 0);
        assert!(pace.learn_from_page(600, 60_000)); // 600/min
        assert_eq!(pace.samples, 1);
        assert!((pace.chars_per_minute - 600.0).abs() < 0.01);
        assert!((pace.chars_per_page - 600.0).abs() < 0.01);
        assert!(!pace.is_learned());
        assert_eq!(pace.minutes_left(0, None), 0);
        assert_eq!(pace.minutes_left(10, None), 10);
        assert_eq!(pace.minutes_left(10, Some(300)), 5);
        assert_eq!(pages_left_in_chapter(3, 2, 10), 5);
        assert_eq!(pages_left_in_book(9, 2, 10), 0);
        assert_eq!(split_minutes(125), (2, 5));
        // Saved values outside the plausible range reset.
        assert_eq!(
            ReadingPace::from_saved(10.0, 400.0, 9),
            ReadingPace::default()
        );
        assert_eq!(ReadingPace::from_saved(600.0, 450.0, 9).samples, 9);
    }

    #[test]
    fn contrast_and_theme_readability() {
        let black = Color::rgb(0, 0, 0);
        let white = Color::WHITE;
        assert!((contrast_ratio(black, white) - 21.0).abs() < 0.1);
        assert!((contrast_ratio(white, white) - 1.0).abs() < 0.001);
        assert!(is_dark_background(black));
        assert!(!is_dark_background(white));
        for preset in ThemePreset::all() {
            assert!(
                preset.theme().is_readable(MIN_READABLE_CONTRAST),
                "{preset:?}"
            );
        }
        let faint = Theme {
            name: "faint",
            text: Color::rgba(200, 200, 200, 255),
            background: white,
            link: Color::rgba(210, 210, 210, 255),
            highlight: white,
        };
        assert!(!faint.is_readable(MIN_READABLE_CONTRAST));
    }

    #[test]
    fn display_presets_round_trip_values() {
        let values = DisplayValues {
            font_family: "読書UD明朝".to_string(),
            custom_font: String::new(),
            font_size: 20.0,
            line_height: 1.8,
            letter_spacing_em: 0.05,
            margin: 32.0,
            gutter: 64.0,
            page_width: PageWidthMode::Book,
            spread: true,
            show_ruby: false,
        };
        let mut settings = LayoutSettings::default();
        values.apply(&mut settings);
        assert_eq!(settings.font_family, "読書UD明朝");
        assert_eq!(settings.line_pitch, Some(36.0));
        assert_eq!(settings.letter_spacing, 1.0);
        assert_eq!(settings.margin, 32.0);
        assert_eq!(settings.gutter, 64.0);
        assert!(!settings.ruby_visible);

        let mut presets = Vec::new();
        assert!(add_display_preset(
            &mut presets,
            "preset-1".into(),
            "  小説  用 ",
            values.clone()
        ));
        assert_eq!(presets[0].name, "小説 用");
        assert_eq!(
            matching_display_preset(&presets, &values).unwrap().id,
            "preset-1"
        );
        assert!(rename_display_preset(&mut presets, "preset-1", "技術書"));
        assert!(!rename_display_preset(&mut presets, "preset-1", "  "));
        let mut changed = values.clone();
        changed.spread = false;
        assert!(overwrite_display_preset(&mut presets, "preset-1", changed));
        assert!(matching_display_preset(&presets, &values).is_none());
        assert!(delete_display_preset(&mut presets, "preset-1"));
        assert!(!add_display_preset(
            &mut presets,
            "x".into(),
            " ",
            values.clone()
        ));
        for i in 0..MAX_DISPLAY_PRESETS {
            assert!(add_display_preset(
                &mut presets,
                format!("preset-{i}"),
                "n",
                values.clone()
            ));
        }
        assert!(!add_display_preset(
            &mut presets,
            "over".into(),
            "n",
            values
        ));
    }

    #[test]
    fn excerpt_and_bookmark_heading() {
        let mut book =
            book_with_chapters(&["　朝の光が窓辺に差し込むころ、彼女はまだ眠っていた。"]);
        assert_eq!(
            page_excerpt(&book, 0, CharOffset(1)),
            "朝の光が窓辺に差し込むころ、彼女はまだ眠っていた。"
        );
        assert_eq!(page_excerpt(&book, 9, CharOffset(0)), "");
        assert_eq!(tidy_excerpt("あ  い\nう", 60), "あ い う");
        assert!(tidy_excerpt(&"あ".repeat(70), 60).ends_with('…'));
        assert!(is_weak_heading_label("五"));
        assert!(is_weak_heading_label("Chapter 3"));
        assert!(!is_weak_heading_label("Rain"));
        assert!(!is_weak_heading_label("上"));
        book.toc = vec![
            TocEntry {
                label: "上".into(),
                chapter_index: Some(0),
                char_offset: Some(CharOffset(0)),
                level: 0,
                ..Default::default()
            },
            TocEntry {
                label: "五".into(),
                chapter_index: Some(0),
                char_offset: Some(CharOffset(0)),
                level: 1,
                ..Default::default()
            },
        ];
        assert_eq!(
            bookmark_heading(&book, 0, CharOffset(0)).as_deref(),
            Some("上 › 五")
        );
    }

    #[test]
    fn query_from_selection_collapses_breaks() {
        assert_eq!(
            query_from_selection("  海が\n　見えた。 ").as_deref(),
            Some("海が 見えた。")
        );
        assert_eq!(query_from_selection(" \n "), None);
        assert_eq!(query_from_selection(&"あ".repeat(101)), None);
        assert!(query_from_selection(&"あ".repeat(100)).is_some());
    }

    #[test]
    fn pane_geometry_matches_host_rules() {
        // Book shape: height aspect, widened to the floor in a
        // low window, never past the container share.
        assert_eq!(
            reflow_pane_width(800.0, 600.0, 2, PageWidthMode::Book, None),
            400.0
        );
        assert_eq!(
            reflow_pane_width(400.0, 300.0, 1, PageWidthMode::Book, None),
            360.0
        );
        assert_eq!(
            reflow_pane_width(300.0, 300.0, 1, PageWidthMode::Book, None),
            300.0
        );
        assert_eq!(
            reflow_pane_width(1600.0, 900.0, 1, PageWidthMode::Window, Some(900.0)),
            900.0
        );
        assert_eq!(
            max_pane_width(WritingMode::Horizontal, 20.0, 0.0, 32.0, 32.0),
            Some(864.0)
        );
        assert_eq!(
            max_pane_width(WritingMode::Vertical, 20.0, 0.0, 32.0, 32.0),
            None
        );
        assert_eq!(spread_gutter(WritingMode::Horizontal, 0.0, 20.0), 40.0);
        assert_eq!(spread_gutter(WritingMode::Vertical, 0.0, 20.0), 0.0);
        assert!(joins_spread(WritingMode::Vertical, 0.0));
        assert!(!joins_spread(WritingMode::Horizontal, 0.0));
    }

    #[test]
    fn book_position_estimates_unmeasured_chapters() {
        let counts = [Some(10), None, Some(20)];
        assert_eq!(estimate_pages_per_chapter(&counts), 15);
        assert_eq!(estimate_pages_per_chapter(&[None, None]), 1);
        let position = compute_book_position(&counts, 3, 2, 3);
        assert_eq!(position.total_pages, 45);
        assert_eq!(position.current_page, 28);
        assert!(!position.is_page_count_complete);
        assert_eq!(locate_book_page(&counts, 3, 28), Some((2, 3)));
        assert_eq!(locate_book_page(&counts, 3, 999), Some((2, usize::MAX)));
        assert_eq!(locate_book_page(&[], 0, 0), None);
        let complete = compute_book_position(&[Some(2), Some(3)], 2, 1, 9);
        assert!(complete.is_page_count_complete);
        assert_eq!(complete.current_page, 4);
    }
}
