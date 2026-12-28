//! 組んだページから、行ごとに「目に見える順の字」と「論理の順の字」を取り出す道具。
//!
//! 右から左の字は、ギリシャ文字（ヘブライ文字）とキリル文字（アラビア文字）に置き換えて返す。
//! 原文のままだと、エディタや端末がこの文字列をもう一度並べ替えて見せるので、
//! 目に見える順の期待値が読めなくなる。置き換え表は [`shown`] にある。
//!
//! 字の順だけを見る。画素は見ないので、字体の版が変わっても期待値は動かない。

use hayate_kumihan::{
    display::GlyphRole, Book, ChapterRange, CharOffset, DisplayItem, GlyphPlacement, Page, Rect,
    TextRange, WritingMode,
};

/// 1 行（縦書きは 1 列）。
#[derive(Debug, Default)]
pub struct Line {
    /// 左から右（縦書きは上から下）に見える順の字。箇条書きの印と行内の画像（`▣`）も含む。
    pub visual: String,
    /// 章の本文での位置の順の字。
    pub logical: String,
    /// ルビの読みを、左から右（縦書きは上から下）に見える順で。
    pub ruby: String,
    /// 行の字の本文での範囲 `[start, end)`。字が無ければ `(0, 0)`。
    pub range: (usize, usize),
    /// 行の字（空白は除く）の左端と右端。横書きの行で使う。
    pub extent: (f32, f32),
}

/// 章の本文を、字（Unicode のスカラー値）の列で返す。
pub fn chapter_chars(book: &Book) -> Vec<char> {
    let all = TextRange::new(CharOffset::new(0), CharOffset::new(1 << 24));
    book.text_in(ChapterRange::new(0, all))
        .unwrap()
        .chars()
        .collect()
}

/// 原文の字を、期待値に書く字へ置き換える。
///
/// - ヘブライ文字 א〜ת（語末の形を含む）→ ギリシャ文字 α〜ω と ϙ ϛ
/// - アラビア文字 U+0621〜U+064A と پ چ ژ گ ک ی → キリル文字（表に無い右から左の字はそのまま返る）
/// - 母音記号（ヘブライ文字の点 U+05B0〜U+05C7、アラビア文字の U+064B〜U+0652）→ 下付き・修飾の記号
/// - アラビア数字（٠〜９）→ 全角数字、拡張（۰〜۹）→ 丸数字
/// - マカフ、ゲレシュ、ゲルシャイム、アラビア文字の句読点、伸ばし棒 → 見分けの付く欧文の記号
/// - 向きの制御文字は落とす
pub fn shown(text: &str) -> String {
    text.chars().filter_map(shown_char).collect()
}

fn shown_char(c: char) -> Option<char> {
    const HEBREW: &str = "αβγδεζηθικλμνξοπρστυφχψωϙϛϝ";
    const POINTS: &str = "₀₁₂₃₄₅₆₇₈₉ₐₑₒₓₔₕₖₗₘₙₚₛₜ";
    const HARAKAT: &str = "˸˹˺˻˼˽˾˿";
    const ARABIC: &str = "абвгдежзиклмнопрстуфхцчшщъыьэюяєіѕјљњћџґ";
    let nth = |table: &str, i: u32| table.chars().nth(i as usize);
    let u = u32::from(c);
    match u {
        0x05D0..=0x05EA => nth(HEBREW, u - 0x05D0),
        0x05BE => Some('‐'),
        0x05F3 => Some('′'),
        0x05F4 => Some('″'),
        0x05B0..=0x05C7 => nth(POINTS, u - 0x05B0),
        0x0640 => Some('‗'),
        0x0621..=0x0648 => nth(ARABIC, u - 0x0621),
        0x0649 => Some('ұ'),
        0x064A => Some('ү'),
        0x064B..=0x0652 => nth(HARAKAT, u - 0x064B),
        0x067E => Some('Ԥ'),
        0x0686 => Some('Ԧ'),
        0x0698 => Some('Ԩ'),
        0x06AF => Some('Ԫ'),
        0x06A9 => Some('Ԭ'),
        0x06CC => Some('Ԯ'),
        0x0660..=0x0669 => char::from_u32(0xFF10 + u - 0x0660),
        0x06F0 => Some('⓪'),
        0x06F1..=0x06F9 => char::from_u32(0x2460 + u - 0x06F1),
        0x060C => Some('‚'),
        0x061B => Some('⁏'),
        0x061F => Some('⸮'),
        0x200E | 0x200F | 0x202A..=0x202E | 0x2066..=0x2069 => None,
        _ => Some(c),
    }
}

