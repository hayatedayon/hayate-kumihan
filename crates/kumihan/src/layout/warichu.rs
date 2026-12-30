//! 割注: 行の中に、半分の大きさの字を 2 行に組む。
//!
//! 要素の中身（字・ルビ・縦中横・改行）を 1 つの [`Item::Warichu`] にまとめる。行の残りに
//! 収まらなければ、収まる分を 2 行に組んで行を終え、残りを次の行でまた 2 行に組む。
//! 字の位置は字形が持ったまま動かさないので、検索や読書位置は組み方に依らない。

use super::word_runs::{self, WordRun};
use super::{end_prohibited, head_prohibited, ComputedStyle, Glyph, Item, Line};
use crate::css::TextAlign;
use crate::html::{ElemId, ElemTable, Inline};
use std::sync::Arc;

/// 割注の要素。EPUB は慣習の `class="warichu"`、青空文庫の変換は `aozora-warichu` を付ける。
/// 標準の CSS には割注を書く方法がないので、クラスで見分ける。
const CLASSES: [&str; 2] = ["warichu", "aozora-warichu"];

/// 行内の要素が入っている割注の要素。画像と罫線は割注にまとめない。
pub(super) fn element_of(elems: &ElemTable, inline: &Inline) -> Option<ElemId> {
    let leaf = match inline {
        Inline::Text { ctx, .. } | Inline::Ruby { ctx, .. } | Inline::Math { ctx, .. } => ctx.elem,
        Inline::Break { elem, .. } => *elem,
        _ => return None,
    };
    if crate::html::is_rule_mark(elems, inline) {
        return None;
    }
    elems
        .chain(leaf)
        .nearest(|e| CLASSES.iter().any(|class| e.has_class(class)))
}

/// 1 つの割注にまとめる項目の数の上限。行を分けるたびに中身を読み直すので、細工された本の
/// 長い割注で時間が 2 乗に伸びないように、超える分は次の割注にする（実際の注はずっと短い）。
const MAX_ITEMS: usize = 1000;

/// 章の要素に割注のクラスがあるか。無い章では、行内の要素ごとの [`element_of`] を呼ばない。
pub(super) fn any_in(elems: &ElemTable) -> bool {
    elems.any(|e| CLASSES.iter().any(|class| e.has_class(class)))
}

/// 割注の外の要素から来るリンクと線。割注の 2 行には引かず、割注のかたまりの外側に 1 本引く。
#[derive(Clone, Copy, Default, PartialEq, Eq)]
#[cfg_attr(test, derive(Debug))]
pub(super) struct Outer {
    pub(super) link: bool,
    pub(super) underline: bool,
    pub(super) overline: bool,
}

impl Outer {
    /// 外の線とリンクを引くための、かたまり全体を 1 字とした字。引くものが無ければ `None`。
    pub(super) fn cell(self, content: &[Item], size: f32) -> Option<Glyph> {
        if self == Outer::default() {
            return None;
        }
        let mut found: Option<Glyph> = None;
        for item in content {
            item.clone().for_each_glyph_mut(|g: &mut Glyph| {
                if !g.marks.annotation()
                    && found
                        .as_ref()
                        .is_none_or(|f| self.link && f.link().is_none())
                {
                    found = Some(g.clone());
                }
            });
        }
        let mut cell = found?;
        cell.font_size = size;
        cell.keep_lines_of(self);
        Some(cell)
    }
}

/// 組み立て中の割注。
pub(super) struct Open {
    pub(super) element: ElemId,
    /// 中身の始まりの項目の番号。
    from: usize,
    /// 割注の行の字の大きさを、中の本文の字の大きさから出す倍率。
    pub(super) scale: f32,
    /// 親の行の字の大きさ（2 行を合わせた幅）。
    size: f32,
    outer: Outer,
}

impl Open {
    pub(super) fn new(
        elems: &ElemTable,
        element: ElemId,
        from: usize,
        style_of: &mut dyn FnMut(ElemId) -> Arc<ComputedStyle>,
    ) -> Self {
        let own = style_of(element).font_size;
        let ids = elems.chain(element).ids();
        let outside = &ids[..ids.len().saturating_sub(1)];
        let (parent, underline, overline) = match outside.last() {
            Some(&id) => {
                let style = style_of(id);
                (style.font_size, style.underline, style.overline)
            }
            None => (own, false, false),
        };
        let outer = Outer {
            link: outside.iter().any(|&id| elems.get(id).tag == "a"),
            underline,
            overline,
        };
        // 要素が字を親の半分以下にしていれば（青空文庫の既定のスタイル）、もう半分にしない。
        if own <= parent * 0.5 + 0.01 {
            Open {
                element,
                from,
                scale: 1.0,
                size: parent,
                outer,
            }
        } else {
            Open {
                element,
                from,
                scale: 0.5,
                size: own,
                outer,
            }
        }
    }

