//! 本を組んで、比べる物（表示リスト・本文・検索・読み上げ・CFI の往復）を取り出す。

use crate::items::{flat, Flat};
use std::collections::{HashMap, HashSet};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::Arc;

use hayate_kumihan::display::{GlyphRole, Page};
use hayate_kumihan::search::search_book;
use hayate_kumihan::{Book, CharOffset, Engine, Format, OpenOptions};

use super::Source;
use crate::baseline::describe_page;
use crate::synth::TEST_FONT;
use crate::{
    base_settings, encode_page, layout_pages, stored_zip, FONT_NAMES, FORCE_FONT_NAMES,
    OMIT_POSITIONS,
};

/// 比べ方。どれも完全な一致で比べる。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Compare {
    /// 表示リストの全部と、本文・検索・読み上げ・CFI の文字列。
    Exact,
    /// 本文の位置を除いた表示リスト。空白の書き方で位置と CFI の文字列がずれる変換に使う。
    /// 本文・読み上げは空白の並びをまとめて比べ、CFI は往復で比べる。
    NoPositions,
    /// 置いた字と順だけ。ページの割り方と座標は見ない。
    CharsOnly,
    /// [`Compare::Exact`] から CFI の文字列だけを除く。要素を足す書き換えに使う。
    NoCfi,
}

#[derive(Clone)]
pub(crate) struct Observation {
    pub exact: Vec<Vec<u8>>,
    pub bare: Vec<Vec<u8>>,
    /// 違いを読める形で書くための、ページごとの行。
    pub lines: Vec<Vec<String>>,
    pub chars: String,
    pub plain: Vec<String>,
    pub search: Vec<String>,
    pub search_loose: Vec<String>,
    pub speech: Vec<String>,
    pub speech_loose: Vec<String>,
    pub cfi: Vec<String>,
    /// CFI から元の位置に戻らなかった所。
    pub roundtrip: Vec<Miss>,
    /// 字形の位置の本文の字が、その字形の元の字でない所。
    pub misplaced: Vec<String>,
    /// この本で検索に使う語。変えた本にも同じ語を使う。
    pub queries: Vec<String>,
}

/// CFI の往復が合わなかった 1 か所。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Miss {
    pub chapter: usize,
    pub offset: usize,
    /// 解いた先が同じ章なら、その位置。
    pub got: Option<usize>,
    /// その章の本文。
    pub text: Arc<Vec<char>>,
}

/// 違いの種類。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Kind {
    /// 組めない。
    Build,
    /// どちらかに字が無い。
    Empty,
    Pages,
    Chars,
    Text,
    Search,
    Speech,
    Cfi,
    Roundtrip,
    Misplaced,
}

/// 違い 1 件。
#[derive(Clone, Debug)]
pub(crate) struct Difference {
    pub kind: Kind,
    pub detail: String,
    /// `Kind::Roundtrip` のときの、合わなかった所。
    pub miss: Option<Miss>,
}

impl Difference {
    pub(crate) fn new(kind: Kind, detail: impl Into<String>) -> Self {
        Difference {
            kind,
            detail: detail.into(),
            miss: None,
        }
    }

    fn vanished(miss: &Miss) -> Self {
        Difference::new(
            Kind::Roundtrip,
            format!(
                "書き換える前の CFI の往復の失敗が、後に無い: 章 {} の {}",
                miss.chapter, miss.offset
            ),
        )
    }

    pub(crate) fn miss(miss: &Miss) -> Self {
        let near: String = miss
            .text
            .iter()
            .skip(miss.offset.saturating_sub(6))
            .take(10)
            .collect();
        Difference {
            kind: Kind::Roundtrip,
            detail: format!(
                "CFI の往復が合わない: 章 {} の {} が {:?} に戻る（{near:?} の辺り）",
                miss.chapter, miss.offset, miss.got
            ),
            miss: Some(miss.clone()),
        }
    }
}

/// 字の形を変える指定（大文字と小文字、全角）と空白の違いを除いて、同じ字か。
fn same_char(drawn: char, source: char) -> bool {
    let space = |c: char| c.is_whitespace();
    let narrow = |c: char| match c {
        '\u{ff01}'..='\u{ff5e}' => char::from_u32(c as u32 - 0xfee0).unwrap_or(c),
        c => c,
    };
    let drawn = narrow(drawn);
    drawn == source
        || drawn == narrow(source)
        || (space(drawn) && space(source))
        || source.to_uppercase().any(|c| c == drawn)
        || source.to_lowercase().any(|c| c == drawn)
}

