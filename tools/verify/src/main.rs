//! 組版の結果が変わっていないことを、バイト単位で確かめる道具。
//!
//! 本の入った場所を環境変数 `VERIFY_BOOKS` で渡す。本は読むだけで、公開しない。
//! `VERIFY_MODE` が `h` または `v` のときは、書字方向を固定する。
//! `VERIFY_FONT` を渡すと、本文の字体の家族名をその名前にする（既定はライブラリの既定の `serif`。`Noto Serif CJK JP` や、無い名前を渡して、ほかの道を通す）。
//! `VERIFY_LAYOUT` が `flow`・`stacked` のときは章ごとのスクロール表示を、`fixed` のときは固定レイアウトの本を組む。
//! 引数のどこかに `--font-names` を付けると、字体の番号の代わりに、字体の面が持つ実際の家族名・太さ・傾きを書く
//! （字体を登録する順や入れ方が変わっても、絵が同じなら同じになる。内部の名前は書かない）。
//! 写し方は v2（項目は並びのまま書き、`z_index` と v1 の合成した `radius` は書かない）。
//! 凍結した v2 の基準は、描く順を変える前のコードで、項目を `z_index` で安定に並べ替えて書いたもの。
//!
//! ```text
//! verify snapshot <dir>    全ページの表示リストを <dir> に書く（基準を取る）
//! verify compare <dir>     今の組版を <dir> の基準と比べる（違えば終了コード 1）
//! verify pagesum <out.tsv> ページごとの範囲・項目数・ハッシュの表を書く
//! verify pixsum <out.tsv>  ページごとの画素のハッシュの表を書く
//! verify makefixed <dir>   固定レイアウトの合成の本を <dir> に書く（`VERIFY_LAYOUT=fixed` で組む）
//! verify makescroll <dir>  スクロール表示の確かめに使う合成の本を <dir> に書く（`VERIFY_LAYOUT=flow`・`stacked` で組む）
//! verify pagedetail <本のファイル名> <章:開始,...> <out.txt>  指定したページの字を 1 行ずつ書く
//! verify baseline check|update|list  リポジトリの中の合成の本の基準を比べる・書き直す（`baseline.rs`）
//! verify itemdump <本> [out]  1 冊の表示リストを、項目ごとの行にして書く（`compare.rs`）
//! verify firstdiff <前の実行ファイル> <後の実行ファイル> [本...]  同じ本を 2 つで組み、最初に違う項目を示す
//! verify glyphimages  テスト用の字体で字形の画像と絵の画素の hash の表を書く（`glyphs.rs`。基準の `glyph-images.tsv` と同じ）
//! verify synth <dir>  基準に使う合成の本を <dir> に EPUB で書く（目で見るため）
//! verify synth-chars  合成の本が使う字を書く
//! verify missing-chars [字体]  合成の本が使う字のうち、字体（既定はテスト用の字体）に無い字を書く
//! ```

mod baseline;
mod chars;
mod compare;
mod glyphs;
#[cfg(test)]
mod invariant;
mod items;
#[cfg(test)]
mod lines;
mod synth;

use items::{flat, Flat};
use std::cell::RefCell;
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};

use hayate_kumihan::display::{
    BlendMode, ClipCoord, ClipPath, DecodedImage, DisplayEffects, FilterFn, GlyphOrientation,
    GlyphRole, Gradient, GradientKind, ImagePlacement, LinkArea, LinkTarget, Page, RectView,
    Shadow, Transform,
};
use hayate_kumihan::fixed_layout::fixed_layout_spreads;
use hayate_kumihan::Glyph;
use hayate_kumihan::Item;
use hayate_kumihan::{
    Book, BookSession, Engine, FontId, Fonts, LayoutSettings, NonLinear, ScrollMode, StrokeOrder,
    WritingMode,
};

/// 本の入った場所。環境変数で必ず渡す（道具の中に既定の場所は持たない）。
fn books_dir() -> String {
    std::env::var("VERIFY_BOOKS").expect("VERIFY_BOOKS に本のフォルダを渡す")
}

/// 書字方向を `VERIFY_MODE` で固定する。
fn fixed_mode() -> Option<WritingMode> {
    match std::env::var("VERIFY_MODE").as_deref() {
        Ok("h") => Some(WritingMode::Horizontal),
        Ok("v") => Some(WritingMode::Vertical),
        _ => None,
    }
}

/// 比べるときの設定。ライブラリの既定が変わっても基準が動かないように、
/// 公開の欄を全部この道具が決める。
fn verify_settings() -> LayoutSettings {
    let explicit_mode = fixed_mode();
    // `VERIFY_DEFAULTS=1`: ライブラリの既定の設定で組む（既定の数を変えたときに、変わる所と
    // 変わらない所を調べるため。基準を作るときには使わない）。
    if std::env::var_os("VERIFY_DEFAULTS").is_some() {
        let mut s = LayoutSettings::default();
        s.writing_mode = explicit_mode;
        s.non_linear = NonLinear::InFlow;
        return s;
    }
    base_settings(explicit_mode)
}

/// 基準に使う設定。環境変数に依らず、公開の欄を全部ここで決める。
pub(crate) fn base_settings(explicit_mode: Option<WritingMode>) -> LayoutSettings {
    let viewport = (900u32, 700u32);
    let font_size = 18.0f32;
    let line_height = 1.8f32;
    let margin = 32.0f32;
    // 1 つの窓の幅は、短い辺の 0.7 倍を上限にして、360 を下限にする。
    let share = viewport.0 as f32;
    let pane = share.min((viewport.1 as f32 * 0.7).max(360.0));
    let page_width = pane.round().clamp(1.0, viewport.0 as f32);
    let page_height = viewport.1 as f32;
    let pitch = (font_size * line_height).round().max(1.0);
    let mut s = LayoutSettings::default();
    s.page_width = page_width;
    s.page_height = page_height;
    s.margin = Some(margin);
    s.margin_top = None;
    s.margin_right = None;
    s.margin_bottom = None;
    s.margin_left = None;
    s.max_line_length = None;
    s.font_size = font_size;
    // `VERIFY_FONT`: 本文の字体の家族名（字体の設定の違いで基準を取り分けるため。指定が無ければ
    // ライブラリの既定）。
    if let Ok(family) = std::env::var("VERIFY_FONT") {
        s.font_family = family;
    }
    s.line_pitch = Some(pitch);
    s.ruby_scale = 0.5;
    s.ruby_visible = true;
    s.letter_spacing = 0.0;
    s.writing_mode = explicit_mode;
    s.text_color = None;
    s.background_color = None;
    s.override_css_color = false;
    s.non_linear = NonLinear::InFlow;
    s
}