    /// `from` から後の項目を、1 つの割注にまとめる。まとめて減った項目の数を返す。割注に移る項目を
    /// 指す `runs` は捨てる（項目の番号がずれる）。
    pub(super) fn close(self, items: &mut Vec<Item>, runs: &mut Vec<WordRun>) -> usize {
        if self.from >= items.len() {
            return 0;
        }
        word_runs::forget_from(runs, self.from);
        let before = items.len();
        // 1 つの割注に入る改行は 2 つまで（2 行目の終わりまで）。それより後ろは次の割注にする。
        let mut chunk: Vec<Item> = Vec::new();
        let mut breaks = 0;
        let (size, outer) = (self.size, self.outer);
        let push = |chunk: Vec<Item>, items: &mut Vec<Item>| {
            let split = balanced(&chunk);
            items.push(Item::Warichu {
                content: chunk,
                split,
                size,
                outer,
            });
        };
        for item in items.split_off(self.from) {
            // 先頭の改行は、空の 1 行目にしかならないので持たない。改行だけの割注は何も置かない。
            if chunk.is_empty() && matches!(item, Item::Break(..)) {
                continue;
            }
            breaks += usize::from(matches!(item, Item::Break(..)));
            chunk.push(item);
            if breaks == 2 || chunk.len() == MAX_ITEMS {
                push(std::mem::take(&mut chunk), items);
                breaks = 0;
            }
        }
        if !chunk.is_empty() {
            push(chunk, items);
        }
        before.saturating_sub(items.len())
    }
}

/// 割注の中の字の大きさを、行の大きさにする。
pub(super) fn scaled(open: &Option<Open>, style: Arc<ComputedStyle>) -> Arc<ComputedStyle> {
    match open {
        Some(open) if open.scale != 1.0 => {
            let mut style = (*style).clone();
            style.font_size *= open.scale;
            Arc::new(style)
        }
        _ => style,
    }
}

fn row_len(items: &[Item]) -> f32 {
    items.iter().map(Item::advance).sum()
}

pub(super) fn advance(content: &[Item], split: usize) -> f32 {
    let (first, second) = content.split_at(split.min(content.len()));
    row_len(first).max(row_len(second))
}

/// `at` の前で行を分けると、禁則に当たるか。
fn prohibited_at(content: &[Item], at: usize) -> bool {
    let head = content.get(at).and_then(Item::kinsoku_head_char);
    let tail = at
        .checked_sub(1)
        .and_then(|i| content.get(i))
        .and_then(Item::kinsoku_tail_char);
    // 描かないハイフンの位置で分けると、ハイフンなしで語の途中になる。
    let hyphen = at < content.len()
        && at
            .checked_sub(1)
            .is_some_and(|i| matches!(content.get(i), Some(Item::Hyphen { .. })));
    hyphen || head.is_some_and(head_prohibited) || tail.is_some_and(end_prohibited)
}

/// 2 行目の始まり。中ほどに改行があればそのすぐ後ろ、なければ、長い方の行がいちばん短くなる所
/// （同じなら 1 行目が長い方）。先頭と末尾の改行は数えない。
fn balanced(content: &[Item]) -> usize {
    let inner = content.len().saturating_sub(1);
    if let Some(i) = (1..inner).find(|&i| matches!(content[i], Item::Break(..))) {
        return i + 1;
    }
    let total = row_len(content);
    let mut first = 0.0;
    let mut best = (f32::INFINITY, content.len());
    for (i, item) in content.iter().enumerate() {
        first += item.advance();
        let at = i + 1;
        let longer = first.max(total - first);
        if longer <= best.0 + 0.01 && !prohibited_at(content, at) {
            best = (longer, at);
        }
    }
    best.1
}