/// 段落や行の区切りの改行と、表のセルの区切りの字（全角の空白）は、本の要素の中に無いことがある。
/// その CFI は後ろの字を指すので、飛び越してよいのはこの 2 つだけ。全角の空白は本文の字のことも
/// あるので、改行の後ろにあって、字形として置かれていないものを区切りとみなす。
fn skips_separators(
    text: &[char],
    offset: usize,
    got: usize,
    drawn: &dyn Fn(usize) -> bool,
) -> bool {
    got > offset
        && got <= text.len()
        && (offset..got).all(|at| match text[at] {
            '\n' => true,
            '\u{3000}' => at > 0 && text[at - 1] == '\n' && !drawn(at),
            _ => false,
        })
}

fn fold_space(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn no_space(s: &str) -> String {
    s.split_whitespace().collect()
}

/// 本文から選ぶ検索の語（頭・3 分の 1・半分の所の数字ぶん、空白をまたぐ所の前後）。
fn pick_queries(plain: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for text in plain {
        let chars: Vec<char> = text.chars().collect();
        let mut starts = vec![0, chars.len() / 3, chars.len() / 2];
        if let Some(at) = chars.iter().position(|c| *c == ' ') {
            starts.push(at.saturating_sub(2));
        }
        for start in starts {
            let piece: String = chars.iter().skip(start).take(4).collect();
            let piece = piece.trim().to_string();
            if !piece.is_empty() && !piece.contains('\n') && !out.contains(&piece) {
                out.push(piece);
            }
        }
    }
    out
}

/// 本を組んで比べる物を取り出す。`queries` が空なら、この本の本文から語を選ぶ。
/// 組めずに panic したときも `Err` にする（小さくする仕組みを通すため）。
pub(crate) fn observe(source: &Source, queries: &[String]) -> Result<Observation, String> {
    catch_unwind(AssertUnwindSafe(|| observe_book(source, queries))).unwrap_or_else(|panic| {
        let text = panic
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| panic.downcast_ref::<&str>().map(ToString::to_string));
        Err(format!("panic: {text:?}"))
    })
}