/// 右から左に書く字（ヘブライ文字・アラビア文字の字と記号）。
pub fn is_rtl_letter(c: char) -> bool {
    matches!(c, '\u{0591}'..='\u{05F4}' | '\u{0621}'..='\u{065F}' | '\u{066E}'..='\u{06D3}')
}

/// 前の字に重ねる記号。
pub fn is_mark(c: char) -> bool {
    matches!(c,
        '\u{0591}'..='\u{05BD}' | '\u{05BF}' | '\u{05C1}' | '\u{05C2}' | '\u{05C4}'
        | '\u{05C5}' | '\u{05C7}' | '\u{064B}'..='\u{065F}' | '\u{0670}')
}

/// 字形がページのどこにあるか、何の字か。
struct Unit {
    cell: Rect,
    /// 本文の字の範囲（`[start, end)`）。印や画像は本文に字が無い。
    range: Option<(usize, usize)>,
    text: String,
    size: f32,
}

impl Unit {
    fn empty() -> Self {
        Self {
            cell: Rect {
                x: 0.0,
                y: 0.0,
                width: 0.0,
                height: 0.0,
            },
            range: None,
            text: String::new(),
            size: 0.0,
        }
    }
}

/// `page` の行を、読む順（横書きは上から、縦書きは右から）に返す。
pub fn lines(page: &Page, chars: &[char]) -> Vec<Line> {
    let mut units = Vec::new();
    let mut ruby = Vec::new();
    for item in page.items() {
        match item {
            DisplayItem::Glyph(g) if g.role() == GlyphRole::Annotation => ruby.push(Unit {
                cell: g.cell(),
                range: None,
                text: g.source_char().to_string(),
                size: g.font_size(),
            }),
            DisplayItem::Glyph(g) => {
                if let Some(unit) = unit(g, chars) {
                    units.push(unit);
                }
            }
            DisplayItem::Image(image) => units.push(Unit {
                cell: image.rect(),
                range: None,
                text: "▣".to_string(),
                size: 0.0,
            }),
            _ => {}
        }
    }
    merge_marks(&mut units);
    let vertical = page.writing_mode() == WritingMode::Vertical;
    if vertical {
        merge_side_by_side(&mut units);
    }
    let mut rows = group(units, vertical);
    // 箇条書きの印も注記の扱いだが、行と同じ位置にあるので、行の字に入れる。
    ruby.retain_mut(|mark| {
        let at = cross(&mark.cell, vertical);
        let row = rows
            .iter_mut()
            .find(|r| (cross(&r[0].cell, vertical) - at).abs() < r[0].size * 0.3);
        match row {
            Some(row) => {
                row.push(std::mem::replace(mark, Unit::empty()));
                false
            }
            None => true,
        }
    });
    let mut ruby_rows = group(ruby, vertical);
    rows.iter_mut()
        .map(|row| {
            // ルビは、いちばん近い行に付ける。
            let center = cross(&row[0].cell, vertical);
            let mut mine = Vec::new();
            ruby_rows.retain_mut(|r| {
                if (cross(&r[0].cell, vertical) - center).abs() < row[0].size * 1.6 {
                    mine.append(r);
                    false
                } else {
                    true
                }
            });
            line(row, mine, vertical, chars)
        })
        .collect()
}