/// `from` から、長さ `width` の 1 行に入る項目の次の番号。改行はその行に含めて終える。
fn row_end(content: &[Item], from: usize, width: f32) -> usize {
    let mut used = 0.0;
    let mut end = from;
    while let Some(item) = content.get(end) {
        if matches!(item, Item::Break(..)) {
            return end + 1;
        }
        used += item.advance();
        if used > width + 0.01 {
            break;
        }
        end += 1;
    }
    // 追い出し: 行頭・行末の禁則に当たる所では分けない。
    let mut at = end;
    while at < content.len() && at > from + 1 && prohibited_at(content, at) {
        at -= 1;
    }
    if at < content.len() && prohibited_at(content, at) {
        end
    } else {
        at
    }
}

/// `item` が行の残り `room` に収まらない割注なら、この行の分と残りに分ける。
/// 行に何もない（`at_start`）ときは、収まらなくても 1 字は置く。
pub(super) fn split(item: &Item, room: f32, at_start: bool) -> Option<(Item, Item)> {
    let Item::Warichu {
        content,
        split,
        size,
        outer,
    } = item
    else {
        return None;
    };
    if advance(content, *split) <= room + 0.01 {
        return None;
    }
    let mut first = row_end(content, 0, room);
    if first == 0 {
        if !at_start {
            return None;
        }
        first = 1;
    }
    let mut end = row_end(content, first, room);
    if end == first && first < content.len() {
        end = first + 1;
    }
    // 残りの先頭の改行は、次の行で空の 1 行目にしかならないので持たない。
    let from = end
        + content
            .get(end..)?
            .iter()
            .take_while(|item| matches!(item, Item::Break(..)))
            .count();
    if from >= content.len() {
        return None;
    }
    let tail = content[from..].to_vec();
    let tail_split = balanced(&tail);
    Some((
        Item::Warichu {
            content: content[..end].to_vec(),
            split: first,
            size: *size,
            outer: *outer,
        },
        Item::Warichu {
            content: tail,
            split: tail_split,
            size: *size,
            outer: *outer,
        },
    ))
}

/// 描くための 2 行。組は行と、行の中心が寄る向き（1 行目は `1.0`、2 行目は `-1.0`）。
/// 2 行目のルビと圏点は、1 行目に重ならないように外の側に置く。
pub(super) fn rows(content: &[Item], split: usize, outer: Outer) -> [(Line, f32); 2] {
    let (first, second) = content.split_at(split.min(content.len()));
    let mut first = first.to_vec();
    let mut second = second.to_vec();
    if outer != Outer::default() {
        for item in first.iter_mut().chain(&mut second) {
            item.for_each_glyph_mut(&mut |g: &mut Glyph| g.drop_lines_of(outer));
        }
    }
    for item in &mut second {
        if let Item::Ruby { left, .. } = item {
            *left = true;
        }
        item.for_each_glyph_mut(&mut |g: &mut Glyph| g.set_emphasis_under());
    }
    let line = |items| Line {
        items,
        ends_paragraph: true,
        align: TextAlign::Start,
        flags: 0,
        holds_next: false,
        break_offset: crate::display::NO_BREAK_OFFSET,
        metrics: None,
    };
    [(line(first), 1.0), (line(second), -1.0)]
}

#[cfg(test)]
mod tests {
    use crate::book::ChapterPart;
    use crate::book::Inner;
    use crate::display::{DisplayItem, GlyphPlacement, Page};
    use crate::{Engine, LayoutSettings, WritingMode};

    const SERIF: &[u8] = include_bytes!("../../tests/fonts/HayateTestSerif.ttf");

    /// 1 行 20 字（字の大きさ 20px、行の長さ 400px）で組む。
    fn layout(body: &str, vertical: bool) -> Vec<Page> {
        let mut engine = Engine::builder()
            .system_fonts(false)
            .max_layout_threads(1)
            .build();
        engine.load_user_font_bytes(SERIF).unwrap();
        let book = Inner {
            chapters: vec![ChapterPart {
                href: "c.xhtml".to_string(),
                xhtml: format!("<html><body><p>{body}</p></body></html>").into(),
                linear: true,
                ..Default::default()
            }],
            css: ".aozora-warichu { font-size: 0.5em; }".to_string(),
            css_files: vec![(
                "s.css".to_string(),
                ".aozora-warichu { font-size: 0.5em; } p { margin: 0; text-indent: 0; }"
                    .to_string(),
            )],
            ..Inner::default()
        }
        .into_test_book();
        let settings = LayoutSettings {
            writing_mode: Some(if vertical {
                WritingMode::Vertical
            } else {
                WritingMode::Horizontal
            }),
            page_width: 440.0,
            page_height: 440.0,
            margin: Some(20.0),
            font_size: 20.0,
            ..LayoutSettings::default()
        };
        engine
            .session(book)
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages
    }

