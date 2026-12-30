//! Media-overlay synchronisation lookups: which clip plays at a time of an
//! audio file, which clip reads a place in the text, and which comes next.
//!
//! The timing follows EPUB 3.3 and its reading-system rules: a clip starts at
//! `clipBegin` of its audio file (0 when not said) and ends at `clipEnd`, or at
//! the end of the audio.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::book::{is_retryable_read, Book, MediaOverlay, OverlayClip};
use crate::html::ElemId;
use crate::location::{AnchorMatch, BookPosition, ChapterRange, CharOffset, TextRange};
use crate::overlay_data::{OverlayData, OverlayIndex};
use crate::{CancelToken, Error, ErrorKind, NonLinear, Result};

impl MediaOverlay {
    /// 章 `chapter` を読む区切りを持ちうるか。
    fn reads(&self, chapter: usize) -> bool {
        self.chapter_index == Some(chapter) || self.data.names_chapter(chapter)
    }

    /// 同じ中身で同じ章の overlay を、1 度だけ見るための鍵。
    fn shared_key(&self) -> (*const OverlayData, Option<usize>) {
        (Arc::as_ptr(&self.data), self.chapter_index)
    }
}

/// 章の中で区切りが名指す `id` の、字の始めと終わり。
pub(crate) type Spans = HashMap<String, (usize, usize)>;

impl Book {
    /// The clip that plays at `time_ms` of the audio file `audio_href`, the
    /// name an [`OverlayClip::audio_href`] has. The name may also be written
    /// with `%` escapes or `.` and `..`; letter case matters, as in the book.
    ///
    /// Where clips of the file overlap, the one that starts last is given, and
    /// of those the last in reading order. A clip without an end holds every
    /// later time of its file. `None` when no clip holds the time: in a short
    /// gap between clips a player may keep showing the clip before.
    ///
    /// # Errors
    ///
    /// When reading the chapter of the clip fails in a way that may succeed if
    /// tried again.
    pub fn overlay_clip_at_time(
        &self,
        audio_href: &str,
        time_ms: u64,
    ) -> Result<Option<OverlayClip>> {
        let index = self.overlay_index();
        let name = audio_name(&index, audio_href);
        index
            .at(&name, time_ms)
            .map(|(overlay, clip)| self.located(overlay, clip))
            .transpose()
    }

    /// [`Book::overlay_clip_at_time`] that stops when `cancel` is cancelled.
    ///
    /// # Errors
    ///
    /// Those of [`Book::overlay_clip_at_time`], and [`ErrorKind::Cancelled`].
    pub fn overlay_clip_at_time_with(
        &self,
        audio_href: &str,
        time_ms: u64,
        cancel: &CancelToken,
    ) -> Result<Option<OverlayClip>> {
        crate::cancel::scope(Some(cancel), || {
            self.overlay_clip_at_time(audio_href, time_ms)
        })
    }

    /// The clip that reads the text at `position`, to play from a place that
    /// was tapped: the clip whose element holds the position, the shortest
    /// one when several do. `None` where nothing is narrated.
    ///
    /// # Errors
    ///
    /// When reading the chapter of `position` fails in a way that may succeed if
    /// tried again. In a broken chapter no clip is found.
    pub fn overlay_clip_at_position(&self, position: BookPosition) -> Result<Option<OverlayClip>> {
        let (chapter, offset) = (position.chapter_index, position.char_offset.get());
        let index = self.overlay_index();
        let mut places = Places::new(self, chapter);
        let mut seen = HashSet::new();
        let mut best: Option<(usize, usize, usize)> = None;
        // 後ろから見て、同じ長さは先に見た（読む順で後の）物を残す。
        for &i in index.order.iter().rev() {
            let overlay = &self.media_overlays[i];
            if !overlay.reads(chapter) || !seen.insert(overlay.shared_key()) {
                continue;
            }
            for clip in (0..overlay.data.len()).rev() {
                if overlay.data.chapter_of(clip, overlay.chapter_index) != Some(chapter) {
                    continue;
                }
                let (range, anchor) = places.of(overlay.data.fragment(clip))?;
                if anchor != AnchorMatch::Matched {
                    continue;
                }
                let (start, end) = (range.start().get(), range.end().get());
                let holds = if start == end {
                    offset == start
                } else {
                    (start..end).contains(&offset)
                };
                if holds && best.is_none_or(|(length, ..)| end - start < length) {
                    best = Some((end - start, i, clip));
                }
            }
        }
        best.map(|(_, overlay, clip)| self.located(overlay, clip))
            .transpose()
    }

    /// [`Book::overlay_clip_at_position`] that stops when `cancel` is cancelled.
    ///
    /// # Errors
    ///
    /// Those of [`Book::overlay_clip_at_position`], and
    /// [`ErrorKind::Cancelled`].
    pub fn overlay_clip_at_position_with(
        &self,
        position: BookPosition,
        cancel: &CancelToken,
    ) -> Result<Option<OverlayClip>> {
        crate::cancel::scope(Some(cancel), || self.overlay_clip_at_position(position))
    }