/// 描くときの倍率。`VERIFY_SCALE`（既定は 1）。
fn verify_scale() -> f32 {
    std::env::var("VERIFY_SCALE")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1.0)
}

pub(crate) fn list_books() -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = fs::read_dir(books_dir())
        .expect("本のフォルダを読む")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_file())
        .collect();
    paths.sort();
    paths
}

/// 何を組んで比べるかを `VERIFY_LAYOUT` で選ぶ。
/// `pages`（既定）はページ割り、`flow`・`stacked` は章ごとのスクロール表示、
/// `fixed` は固定レイアウトの本の見開きと 1 ページずつ。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum LayoutKind {
    Pages,
    Flow,
    Stacked,
    Fixed,
}

fn layout_kind() -> LayoutKind {
    match std::env::var("VERIFY_LAYOUT").as_deref() {
        Ok("flow") => LayoutKind::Flow,
        Ok("stacked") => LayoutKind::Stacked,
        Ok("fixed") => LayoutKind::Fixed,
        _ => LayoutKind::Pages,
    }
}

/// 固定レイアウトの確かめで使う、見る枠の大きさ。
const FIXED_VIEWPORT: (f32, f32) = (1000.0, 1400.0);

/// 本を開いて組み、警告があれば `Err` で返す。
fn layout_book(path: &Path) -> Result<(Engine, Vec<Page>), String> {
    let engine = Engine::new();
    let book = hayate_kumihan::open(path).expect("本を開く");
    LINK_BOOK.with(|links| *links.borrow_mut() = Some(book.clone()));
    let mut session = engine.session(book).expect("本を開く");
    let pages = layout_pages(&mut session, &verify_settings(), layout_kind())?;
    if font_names() {
        FONT_NAMES.with(|f| *f.borrow_mut() = Some((session.fonts().clone(), HashMap::new())));
    }
    Ok((engine, pages))
}

/// 開いた本を `kind` の形で組み、警告があれば `Err` で返す。
pub(crate) fn layout_pages(
    session: &mut BookSession,
    settings: &LayoutSettings,
    kind: LayoutKind,
) -> Result<Vec<Page>, String> {
    let mut warnings = Vec::new();
    let pages = match kind {
        LayoutKind::Pages => {
            let laid = session.layout(settings).expect("組む");
            warnings.extend(laid.warnings);
            laid.pages
        }
        LayoutKind::Flow | LayoutKind::Stacked => {
            let mode = if kind == LayoutKind::Flow {
                ScrollMode::Flow
            } else {
                ScrollMode::Stacked
            };
            let mut pages = Vec::new();
            let count = session.book().chapters().len();
            for chapter in 0..count {
                let laid = session
                    .layout_chapter_scroll(chapter, settings, mode)
                    .expect("スクロールで組む");
                warnings.extend(laid.warnings);
                pages.push(laid.page);
            }
            pages
        }
        LayoutKind::Fixed => {
            let (w, h) = FIXED_VIEWPORT;
            let mut pages = Vec::new();
            let spreads = fixed_layout_spreads(session.book(), w, h, true);
            for spread in spreads {
                let laid = session
                    .fixed_layout_spread_page_typeset(&spread, w, h, settings)
                    .expect("見開きを組む");
                warnings.extend(laid.warnings);
                pages.push(laid.page);
            }
            for index in 0..session.book().fixed_layout_pages().len() {
                let laid = session
                    .fixed_layout_single_page_typeset(index, w, h, settings)
                    .expect("1 ページを組む");
                if let Some(laid) = laid {
                    warnings.extend(laid.warnings);
                    pages.push(laid.page);
                }
            }
            pages
        }
    };
    // 合成の本には、テスト用の字体に無い字がある。ページは代わりの字も含めて照らす。
    warnings.retain(|w| w.kind != hayate_kumihan::LayoutWarningKind::GlyphsMissing);
    if warnings.is_empty() {
        Ok(pages)
    } else {
        Err(format!("{warnings:?}"))
    }
}

/// `--font-names` が付いているか。
fn font_names() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    FORCE_FONT_NAMES.with(std::cell::Cell::get)
        || *ON.get_or_init(|| std::env::args().any(|a| a == "--font-names"))
}

thread_local! {
    /// 本文の位置（字の範囲の始まり、ページの範囲、リンクの先の位置）を 0 として書く。
    /// 空白の書き方だけを変えた本どうしを比べるときに使う。
    pub(crate) static OMIT_POSITIONS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// 書き出す本文の位置。
fn position(at: usize) -> usize {
    if OMIT_POSITIONS.with(std::cell::Cell::get) {
        0
    } else {
        at
    }
}

thread_local! {
    /// このスレッドだけ、字体の名前で書く（`--font-names` と同じ）。リポジトリの基準が使う。
    /// テストは並んで動くので、スレッドごとに持つ。
    pub(crate) static FORCE_FONT_NAMES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

thread_local! {
    /// リンクの行き先の位置を引くための、直近に組んだ本。
    pub(crate) static LINK_BOOK: RefCell<Option<Book>> = const { RefCell::new(None) };
}

thread_local! {
    /// `--font-names` で字体の名前を引くための、直近に組んだ本の字体と、引いた結果。
    pub(crate) static FONT_NAMES: RefCell<Option<(Fonts, HashMap<FontId, String>)>> =
        const { RefCell::new(None) };
}

/// 字体の面の名前を `家族名/太さ/傾き` の形で返す。引けないときは `?` を返す。
pub(crate) fn font_name(id: FontId) -> String {
    FONT_NAMES.with(|f| {
        let mut f = f.borrow_mut();
        let Some((fonts, cache)) = f.as_mut() else {
            return "?".to_string();
        };
        cache
            .entry(id)
            .or_insert_with(|| match fonts.font_data(id) {
                Some(d) => face_name(d.bytes(), d.face_index()).unwrap_or_else(|| "?".into()),
                None => "?".into(),
            })
            .clone()
    })
}

fn be16(b: &[u8], at: usize) -> Option<usize> {
    Some(u16::from_be_bytes(b.get(at..at + 2)?.try_into().ok()?) as usize)
}

fn be32(b: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?) as usize)
}