    fn glyphs(pages: &[Page]) -> Vec<&GlyphPlacement> {
        pages
            .iter()
            .flat_map(|p| &p.items)
            .filter_map(|i| match i {
                DisplayItem::Glyph(g) if !g.annotation() => Some(g),
                _ => None,
            })
            .collect()
    }

    /// 字の（行の向きに直交する位置, 行の向きの位置）。
    fn at(g: &GlyphPlacement, vertical: bool) -> (f32, f32) {
        if vertical {
            (g.x, g.y)
        } else {
            (g.y, g.x)
        }
    }

    fn rows_of(glyphs: &[&GlyphPlacement], vertical: bool) -> Vec<String> {
        let mut rows: Vec<(f32, f32, String)> = Vec::new();
        for g in glyphs.iter().filter(|g| g.font_size == 10.0) {
            let (cross, along) = at(g, vertical);
            match rows.last_mut() {
                Some((c, a, s)) if (*c - cross).abs() < 1.0 && along > *a => {
                    *a = along;
                    s.push(g.ch);
                }
                _ => rows.push((cross, along, g.ch.to_string())),
            }
        }
        rows.into_iter().map(|r| r.2).collect()
    }

    #[test]
    fn both_classes_set_two_half_size_rows() {
        for vertical in [true, false] {
            let mut laid = Vec::new();
            for class in ["warichu", "aozora-warichu"] {
                let pages = layout(
                    &format!("前<span class=\"{class}\">あいうえお</span>後"),
                    vertical,
                );
                let glyphs = glyphs(&pages);
                assert_eq!(rows_of(&glyphs, vertical), ["あいう", "えお"], "{class}");
                laid.push(
                    glyphs
                        .iter()
                        .map(|g| (g.ch, g.x, g.y, g.font_size, g.char_offset))
                        .collect::<Vec<_>>(),
                );
            }
            assert_eq!(laid[0], laid[1]);
        }
    }

    #[test]
    fn a_long_one_fills_the_line_in_two_rows_and_goes_on_to_the_next() {
        // 行頭禁則の小書きの仮名を含まない字を並べる。
        let note: String = "あいうえおかきくけこさしすせそたちつてと".repeat(4);
        for vertical in [true, false] {
            let body = format!("前の本文<span class=\"aozora-warichu\">{note}</span>後");
            let pages = layout(&body, vertical);
            let glyphs = glyphs(&pages);
            let rows = rows_of(&glyphs, vertical);
            // 字下げ 1 字と本文 4 字の後の残り 15 字分は、割注の字で 30 字。次の行は残りを半分ずつ。
            assert_eq!(
                rows.iter().map(|r| r.chars().count()).collect::<Vec<_>>(),
                [30, 30, 10, 10]
            );
            assert_eq!(rows.concat(), note);
            let offsets: Vec<u32> = glyphs.iter().map(|g| g.char_offset).collect();
            assert!(offsets.windows(2).all(|w| w[0] + 1 == w[1]), "{offsets:?}");
            assert!(glyphs
                .iter()
                .all(|g| at(g, vertical).1 + g.font_size <= 420.5));
        }
    }

    #[test]
    fn an_absurdly_long_one_keeps_every_character() {
        let note = "あ".repeat(100_000);
        let pages = layout(&format!("<span class=\"warichu\">{note}</span>"), true);
        assert_eq!(glyphs(&pages).len(), 100_000);
    }

    #[test]
    fn what_is_left_after_a_split_does_not_start_with_a_break() {
        use crate::layout::Item;
        // 2 行目の字が残りより広く、そのすぐ後ろに改行がある。
        let item = Item::Warichu {
            content: vec![
                Item::Space(10.0, false),
                Item::Space(100.0, false),
                Item::Break(crate::display::NO_BREAK_OFFSET),
                Item::Space(10.0, false),
            ],
            split: 2,
            size: 20.0,
            outer: super::Outer::default(),
        };
        let (_, rest) = super::split(&item, 20.0, false).unwrap();
        let Item::Warichu { content, .. } = rest else {
            panic!("割注のまま残る");
        };
        assert!(matches!(content[..], [Item::Space(..)]));

        // 残りが 2 つの改行で始まる形。
        let item = Item::Warichu {
            content: vec![
                Item::Space(10.0, false),
                Item::Space(100.0, false),
                Item::Break(crate::display::NO_BREAK_OFFSET),
                Item::Break(crate::display::NO_BREAK_OFFSET),
                Item::Space(10.0, false),
            ],
            split: 2,
            size: 20.0,
            outer: super::Outer::default(),
        };
        let (_, rest) = super::split(&item, 20.0, false).unwrap();
        let Item::Warichu { content, .. } = rest else {
            panic!("割注のまま残る");
        };
        assert!(matches!(content[..], [Item::Space(..)]));
    }