    /// The first clip in reading order, to play the narration from its start.
    /// With [`NonLinear::OutOfFlow`], `linear="no"` chapters are passed over.
    /// `None` when no chapter in the reading order has narration.
    ///
    /// # Errors
    ///
    /// Those of [`Book::overlay_clip_at_time`].
    pub fn first_overlay_clip(&self, non_linear: NonLinear) -> Result<Option<OverlayClip>> {
        let index = self.overlay_index();
        index
            .order
            .iter()
            .find(|&&i| self.is_read_in_order(i, non_linear))
            .map(|&i| self.located(i, 0))
            .transpose()
    }

    /// [`Book::first_overlay_clip`] that stops when `cancel` is cancelled.
    ///
    /// # Errors
    ///
    /// Those of [`Book::first_overlay_clip`], and [`ErrorKind::Cancelled`].
    pub fn first_overlay_clip_with(
        &self,
        non_linear: NonLinear,
        cancel: &CancelToken,
    ) -> Result<Option<OverlayClip>> {
        crate::cancel::scope(Some(cancel), || self.first_overlay_clip(non_linear))
    }

    /// The first clip in reading order that reads at or after `position`, to
    /// start reading aloud from a place where nothing is narrated, such as the
    /// top of a page: a clip whose element holds the position or comes after
    /// it in the chapter, or else the first clip of a later chapter.
    ///
    /// The clips of the chapter of `position` are looked at even when the
    /// chapter is `linear="no"`; with [`NonLinear::OutOfFlow`] later chapters
    /// of that kind are passed over. A clip whose element is not found has no
    /// place and is passed over in the chapter of `position`.
    ///
    /// # Errors
    ///
    /// Those of [`Book::overlay_clip_at_position`].
    pub fn overlay_clip_from_position(
        &self,
        position: BookPosition,
        non_linear: NonLinear,
    ) -> Result<Option<OverlayClip>> {
        let (chapter, offset) = (position.chapter_index, position.char_offset.get());
        let index = self.overlay_index();
        let mut places = Places::new(self, chapter);
        let mut seen = HashSet::new();
        for &i in &index.order {
            let overlay = &self.media_overlays[i];
            if overlay.reads(chapter) && seen.insert(overlay.shared_key()) {
                for clip in 0..overlay.data.len() {
                    if overlay.data.chapter_of(clip, overlay.chapter_index) != Some(chapter) {
                        continue;
                    }
                    let (range, anchor) = places.of(overlay.data.fragment(clip))?;
                    let reaches = range.end().get() > offset || range.start().get() >= offset;
                    if anchor == AnchorMatch::Matched && reaches {
                        return self.located(i, clip).map(Some);
                    }
                }
            }
            if overlay.chapter_index.is_some_and(|at| at > chapter)
                && self.is_read_in_order(i, non_linear)
            {
                return self.located(i, 0).map(Some);
            }
        }
        Ok(None)
    }

    /// [`Book::overlay_clip_from_position`] that stops when `cancel` is
    /// cancelled.
    ///
    /// # Errors
    ///
    /// Those of [`Book::overlay_clip_from_position`], and
    /// [`ErrorKind::Cancelled`].
    pub fn overlay_clip_from_position_with(
        &self,
        position: BookPosition,
        non_linear: NonLinear,
        cancel: &CancelToken,
    ) -> Result<Option<OverlayClip>> {
        crate::cancel::scope(Some(cancel), || {
            self.overlay_clip_from_position(position, non_linear)
        })
    }