fn observe_book(source: &Source, queries: &[String]) -> Result<Observation, String> {
    let refs: Vec<(&str, Vec<u8>)> = source
        .files
        .iter()
        .map(|(n, d)| (n.as_str(), d.clone()))
        .collect();
    let mut engine = Engine::builder().system_fonts(false).build();
    let font = engine
        .load_user_font_bytes(TEST_FONT)
        .map_err(|e| format!("字体を読めない: {e:?}"))?;
    let book = if source.html {
        let html = std::str::from_utf8(&source.files[0].1).map_err(|e| e.to_string())?;
        Book::from_html(html, "t")
    } else {
        OpenOptions::default().open_bytes(&stored_zip(&refs), Format::Epub)
    }
    .map_err(|e| format!("本を開けない: {e:?}"))?;
    let plain: Vec<String> = book
        .chapters()
        .map(|c| c.plain_text().map(|text| text.to_string()))
        .collect::<Result<_, _>>()
        .map_err(|e| format!("本文: {e:?}"))?;
    let queries = if queries.is_empty() {
        pick_queries(&plain)
    } else {
        queries.to_vec()
    };

    let mut search = Vec::new();
    let mut search_loose = Vec::new();
    for query in &queries {
        let hits = search_book(&book, query, &Default::default())
            .map_err(|e| format!("検索: {e:?}"))?
            .hits;
        // 前後の文は字数で切るので、空白の数が変わると端がずれる。当たった章の並びだけを比べる。
        search_loose.push(format!(
            "{query}: {:?}",
            hits.iter()
                .map(|h| h.position().chapter_index)
                .collect::<Vec<_>>()
        ));
        search.push(format!("{query}: {hits:?}"));
    }
    let mut speech = Vec::new();
    let mut speech_loose = Vec::new();
    let mut cfi = Vec::new();
    let mut roundtrip = Vec::new();
    for (chapter, text) in plain.iter().enumerate() {
        let handle = book.chapter(chapter).ok_or("章が無い")?;
        let read = handle
            .speech_segments(&Default::default())
            .map_err(|e| e.to_string())?;
        for segment in read.segments {
            speech_loose.push(format!(
                "{chapter} {:?} {:?}",
                fold_space(&segment.text),
                fold_space(&segment.spoken)
            ));
            speech.push(format!("{segment:?}"));
        }
        let chapter_cfi = handle.cfi().map_err(|e| format!("CFI: {e:?}"))?;
        let chars: Arc<Vec<char>> = Arc::new(text.chars().collect());
        let miss = |offset, got| Miss {
            chapter,
            offset,
            got,
            text: chars.clone(),
        };
        let mut offsets = Vec::new();
        for offset in 0..=chars.len() {
            match chapter_cfi
                .cfi_for(CharOffset::new(offset))
                .map_err(|e| format!("CFI: {e:?}"))?
            {
                Some(s) => {
                    offsets.push(offset);
                    cfi.push(s);
                }
                None => roundtrip.push(miss(offset, None)),
            }
        }
        let strings = &cfi[cfi.len() - offsets.len()..];
        for (offset, found) in offsets.iter().zip(book.resolve_cfis(strings)) {
            let got = found
                .ok()
                .map(|r| r.range.start())
                .filter(|g| g.chapter_index == chapter)
                .map(|g| g.char_offset.get());
            // 後ろの字を指す所は、字形を置いた位置が分かってから見直す。
            if got != Some(*offset) {
                roundtrip.push(miss(*offset, got));
            }
        }
    }

    crate::LINK_BOOK.with(|links| *links.borrow_mut() = Some(book.clone()));
    let mut session = engine
        .session(book)
        .map_err(|e| format!("本を開けない: {e:?}"))?;
    let mut settings = base_settings(source.mode);
    if let Some(page) = source.page {
        settings.page_width = page.width;
        settings.page_height = page.height;
        settings.margin = Some(page.margin);
    }
    settings.font_family = font.families[0].clone();
    let pages: Vec<Page> = layout_pages(&mut session, &settings, source.kind)?;

    let _restore = Restore;
    FORCE_FONT_NAMES.with(|f| f.set(true));
    FONT_NAMES.with(|f| *f.borrow_mut() = Some((session.fonts().clone(), HashMap::new())));
    let exact: Vec<Vec<u8>> = pages.iter().map(encode_page).collect();
    OMIT_POSITIONS.with(|f| f.set(true));
    let bare: Vec<Vec<u8>> = pages.iter().map(encode_page).collect();
    OMIT_POSITIONS.with(|f| f.set(false));
    let lines = pages
        .iter()
        .enumerate()
        .map(|(i, p)| describe_page(i, p))
        .collect();

    let texts: Vec<Vec<char>> = plain.iter().map(|t| t.chars().collect()).collect();
    let mut chars = String::new();
    let mut misplaced = Vec::new();
    let mut drawn = HashSet::new();
    for page in &pages {
        for item in flat(page) {
            if let Flat::Glyph(g) = item {
                // 章の違うページを合わせた見開きは、字ごとに章が違う。
                let chapter = page.chapter_of(g);
                chars.push(g.source_char());
                if g.role() == GlyphRole::Annotation {
                    chars.push('\u{2}');
                    continue;
                }
                let range = g.text_range();
                let start = range.start().get();
                drawn.extend((start..range.end().get()).map(|at| (chapter, at)));
                if range.end().get() > start {
                    let found = texts.get(chapter).and_then(|t| t.get(start));
                    if !found.is_some_and(|&c| same_char(g.source_char(), c)) {
                        misplaced.push(format!(
                            "章 {chapter} の {start}: 字形は {:?}、本文は {found:?}",
                            g.source_char()
                        ));
                    }
                }
            }
        }
    }

    roundtrip.retain(|m| {
        !m.got.is_some_and(|got| {
            skips_separators(&m.text, m.offset, got, &|at| {
                drawn.contains(&(m.chapter, at))
            })
        })
    });

    Ok(Observation {
        exact,
        bare,
        lines,
        chars,
        plain,
        search,
        search_loose,
        speech,
        speech_loose,
        cfi,
        roundtrip,
        misplaced,
        queries,
    })
}

/// 書き方の切り替えを、途中で panic しても戻す。
struct Restore;

impl Drop for Restore {
    fn drop(&mut self) {
        FORCE_FONT_NAMES.with(|f| f.set(false));
        OMIT_POSITIONS.with(|f| f.set(false));
    }
}

/// 2 つの列の最初に違う所。
fn first_difference<T: PartialEq + std::fmt::Debug>(
    what: &str,
    a: &[T],
    b: &[T],
) -> Option<String> {
    if a == b {
        return None;
    }
    let at = a
        .iter()
        .zip(b)
        .position(|(x, y)| x != y)
        .unwrap_or(a.len().min(b.len()));
    let show = |x: Option<&T>| {
        let s = x.map_or("（無い）".to_string(), |x| format!("{x:?}"));
        s.chars().take(300).collect::<String>()
    };
    Some(format!(
        "{what} が違う（数 {} と {}、最初は {at} 番目）\n    前 {}\n    後 {}",
        a.len(),
        b.len(),
        show(a.get(at)),
        show(b.get(at))
    ))
}