    /// 割注の 2 行は、外の 1 行の中身になる。行の一覧・キャレット・当たり判定は、割注の字の
    /// 位置をそのまま返す。
    #[test]
    fn both_rows_belong_to_the_one_outer_line() {
        for vertical in [true, false] {
            let pages = layout(
                "前<span class=\"warichu\">「あい」「うえ」</span>後",
                vertical,
            );
            let page = &pages[0];
            let glyphs = glyphs(&pages);
            assert_eq!(page.lines().len(), 1, "{vertical}");
            let line = &page.lines()[0];
            assert_eq!(line.range().range().start().get(), 0);
            assert_eq!(line.range().range().end().get(), glyphs.len());
            for g in &glyphs {
                let cell = g.cell();
                let at = page
                    .position_at_point((cell.x + cell.width * 0.25, cell.y + cell.height * 0.25));
                assert_eq!(
                    at.map(|p| p.char_offset.get()),
                    Some(g.char_offset as usize),
                    "{vertical} {}",
                    g.ch
                );
                let caret = page.caret_rect(at.unwrap()).unwrap();
                assert_eq!(
                    page.position_at_point((
                        caret.x + caret.width / 2.0,
                        caret.y + caret.height / 2.0
                    )),
                    at,
                    "{vertical} {} {caret:?}",
                    g.ch
                );
                // 左から右の字の前は、行の向きで手前の側。
                let before = if vertical {
                    (caret.y - cell.y).abs()
                } else {
                    (caret.x - cell.x).abs()
                };
                assert!(before < 1.0, "{vertical} {} {caret:?} {cell:?}", g.ch);
            }
        }
    }

    #[test]
    fn a_break_ends_the_row() {
        let pages = layout(
            "<span class=\"aozora-warichu\">あい<br/>うえおかき<br/>くけ</span>後",
            true,
        );
        assert_eq!(
            rows_of(&glyphs(&pages), true),
            ["あい", "うえおかき", "く", "け"]
        );
    }

    #[test]
    fn rows_of_unequal_widths_that_fit_stay_on_the_line() {
        // 幅の違う字が混じると、字の数の半分で分けた 1 行目は残りに収まらない。
        let pages = layout(
            "あいうえおかきくけこさしすせそ<span class=\"warichu\">漢漢漢iiiiii</span>後",
            false,
        );
        let glyphs = glyphs(&pages);
        let first = at(glyphs[0], false).0;
        let last = glyphs.last().unwrap();
        assert!((at(last, false).0 - first).abs() < 20.0, "{glyphs:?}");
    }

    #[test]
    fn breaks_at_the_ends_do_not_leave_a_row_empty() {
        for body in ["<br/>あいうえ", "あいうえ<br/>"] {
            let pages = layout(&format!("<span class=\"warichu\">{body}</span>"), true);
            assert_eq!(rows_of(&glyphs(&pages), true), ["あい", "うえ"], "{body}");
        }
    }

    #[test]
    fn ruby_and_elements_inside_stay_in_the_rows() {
        let pages = layout(
            "<span class=\"warichu\">あ<span>い</span><ruby>う<rt>ア</rt></ruby>え<ruby>お<rt>イ</rt></ruby></span>",
            true,
        );
        assert_eq!(rows_of(&glyphs(&pages), true), ["あいう", "えお"]);
        let x = |c: char| {
            pages[0]
                .items
                .iter()
                .find_map(|i| match i {
                    DisplayItem::Glyph(g) if g.ch == c => Some(g.x),
                    _ => None,
                })
                .unwrap()
        };
        // ルビは、1 行目は右の外、2 行目は左の外。
        assert!(x('ア') > x('う') && x('イ') < x('お'));
    }