    /// The clip after `clip` in reading order: the next one of its overlay, or
    /// the first of the overlay of a later chapter, whatever audio file it is
    /// in. `None` after the last one.
    ///
    /// `non_linear` says whether `linear="no"` chapters are gone into: with
    /// [`NonLinear::OutOfFlow`] they are passed over, unless `clip` is already
    /// in one, whose clips are then given to its end. An overlay without a
    /// chapter is not in the reading order, and ends at its own last clip.
    ///
    /// Where the narration was cut at [`Limit::MediaOverlays`], the last clip
    /// that was kept is followed by the first of a later chapter.
    ///
    /// [`Limit::MediaOverlays`]: crate::Limit::MediaOverlays
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] when an index of `clip` is out of range for
    /// this book. Otherwise those of [`Book::overlay_clip_at_time`].
    pub fn next_overlay_clip(
        &self,
        clip: &OverlayClip,
        non_linear: NonLinear,
    ) -> Result<Option<OverlayClip>> {
        let overlay = self.overlay_of(clip)?;
        if clip.clip_index + 1 < overlay.data.len() {
            return self
                .located(clip.overlay_index, clip.clip_index + 1)
                .map(Some);
        }
        if overlay.chapter_index.is_none() {
            return Ok(None);
        }
        let index = self.overlay_index();
        index
            .order
            .iter()
            .skip_while(|&&i| i != clip.overlay_index)
            .skip(1)
            .find(|&&i| self.is_read_in_order(i, non_linear))
            .map(|&i| self.located(i, 0))
            .transpose()
    }

    /// [`Book::next_overlay_clip`] that stops when `cancel` is cancelled.
    ///
    /// # Errors
    ///
    /// Those of [`Book::next_overlay_clip`], and [`ErrorKind::Cancelled`].
    pub fn next_overlay_clip_with(
        &self,
        clip: &OverlayClip,
        non_linear: NonLinear,
        cancel: &CancelToken,
    ) -> Result<Option<OverlayClip>> {
        crate::cancel::scope(Some(cancel), || self.next_overlay_clip(clip, non_linear))
    }

    /// The clip before `clip` in reading order, the other way round from
    /// [`Book::next_overlay_clip`]. `None` before the first one.
    ///
    /// # Errors
    ///
    /// Those of [`Book::next_overlay_clip`].
    pub fn previous_overlay_clip(
        &self,
        clip: &OverlayClip,
        non_linear: NonLinear,
    ) -> Result<Option<OverlayClip>> {
        let overlay = self.overlay_of(clip)?;
        if let Some(before) = clip.clip_index.checked_sub(1) {
            return self.located(clip.overlay_index, before).map(Some);
        }
        if overlay.chapter_index.is_none() {
            return Ok(None);
        }
        let index = self.overlay_index();
        index
            .order
            .iter()
            .rev()
            .skip_while(|&&i| i != clip.overlay_index)
            .skip(1)
            .find(|&&i| self.is_read_in_order(i, non_linear))
            .map(|&i| self.located(i, self.media_overlays[i].data.len() - 1))
            .transpose()
    }

    /// [`Book::previous_overlay_clip`] that stops when `cancel` is cancelled.
    ///
    /// # Errors
    ///
    /// Those of [`Book::previous_overlay_clip`], and [`ErrorKind::Cancelled`].
    pub fn previous_overlay_clip_with(
        &self,
        clip: &OverlayClip,
        non_linear: NonLinear,
        cancel: &CancelToken,
    ) -> Result<Option<OverlayClip>> {
        crate::cancel::scope(Some(cancel), || {
            self.previous_overlay_clip(clip, non_linear)
        })
    }

    /// The length of all the narration, in milliseconds: for each overlay its
    /// `media:duration`, or else the lengths of its clips added up, a clip
    /// that is named twice (the same file, start and end) counted once.
    /// `None` when an overlay says no duration and has a clip without an end,
    /// whose length the book does not tell.
    ///
    /// `None` too when the narration was cut at [`Limit::MediaOverlays`]: the
    /// sum of a part is not the length of the whole.
    ///
    /// [`Limit::MediaOverlays`]: crate::Limit::MediaOverlays
    pub fn overlay_total_duration_ms(&self) -> Option<u64> {
        if self.overlays_cut {
            return None;
        }
        let mut counted = HashSet::new();
        let mut added = HashSet::new();
        let mut total = 0u64;
        for overlay in &self.media_overlays {
            if let Some(duration) = overlay.duration_ms {
                total = total.saturating_add(duration);
                continue;
            }
            // 同じ中身を分け合う overlay は、1 度足せば足りる。
            if !added.insert(Arc::as_ptr(&overlay.data)) {
                continue;
            }
            for clip in 0..overlay.data.len() {
                let (audio, begin, end) = overlay.data.times(clip);
                let end = end?;
                if counted.insert((audio, begin, end)) {
                    total = total.saturating_add(end.saturating_sub(begin));
                }
            }
        }
        Some(total)
    }

    fn overlay_index(&self) -> Arc<OverlayIndex> {
        self.anchors.overlay_index(&self.media_overlays)
    }

    fn overlay_of(&self, clip: &OverlayClip) -> Result<&MediaOverlay> {
        self.media_overlays
            .get(clip.overlay_index)
            .filter(|overlay| clip.clip_index < overlay.data.len())
            .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "no such media overlay clip"))
    }

    /// overlay `i` が、区切りを持ち、読む順に入る章の物か。
    fn is_read_in_order(&self, i: usize, non_linear: NonLinear) -> bool {
        let overlay = &self.media_overlays[i];
        overlay.data.len() > 0
            && overlay
                .chapter_index
                .and_then(|i| self.chapters.get(i))
                .is_some_and(|chapter| non_linear.includes_linear(chapter.linear))
    }

    /// overlay `overlay` の区切り `clip` に、本文の中の場所を足した物。
    fn located(&self, overlay: usize, clip: usize) -> Result<OverlayClip> {
        let mut found = self.media_overlays[overlay].clip(clip);
        if let Some(chapter) = found.chapter_index {
            let (range, anchor) = Places::new(self, chapter).of(found.fragment.as_deref())?;
            found.range = Some(ChapterRange::new(chapter, range));
            found.anchor = Some(anchor);
        }
        Ok(found)
    }

    /// 章の中で区切りが名指す要素の範囲。壊れた章は `None`。章ごとに 1 度作って覚える。
    fn overlay_spans(&self, chapter_index: usize) -> Result<Option<Arc<Spans>>> {
        let found = self.anchors.spans(chapter_index, || {
            let chapter = self
                .chapter(chapter_index)
                .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "chapter index out of range"))?;
            let xhtml = chapter.shared_xhtml()?;
            let mut seen = HashSet::new();
            let wanted: HashSet<&str> = self
                .media_overlays
                .iter()
                .filter(|overlay| overlay.reads(chapter_index))
                .filter(|overlay| seen.insert(overlay.shared_key()))
                .flat_map(|overlay| {
                    (0..overlay.data.len())
                        .filter(move |&clip| {
                            let chapter = overlay.data.chapter_of(clip, overlay.chapter_index);
                            chapter == Some(chapter_index)
                        })
                        .filter_map(|clip| overlay.data.fragment(clip))
                })
                .collect();
            Ok(Arc::new(spans(&xhtml, chapter.href(), &wanted)))
        });
        match found {
            Ok(spans) => Ok(Some(spans)),
            Err(error) if may_pass(&error) => Err(error),
            Err(_) => Ok(None),
        }
    }
}