/// フォントのファイルから、面の家族名（名前表の 16、なければ 1）・太さ（OS/2）・傾き（OS/2 か head）を読む。
fn face_name(bytes: &[u8], face_index: u32) -> Option<String> {
    let base = if bytes.get(0..4)? == b"ttcf" {
        be32(bytes, 12 + 4 * face_index as usize)?
    } else {
        0
    };
    let count = be16(bytes, base + 4)?;
    let table = |tag: &[u8; 4]| -> Option<usize> {
        (0..count).find_map(|i| {
            let rec = base + 12 + 16 * i;
            (bytes.get(rec..rec + 4)? == tag).then(|| be32(bytes, rec + 8))?
        })
    };
    let name = table(b"name")?;
    let n = be16(bytes, name + 2)?;
    let strings = name + be16(bytes, name + 4)?;
    let mut best: Option<(u8, String)> = None;
    for i in 0..n {
        let r = name + 6 + 12 * i;
        let (platform, id) = (be16(bytes, r)?, be16(bytes, r + 6)?);
        if id != 1 && id != 16 {
            continue;
        }
        let (len, off) = (be16(bytes, r + 8)?, be16(bytes, r + 10)?);
        let raw = bytes.get(strings + off..strings + off + len)?;
        let text = if platform == 3 || platform == 0 {
            let units: Vec<u16> = raw
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_be_bytes(*c))
                .collect();
            String::from_utf16_lossy(&units)
        } else {
            String::from_utf8_lossy(raw).into_owned()
        };
        let rank = u8::from(id == 16) * 2 + u8::from(platform == 3);
        if best.as_ref().is_none_or(|(b, _)| rank > *b) {
            best = Some((rank, text));
        }
    }
    let (_, family) = best?;
    let (mut weight, mut italic) = (400, false);
    if let Some(os2) = table(b"OS/2") {
        weight = be16(bytes, os2 + 4)?;
        italic = be16(bytes, os2 + 62)? & 1 != 0;
    } else if let Some(head) = table(b"head") {
        italic = be16(bytes, head + 44)? & 2 != 0;
    }
    Some(format!(
        "{family}/{weight}/{}",
        if italic { "italic" } else { "upright" }
    ))
}

// === Canonical binary encoder for exact Page display list comparison ===

struct BinWriter<W: Write> {
    w: W,
}
impl<W: Write> BinWriter<W> {
    fn u8(&mut self, v: u8) {
        self.w.write_all(&[v]).unwrap();
    }
    fn bool(&mut self, v: bool) {
        self.u8(u8::from(v));
    }
    fn u16(&mut self, v: u16) {
        self.w.write_all(&v.to_le_bytes()).unwrap();
    }
    fn u32(&mut self, v: u32) {
        self.w.write_all(&v.to_le_bytes()).unwrap();
    }
    fn u64(&mut self, v: u64) {
        self.w.write_all(&v.to_le_bytes()).unwrap();
    }
    fn f32(&mut self, v: f32) {
        self.u32(v.to_bits());
    }
    fn bytes(&mut self, b: &[u8]) {
        self.u64(b.len() as u64);
        self.w.write_all(b).unwrap();
    }
    fn str(&mut self, s: &str) {
        self.bytes(s.as_bytes());
    }
    fn opt_str(&mut self, s: Option<&str>) {
        match s {
            None => self.u8(0),
            Some(v) => {
                self.u8(1);
                self.str(v);
            }
        }
    }
    fn opt_usize(&mut self, v: Option<usize>) {
        match v {
            None => self.u8(0),
            Some(n) => {
                self.u8(1);
                self.u64(n as u64);
            }
        }
    }
    fn rgba(&mut self, c: hayate_kumihan::Color) {
        let c = c.to_array();
        self.w.write_all(&c).unwrap();
    }
}