    /// 傍線の四角の（行の向きに直交する位置, 始まり, 終わり）。
    fn lines(pages: &[Page], vertical: bool) -> Vec<(f32, f32, f32)> {
        pages
            .iter()
            .flat_map(|p| &p.items)
            .filter_map(|i| match i {
                DisplayItem::Rect(r) => Some(if vertical {
                    (r.rect.x, r.rect.y, r.rect.y + r.rect.height)
                } else {
                    (r.rect.y, r.rect.x, r.rect.x + r.rect.width)
                }),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_line_from_outside_runs_once_beside_the_whole_note() {
        let note = "<span class=\"warichu\">かきくけ</span>";
        for vertical in [true, false] {
            for body in [
                format!("前<a href=\"https://example.com/\">あ{note}い</a>後"),
                format!("前<span style=\"text-decoration: underline\">あ{note}い</span>後"),
                format!("前<a href=\"https://example.com/\">{note}</a>後"),
            ] {
                let pages = layout(&body, vertical);
                let lines = lines(&pages, vertical);
                assert!(!lines.is_empty(), "{body}");
                // 線は 1 か所の位置に並び、重ならない。
                assert!(
                    lines.iter().all(|l| (l.0 - lines[0].0).abs() < 0.5),
                    "{vertical} {body} {lines:?}"
                );
                let mut spans: Vec<(f32, f32)> = lines.iter().map(|l| (l.1, l.2)).collect();
                spans.sort_by(|a, b| a.0.total_cmp(&b.0));
                assert!(
                    spans.windows(2).all(|w| w[0].1 <= w[1].0 + 0.5),
                    "{spans:?}"
                );
                // かたまりの幅（20px の字の 2 字分）も線が通る。
                let glyphs = glyphs(&pages);
                let k = glyphs.iter().find(|g| g.ch == 'か').unwrap();
                let from = at(k, vertical).1;
                assert!(
                    spans
                        .iter()
                        .any(|s| s.0 <= from + 0.5 && s.1 >= from + 19.5),
                    "{spans:?} {from}"
                );
            }
        }
    }

    #[test]
    fn a_line_inside_the_note_stays_on_its_rows() {
        let body =
            "前<span class=\"warichu\"><a href=\"https://example.com/\">かきくけ</a></span>後";
        let pages = layout(body, true);
        let mut across: Vec<i32> = lines(&pages, true).iter().map(|l| l.0 as i32).collect();
        across.dedup();
        assert_eq!(across.len(), 2, "{across:?}");
    }

    #[test]
    fn a_note_of_only_a_break_puts_nothing() {
        let with = layout("<span class=\"warichu\"><br/></span></p><p>後", true);
        let without = layout("</p><p>後", true);
        let at_of = |pages: &[Page]| {
            let g = glyphs(pages)[0];
            (g.x, g.y)
        };
        assert_eq!(at_of(&with), at_of(&without));
    }

    #[test]
    fn a_leading_break_does_not_leave_the_first_row_empty_across_lines() {
        let note: String = "あいうえおかきくけこさしすせそたちつてと".repeat(2);
        let head = "あいうえおかきくけこさしす";
        let glyph_at = |body: &str| {
            glyphs(&layout(body, true))
                .iter()
                .map(|g| (g.ch, g.x, g.y))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            glyph_at(&format!("{head}<span class=\"warichu\"><br/>{note}</span>")),
            glyph_at(&format!("{head}<span class=\"warichu\">{note}</span>"))
        );
    }

    #[test]
    fn the_characters_inside_count_toward_the_block_limit() {
        let body = "<span class=\"warichu\">ああ</span>".repeat(60);
        crate::layout::TEST_ITEM_CEILING.with(|c| c.set(Some(100)));
        let mut engine = Engine::builder().system_fonts(false).build();
        engine.load_user_font_bytes(SERIF).unwrap();
        let book = Inner {
            chapters: vec![ChapterPart {
                href: "c.xhtml".to_string(),
                xhtml: format!("<html><body><p>{body}</p></body></html>").into(),
                linear: true,
                ..Default::default()
            }],
            ..Inner::default()
        }
        .into_test_book();
        let out = engine
            .session(book)
            .unwrap()
            .layout(&LayoutSettings::default())
            .unwrap();
        crate::layout::TEST_ITEM_CEILING.with(|c| c.set(None));
        assert!(
            out.warnings
                .iter()
                .any(|w| format!("{w:?}").contains("BlockItems")),
            "{:?}",
            out.warnings
        );
    }
}