/// 章 1 つの中で、区切りの場所を引く。範囲の表は、要る時に 1 度だけ取る。
struct Places<'a> {
    book: &'a Book,
    chapter: usize,
    spans: Option<Option<Arc<Spans>>>,
}

impl<'a> Places<'a> {
    fn new(book: &'a Book, chapter: usize) -> Self {
        Places {
            book,
            chapter,
            spans: None,
        }
    }

    /// `fragment` が指す字の範囲。名指しが無ければ章の全部。
    fn of(&mut self, fragment: Option<&str>) -> Result<(TextRange, AnchorMatch)> {
        let at = |start, end| TextRange::new(CharOffset::new(start), CharOffset::new(end));
        let unreadable = (at(0, 0), AnchorMatch::UnreadableChapter);
        let Some(fragment) = fragment else {
            return match self.book.chapter_chars(self.chapter) {
                Ok(chars) => Ok((at(0, chars), AnchorMatch::Matched)),
                Err(error) if may_pass(&error) => Err(error),
                Err(_) => Ok(unreadable),
            };
        };
        let spans = match &self.spans {
            Some(spans) => spans,
            None => self.spans.insert(self.book.overlay_spans(self.chapter)?),
        };
        Ok(match spans {
            None => unreadable,
            Some(spans) => match spans.get(fragment) {
                Some(&(start, end)) => (at(start, end), AnchorMatch::Matched),
                None => (at(0, 0), AnchorMatch::MissingId),
            },
        })
    }
}

/// 呼ぶ側の書いた音声の名前を、overlay が持つ名前にそろえる。
fn audio_name<'a>(index: &OverlayIndex, written: &'a str) -> Cow<'a, str> {
    if index.has_audio(written) || crate::book::is_outside_url(written) {
        Cow::Borrowed(written)
    } else {
        Cow::Owned(crate::book::resolve("", written))
    }
}

/// もう一度呼べば読めるかもしれない失敗。取り消しも含む。
fn may_pass(error: &Error) -> bool {
    is_retryable_read(error) || error.kind() == ErrorKind::Cancelled
}

