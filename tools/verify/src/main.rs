//! 組版の結果が変わっていないことを、バイト単位で確かめる道具。
//!
//! 本の入った場所を環境変数 `VERIFY_BOOKS` で渡す。本は読むだけで、公開しない。
//! `VERIFY_MODE` が `h` または `v` のときは、書字方向を固定する。
//! `VERIFY_LAYOUT` が `flow`・`stacked` のときは章ごとのスクロール表示を、`fixed` のときは固定レイアウトの本を組む。
//! `VERIFY_FORMAT` が `v2` のときは、写し方を v2 にする（項目を `z_index` で安定に並べ替えてから書き、`z_index` は書かない）。
//!
//! ```text
//! verify snapshot <dir>    全ページの表示リストを <dir> に書く（基準を取る）
//! verify compare <dir>     今の組版を <dir> の基準と比べる（違えば終了コード 1）
//! verify pagesum <out.tsv> ページごとの範囲・項目数・ハッシュの表を書く
//! verify pixsum <out.tsv>  ページごとの画素のハッシュの表を書く
//! verify makefixed <dir>   固定レイアウトの合成の本を <dir> に書く（`VERIFY_LAYOUT=fixed` で組む）
//! verify makescroll <dir>  スクロール表示の確かめに使う合成の本を <dir> に書く（`VERIFY_LAYOUT=flow`・`stacked` で組む）
//! verify pagedetail <本のファイル名> <章:開始,...> <out.txt>  指定したページの字を 1 行ずつ書く
//! ```

use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};

use hayate_kumihan::display::{
    BlendMode, ClipCoord, ClipPath, DecodedImage, DisplayEffects, DisplayItem, FilterFn,
    GlyphOrientation, GlyphPlacement, GlyphRole, Gradient, GradientKind, ImageMeta, ImagePlacement,
    LinkArea, LinkTarget, Page, RectPlacement, Shadow, Transform,
};
use hayate_kumihan::fixed_layout::fixed_layout_spreads;
use hayate_kumihan::{Engine, LayoutSettings, NonLinear, PageSide, ScrollMode, WritingMode};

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
    s.margin = margin;
    s.margin_top = None;
    s.margin_right = None;
    s.margin_bottom = None;
    s.margin_left = None;
    s.gutter = 0.0;
    s.page_side = PageSide::Single;
    s.max_line_length = None;
    s.font_size = font_size;
    s.font_family = "Noto Serif CJK JP".to_string();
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