pub(crate) fn fnv1a_64(data: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in data {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn write_shadow<W: Write>(bw: &mut BinWriter<W>, s: &Shadow) {
    bw.f32(s.dx);
    bw.f32(s.dy);
    bw.f32(s.blur);
    bw.f32(s.spread);
    bw.rgba(s.color);
    bw.bool(s.inset);
}

fn write_transform<W: Write>(bw: &mut BinWriter<W>, t: &Transform) {
    for &v in &t.0 {
        bw.f32(v);
    }
}

fn write_clip_coord<W: Write>(bw: &mut BinWriter<W>, c: &ClipCoord) {
    bw.f32(c.value);
    bw.bool(c.percent);
}

fn write_clip<W: Write>(bw: &mut BinWriter<W>, c: &ClipPath) {
    match c {
        ClipPath::Inset {
            top,
            right,
            bottom,
            left,
            radius,
        } => {
            bw.u8(1);
            write_clip_coord(bw, top);
            write_clip_coord(bw, right);
            write_clip_coord(bw, bottom);
            write_clip_coord(bw, left);
            bw.f32(*radius);
        }
        ClipPath::Circle { radius, cx, cy } => {
            bw.u8(2);
            write_clip_coord(bw, radius);
            write_clip_coord(bw, cx);
            write_clip_coord(bw, cy);
        }
        ClipPath::Ellipse { rx, ry, cx, cy } => {
            bw.u8(3);
            write_clip_coord(bw, rx);
            write_clip_coord(bw, ry);
            write_clip_coord(bw, cx);
            write_clip_coord(bw, cy);
        }
        ClipPath::EvenOddPolygon(pts) => {
            bw.u8(6);
            bw.u64(pts.len() as u64);
            for (a, b) in pts {
                write_clip_coord(bw, a);
                write_clip_coord(bw, b);
            }
        }
        ClipPath::Polygon(pts) => {
            bw.u8(4);
            bw.u64(pts.len() as u64);
            for (a, b) in pts {
                write_clip_coord(bw, a);
                write_clip_coord(bw, b);
            }
        }
        ClipPath::PageRect { x, y, w, h } => {
            bw.u8(5);
            bw.f32(*x);
            bw.f32(*y);
            bw.f32(*w);
            bw.f32(*h);
        }
        _ => panic!("unknown variant"),
    }
}

fn write_filter<W: Write>(bw: &mut BinWriter<W>, f: &FilterFn) {
    match f {
        FilterFn::Blur(v) => {
            bw.u8(1);
            bw.f32(*v);
        }
        FilterFn::Brightness(v) => {
            bw.u8(2);
            bw.f32(*v);
        }
        FilterFn::Contrast(v) => {
            bw.u8(3);
            bw.f32(*v);
        }
        FilterFn::Grayscale(v) => {
            bw.u8(4);
            bw.f32(*v);
        }
        FilterFn::Sepia(v) => {
            bw.u8(5);
            bw.f32(*v);
        }
        FilterFn::Saturate(v) => {
            bw.u8(6);
            bw.f32(*v);
        }
        FilterFn::HueRotate(v) => {
            bw.u8(7);
            bw.f32(*v);
        }
        FilterFn::Invert(v) => {
            bw.u8(8);
            bw.f32(*v);
        }
        FilterFn::Opacity(v) => {
            bw.u8(9);
            bw.f32(*v);
        }
        FilterFn::DropShadow(s) => {
            bw.u8(10);
            write_shadow(bw, s);
        }
        _ => panic!("unknown variant"),
    }
}

fn write_gradient<W: Write>(bw: &mut BinWriter<W>, g: &Gradient) {
    match g.kind {
        GradientKind::Linear { angle_deg } => {
            bw.u8(1);
            bw.f32(angle_deg);
        }
        GradientKind::Radial { cx, cy, radius } => {
            bw.u8(2);
            bw.f32(cx);
            bw.f32(cy);
            bw.f32(radius);
        }
        GradientKind::Conic { cx, cy, from_deg } => {
            bw.u8(3);
            bw.f32(cx);
            bw.f32(cy);
            bw.f32(from_deg);
        }
        _ => panic!("unknown variant"),
    }
    bw.u64(g.stops.len() as u64);
    for &(pos, color) in &g.stops {
        bw.f32(pos);
        bw.rgba(color);
    }
    bw.bool(g.repeating);
}

fn write_decoded_image<W: Write>(bw: &mut BinWriter<W>, img: &DecodedImage) {
    bw.u32(img.width());
    bw.u32(img.height());
    let rgba = img.to_rgba();
    bw.u64(rgba.len() as u64);
    bw.u64(fnv1a_64(&rgba));
}

fn effects_are_empty(e: &DisplayEffects) -> bool {
    e.shadow.is_empty()
        && e.transform.is_none()
        && e.clip.is_none()
        && e.filter.is_empty()
        && e.mask.is_none()
        && e.mask_image.is_none()
        && e.gradient.is_none()
        && e.blend_mode.is_none()
        && e.backdrop_filter.is_empty()
        && e.stroke.is_none()
}

fn write_effects<W: Write>(bw: &mut BinWriter<W>, e: &DisplayEffects) {
    if effects_are_empty(e) {
        bw.u8(0);
        return;
    }
    bw.u8(1);
    bw.u64(e.shadow.len() as u64);
    for s in &e.shadow {
        write_shadow(bw, s);
    }
    match &e.transform {
        None => bw.u8(0),
        Some(t) => {
            bw.u8(1);
            write_transform(bw, t);
        }
    }
    match &e.clip {
        None => bw.u8(0),
        Some(c) => {
            bw.u8(1);
            write_clip(bw, c);
        }
    }
    bw.u64(e.filter.len() as u64);
    for f in &e.filter {
        write_filter(bw, f);
    }
    match &e.mask {
        None => bw.u8(0),
        Some(g) => {
            bw.u8(1);
            write_gradient(bw, g);
        }
    }
    match &e.mask_image {
        None => bw.u8(0),
        Some(img) => {
            bw.u8(1);
            write_decoded_image(bw, &img.decode().expect("decode"));
        }
    }
    match &e.gradient {
        None => bw.u8(0),
        Some(g) => {
            bw.u8(1);
            write_gradient(bw, g);
        }
    }
    bw.opt_str(e.blend_mode.map(BlendMode::css_keyword));
    bw.u64(e.backdrop_filter.len() as u64);
    for f in &e.backdrop_filter {
        write_filter(bw, f);
    }
    // 線の無い字の記録は変えないので、線がある時だけ書き足す。
    // 後で足す欄と読み違えないように、印を先に書く。
    if let Some(stroke) = e.stroke {
        bw.u8(1);
        bw.f32(stroke.width);
        bw.rgba(stroke.color);
        bw.u8(match stroke.order {
            StrokeOrder::AboveFill => 0,
            StrokeOrder::BelowFill => 1,
            _ => panic!("unknown variant"),
        });
    }
}

fn write_glyph<W: Write>(bw: &mut BinWriter<W>, g: Glyph<'_>) {
    let cell = g.cell();
    let range = g.text_range();
    if font_names() {
        bw.str(&font_name(g.font()));
    } else {
        bw.str(&format!("{:?}", g.font()));
    }
    write_effects(bw, g.effects());
    bw.f32(cell.x);
    bw.f32(cell.y);
    bw.f32(cell.width);
    bw.f32(cell.height);
    bw.f32(g.font_size());
    bw.u32(position(range.start().get()) as u32);
    bw.rgba(g.color());
    bw.u32(g.source_char() as u32);
    bw.u32(g.flags().bits());
    bw.u16(g.glyph_id());
    bw.u16(g.weight().0);
    // 字の数も位置の差。空白をたたんだ字形は、ソースの空白の数だけ長くなる。
    bw.u16(position(range.end().get() - range.start().get()) as u16);
    // 縦組みの横倒しまでは真偽の値と同じバイトになる。
    bw.u8(match g.orientation() {
        GlyphOrientation::Upright => 0,
        GlyphOrientation::Sideways => 1,
        GlyphOrientation::TurnedRight => 2,
        GlyphOrientation::TurnedLeft => 3,
        _ => u8::MAX,
    });
    bw.bool(g.role() == GlyphRole::Annotation);
}

fn write_rect<W: Write>(bw: &mut BinWriter<W>, r: RectView<'_>) {
    let rect = r.rect();
    bw.f32(rect.x);
    bw.f32(rect.y);
    bw.f32(rect.width);
    bw.f32(rect.height);
    bw.rgba(r.color());
    for &rad in &r.corner_radii() {
        bw.f32(rad);
    }
    write_effects(bw, r.effects());
}

fn write_image_meta<W: Write>(bw: &mut BinWriter<W>, img: &ImagePlacement) {
    if !img.has_meta() {
        bw.u8(0);
        return;
    }
    bw.u8(1);
    bw.opt_str(img.href());
    bw.str(img.alt());
    match img.crop() {
        None => bw.u8(0),
        Some(c) => {
            bw.u8(1);
            bw.f32(c.x);
            bw.f32(c.y);
            bw.f32(c.width);
            bw.f32(c.height);
        }
    }
}

fn write_image<W: Write>(bw: &mut BinWriter<W>, img: &ImagePlacement) {
    let rect = img.rect();
    bw.f32(rect.x);
    bw.f32(rect.y);
    bw.f32(rect.width);
    bw.f32(rect.height);
    write_decoded_image(bw, &img.image().decode().expect("decode"));
    write_image_meta(bw, img);
    bw.u32(img.image().width());
    bw.u32(img.image().height());
    bw.f32(img.corner_radius());
    write_effects(bw, img.effects());
}

fn write_link<W: Write>(bw: &mut BinWriter<W>, l: &LinkArea) {
    let rect = l.rect();
    bw.f32(rect.x);
    bw.f32(rect.y);
    bw.f32(rect.width);
    bw.f32(rect.height);
    match l.target() {
        LinkTarget::Internal {
            href,
            chapter_index,
            ..
        } => {
            let at = LINK_BOOK.with(|book| {
                book.borrow()
                    .as_ref()
                    .expect("リンクのある本は LINK_BOOK に置く")
                    .link_position(l.target())
                    .expect("リンクの行き先を引く")
            });
            bw.str(href);
            bw.opt_usize(Some(*chapter_index));
            bw.opt_usize(at.map(|at| position(at.position.char_offset.get())));
        }
        LinkTarget::External { href } => {
            bw.str(href);
            bw.opt_usize(None);
            bw.opt_usize(None);
        }
        _ => panic!("unknown variant"),
    }
}

pub(crate) fn encode_page(page: &Page) -> Vec<u8> {
    let mut buf = Vec::with_capacity(flat(page).len() * 64 + 64);
    let mut bw = BinWriter { w: &mut buf };
    bw.f32(page.width());
    bw.f32(page.height());
    let range = page.range();
    bw.u64(range.chapter_index() as u64);
    bw.u64(position(range.range().start().get()) as u64);
    bw.u64(position(range.range().end().get()) as u64);
    bw.bool(page.writing_mode() == WritingMode::Vertical);
    match page.background() {
        None => bw.u8(0),
        Some(bg) => {
            bw.u8(1);
            bw.rgba(bg);
        }
    }
    bw.u64(page.links().len() as u64);
    for l in page.links() {
        write_link(&mut bw, l);
    }
    bw.u64(flat(page).len() as u64);
    for item in flat(page) {
        write_item(&mut bw, &item);
    }
    write_layers(&mut bw, page);
    buf
}

/// まとまりの開きと閉じを、前にある項目の数と一緒に書く。まとまりの無いページでは何も足さない。
fn write_layers<W: Write>(bw: &mut BinWriter<W>, page: &Page) {
    let mut before = 0u64;
    for item in page.items() {
        match item {
            Item::Glyphs(run) => before += run.glyphs().len() as u64,
            Item::PushLayer(layer) => {
                bw.u8(4);
                bw.u64(before);
                let (frame, bounds) = (layer.frame(), layer.bounds());
                for rect in [frame, bounds] {
                    for value in [rect.x, rect.y, rect.width, rect.height] {
                        bw.f32(value);
                    }
                }
                bw.bytes(format!("{:?} {:?}", layer.transform(), layer.effects()).as_bytes());
            }
            Item::PopLayer => {
                bw.u8(5);
                bw.u64(before);
            }
            _ => before += 1,
        }
    }
}

fn write_item<W: Write>(bw: &mut BinWriter<W>, item: &Flat<'_>) {
    match item {
        Flat::Glyph(g) => {
            bw.u8(1);
            write_glyph(bw, *g);
        }
        Flat::Rect(r) => {
            bw.u8(2);
            write_rect(bw, *r);
        }
        Flat::Image(img) => {
            bw.u8(3);
            write_image(bw, img);
        }
    }
}

/// 表示項目 1 つぶんの正準のバイト列（`encode_page` が項目ごとに書くものと同じ）。
pub(crate) fn encode_item(item: &Flat<'_>) -> Vec<u8> {
    let mut buf = Vec::new();
    write_item(&mut BinWriter { w: &mut buf }, item);
    buf
}

fn write_book_snapshot(path: &Path, pages: &[Page]) {
    let f = File::create(path).expect("create snap file");
    let mut bw = BinWriter {
        w: BufWriter::new(f),
    };
    bw.u64(pages.len() as u64);
    for p in pages {
        let encoded = encode_page(p);
        bw.bytes(&encoded);
    }
}

fn read_u64<R: Read>(r: &mut R) -> u64 {
    let mut b = [0u8; 8];
    r.read_exact(&mut b).unwrap();
    u64::from_le_bytes(b)
}

pub(crate) fn file_name(path: &Path) -> String {
    path.file_name().unwrap().to_string_lossy().to_string()
}

fn snapshot_all(out_dir: &Path) {
    fs::create_dir_all(out_dir).expect("基準のフォルダを作る");
    let mut manifest = BufWriter::new(File::create(out_dir.join("manifest.txt")).unwrap());
    for path in &list_books() {
        let name = file_name(path);
        let (_engine, pages) = layout_book(path).unwrap_or_else(|e| panic!("{name}: {e}"));
        write_book_snapshot(&out_dir.join(format!("{name}.snap")), &pages);
        let total_items: usize = pages.iter().map(|p| flat(p).len()).sum();
        let total_links: usize = pages.iter().map(|p| p.links().len()).sum();
        let mut all_hash: u64 = 0xcbf29ce484222325;
        for p in &pages {
            all_hash ^= fnv1a_64(&encode_page(p));
            all_hash = all_hash.wrapping_mul(0x100000001b3);
        }
        let line = format!(
            "{:<42} pages={:<5} items={:<8} links={:<6} hash={all_hash:016x}",
            name,
            pages.len(),
            total_items,
            total_links
        );
        writeln!(manifest, "{line}").unwrap();
        println!("SNAP {line}");
    }
}

/// 全部の本が基準と同じなら `true`。
fn compare_all(base_dir: &Path) -> bool {
    let books = list_books();
    let mut any_diff = false;
    let (mut total_pages, mut total_items) = (0usize, 0usize);
    for path in &books {
        let name = file_name(path);
        let pages = match layout_book(path) {
            Ok((_, pages)) => pages,
            Err(e) => {
                println!("ERR  {name}: layout errors {e}");
                any_diff = true;
                continue;
            }
        };
        let mut r =
            BufReader::new(File::open(base_dir.join(format!("{name}.snap"))).expect("基準を開く"));
        let expected_pages = read_u64(&mut r) as usize;
        if expected_pages != pages.len() {
            println!(
                "DIFF {name}: page count expected={expected_pages} got={}",
                pages.len()
            );
            any_diff = true;
            continue;
        }
        let mut book_diff = false;
        for (pi, page) in pages.iter().enumerate() {
            let exp_len = read_u64(&mut r) as usize;
            let mut exp_buf = vec![0u8; exp_len];
            r.read_exact(&mut exp_buf).unwrap();
            let got_buf = encode_page(page);
            if exp_buf != got_buf {
                println!(
                    "DIFF {name} page {pi} (chapter {}): bytes differ (expected_len={}, got_len={}, items={}, char={}..{})",
                    page.range().chapter_index(),
                    exp_buf.len(),
                    got_buf.len(),
                    flat(page).len(),
                    page.range().range().start(),
                    page.range().range().end()
                );
                if let Some(pos) = exp_buf.iter().zip(&got_buf).position(|(a, b)| a != b) {
                    println!(
                        "  first diff at byte {pos}: exp={:02x} got={:02x}",
                        exp_buf[pos], got_buf[pos]
                    );
                }
                book_diff = true;
                any_diff = true;
                break;
            }
        }
        total_pages += pages.len();
        let items: usize = pages.iter().map(|p| flat(p).len()).sum();
        total_items += items;
        if !book_diff {
            println!(
                "OK   {:<42} pages={:<5} items={:<8} (exact match)",
                name,
                pages.len(),
                items
            );
        }
    }
    println!(
        "\nSummary: books={} pages={total_pages} items={total_items} status={}",
        books.len(),
        if any_diff { "MISMATCH" } else { "EXACT_MATCH" }
    );
    !any_diff
}

/// 本ごと・ページごとの表（本, ページ, 章, 開始, 終了, 項目数, ハッシュ, 字の数, 横に倒した字の数）。
fn pagesum(out: &Path) {
    let mut w = BufWriter::new(File::create(out).expect("表を作る"));
    for path in list_books() {
        let name = file_name(&path);
        let (_engine, pages) = layout_book(&path).unwrap_or_else(|e| panic!("{name}: {e}"));
        for (i, p) in pages.iter().enumerate() {
            let h = fnv1a_64(&encode_page(p));
            let (mut glyphs, mut rotated) = (0usize, 0usize);
            for it in flat(p) {
                if let Flat::Glyph(g) = it {
                    glyphs += 1;
                    if g.orientation() != GlyphOrientation::Upright {
                        rotated += 1;
                    }
                }
            }
            writeln!(
                w,
                "{}\t{}\t{}\t{}\t{}\t{}\t{:016x}\t{}\t{}",
                name,
                i,
                p.range().chapter_index(),
                p.range().range().start(),
                p.range().range().end(),
                flat(p).len(),
                h,
                glyphs,
                rotated
            )
            .unwrap();
        }
    }
}

/// 指定したページ（`章:開始位置` のコンマ区切り）の字を 1 行ずつ書く。
fn pagedetail(book_name: &str, keys: &str, out: &Path) {
    let path = Path::new(&books_dir()).join(book_name);
    let (_engine, pages) = layout_book(&path).unwrap_or_else(|e| panic!("{book_name}: {e}"));
    let want: Vec<(usize, usize)> = keys
        .split(',')
        .filter_map(|k| {
            let (c, s) = k.split_once(':')?;
            Some((c.parse().ok()?, s.parse().ok()?))
        })
        .collect();
    let mut w = BufWriter::new(File::create(out).expect("書き出し先を作る"));
    for p in &pages {
        if !want.contains(&(p.range().chapter_index(), p.range().range().start().get())) {
            continue;
        }
        writeln!(
            w,
            "PAGE {}:{} end={} items={}",
            p.range().chapter_index(),
            p.range().range().start(),
            p.range().range().end(),
            flat(p).len()
        )
        .unwrap();
        for it in flat(p) {
            if let Flat::Glyph(g) = it {
                writeln!(
                    w,
                    "G {:?} off={} x={:.2} y={:.2} cw={:.2} ch={:.2} fs={:.2} rot={} ann={}",
                    g.source_char(),
                    g.text_range().start().get(),
                    g.cell().x,
                    g.cell().y,
                    g.cell().width,
                    g.cell().height,
                    g.font_size(),
                    g.orientation() != GlyphOrientation::Upright,
                    g.role() == GlyphRole::Annotation
                )
                .unwrap();
            }
        }
    }
}

/// ページごとの画素のハッシュの表（本, ページ, ハッシュ, 横に倒した字の数）。
fn pixsum(out: &Path) {
    let mut w = BufWriter::new(File::create(out).expect("表を作る"));
    for path in list_books() {
        let name = file_name(&path);
        let (_engine, pages) = layout_book(&path).unwrap_or_else(|e| panic!("{name}: {e}"));
        let mut renderer = hayate_kumihan_render_tiny_skia::Renderer::new();
        for (i, p) in pages.iter().enumerate() {
            let pm = renderer
                .render(
                    p,
                    &hayate_kumihan_render_tiny_skia::RenderOptions::new(verify_scale()),
                )
                .expect("描く")
                .into_pixmap();
            let rotated = flat(p)
                .into_iter()
                .filter(|it| matches!(it, Flat::Glyph(g) if g.orientation() != GlyphOrientation::Upright))
                .count();
            writeln!(
                w,
                "{}\t{}\t{:016x}\t{}",
                name,
                i,
                fnv1a_64(pm.data()),
                rotated
            )
            .unwrap();
        }
    }
}

// === 固定レイアウトの本を作る（外の本を使わず、描く順を確かめるための合成の本） ===

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for &x in data {
        a = (a + u32::from(x)) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

/// 縮めない（stored）の zlib で包んだ、`width` × `height` の RGBA の PNG。
pub(crate) fn png(width: u32, height: u32, color: [u8; 4]) -> Vec<u8> {
    let mut raw = Vec::new();
    for y in 0..height {
        raw.push(0);
        for x in 0..width {
            let shade = ((x + y) % 4) as u8 * 16;
            raw.extend_from_slice(&[
                color[0].saturating_sub(shade),
                color[1].saturating_sub(shade),
                color[2].saturating_sub(shade),
                color[3],
            ]);
        }
    }
    let mut z = vec![0x78, 0x01];
    let mut chunks = raw.chunks(65535).peekable();
    while let Some(chunk) = chunks.next() {
        z.push(u8::from(chunks.peek().is_none()));
        z.extend_from_slice(&(chunk.len() as u16).to_le_bytes());
        z.extend_from_slice(&(!(chunk.len() as u16)).to_le_bytes());
        z.extend_from_slice(chunk);
    }
    z.extend_from_slice(&adler32(&raw).to_be_bytes());
    let mut out = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    let mut chunk = |kind: &[u8; 4], data: &[u8]| {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let mut body = kind.to_vec();
        body.extend_from_slice(data);
        out.extend_from_slice(&body);
        out.extend_from_slice(&crc32(&body).to_be_bytes());
    };
    let mut header = Vec::new();
    header.extend_from_slice(&width.to_be_bytes());
    header.extend_from_slice(&height.to_be_bytes());
    header.extend_from_slice(&[8, 6, 0, 0, 0]);
    chunk(b"IHDR", &header);
    chunk(b"IDAT", &z);
    chunk(b"IEND", &[]);
    out
}

/// 縮めない（stored）ZIP を作る。
pub(crate) fn stored_zip(files: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut directory = Vec::new();
    for (name, data) in files {
        let offset = out.len() as u32;
        let crc = crc32(data);
        let mut local = Vec::new();
        local.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        local.extend_from_slice(&[20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        local.extend_from_slice(&crc.to_le_bytes());
        local.extend_from_slice(&(data.len() as u32).to_le_bytes());
        local.extend_from_slice(&(data.len() as u32).to_le_bytes());
        local.extend_from_slice(&(name.len() as u16).to_le_bytes());
        local.extend_from_slice(&[0, 0]);
        local.extend_from_slice(name.as_bytes());
        out.extend_from_slice(&local);
        out.extend_from_slice(data);
        let mut entry = Vec::new();
        entry.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        entry.extend_from_slice(&[20, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        entry.extend_from_slice(&crc.to_le_bytes());
        entry.extend_from_slice(&(data.len() as u32).to_le_bytes());
        entry.extend_from_slice(&(data.len() as u32).to_le_bytes());
        entry.extend_from_slice(&(name.len() as u16).to_le_bytes());
        entry.extend_from_slice(&[0; 12]);
        entry.extend_from_slice(&offset.to_le_bytes());
        entry.extend_from_slice(name.as_bytes());
        directory.extend_from_slice(&entry);
    }
    let start = out.len() as u32;
    out.extend_from_slice(&directory);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&[0, 0, 0, 0]);
    out.extend_from_slice(&(files.len() as u16).to_le_bytes());
    out.extend_from_slice(&(files.len() as u16).to_le_bytes());
    out.extend_from_slice(&(directory.len() as u32).to_le_bytes());
    out.extend_from_slice(&start.to_le_bytes());
    out.extend_from_slice(&[0, 0]);
    out
}

/// 固定レイアウトの EPUB を 1 冊作る。画像だけのページと、`z-index` の違う箱・段落が
/// 重なる文字のページ、右ページと左ページの対を含む。
pub(crate) fn synthetic_fixed_epub() -> Vec<u8> {
    stored_zip(&synthetic_fixed_files())
}

/// `synthetic_fixed_epub` の ZIP の中のファイル。
pub(crate) fn synthetic_fixed_files() -> Vec<(&'static str, Vec<u8>)> {
    let container = r#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
<rootfiles><rootfile full-path="content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#;
    let opf = r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:title>固定レイアウトの確かめ</dc:title><dc:language>ja</dc:language>
<meta property="rendition:layout">pre-paginated</meta>
<meta property="rendition:viewport">width=600, height=800</meta>
</metadata>
<manifest>
<item id="p1" href="p1.xhtml" media-type="application/xhtml+xml"/>
<item id="p2" href="p2.xhtml" media-type="application/xhtml+xml"/>
<item id="p3" href="p3.xhtml" media-type="application/xhtml+xml"/>
<item id="a" href="img/a.png" media-type="image/png"/>
<item id="b" href="img/b.png" media-type="image/png"/>
</manifest>
<spine page-progression-direction="rtl">
<itemref idref="p1"/>
<itemref idref="p2" properties="rendition:page-spread-right"/>
<itemref idref="p3" properties="rendition:page-spread-left"/>
</spine>
</package>"#;
    let head = r#"<?xml version="1.0" encoding="UTF-8"?><html xmlns="http://www.w3.org/1999/xhtml"><head><meta name="viewport" content="width=600, height=800"/><title>t</title></head>"#;
    let p1 = format!(
        r#"{head}<body><img src="img/a.png" style="width:600px;height:800px"/></body></html>"#
    );
    let p2 = format!(
        r#"{head}<body><div style="background:#cde;z-index:-1;padding:8px;position:relative">うしろの箱</div><p style="position:relative;z-index:3;background:#fdd">前の段落です。</p><p>本文は、重なりを確かめるための短い文である。</p><div style="position:relative;z-index:1;background:#dfd">中の箱</div><div style="position:relative;z-index:2;background:#ddf;margin-top:-20px">手前の箱</div></body></html>"#
    );
    let p3 = format!(
        r#"{head}<body><p>三ページ目の本文。</p><img src="img/a.png" style="width:300px;height:300px"/></body></html>"#
    );
    vec![
        ("mimetype", b"application/epub+zip".to_vec()),
        ("META-INF/container.xml", container.as_bytes().to_vec()),
        ("content.opf", opf.as_bytes().to_vec()),
        ("p1.xhtml", p1.into_bytes()),
        ("p2.xhtml", p2.into_bytes()),
        ("p3.xhtml", p3.into_bytes()),
        ("img/a.png", png(24, 32, [200, 120, 80, 255])),
        ("img/b.png", png(16, 16, [60, 120, 200, 255])),
    ]
}

fn make_fixed(dir: &Path) {
    fs::create_dir_all(dir).expect("フォルダを作る");
    fs::write(dir.join("fixed-synthetic.epub"), synthetic_fixed_epub()).expect("本を書く");
}

/// スクロール表示の確かめに使う、`z-index` の違う段落が章をまたいで並ぶ合成の EPUB。
/// 帯をつなげて 1 枚にしたとき、帯ごとでなく全体で並べ替えないと順が変わる。
fn synthetic_scroll_epub() -> Vec<u8> {
    let container = r#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
<rootfiles><rootfile full-path="content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#;
    let opf = r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:title>スクロールの確かめ</dc:title><dc:language>ja</dc:language>
</metadata>
<manifest>
<item id="c1" href="c1.xhtml" media-type="application/xhtml+xml"/>
<item id="c2" href="c2.xhtml" media-type="application/xhtml+xml"/>
</manifest>
<spine>
<itemref idref="c1"/>
<itemref idref="c2"/>
</spine>
</package>"#;
    let chapter = |tag: &str| {
        let mut body = String::new();
        for i in 0..60 {
            let z = [5, -2, 0, 3, 1][i % 5];
            let color = ["#fdd", "#dfd", "#ddf", "#ffd", "#dff"][i % 5];
            body.push_str(&format!(
                r#"<p style="position:relative;z-index:{z};background:{color}">{tag}の{i}番目の段落です。重なる順を確かめるために、少し長めの文を置いておきます。</p>"#
            ));
        }
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><html xmlns="http://www.w3.org/1999/xhtml"><head><title>t</title></head><body>{body}</body></html>"#
        )
    };
    stored_zip(&[
        ("mimetype", b"application/epub+zip".to_vec()),
        ("META-INF/container.xml", container.as_bytes().to_vec()),
        ("content.opf", opf.as_bytes().to_vec()),
        ("c1.xhtml", chapter("前の章").into_bytes()),
        ("c2.xhtml", chapter("後の章").into_bytes()),
    ])
}

fn make_scroll(dir: &Path) {
    fs::create_dir_all(dir).expect("フォルダを作る");
    fs::write(dir.join("scroll-synthetic.epub"), synthetic_scroll_epub()).expect("本を書く");
}

fn main() {
    let args: Vec<String> = std::env::args().filter(|a| a != "--font-names").collect();
    let arg = |i: usize| args.get(i).unwrap_or_else(|| usage());
    match args.get(1).map(String::as_str) {
        Some("snapshot") => snapshot_all(Path::new(arg(2))),
        Some("compare") => {
            if !compare_all(Path::new(arg(2))) {
                std::process::exit(1);
            }
        }
        Some("pagesum") => pagesum(Path::new(arg(2))),
        Some("pixsum") => pixsum(Path::new(arg(2))),
        Some("makescroll") => make_scroll(Path::new(arg(2))),
        Some("makefixed") => make_fixed(Path::new(arg(2))),
        Some("pagedetail") => pagedetail(arg(2), arg(3), Path::new(arg(4))),
        Some("baseline") => baseline::run(&args[2..]),
        Some("itemdump") => compare::itemdump(arg(2), args.get(3).map(Path::new)),
        Some("firstdiff") => {
            if !compare::firstdiff(arg(2), arg(3), &args[4.min(args.len())..]) {
                std::process::exit(1);
            }
        }
        Some("glyphimages") => match glyphs::render_glyph_images() {
            Ok(text) => print!("{text}"),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        },
        Some("synth") => synth::write_all(Path::new(arg(2))),
        Some("synth-chars") => chars::print_used(),
        Some("missing-chars") => chars::print_missing(args.get(2).map(String::as_str)),
        _ => usage(),
    }
}

fn usage() -> ! {
    eprintln!("使い方: verify [--font-names] <snapshot DIR | compare DIR | pagesum OUT | pixsum OUT | makefixed DIR | makescroll DIR | pagedetail 本 章:開始,... OUT | baseline check/update/list | itemdump 本 [OUT] | firstdiff 前の実行ファイル 後の実行ファイル [本...] | synth DIR | synth-chars | missing-chars [字体]>（本の場所は VERIFY_BOOKS）");
    std::process::exit(2);
}

#[cfg(test)]
mod tests {
    use super::*;
    use hayate_kumihan::Book;

    const TEST_FONT: &[u8] =
        include_bytes!("../../../crates/kumihan/tests/fonts/HayateTestSerif.ttf");

    fn tiny_pages() -> Vec<Page> {
        let mut engine = Engine::new();
        let font = engine.load_user_font_bytes(TEST_FONT).expect("字体を読む");
        let book =
            Book::from_html("<p>吾輩は猫である。名前はまだ無い。</p>", "t").expect("本を作る");
        let mut settings = verify_settings();
        settings.font_family = font.families[0].clone();
        engine
            .session(book)
            .expect("本を開く")
            .layout(&settings)
            .expect("組む")
            .pages
    }

    #[test]
    fn a_face_is_named_by_its_own_family_weight_and_slant() {
        let mut engine = Engine::new();
        let font = engine.load_user_font_bytes(TEST_FONT).expect("字体を読む");
        let name = face_name(TEST_FONT, 0).expect("名前を読む");
        assert_eq!(name, format!("{}/400/upright", font.families[0]));
        assert_eq!(face_name(&TEST_FONT[..40], 0), None);
    }

    #[test]
    fn fnv1a_matches_the_published_vectors() {
        assert_eq!(fnv1a_64(b""), 0xcbf29ce484222325);
        assert_eq!(fnv1a_64(b"a"), 0xaf63dc4c8601ec8c);
        assert_eq!(fnv1a_64(b"foobar"), 0x85944171f73967e8);
    }

    #[test]
    fn a_page_encodes_to_the_same_bytes_every_time() {
        let (first, second) = (tiny_pages(), tiny_pages());
        assert!(!first.is_empty());
        assert_eq!(first.len(), second.len());
        for (a, b) in first.iter().zip(&second) {
            assert!(!encode_page(a).is_empty());
            assert_eq!(encode_page(a), encode_page(b));
        }
    }

    /// 合成した固定レイアウトの本の文字のページで、`z-index` の違う箱が、値の小さい順に並ぶこと。
    #[test]
    fn the_synthetic_fixed_book_paints_boxes_in_z_index_order() {
        let dir = std::env::temp_dir().join(format!("kumihan-verify-fixed-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("fixed.epub");
        fs::write(&file, synthetic_fixed_epub()).unwrap();
        let mut engine = Engine::new();
        let font = engine.load_user_font_bytes(TEST_FONT).expect("字体を読む");
        let book = hayate_kumihan::open(&file).expect("本を開く");
        fs::remove_dir_all(&dir).unwrap();
        assert!(book.is_fixed_layout());
        assert_eq!(book.fixed_layout_pages().len(), 3);
        let mut settings = verify_settings();
        settings.font_family = font.families[0].clone();
        let page = engine
            .session(book)
            .expect("本を開く")
            .fixed_layout_single_page_typeset(1, 1000.0, 1400.0, &settings)
            .expect("組む")
            .expect("ページがある")
            .page;
        // 文書の中では、うしろ（-1）・前（3）・間（1）・手前（2）の順に書いてある。
        let position = |rgb: [u8; 3]| {
            flat(&page)
                .into_iter()
                .position(|item| matches!(item, Flat::Rect(r) if [r.color().r, r.color().g, r.color().b] == rgb))
                .expect("箱がある")
        };
        let (back, between, front, top) = (
            position([0xcc, 0xdd, 0xee]),
            position([0xdd, 0xff, 0xdd]),
            position([0xdd, 0xdd, 0xff]),
            position([0xff, 0xdd, 0xdd]),
        );
        assert!(back < between && between < front && front < top);
    }

    #[test]
    fn a_snapshot_file_holds_what_encode_page_gives() {
        let pages = tiny_pages();
        let dir = std::env::temp_dir().join(format!("kumihan-verify-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("one.snap");
        write_book_snapshot(&file, &pages);
        let mut r = BufReader::new(File::open(&file).unwrap());
        assert_eq!(read_u64(&mut r) as usize, pages.len());
        for page in &pages {
            let len = read_u64(&mut r) as usize;
            let mut bytes = vec![0u8; len];
            r.read_exact(&mut bytes).unwrap();
            assert_eq!(bytes, encode_page(page));
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    /// 本のフォルダ（`VERIFY_BOOKS`）が渡されているときだけ、基準を取ってすぐ比べて一致することを確かめる。
    /// 本が無い環境では何もしない。
    #[test]
    fn books_match_their_own_snapshot() {
        if std::env::var_os("VERIFY_BOOKS").is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("kumihan-verify-books-{}", std::process::id()));
        snapshot_all(&dir);
        assert!(compare_all(&dir));
        fs::remove_dir_all(&dir).unwrap();
    }
}