/// 表示リストの違い。`positions` が偽なら、行の中の本文の位置を読み飛ばす。
fn page_difference(a: &Observation, b: &Observation, positions: bool) -> Option<String> {
    let (x, y) = if positions {
        (&a.exact, &b.exact)
    } else {
        (&a.bare, &b.bare)
    };
    if x == y {
        return None;
    }
    let at = x
        .iter()
        .zip(y)
        .position(|(p, q)| p != q)
        .unwrap_or(x.len().min(y.len()));
    let strip = |lines: Option<&Vec<String>>| -> Vec<String> {
        lines.map_or(Vec::new(), |lines| {
            lines
                .iter()
                .map(|l| {
                    l.split('\t')
                        .filter(|f| {
                            positions
                                || !(f.starts_with('@')
                                    || f.contains("..")
                                    || f.starts_with('#')
                                    || f.len() == 16)
                        })
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .collect()
        })
    };
    let detail = first_difference("項目", &strip(a.lines.get(at)), &strip(b.lines.get(at)))
        .unwrap_or_else(|| "項目の行は同じで、値の細かい所か順が違う".to_string());
    Some(format!(
        "表示リストが違う（ページ数 {} と {}、ページ {at}）: {detail}",
        x.len(),
        y.len()
    ))
}

/// 違いの全部（種類ごとに最初の 1 件、CFI の往復は 1 か所ずつ）。同じなら空。
/// どちらかに字が無ければ、比べたことにならないので違いにする。
pub(crate) fn difference(a: &Observation, b: &Observation, compare: Compare) -> Vec<Difference> {
    if a.chars.is_empty() || b.chars.is_empty() {
        return vec![Difference::new(
            Kind::Empty,
            "字が 1 つも置かれていない（空どうしは比べられない）",
        )];
    }
    let fold = |v: &[String]| v.iter().map(|s| fold_space(s)).collect::<Vec<_>>();
    let text = |o: &Observation| o.plain.iter().map(|s| no_space(s)).collect::<Vec<_>>();
    let mut out: Vec<Difference> = Vec::new();
    let mut add = |kind, detail: Option<String>| {
        out.extend(detail.map(|d| Difference::new(kind, d)));
    };
    match compare {
        Compare::Exact | Compare::NoCfi => {
            add(Kind::Pages, page_difference(a, b, true));
            add(Kind::Text, first_difference("本文", &a.plain, &b.plain));
            add(Kind::Search, first_difference("検索", &a.search, &b.search));
            add(
                Kind::Speech,
                first_difference("読み上げ", &a.speech, &b.speech),
            );
            if compare == Compare::Exact {
                add(Kind::Cfi, first_difference("CFI", &a.cfi, &b.cfi));
            }
        }
        Compare::NoPositions => {
            add(Kind::Pages, page_difference(a, b, false));
            add(
                Kind::Text,
                first_difference("本文", &fold(&a.plain), &fold(&b.plain)),
            );
            add(
                Kind::Search,
                first_difference("検索", &a.search_loose, &b.search_loose),
            );
            add(
                Kind::Speech,
                first_difference("読み上げ", &a.speech_loose, &b.speech_loose),
            );
        }
        Compare::CharsOnly => {
            add(
                Kind::Chars,
                first_difference(
                    "置いた字",
                    &a.chars.chars().collect::<Vec<_>>(),
                    &b.chars.chars().collect::<Vec<_>>(),
                ),
            );
            add(Kind::Text, first_difference("本文", &text(a), &text(b)));
        }
    }
    if a.misplaced.len() != b.misplaced.len() {
        add(
            Kind::Misplaced,
            first_difference("本文の字と合わない字形", &a.misplaced, &b.misplaced),
        );
    }
    // 位置がずれない比べ方では中身が、ずれる比べ方では数が同じはず。
    let kept = matches!(compare, Compare::Exact | Compare::NoCfi);
    let same = if kept {
        a.roundtrip == b.roundtrip
    } else {
        a.roundtrip.len() == b.roundtrip.len()
    };
    if !same {
        out.extend(b.roundtrip.iter().map(Difference::miss));
        // 前にあって後に無い失敗も違い。位置がずれる比べ方では、減った数で分かる。
        if kept {
            out.extend(
                a.roundtrip
                    .iter()
                    .filter(|m| !b.roundtrip.contains(m))
                    .map(Difference::vanished),
            );
        } else if b.roundtrip.len() < a.roundtrip.len() {
            out.push(Difference::new(Kind::Roundtrip, "CFI の往復の失敗が減った"));
        }
    }
    out
}