fn unit(g: &GlyphPlacement, chars: &[char]) -> Option<Unit> {
    let r = g.text_range();
    let (start, end) = (r.start().get(), r.end().get());
    let (range, text) = if end > start {
        (
            Some((start, end)),
            chars[start..end.min(chars.len())].iter().collect(),
        )
    } else if is_rtl_letter(g.source_char()) {
        // 1 字を 2 つの字形で描くときの 2 つ目（アラビア文字の点など）。字は 1 つ目が持つ。
        return None;
    } else {
        // 本文に無い字（箇条書きの印）。
        (None, g.source_char().to_string())
    };
    Some(Unit {
        cell: g.cell(),
        range,
        text,
        size: g.font_size(),
    })
}

/// 縦書きで横に並ぶ字形（縦中横）は、進む向きの位置が同じになるので、左から右の順に 1 つにまとめる。
fn merge_side_by_side(units: &mut Vec<Unit>) {
    units.sort_by_key(|u| u.range.map_or(usize::MAX, |r| r.0));
    let mut merged: Vec<Unit> = Vec::with_capacity(units.len());
    for u in units.drain(..) {
        match merged.last_mut() {
            Some(last) if side_by_side(last, &u) => {
                let (a, b) = (last.cell, u.cell);
                if b.x < a.x {
                    last.text.insert_str(0, &u.text);
                } else {
                    last.text.push_str(&u.text);
                }
                let x = a.x.min(b.x);
                let y = a.y.min(b.y);
                last.cell = Rect {
                    x,
                    y,
                    width: (a.x + a.width).max(b.x + b.width) - x,
                    height: (a.y + a.height).max(b.y + b.height) - y,
                };
                last.range = match (last.range, u.range) {
                    (Some(a), Some(b)) => Some((a.0.min(b.0), a.1.max(b.1))),
                    (a, b) => a.or(b),
                };
            }
            _ => merged.push(u),
        }
    }
    *units = merged;
}

/// 縦書きの列の中で、高さがほとんど重なり、横にずれて隣り合う 2 つの字形か。
fn side_by_side(a: &Unit, b: &Unit) -> bool {
    let overlap = (a.cell.y + a.cell.height).min(b.cell.y + b.cell.height) - a.cell.y.max(b.cell.y);
    let apart = (a.cell.x + a.cell.width / 2.0 - b.cell.x - b.cell.width / 2.0).abs();
    overlap > a.cell.height.min(b.cell.height) * 0.5 && apart > 1.0 && apart < a.size.max(b.size)
}

/// 記号だけの字形は、直前の字の字形にまとめる（記号は土台の字と一緒に動く）。
fn merge_marks(units: &mut Vec<Unit>) {
    units.sort_by_key(|u| u.range.map_or(usize::MAX, |r| r.0));
    let mut merged: Vec<Unit> = Vec::with_capacity(units.len());
    for u in units.drain(..) {
        let is_mark_only = u.text.chars().all(is_mark);
        match (merged.last_mut(), u.range) {
            (Some(base), Some((start, end))) if is_mark_only => match base.range {
                Some((s, e)) if e == start => {
                    base.range = Some((s, end));
                    base.text.push_str(&u.text);
                }
                _ => merged.push(u),
            },
            // 同じ字の範囲を持つ字形は 1 つだけ数える。
            (Some(base), Some(range)) if base.range == Some(range) => {}
            _ => merged.push(u),
        }
    }
    *units = merged;
}

fn cross(r: &Rect, vertical: bool) -> f32 {
    if vertical {
        r.x + r.width / 2.0
    } else {
        r.y + r.height / 2.0
    }
}

fn main_start(r: &Rect, vertical: bool) -> f32 {
    if vertical {
        r.y
    } else {
        r.x
    }
}

fn main_len(r: &Rect, vertical: bool) -> f32 {
    if vertical {
        r.height
    } else {
        r.width
    }
}