/// `wanted` の `id` を持つ要素の、字の範囲。字の無い要素は、その場所の空の範囲。
fn spans(xhtml: &str, href: &str, wanted: &HashSet<&str>) -> Spans {
    // 字の一覧と意味の一覧は要らないので、組版と同じ軽い読みにする。
    let (blocks, elems, anchors) =
        crate::html::parse_blocks_for_screen(xhtml, href, Default::default(), None, false);
    // 値の 3 つ目は、字を持つ要素のうち、その `id` の最初の物。
    let mut spans: HashMap<&str, (usize, usize, Option<ElemId>)> = anchors
        .iter()
        .filter(|(id, _)| wanted.contains(id.as_str()))
        .map(|(id, &at)| (id.as_str(), (at, at, None)))
        .collect();
    // 同じ要素の字は続くので、直前の要素の `id` は引き直さない。
    let mut last = None;
    let mut ids: Vec<(&str, ElemId)> = Vec::new();
    for block in &blocks {
        for (inline, range) in block.inline_ranges() {
            for piece in inline.pieces(range) {
                let Some(context) = piece.ctx else { continue };
                if piece.range.is_empty() {
                    continue;
                }
                if last != Some(context.elem) {
                    last = Some(context.elem);
                    ids.clear();
                    ids.extend(elems.up(context.elem).filter_map(|elem| {
                        let id = elems.get(elem).attr("id")?;
                        spans.contains_key(id).then_some((id, elem))
                    }));
                }
                let (start, end) = (piece.range.start().get(), piece.range.end().get());
                for &(id, elem) in &ids {
                    // 同じ `id` が 2 度あれば、先の要素だけを範囲にする。
                    let Some(span) = spans.get_mut(id) else {
                        continue;
                    };
                    match span.2 {
                        None => *span = (start, end, Some(elem)),
                        Some(owner) if owner == elem => {
                            *span = (span.0.min(start), span.1.max(end), span.2)
                        }
                        Some(_) => {}
                    }
                }
            }
        }
    }
    spans
        .into_iter()
        .map(|(id, (start, end, _))| (id.to_string(), (start, end)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::{BookParts, ChapterPart, OverlayStructure};
    use crate::location::CharOffset;
    use crate::overlay_data::{OverlayBudget, OverlayBuilder, TextAt};

    fn chapter(href: &str, body: &str) -> ChapterPart {
        ChapterPart {
            href: href.to_string(),
            xhtml: format!("<html><body>{body}</body></html>").into(),
            linear: true,
            spine_index: 0,
            idref: None,
            semantic_types: Vec::new(),
            continued: false,
            itemref_id: None,
            marks: Default::default(),
        }
    }

    /// 区切り 1 つ分: (名指し、音声、始め、終わり)。
    type Made = (String, String, u64, Option<u64>);

    fn clip(fragment: &str, audio: &str, begin: u64, end: Option<u64>) -> Made {
        (fragment.to_string(), audio.to_string(), begin, end)
    }

    fn data(clips: &[Made]) -> Arc<OverlayData> {
        let mut budget = OverlayBudget::new();
        let mut builder = OverlayBuilder::default();
        for (fragment, audio, begin, end) in clips {
            builder
                .clip(
                    (fragment, TextAt::Own),
                    audio,
                    (*begin, *end),
                    None,
                    &mut budget,
                )
                .unwrap();
        }
        Arc::new(builder.finish())
    }

    /// `overlays` は (章, `media:duration`, 区切り)。
    fn book_with(
        chapters: Vec<ChapterPart>,
        overlays: Vec<(Option<usize>, Option<u64>, Vec<Made>)>,
    ) -> Book {
        let mut book = BookParts {
            title: "t".to_string(),
            chapters,
            ..BookParts::default()
        };
        for (index, (chapter_index, duration_ms, clips)) in overlays.into_iter().enumerate() {
            book.media_overlays.push(MediaOverlay {
                chapter_index,
                smil_href: format!("o{index}.smil"),
                duration_ms,
                data: data(&clips),
                index,
            });
        }
        book.into_book()
    }

    fn at(book: &Book, audio: &str, time_ms: u64) -> Option<(usize, usize)> {
        let found = book.overlay_clip_at_time(audio, time_ms).unwrap();
        found.map(|clip| (clip.overlay_index, clip.clip_index))
    }

    fn range_of(clip: &OverlayClip) -> (usize, usize) {
        let range = clip.range.unwrap().range();
        (range.start().get(), range.end().get())
    }

    fn position(chapter: usize, offset: usize) -> BookPosition {
        BookPosition::new(chapter, CharOffset::new(offset))
    }

    /// 章の順と overlay の順が逆で、1 つの音声を 2 つの章が使う本。
    fn two_chapters() -> Book {
        let mut chapters = vec![
            chapter("c1.xhtml", "<p id=\"a\">あい</p><p id=\"b\">うえお</p>"),
            chapter("c2.xhtml", "<p id=\"c\">かき</p>"),
        ];
        chapters.push(chapter("c3.xhtml", "<p id=\"d\">く</p>"));
        chapters[1].linear = false;
        book_with(
            chapters,
            vec![
                (Some(2), None, vec![clip("d", "b.mp3", 9_000, Some(9_500))]),
                (
                    Some(0),
                    None,
                    vec![
                        clip("a", "a.mp3", 0, Some(3_000)),
                        clip("b", "a.mp3", 3_000, None),
                    ],
                ),
                (Some(1), None, vec![clip("c", "b.mp3", 0, Some(4_000))]),
            ],
        )
    }

    #[test]
    fn a_time_is_looked_up_in_the_audio_file_it_belongs_to() {
        let book = two_chapters();
        assert_eq!(at(&book, "a.mp3", 0), Some((1, 0)));
        assert_eq!(at(&book, "a.mp3", 3_000), Some((1, 1)));
        assert_eq!(at(&book, "a.mp3", 3_500), Some((1, 1)));
        assert_eq!(at(&book, "b.mp3", 1_000), Some((2, 0)));
        assert_eq!(at(&book, "b.mp3", 9_000), Some((0, 0)));
        assert_eq!(at(&book, "b.mp3", 5_000), None);
        assert_eq!(at(&book, "none.mp3", 0), None);
        // 書き方が違っても同じ名前になる。大文字と小文字は別のファイル。
        assert_eq!(at(&book, "./x/../a%2Emp3", 0), Some((1, 0)));
        assert_eq!(at(&book, "A.mp3", 0), None);
    }

    #[test]
    fn where_clips_overlap_the_later_start_wins() {
        let book = book_with(
            vec![chapter("c.xhtml", "<p id=\"a\">あ</p>")],
            vec![(
                Some(0),
                None,
                vec![
                    clip("a", "a.mp3", 1_000, Some(3_000)),
                    clip("a", "a.mp3", 0, Some(5_000)),
                    clip("a", "a.mp3", 1_000, Some(2_000)),
                ],
            )],
        );
        assert_eq!(at(&book, "a.mp3", 500), Some((0, 1)));
        assert_eq!(at(&book, "a.mp3", 1_500), Some((0, 2)));
        assert_eq!(at(&book, "a.mp3", 2_500), Some((0, 0)));
        assert_eq!(at(&book, "a.mp3", 4_000), Some((0, 1)));
    }

    #[test]
    fn a_clip_has_the_characters_of_its_whole_element() {
        let body = "<p id=\"p\">あい<span id=\"s\">う<ruby>漢<rt>かん</rt></ruby></span>え</p>\
                    <div id=\"d\"><p>お</p><p>か</p></div>\
                    <span id=\"mark\"></span><p>き</p>";
        let book = book_with(
            vec![chapter("c.xhtml", body)],
            vec![(
                Some(0),
                None,
                ["p", "s", "d", "mark", "gone", ""]
                    .iter()
                    .enumerate()
                    .map(|(i, id)| clip(id, "a.mp3", i as u64, Some(i as u64 + 1)))
                    .collect(),
            )],
        );
        let text = book.chapter(0).unwrap().plain_text().unwrap();
        let found = |time| {
            let clip = book.overlay_clip_at_time("a.mp3", time).unwrap().unwrap();
            let (start, end) = range_of(&clip);
            let chars: String = text.chars().skip(start).take(end - start).collect();
            (chars.replace('\n', ""), start, clip.anchor.unwrap())
        };
        assert_eq!(found(0).0, "あいう漢え");
        assert_eq!(found(1).0, "う漢");
        assert_eq!(found(2).0, "おか");
        let mark = found(3);
        assert_eq!((mark.0.as_str(), mark.2), ("", AnchorMatch::Matched));
        assert!(mark.1 > found(2).1);
        assert_eq!(found(4), (String::new(), 0, AnchorMatch::MissingId));
        assert_eq!(found(5).0, text.replace('\n', ""));
        // 覚えた物を返しても同じ。
        book.release_memory();
        assert_eq!(found(1).0, "う漢");

        // 位置からは、含む中でいちばん短い区切り。
        let at_position = |offset| {
            let clip = book.overlay_clip_at_position(position(0, offset)).unwrap();
            clip.map(|clip| clip.clip_index)
        };
        assert_eq!(at_position(0), Some(0));
        assert_eq!(at_position(2), Some(1));
        assert_eq!(at_position(found(2).1), Some(2));
    }

    #[test]
    fn the_listed_clips_have_no_place_until_looked_up() {
        let book = two_chapters();
        assert_eq!(book.media_overlays()[1].clips().next().unwrap().range, None);
        let found = book.overlay_clip_at_position(position(0, 3)).unwrap();
        let found = found.unwrap();
        assert_eq!((found.clip_index, range_of(&found)), (1, (3, 6)));
        assert_eq!(found.range.unwrap().chapter_index(), 0);
        assert_eq!(
            book.overlay_clip_at_position(position(0, 99)).unwrap(),
            None
        );
        assert_eq!(book.overlay_clip_at_position(position(9, 0)).unwrap(), None);
    }

    #[test]
    fn the_next_clip_follows_the_reading_order() {
        let book = two_chapters();
        let walk = |from: Option<OverlayClip>, non_linear| {
            let mut clip = from.unwrap();
            let mut seen = vec![(clip.overlay_index, clip.clip_index)];
            while let Some(next) = book.next_overlay_clip(&clip, non_linear).unwrap() {
                assert!(next.range.is_some());
                seen.push((next.overlay_index, next.clip_index));
                clip = next;
            }
            seen
        };
        let first = book.overlay_clip_at_time("a.mp3", 0).unwrap();
        assert_eq!(
            walk(first.clone(), NonLinear::OutOfFlow),
            [(1, 0), (1, 1), (0, 0)]
        );
        assert_eq!(
            walk(first, NonLinear::InFlow),
            [(1, 0), (1, 1), (2, 0), (0, 0)]
        );
        // 流れの外の章に居るなら、その章を読み終えて先へ進む。
        let aside = book.overlay_clip_at_time("b.mp3", 0).unwrap();
        assert_eq!(walk(aside, NonLinear::OutOfFlow), [(2, 0), (0, 0)]);
    }

    #[test]
    fn a_clip_that_is_not_of_the_book_is_an_error() {
        let book = two_chapters();
        for (overlay_index, clip_index) in [(9, 0), (0, 9)] {
            let mut made = book.media_overlays()[0].clips().next().unwrap();
            made.overlay_index = overlay_index;
            made.clip_index = clip_index;
            let error = book
                .next_overlay_clip(&made, NonLinear::InFlow)
                .unwrap_err();
            assert_eq!(error.kind(), ErrorKind::InvalidInput);
        }
    }

    #[test]
    fn an_overlay_without_a_chapter_keeps_to_itself() {
        let book = book_with(
            vec![chapter("c.xhtml", "<p id=\"a\">あ</p>")],
            vec![
                (Some(0), None, vec![clip("a", "a.mp3", 0, Some(1))]),
                (None, None, vec![clip("x", "x.mp3", 0, Some(1))]),
            ],
        );
        for audio in ["a.mp3", "x.mp3"] {
            let clip = book.overlay_clip_at_time(audio, 0).unwrap().unwrap();
            let next = book.next_overlay_clip(&clip, NonLinear::InFlow).unwrap();
            assert_eq!(next, None);
        }
        let lone = book.overlay_clip_at_time("x.mp3", 0).unwrap().unwrap();
        assert_eq!((lone.range, lone.anchor), (None, None));
    }

    #[test]
    fn the_total_length_is_unknown_when_an_end_is() {
        let total = |overlays: Vec<(Option<u64>, Vec<Made>)>| {
            book_with(
                Vec::new(),
                overlays.into_iter().map(|(d, c)| (None, d, c)).collect(),
            )
            .overlay_total_duration_ms()
        };
        let two = || {
            vec![
                clip("", "a.mp3", 0, Some(3_000)),
                clip("", "b.mp3", 0, Some(4_000)),
            ]
        };
        assert_eq!(total(Vec::new()), Some(0));
        assert_eq!(total(vec![(None, two())]), Some(7_000));
        // 同じ区切りは 1 度だけ。
        assert_eq!(total(vec![(None, two()), (None, two())]), Some(7_000));
        assert_eq!(total(vec![(Some(100), two()), (None, two())]), Some(7_100));
        let open = || vec![clip("", "a.mp3", 0, None)];
        assert_eq!(total(vec![(None, two()), (None, open())]), None);
        assert_eq!(total(vec![(Some(100), open())]), Some(100));
    }

    #[test]
    fn a_failure_that_may_pass_is_returned_and_not_remembered() {
        use crate::book::read_fault::{arm, Part};
        let href = "fault-overlay.xhtml";
        let book = book_with(
            vec![chapter(href, "<p id=\"a\">あい</p>")],
            vec![(
                Some(0),
                None,
                vec![
                    clip("a", "a.mp3", 0, Some(1)),
                    clip("", "a.mp3", 1, Some(2)),
                ],
            )],
        );
        for kind in [ErrorKind::Io, ErrorKind::Cancelled] {
            let armed = arm(href, Part::Xhtml, kind);
            for time in [0, 1] {
                let error = book.overlay_clip_at_time("a.mp3", time).unwrap_err();
                assert_eq!(error.kind(), kind);
            }
            let error = book.overlay_clip_at_position(position(0, 0)).unwrap_err();
            assert_eq!(error.kind(), kind);
            drop(armed);
        }
        for time in [0, 1] {
            let found = book.overlay_clip_at_time("a.mp3", time).unwrap().unwrap();
            assert_eq!(range_of(&found), (0, 2));
        }
    }

    #[test]
    fn a_structure_is_told_by_its_term() {
        let book = book_with(
            Vec::new(),
            vec![(None, None, vec![clip("a", "a.mp3", 0, None)])],
        );
        let mut inside = book.media_overlays()[0].clips().next().unwrap();
        inside.structures = vec![OverlayStructure {
            epub_type: "bodymatter table".to_string(),
            element: 1,
        }];
        assert!(inside.is_in("table") && !inside.is_in("tab"));
    }

    /// 表から引いた答えは、全部の区切りを見て選んだ答えと同じ。重なり、終わりの無い区切り、
    /// すき間、同じ始めを混ぜる。
    #[test]
    fn the_table_of_times_answers_as_looking_at_every_clip_does() {
        let mut seed = 7u64;
        let mut random = move |below: u64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (seed >> 33) % below
        };
        for _ in 0..200 {
            let overlays: Vec<(Option<usize>, Option<u64>, Vec<Made>)> = (0..1 + random(4))
                .map(|_| {
                    let clips = (0..random(8))
                        .map(|_| {
                            let begin = random(40);
                            let end = (random(5) > 0).then(|| begin + 1 + random(12));
                            let audio = if random(3) > 0 { "a.mp3" } else { "b.mp3" };
                            clip("", audio, begin, end)
                        })
                        .collect();
                    let chapter = (random(4) > 0).then(|| random(3) as usize);
                    (chapter, None, clips)
                })
                .collect();
            let book = book_with(Vec::new(), overlays.clone());
            let mut order: Vec<usize> = (0..overlays.len()).collect();
            order.sort_by_key(|&i| overlays[i].0.unwrap_or(usize::MAX));
            for time in 0..60 {
                let mut best: Option<(u64, usize, usize)> = None;
                for &i in &order {
                    for (c, (_, audio, begin, end)) in overlays[i].2.iter().enumerate() {
                        if audio == "a.mp3"
                            && *begin <= time
                            && end.is_none_or(|end| time < end)
                            && best.is_none_or(|(b, ..)| *begin >= b)
                        {
                            best = Some((*begin, i, c));
                        }
                    }
                }
                let index = OverlayIndex::new(&book.media_overlays);
                let expected = best.map(|(_, i, c)| (i, c));
                assert_eq!(index.at("a.mp3", time), expected, "{time} {overlays:?}");
            }
        }
    }

    /// 同じ中身を分け合う overlay は、読む順で後の 1 つの区切りが引ける。
    #[test]
    fn overlays_that_share_their_clips_are_looked_at_once() {
        let chapters = vec![chapter("c.xhtml", "<p id=\"a\">あ</p>")];
        let mut book = book_with(
            chapters,
            vec![(Some(0), None, vec![clip("a", "a.mp3", 0, Some(1_000))])],
        );
        let shared = book.media_overlays()[0].clone();
        let mut parts = BookParts {
            title: "t".to_string(),
            chapters: vec![chapter("c.xhtml", "<p id=\"a\">あ</p>")],
            ..Default::default()
        };
        for index in 0..3 {
            let mut overlay = shared.clone();
            overlay.index = index;
            parts.media_overlays.push(overlay);
        }
        book = parts.into_book();
        assert_eq!(at(&book, "a.mp3", 0), Some((2, 0)));
        let here = book.overlay_clip_at_position(position(0, 0)).unwrap();
        assert_eq!(here.unwrap().overlay_index, 2);
        assert_eq!(book.overlay_total_duration_ms(), Some(1_000));
    }

    #[test]
    fn a_clip_before_and_the_first_one_follow_the_reading_order() {
        let book = two_chapters();
        for non_linear in [NonLinear::OutOfFlow, NonLinear::InFlow] {
            let mut forward = Vec::new();
            let mut clip = book.first_overlay_clip(non_linear).unwrap();
            let mut last = None;
            while let Some(found) = clip {
                assert!(found.range.is_some());
                forward.push((found.overlay_index, found.clip_index));
                clip = book.next_overlay_clip(&found, non_linear).unwrap();
                last = Some(found);
            }
            let mut back = Vec::new();
            while let Some(found) = last {
                back.push((found.overlay_index, found.clip_index));
                last = book.previous_overlay_clip(&found, non_linear).unwrap();
            }
            back.reverse();
            assert_eq!(forward, back);
            assert_eq!(
                forward.len(),
                if non_linear == NonLinear::InFlow {
                    4
                } else {
                    3
                }
            );
        }
    }

    #[test]
    fn reading_starts_at_the_first_clip_from_a_place() {
        let chapters = vec![
            chapter(
                "c1.xhtml",
                "<h1>題</h1><p id=\"a\">あい</p><p>間</p><p id=\"b\">う</p><p>後</p>",
            ),
            chapter("c2.xhtml", "<p id=\"c\">え</p>"),
            chapter("c3.xhtml", "<p id=\"d\">お</p>"),
        ];
        let mut chapters = chapters;
        chapters[1].linear = false;
        let book = book_with(
            chapters,
            vec![
                (
                    Some(0),
                    None,
                    vec![
                        clip("gone", "a.mp3", 0, Some(1)),
                        clip("a", "a.mp3", 1, Some(2)),
                        clip("b", "a.mp3", 2, Some(3)),
                    ],
                ),
                (Some(1), None, vec![clip("c", "a.mp3", 3, Some(4))]),
                (Some(2), None, vec![clip("d", "a.mp3", 4, Some(5))]),
            ],
        );
        let text = book.chapter(0).unwrap().plain_text().unwrap();
        let offset = |c: char| text.chars().position(|found| found == c).unwrap();
        let from = |chapter, offset, non_linear| {
            let found = book
                .overlay_clip_from_position(position(chapter, offset), non_linear)
                .unwrap();
            found.map(|clip| (clip.overlay_index, clip.clip_index))
        };
        let out = NonLinear::OutOfFlow;
        assert_eq!(from(0, 0, out), Some((0, 1)));
        assert_eq!(from(0, offset('い'), out), Some((0, 1)));
        assert_eq!(from(0, offset('間'), out), Some((0, 2)));
        assert_eq!(from(0, offset('後'), out), Some((2, 0)));
        assert_eq!(from(0, offset('後'), NonLinear::InFlow), Some((1, 0)));
        assert_eq!(from(1, 0, out), Some((1, 0)));
        assert_eq!(from(2, 9, out), None);
    }

    /// 同じ `id` の要素が 2 つあれば、先の要素だけを指す。
    #[test]
    fn a_repeated_id_names_the_first_element_only() {
        let book = book_with(
            vec![chapter(
                "c.xhtml",
                "<p id=\"a\">あい</p><p>う</p><p id=\"a\">え</p>",
            )],
            vec![(Some(0), None, vec![clip("a", "a.mp3", 0, Some(1))])],
        );
        let found = book.overlay_clip_at_time("a.mp3", 0).unwrap().unwrap();
        assert_eq!(range_of(&found), (0, 2));
    }

    #[test]
    fn a_lookup_with_a_cancelled_token_stops() {
        let book = two_chapters();
        let cancel = CancelToken::new();
        cancel.cancel();
        let clip = book.media_overlays()[1].clips().next().unwrap();
        let out = NonLinear::OutOfFlow;
        let found = [
            book.overlay_clip_at_time_with("a.mp3", 0, &cancel),
            book.overlay_clip_at_position_with(position(0, 0), &cancel),
            book.first_overlay_clip_with(out, &cancel),
            book.overlay_clip_from_position_with(position(0, 0), out, &cancel),
            book.next_overlay_clip_with(&clip, out, &cancel),
            book.previous_overlay_clip_with(&clip, out, &cancel),
        ];
        for result in found {
            assert_eq!(result.unwrap_err().kind(), ErrorKind::Cancelled);
        }
    }
}