fn list_books() -> Vec<PathBuf> {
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
enum LayoutKind {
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
    let mut engine = Engine::new();
    let book = engine.open_book(path).expect("本を開く");
    let settings = verify_settings();
    let pages = match layout_kind() {
        LayoutKind::Pages => engine.layout(&book, &settings).expect("組む"),
        LayoutKind::Flow | LayoutKind::Stacked => {
            let mode = if layout_kind() == LayoutKind::Flow {
                ScrollMode::Flow
            } else {
                ScrollMode::Stacked
            };
            (0..book.chapters.len())
                .map(|chapter| {
                    engine
                        .layout_chapter_scroll(&book, chapter, &settings, mode)
                        .expect("スクロールで組む")
                })
                .collect()
        }
        LayoutKind::Fixed => {
            let (w, h) = FIXED_VIEWPORT;
            let mut pages = Vec::new();
            for spread in fixed_layout_spreads(&book, w, h, true) {
                pages.push(
                    engine
                        .fixed_layout_spread_page_typeset(&book, &spread, w, h, &settings)
                        .expect("見開きを組む"),
                );
            }
            for index in 0..book.fixed_layout_pages.len() {
                pages.extend(
                    engine
                        .fixed_layout_single_page_typeset(&book, index, w, h, &settings)
                        .expect("1 ページを組む"),
                );
            }
            pages
        }
    };
    let warnings = engine.take_layout_warnings();
    if warnings.is_empty() {
        Ok((engine, pages))
    } else {
        Err(format!("{warnings:?}"))
    }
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
    fn i32(&mut self, v: i32) {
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

fn fnv1a_64(data: &[u8]) -> u64 {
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
    bw.u32(img.width);
    bw.u32(img.height);
    bw.u64(img.rgba.len() as u64);
    bw.u64(fnv1a_64(&img.rgba));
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
}

fn write_glyph<W: Write>(bw: &mut BinWriter<W>, g: &GlyphPlacement, v2: bool) {
    let cell = g.cell();
    let range = g.text_range();
    bw.str(&format!("{:?}", g.font()));
    write_effects(bw, g.effects());
    bw.f32(cell.x);
    bw.f32(cell.y);
    bw.f32(cell.width);
    bw.f32(cell.height);
    bw.f32(g.font_size());
    bw.u32(range.start.get() as u32);
    if !v2 {
        bw.i32(g.z_index());
    }
    bw.rgba(g.color());
    bw.u32(g.source_char() as u32);
    bw.u32(g.flags().bits());
    bw.u16(g.glyph_id());
    bw.u16(g.weight().0);
    bw.u16((range.end.get() - range.start.get()) as u16);
    bw.bool(g.orientation() == GlyphOrientation::Sideways);
    bw.bool(g.role() == GlyphRole::Annotation);
}

fn write_rect<W: Write>(bw: &mut BinWriter<W>, r: &RectPlacement, v2: bool) {
    bw.f32(r.rect.x);
    bw.f32(r.rect.y);
    bw.f32(r.rect.width);
    bw.f32(r.rect.height);
    bw.rgba(r.color);
    if !v2 {
        // v1 の `radius`（四隅が同じときの値）は、四隅の値から作る。
        let [a, b, c, d] = r.corner_radii;
        bw.f32(if a == b && b == c && c == d { a } else { 0.0 });
    }
    for &rad in &r.corner_radii {
        bw.f32(rad);
    }
    write_effects(bw, r.effects());
    if !v2 {
        bw.i32(r.z_index);
    }
}

fn write_image_meta<W: Write>(bw: &mut BinWriter<W>, m: Option<&ImageMeta>) {
    let Some(m) = m else {
        bw.u8(0);
        return;
    };
    bw.u8(1);
    bw.opt_str(m.href.as_deref());
    bw.str(&m.alt);
    match m.crop {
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

fn write_image<W: Write>(bw: &mut BinWriter<W>, img: &ImagePlacement, v2: bool) {
    bw.f32(img.rect.x);
    bw.f32(img.rect.y);
    bw.f32(img.rect.width);
    bw.f32(img.rect.height);
    write_decoded_image(bw, &img.image.decode().expect("decode"));
    write_image_meta(bw, img.meta.as_deref());
    bw.u32(img.intrinsic_width);
    bw.u32(img.intrinsic_height);
    bw.f32(img.corner_radius);
    write_effects(bw, img.effects());
    if !v2 {
        bw.i32(img.z_index);
    }
}

fn write_link<W: Write>(bw: &mut BinWriter<W>, l: &LinkArea) {
    bw.f32(l.rect.x);
    bw.f32(l.rect.y);
    bw.f32(l.rect.width);
    bw.f32(l.rect.height);
    match &l.target {
        LinkTarget::Internal {
            href,
            chapter_index,
            char_offset,
        } => {
            bw.str(href);
            bw.opt_usize(Some(*chapter_index));
            bw.opt_usize(char_offset.map(|c| c.get()));
        }
        LinkTarget::External { href } => {
            bw.str(href);
            bw.opt_usize(None);
            bw.opt_usize(None);
        }
        _ => panic!("unknown variant"),
    }
}

/// 写し方を `VERIFY_FORMAT` で選ぶ。`v2` のときは、項目を `z_index` で安定に並べ替えてから書き、
/// `z_index` と v1 の合成した `radius` は書かない。それ以外は v1。
fn is_v2() -> bool {
    static V2: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *V2.get_or_init(|| std::env::var("VERIFY_FORMAT").as_deref() == Ok("v2"))
}

fn encode_page(page: &Page) -> Vec<u8> {
    encode_page_as(page, is_v2())
}

fn encode_page_as(page: &Page, v2: bool) -> Vec<u8> {
    let mut buf = Vec::with_capacity(page.items.len() * 64 + 64);
    let mut bw = BinWriter { w: &mut buf };
    bw.f32(page.width);
    bw.f32(page.height);
    bw.u64(page.chapter_index as u64);
    bw.u64(page.char_start.get() as u64);
    bw.u64(page.char_end.get() as u64);
    bw.bool(page.vertical);
    match page.background {
        None => bw.u8(0),
        Some(bg) => {
            bw.u8(1);
            bw.rgba(bg);
        }
    }
    bw.u64(page.links.len() as u64);
    for l in &page.links {
        write_link(&mut bw, l);
    }
    bw.u64(page.items.len() as u64);
    let mut items: Vec<&DisplayItem> = page.items.iter().collect();
    if v2 {
        items.sort_by_key(|item| item.z_index());
    }
    for item in items {
        match item {
            DisplayItem::Glyph(g) => {
                bw.u8(1);
                write_glyph(&mut bw, g, v2);
            }
            DisplayItem::Rect(r) => {
                bw.u8(2);
                write_rect(&mut bw, r, v2);
            }
            DisplayItem::Image(img) => {
                bw.u8(3);
                write_image(&mut bw, img, v2);
            }
            _ => panic!("unknown variant"),
        }
    }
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

fn file_name(path: &Path) -> String {
    path.file_name().unwrap().to_string_lossy().to_string()
}

fn snapshot_all(out_dir: &Path) {
    fs::create_dir_all(out_dir).expect("基準のフォルダを作る");
    let mut manifest = BufWriter::new(File::create(out_dir.join("manifest.txt")).unwrap());
    for path in &list_books() {
        let name = file_name(path);
        let (_engine, pages) = layout_book(path).unwrap_or_else(|e| panic!("{name}: {e}"));
        write_book_snapshot(&out_dir.join(format!("{name}.snap")), &pages);
        let total_items: usize = pages.iter().map(|p| p.items.len()).sum();
        let total_links: usize = pages.iter().map(|p| p.links.len()).sum();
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
                    page.chapter_index,
                    exp_buf.len(),
                    got_buf.len(),
                    page.items.len(),
                    page.char_start,
                    page.char_end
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
        let items: usize = pages.iter().map(|p| p.items.len()).sum();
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
            for it in &p.items {
                if let DisplayItem::Glyph(g) = it {
                    glyphs += 1;
                    if g.orientation() == GlyphOrientation::Sideways {
                        rotated += 1;
                    }
                }
            }
            writeln!(
                w,
                "{}\t{}\t{}\t{}\t{}\t{}\t{:016x}\t{}\t{}",
                name,
                i,
                p.chapter_index,
                p.char_start,
                p.char_end,
                p.items.len(),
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
        if !want.contains(&(p.chapter_index, p.char_start.get())) {
            continue;
        }
        writeln!(
            w,
            "PAGE {}:{} end={} items={}",
            p.chapter_index,
            p.char_start,
            p.char_end,
            p.items.len()
        )
        .unwrap();
        for it in &p.items {
            if let DisplayItem::Glyph(g) = it {
                writeln!(
                    w,
                    "G {:?} off={} x={:.2} y={:.2} cw={:.2} ch={:.2} fs={:.2} rot={} ann={}",
                    g.source_char(),
                    g.text_range().start.get(),
                    g.cell().x,
                    g.cell().y,
                    g.cell().width,
                    g.cell().height,
                    g.font_size(),
                    g.orientation() == GlyphOrientation::Sideways,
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
        let (engine, pages) = layout_book(&path).unwrap_or_else(|e| panic!("{name}: {e}"));
        let mut renderer = hayate_kumihan_render_tiny_skia::Renderer::new();
        for (i, p) in pages.iter().enumerate() {
            let pm = renderer.render(p, engine.fonts()).expect("描く");
            let rotated = p
                .items
                .iter()
                .filter(|it| matches!(it, DisplayItem::Glyph(g) if g.orientation() == GlyphOrientation::Sideways))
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
fn png(width: u32, height: u32, color: [u8; 4]) -> Vec<u8> {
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
fn stored_zip(files: &[(&str, Vec<u8>)]) -> Vec<u8> {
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
fn synthetic_fixed_epub() -> Vec<u8> {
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
        r#"{head}<body><div style="background:#cde;z-index:-1;padding:8px;position:relative">うしろの箱</div><p style="position:relative;z-index:3;background:#fdd">前の段落です。</p><p>本文は、描く順を確かめるための短い文である。</p><div style="position:relative;z-index:1;background:#dfd">間の箱</div><div style="position:relative;z-index:2;background:#ddf;margin-top:-20px">手前の箱</div></body></html>"#
    );
    let p3 = format!(
        r#"{head}<body><p>三ページ目の本文。</p><img src="img/a.png" style="width:300px;height:300px"/></body></html>"#
    );
    stored_zip(&[
        ("mimetype", b"application/epub+zip".to_vec()),
        ("META-INF/container.xml", container.as_bytes().to_vec()),
        ("content.opf", opf.as_bytes().to_vec()),
        ("p1.xhtml", p1.into_bytes()),
        ("p2.xhtml", p2.into_bytes()),
        ("p3.xhtml", p3.into_bytes()),
        ("img/a.png", png(24, 32, [200, 120, 80, 255])),
        ("img/b.png", png(16, 16, [60, 120, 200, 255])),
    ])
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
    let args: Vec<String> = std::env::args().collect();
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
        _ => usage(),
    }
}

fn usage() -> ! {
    eprintln!("使い方: verify <snapshot DIR | compare DIR | pagesum OUT | pixsum OUT | makefixed DIR | makescroll DIR | pagedetail 本 章:開始,... OUT>（本の場所は VERIFY_BOOKS）");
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
        engine.layout(&book, &settings).expect("組む")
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

    #[test]
    fn v2_sorts_items_by_z_index_and_leaves_it_out() {
        let rect = |x: f32, z: i32| {
            let mut r = RectPlacement::new(x, 0.0, 10.0, 10.0, hayate_kumihan::Color::BLACK);
            r.z_index = z;
            DisplayItem::Rect(r)
        };
        let mut a = Page::new(100.0, 100.0);
        a.items = vec![rect(1.0, 2), rect(2.0, 0), rect(3.0, 2), rect(4.0, 0)];
        let mut b = Page::new(100.0, 100.0);
        b.items = vec![rect(2.0, 5), rect(4.0, 5), rect(1.0, 6), rect(3.0, 6)];
        assert_eq!(encode_page_as(&a, true), encode_page_as(&b, true));
        assert_ne!(encode_page_as(&a, false), encode_page_as(&b, false));
        let mut c = Page::new(100.0, 100.0);
        c.items = vec![rect(4.0, 0), rect(2.0, 0), rect(1.0, 2), rect(3.0, 2)];
        assert_ne!(encode_page_as(&a, true), encode_page_as(&c, true));
    }

    /// 合成した固定レイアウトの本が、並べ替えで順が変わる（`z_index` の違う）項目を持つこと。
    #[test]
    fn the_synthetic_fixed_book_has_items_whose_order_depends_on_z_index() {
        let dir = std::env::temp_dir().join(format!("kumihan-verify-fixed-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("fixed.epub");
        fs::write(&file, synthetic_fixed_epub()).unwrap();
        let mut engine = Engine::new();
        let font = engine.load_user_font_bytes(TEST_FONT).expect("字体を読む");
        let book = engine.open_book(&file).expect("本を開く");
        fs::remove_dir_all(&dir).unwrap();
        assert!(book.fixed_layout);
        assert_eq!(book.fixed_layout_pages.len(), 3);
        let mut settings = verify_settings();
        settings.font_family = font.families[0].clone();
        let page = engine
            .fixed_layout_single_page_typeset(&book, 1, 1000.0, 1400.0, &settings)
            .expect("組む")
            .expect("ページがある");
        let order: Vec<i32> = page.items.iter().map(DisplayItem::z_index).collect();
        assert!(order.iter().any(|&z| z < 0) && order.iter().any(|&z| z > 0));
        assert!(
            order.windows(2).any(|w| w[0] > w[1]),
            "並べ替えが要る並び: {order:?}"
        );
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