/// 行の進む向きと直交する位置が近いものを 1 行にまとめる。行の中の順はまだ決めない。
/// 画像は大きさ 0 なので、行の字の大きさの 0.6 倍以内に中心があれば同じ行にする。
/// 今の配置（8 画素の画像が基線に乗る）ではぎりぎり入る。画像の高さや揃え方を変えて別の行になれば、期待値が合わなくなる。
fn group(mut units: Vec<Unit>, vertical: bool) -> Vec<Vec<Unit>> {
    let key = |u: &Unit| {
        let c = cross(&u.cell, vertical);
        if vertical {
            -c
        } else {
            c
        }
    };
    units.sort_by(|a, b| key(a).total_cmp(&key(b)));
    let mut rows: Vec<Vec<Unit>> = Vec::new();
    for u in units {
        match rows.last_mut() {
            Some(row)
                if (cross(&u.cell, vertical) - cross(&row[0].cell, vertical)).abs()
                    < row[0].size.max(u.size) * 0.6 =>
            {
                row.push(u)
            }
            _ => rows.push(vec![u]),
        }
    }
    rows
}

fn visual_text(row: &mut [Unit], vertical: bool, chars: &[char]) -> String {
    let cell = cells(row, chars);
    let mut order: Vec<usize> = (0..row.len()).collect();
    order.sort_by(|&a, &b| {
        let center = |u: &Unit| main_start(&u.cell, vertical) + main_len(&u.cell, vertical) / 2.0;
        center(&row[a]).total_cmp(&center(&row[b]))
    });
    let mut out = String::new();
    let mut at_cell = None;
    for &i in &order {
        let u = &row[i];
        if at_cell.is_some_and(|c| c != cell[i]) {
            out.push('|');
        }
        at_cell = Some(cell[i]);
        // 右から左の字の組（合字、字と記号）は、中の字も右から左に見える。
        if u.text.chars().next().is_some_and(is_rtl_letter) {
            out.extend(u.text.chars().rev());
        } else {
            out.push_str(&u.text);
        }
    }
    shown(out.trim())
}

/// 字形ごとに、表の何番目の欄にあるか。欄の区切りは、本文の U+3000 で字形の無いものである。
fn cells(row: &[Unit], chars: &[char]) -> Vec<usize> {
    let covered = |i: usize| {
        row.iter()
            .filter_map(|u| u.range)
            .any(|(s, e)| s <= i && i < e)
    };
    let start = row.iter().filter_map(|u| u.range).map(|r| r.0).min();
    let end = row.iter().filter_map(|u| u.range).map(|r| r.1).max();
    let mut borders = Vec::new();
    if let Some((start, end)) = start.zip(end) {
        borders = (start..end.min(chars.len()))
            .filter(|&i| chars[i] == '\u{3000}' && !covered(i))
            .collect();
    }
    row.iter()
        .map(|u| {
            u.range
                .map_or(0, |(s, _)| borders.iter().filter(|&&b| b < s).count())
        })
        .collect()
}

fn line(row: &mut Vec<Unit>, mut ruby: Vec<Unit>, vertical: bool, chars: &[char]) -> Line {
    let visual = visual_text(row, vertical, chars);
    let inked = row.iter().filter(|u| !u.text.trim().is_empty());
    let extent = inked.fold((f32::MAX, f32::MIN), |(l, r), u| {
        (l.min(u.cell.x), r.max(u.cell.x + u.cell.width))
    });
    row.retain(|u| u.range.is_some());
    row.sort_by_key(|u| u.range.map(|r| r.0));
    let logical: String = row.iter().map(|u| u.text.as_str()).collect();
    let start = row.iter().filter_map(|u| u.range).map(|r| r.0).min();
    let end = row.iter().filter_map(|u| u.range).map(|r| r.1).max();
    Line {
        visual,
        logical: shown(logical.trim()),
        ruby: if ruby.is_empty() {
            String::new()
        } else {
            visual_text(&mut ruby, vertical, &[])
        },
        range: start.zip(end).unwrap_or((0, 0)),
        extent,
    }
}
