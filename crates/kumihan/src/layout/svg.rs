//! SVG の復号（resvg）と、SVG 用の字体の表、SVG に対する上限の検査。

use super::{MAX_IMAGE_ALLOC, MAX_IMAGE_DIMENSION};
use crate::display::{DecodedImage, ImageId, LeftOutImage};
use crate::fonts::FontSystem;
use crate::FontAlias;
use fontdb::Family;
use std::sync::Arc;

/// The font database SVG `<text>` resolves its fonts from. Without the `svg`
/// feature no SVG is drawn, so this is an empty type that is never built.
#[cfg(feature = "svg")]
pub(crate) struct SvgFontDb {
    db: Arc<resvg::usvg::fontdb::Database>,
    /// 表の中の字体と総称の割り当てを見分ける値。表を作るときに 1 回だけ計算する。
    print: u64,
    fallback: super::svg_resolver::Fallback,
    /// 範囲のある面の写し。
    copies: Arc<super::svg_ranged::Copies>,
}

#[cfg(feature = "svg")]
impl std::ops::Deref for SvgFontDb {
    type Target = resvg::usvg::fontdb::Database;

    fn deref(&self) -> &Self::Target {
        &self.db
    }
}
#[cfg(not(feature = "svg"))]
pub(crate) struct SvgFontDb;

/// Without the `svg` feature an SVG is not an image: the caller drops it, as it drops
/// any image it cannot decode.
#[cfg(not(feature = "svg"))]
pub(crate) struct SvgImage(std::convert::Infallible);

#[cfg(not(feature = "svg"))]
impl SvgImage {
    pub(crate) fn raster_size(&self) -> (u32, u32) {
        match self.0 {}
    }

    pub(crate) fn self_contained(
        &self,
        _cancel: &crate::CancelToken,
    ) -> crate::Result<(Vec<u8>, bool)> {
        match self.0 {}
    }

    pub(crate) fn source(&self) -> Arc<[u8]> {
        match self.0 {}
    }

    pub(crate) fn copied_bytes(&self) -> usize {
        match self.0 {}
    }

    pub(crate) fn decode_cost(&self, _width: u32, _height: u32) -> u64 {
        match self.0 {}
    }

    pub(crate) fn key(&self) -> u64 {
        match self.0 {}
    }

    pub(crate) fn refused_image(&self) -> bool {
        match self.0 {}
    }

    pub(crate) fn text_left_out(&self) -> bool {
        match self.0 {}
    }

    pub(crate) fn faces_left_out(&self) -> bool {
        match self.0 {}
    }

    pub(crate) fn refused_names(&self) -> &[String] {
        match self.0 {}
    }

    pub(crate) fn same_picture(&self, _other: &SvgImage) -> bool {
        match self.0 {}
    }

    pub(crate) fn render(&self, _size: Option<(u32, u32)>) -> Option<Arc<DecodedImage>> {
        match self.0 {}
    }
}

#[cfg(not(feature = "svg"))]
pub(super) fn open_svg(
    _bytes: &Arc<[u8]>,
    _copied: usize,
    _svg_fonts: Option<&Arc<SvgFontDb>>,
    _book_images: Option<&SvgBookImages<'_>>,
    _pictures: Option<&mut Option<Vec<SvgPicture>>>,
    _drawn: Option<&mut SvgDrawn>,
) -> Result<SvgImage, Refused> {
    Err(Refused::Unreadable)
}

#[cfg(not(feature = "svg"))]
#[allow(clippy::too_many_arguments)]
pub(super) fn build_svg_font_db(
    _fs: &mut FontSystem,
    _own: &[FontAlias],
    _wanted: &std::collections::HashSet<String>,
    _bold: bool,
    _italic: bool,
    _preferred: Option<SvgPreferred<'_>>,
    _han: Option<crate::font_order::HanForm>,
    _chosen: &super::shaper::ChosenGenerics,
) -> Arc<SvgFontDb> {
    Arc::new(SvgFontDb)
}

/// 本文の `svg` の中のリンクの矩形を求めるのに、描く絵の木から取る物。
#[derive(Default)]
pub(crate) struct SvgDrawn {
    /// 絵の大きさ。
    pub(crate) size: (f32, f32),
    /// `id` のある `text` の矩形。
    pub(crate) texts: Vec<(String, TextArea)>,
    /// 中に `a` のある `text` の `id`。字ごとの矩形はこの `text` だけ集める。
    pub(crate) linked: std::collections::HashSet<String>,
}

/// 本文の `svg` の `text` 1 つの矩形。どれも絵に対する割合（左・上・右・下）。
pub(crate) struct TextArea {
    /// `text` の全体。
    pub(crate) area: [f32; 4],
    /// 中に `a` がある。
    pub(crate) linked: bool,
    /// 字ごとの矩形を、置いた順に。1 つの並びだけでできた `text` と、`a` の無い `text` では空。
    pub(crate) letters: Vec<Letter>,
    /// `letters` の字を置いた順につないだ物。
    pub(crate) written: String,
}

/// `text` の中の字 1 つ（合字なら 1 組）。
pub(crate) struct Letter {
    /// 字が属する並びの番号。行や書き方が変わると変わる。
    pub(crate) run: usize,
    /// [`TextArea::written`] の中の範囲。
    pub(crate) text: std::ops::Range<usize>,
    pub(crate) area: [f32; 4],
}

/// SVG を画像にできない理由。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refused {
    /// SVG でないか、読めない。
    Unreadable,
    /// 上限を超える。
    OverLimit,
}

/// SVG documents above this size, or with more elements than
/// this, are not rendered (parser CPU/memory guard).
pub(crate) const MAX_SVG_BYTES: usize = 8 * 1024 * 1024;
pub(crate) const MAX_SVG_ELEMENTS: usize = 100_000;
/// `clip-path`・`mask` が別の `clip-path`・`mask` を指す鎖の深さの上限。
/// 1 段ごとに、描く画像と同じ大きさのマスクが 1 枚（約 10 MB）要る。
const MAX_SVG_REFERENCE_DEPTH: usize = 8;
/// フィルターの費用（フィルターの項目の重み × 掛ける領域の画素数）の合計の上限。
/// 重みは、`feTurbulence` が octave の数、`feConvolveMatrix` が核の大きさ、
/// `feMorphology` が半径、そのほかは 1。ぼかしや影のような普通のフィルターは
/// 全面（1600×1600）でも、項目 1 つで 4×10⁶ ほど。上限は、最適化したビルドで 1 秒ほどかかる費用。
const MAX_SVG_FILTER_COST: f64 = 4.0e8;
/// 参照を辿った後の要素の数の上限。解析の前に数える。
#[cfg(feature = "svg")]
const MAX_SVG_EXPANDED_ELEMENTS: u64 = 4 * MAX_SVG_ELEMENTS as u64;
/// 参照を辿った後の、属性の値と字の中身のバイト数の上限。
#[cfg(feature = "svg")]
const MAX_SVG_EXPANDED_BYTES: u64 = 4 * MAX_SVG_BYTES as u64;
/// `<text>` の中の、空白を除いた字数（参照で繰り返す分を含む）の上限。超える SVG は字を描かない。
const MAX_SVG_TEXT_CHARS: usize = 20_000;
/// パターンの升 1 枚の画素の上限。resvg は、絵の大きさで切らずに升を作る。
const MAX_SVG_PATTERN_PIXELS: f64 = (MAX_IMAGE_ALLOC / 4) as f64;
/// 図形を塗る画素（図形ごとの外接矩形の面積の合計）の上限。これを超える大きさでは小さく描く。
const MAX_SVG_PAINT_PIXELS: f64 = 2.0e9;
/// 描く費用の見積もりの下限（バイト）。小さい絵を数えきれないほど描かせない。
const MIN_SVG_COST: u64 = 64 * 1024;
/// 描く費用の見積もりに足す、木の節・字・破線の刻み 1 つずつの重み（バイト）。既定の予算は
/// 最適化したビルドで 1 秒ほどの仕事にあたり、解析と描画にかかる時間に合わせて決めた。
const SVG_NODE_COST: u64 = 2 * 1024;
const SVG_CHAR_COST: u64 = 12 * 1024;
const SVG_DASH_COST: u64 = 16;
/// 破線の刻みの合計の上限。面積が小さくても、刻みの数だけ仕事がある。
const MAX_SVG_DASHES: u64 = 50_000_000;
/// 1 枚の SVG の、描く大きさによらない重み（節・字・破線と CSS を読む手間）の上限。描画器の
/// 1 回の復号の予算の既定と同じ 512 MiB。最初の 1 枚は予算を超えていても描くので、ここで揃える。
const MAX_SVG_WORK: u64 = 4 * MAX_IMAGE_ALLOC;
/// 重みが上限に近い SVG にも、塗る面積とフィルターに残す量（バイト）。[`draw_budget`] を見る。
const MIN_SVG_DRAW_WORK: u64 = MAX_SVG_WORK / 4;
/// tiny-skia が 1 本の線で作る刻みの上限。超える線は描かれない。
const MAX_PATH_DASHES: u64 = 1_000_000;
/// 知らせに名前を載せる、描けなかった中の画像の数。
const MAX_REFUSED_NAMES: usize = 4;

/// 1 つの `<svg>` が引けるラスタ画像（`<image>`）の数の上限。超えた分は描かず、
/// 文書の順で先頭の分だけを描く。
pub(super) const MAX_SVG_BOOK_IMAGES: usize = 16;
/// 1 つの `<svg>` が引く画像の、符号化されたままの大きさの合計の上限（usvg に渡すため写す）。
const MAX_SVG_ENCODED_BYTES: usize = 64 * 1024 * 1024;

#[cfg(feature = "svg")]
mod portable;

#[cfg(all(test, feature = "svg"))]
thread_local! {
    /// 外を読まない文書を書く時に、画像の中身を引くか解くかした回数（テスト用）。
    pub(super) static PICTURES_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// `<image>` の `href` が指す、本の中の名前。章の名前（と `<base href>`）から解く。
#[cfg(feature = "svg")]
fn book_name(chapter_href: &str, base: Option<&crate::html::Base>, href: &str) -> Option<String> {
    let href = match base {
        Some(base) => base.attribute("href", href, false),
        None => std::borrow::Cow::Borrowed(href),
    };
    crate::book::resolve_inside_book(chapter_href, &href)
}

/// 章の本文に書かれた `<svg>` の `<image>` が引く、本の中の画像。
pub(crate) struct SvgBookImages<'a> {
    /// 本の中の画像を、アーカイブの中の名前から引く（符号化されたままの中身）。引くのは本の中だけで、
    /// ファイルのパスとしては開かない。
    pub(crate) images: &'a (dyn Fn(&str) -> Option<Arc<[u8]>> + Send + Sync),
    /// `<svg>` を含む章の、アーカイブの中の名前（相対の参照の基準）。
    pub(crate) chapter_href: &'a str,
    /// その章の `<base href>`。
    pub(crate) base: Option<&'a crate::html::Base>,
}

/// Cached SVG font database: (db, families covered, bold covered,
/// italic covered). Rebuilt only when a document asks for more.
pub(super) type SvgFontCache = Option<(
    Arc<SvgFontDb>,
    std::collections::HashSet<String>,
    bool,
    bool,
    crate::chapter_fonts::FontTable,
)>;

/// 検査を通った SVG。持つのは中身と、描くのに要る本の画像と字体だけで、画素は
/// [`SvgImage::render`] が描くたびに作る。
#[cfg(feature = "svg")]
pub(crate) struct SvgImage {
    /// 字が多すぎて、字を描かないか。
    text_left_out: bool,
    /// 字体の写しが上限を超えるので、使わない面があるか。
    faces_left_out: bool,
    /// SVG の中身（SVGZ は展開したもの）。
    data: Arc<[u8]>,
    /// `data` が本の持つ中身でなく写しのときの、その長さ。
    copied: usize,
    /// 描いた絵を見分ける値。
    key: u64,
    /// 中のラスタ画像を展開する画素のバイト数。
    raster_bytes: u64,
    /// 元の単位の大きさで描くときの、図形を塗る画素とフィルターの費用。
    paint_area: f64,
    filter_area: f64,
    chapter_href: String,
    base: Option<Box<crate::html::Base>>,
    /// 組むときに引けた本の画像（アーカイブの中の名前と中身）。
    book_images: Vec<(String, Arc<[u8]>)>,
    /// `<text>` があるときの字体の表。
    fonts: Option<Arc<SvgFontDb>>,
    /// 中のラスタ画像を描くか（描く費用が上限を超える SVG は図形だけを描く）。
    draw_images: bool,
    /// 本の字体を `@font-face` の family で引くか。章に書いた `svg` だけで、`img` が指す絵では引かない
    /// （ブラウザーでも、画像の SVG は章の `@font-face` を引けない）。
    book_names: bool,
    /// 木の大きさ（SVG の単位）。
    size: (f32, f32),
    /// `<image>` のうち、組むときに描けないと分かるものがある。
    refused_image: bool,
    /// そのうち名前で指されたもの。
    refused_names: Vec<String>,
    /// 向けて PNG にした中の画像（元の中身の指紋と PNG）。解析のたびに作り直さない。
    turned: Vec<(ImageId, Arc<Vec<u8>>)>,
    /// 木の節と字と破線の刻みの重み（描く大きさによらない）。
    work: u64,
    /// 中の画像のうち、本体が壊れていて描けないもの。最初に描くときに調べる。
    broken: std::sync::OnceLock<Vec<LeftOutImage>>,
}

#[cfg(feature = "svg")]
fn refused(error: super::svg_expand::CountError) -> Refused {
    match error {
        super::svg_expand::CountError::Unreadable => Refused::Unreadable,
        super::svg_expand::CountError::TooComplex => Refused::OverLimit,
    }
}

/// Opens an SVG: parses it once, with every check that does not depend on the size it is
/// drawn at, and returns what drawing it needs. An error for non-SVG input and for an SVG
/// past a limit. `<text>` elements resolve fonts from `svg_fonts` (the engine's font database,
/// system + embedded faces) when provided.
#[cfg(feature = "svg")]
pub(super) fn open_svg(
    bytes: &Arc<[u8]>,
    // `bytes` が本の持つ中身でなく写しのときの、その長さ。
    copied: usize,
    svg_fonts: Option<&Arc<SvgFontDb>>,
    book_images: Option<&SvgBookImages<'_>>,
    // 画像を置くだけの SVG なら、画像ごとの位置と中身を入れる（[`pictures_of`]）。
    pictures: Option<&mut Option<Vec<SvgPicture>>>,
    // 描くときの大きさと、`id` のある `text` の矩形（[`text_areas`]）を入れる先。
    drawn: Option<&mut SvgDrawn>,
) -> Result<SvgImage, Refused> {
    // SVGZ is gzip-compressed SVG; expand bounded, then treat
    // as SVG. The cap is on the expanded size, so a zip bomb
    // cannot grow past the plain-SVG limit.
    if bytes.starts_with(&[0x1f, 0x8b]) {
        use std::io::Read;
        let mut expanded = Vec::new();
        flate2::read::GzDecoder::new(&bytes[..])
            .take(MAX_SVG_BYTES as u64 + 1)
            .read_to_end(&mut expanded)
            .map_err(|_| Refused::Unreadable)?;
        if expanded.len() > MAX_SVG_BYTES {
            return Err(Refused::OverLimit);
        }
        let length = expanded.len();
        return open_svg(
            &expanded.into(),
            length,
            svg_fonts,
            book_images,
            pictures,
            drawn,
        );
    }
    // XML の最初の要素が `svg` のものだけを SVG にする（中に `<svg` の字があるだけの
    // ラスタ画像などは、上限より先に外す）。
    if !crate::image::root_is_svg(bytes) {
        return Err(Refused::Unreadable);
    }
    if bytes.len() > MAX_SVG_BYTES
        || bytes.iter().filter(|&&b| b == b'<').count() > MAX_SVG_ELEMENTS
    {
        return Err(Refused::OverLimit);
    }
    // `<use>` などの参照は、解析の中で指す先を写して要素を増やす。解析は途中で止められないので、
    // 前に数える。
    stop_if_cancelled()?;
    let document = super::svg_expand::read(bytes).map_err(refused)?;
    stop_if_cancelled()?;
    let expanded = super::svg_expand::count(&document).map_err(refused)?;
    if expanded.elements > MAX_SVG_EXPANDED_ELEMENTS || expanded.bytes > MAX_SVG_EXPANDED_BYTES {
        return Err(Refused::OverLimit);
    }
    // 字が多すぎれば、字体を渡さずに解析する（usvg は字を図形にせず、ほかは描く）。
    let text_left_out = expanded.chars > MAX_SVG_TEXT_CHARS as u64;
    let fonts = svg_fonts.filter(|_| !text_left_out && svg_has_text(bytes));
    let book_names = book_images.is_some();
    // 引けた本の画像は、描くときのために控える。
    let taken = std::sync::Mutex::new(Vec::<(String, Arc<[u8]>)>::new());
    let take = |name: &str| {
        let bytes = (book_images?.images)(name)?;
        let mut taken = taken
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if taken.len() < MAX_SVG_BOOK_IMAGES && !taken.iter().any(|(n, _)| n == name) {
            taken.push((name.to_string(), Arc::clone(&bytes)));
        }
        Some(bytes)
    };
    let recording = book_images.map(|source| SvgBookImages {
        images: &take,
        chapter_href: source.chapter_href,
        base: source.base,
    });
    // ラスタ画像を引く解析を先に試す。引いた画像の復号の費用（下の `svg_raster_bytes`）が
    // 上限を超えるときは、画像を引かずに解析し直す（SVG の図形は描くが、ラスタ画像は描かない）。
    stop_if_cancelled()?;
    let turned = Turned::new(Vec::new(), true);
    let (mut tree, resolved, refused_image, refused_names) = parse_svg(
        &document,
        fonts,
        book_names,
        recording.as_ref(),
        true,
        &turned,
    )
    .ok_or(Refused::Unreadable)?;
    // 画像を引いて解析した木から拾う。下で画像を引かずに解析し直すと、画像は木に残らない。
    if let Some(pictures) = pictures.filter(|_| !svg_has_text(bytes)) {
        let taken = taken
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *pictures = pictures_of(&tree, &taken, &turned.list());
    }
    let draw_images =
        resolved == 0 || svg_raster_bytes(&tree).is_some_and(|bytes| bytes <= MAX_IMAGE_ALLOC);
    // 画像を引かない解析では、引けた画像もすべて描かない。
    let refused_image = refused_image || !draw_images;
    if !draw_images {
        tree = parse_svg(&document, fonts, book_names, None, false, &turned)
            .ok_or(Refused::Unreadable)?
            .0;
    }
    stop_if_cancelled()?;
    let size = (tree.size().width(), tree.size().height());
    let scale = intrinsic_scale(size);
    let cost = svg_render_cost(&tree, scale).ok_or(Refused::OverLimit)?;
    let squared = f64::from(scale).powi(2);
    let (paint_area, filter_area) = (cost.paint / squared, cost.filter / squared);
    let work = cost.work().saturating_add(expanded.css_cost);
    if work > MAX_SVG_WORK {
        return Err(Refused::OverLimit);
    }
    let raster_bytes = if draw_images {
        svg_raster_bytes(&tree).unwrap_or(MAX_IMAGE_ALLOC)
    } else {
        0
    };
    // 描くのを断る物の後で集める。取り消した時の途中の矩形は使わない。
    if let Some(drawn) = drawn {
        drawn.size = size;
        text_areas(&tree, tree.root(), size, 0, drawn);
        stop_if_cancelled()?;
    }
    drop(tree);
    // 一度断った面は空のままなので、同じ一覧で字を描く後の SVG にも知らせる。
    let faces_left_out = fonts.is_some_and(|fonts| fonts.copies.refused());
    let chapter_href = book_images.map_or("", |source| source.chapter_href);
    let base = book_images.and_then(|source| source.base.cloned().map(Box::new));
    let book_images = if draw_images {
        std::mem::take(
            &mut *taken
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
    } else {
        Vec::new()
    };
    let turned = if draw_images {
        turned.into_list()
    } else {
        Vec::new()
    };
    // 向けた PNG は本の中身でない写し。
    let copied = turned
        .iter()
        .fold(copied, |sum, (_, png)| sum.saturating_add(png.len()));
    let data = Arc::clone(bytes);
    let fonts = fonts.cloned();
    let key = picture_key(
        &data,
        &book_images,
        draw_images,
        book_names,
        fonts.as_deref(),
    );
    Ok(SvgImage {
        text_left_out,
        faces_left_out,
        data,
        copied,
        key,
        raster_bytes,
        paint_area,
        filter_area,
        chapter_href: chapter_href.to_string(),
        base,
        book_images,
        fonts,
        draw_images,
        book_names,
        size,
        refused_image,
        refused_names,
        turned,
        work,
        broken: std::sync::OnceLock::new(),
    })
}

/// 取り消されていれば、続きをしない。組版は結果ごと捨てるので、返す理由は使われない。
#[cfg(feature = "svg")]
fn stop_if_cancelled() -> Result<(), Refused> {
    if crate::cancel::is_cancelled() {
        Err(Refused::OverLimit)
    } else {
        Ok(())
    }
}

/// 元の大きさ（長い辺が 1600 px まで）にするときの倍率。
#[cfg(feature = "svg")]
fn intrinsic_scale(size: (f32, f32)) -> f32 {
    (1600.0 / size.0.max(size.1)).min(1.0)
}

#[cfg(feature = "svg")]
impl SvgImage {
    /// 同じ絵になるか。指紋（[`SvgImage::key`]）が重なっても、違う絵は違うと分かる。
    pub(crate) fn same_picture(&self, other: &SvgImage) -> bool {
        let same_bytes = |a: &Arc<[u8]>, b: &Arc<[u8]>| Arc::ptr_eq(a, b) || a == b;
        same_bytes(&self.data, &other.data)
            && self.chapter_href == other.chapter_href
            && self.book_names == other.book_names
            && self.draw_images == other.draw_images
            && self.book_images.len() == other.book_images.len()
            && self
                .book_images
                .iter()
                .zip(&other.book_images)
                .all(|((a, x), (b, y))| a == b && same_bytes(x, y))
            && self.fonts.as_ref().map(|f| f.print) == other.fonts.as_ref().map(|f| f.print)
    }

    /// 引いた画像に描けないものがあるか（残りは描く）。
    pub(crate) fn refused_image(&self) -> bool {
        self.refused_image
    }

    /// 字が多すぎて、字を描かないか。
    pub(crate) fn text_left_out(&self) -> bool {
        self.text_left_out
    }

    /// 字体の写しが上限を超えるので、使わない面があるか。
    pub(crate) fn faces_left_out(&self) -> bool {
        self.faces_left_out
    }

    /// 描けないと分かった中の画像のうち、名前で指されたもの（先頭の数件）。
    pub(crate) fn refused_names(&self) -> &[String] {
        &self.refused_names
    }

    /// 元の大きさの画素の幅と高さ。
    pub(crate) fn raster_size(&self) -> (u32, u32) {
        let scale = intrinsic_scale(self.size);
        (
            (self.size.0 * scale).ceil().max(1.0) as u32,
            (self.size.1 * scale).ceil().max(1.0) as u32,
        )
    }

    /// 描いた絵を見分ける値。中身が同じでも、引く画像や字体が違えば別の値になる。
    pub(crate) fn key(&self) -> u64 {
        self.key
    }

    /// SVG の中身（SVGZ は展開したもの）。
    pub(crate) fn source(&self) -> Arc<[u8]> {
        Arc::clone(&self.data)
    }

    /// 本の持つ中身でなく、写しを持っているバイト数。
    pub(crate) fn copied_bytes(&self) -> usize {
        self.copied
    }

    /// `width`×`height` に描く仕事の見積もり（バイト）。出来上がりの画素、中の画像の展開、
    /// 中身の解析、図形を塗る画素、フィルターを足す。
    pub(crate) fn decode_cost(&self, width: u32, height: u32) -> u64 {
        let pixels = u64::from(width).saturating_mul(u64::from(height));
        let out = pixels.saturating_mul(4).min(MAX_IMAGE_ALLOC);
        let by =
            f64::from(width) / f64::from(self.size.0) * f64::from(height) / f64::from(self.size.1);
        let paint = (self.paint_area * by).min(MAX_SVG_PAINT_PIXELS);
        let filter = (self.filter_area * by).min(MAX_SVG_FILTER_COST);
        // `render` は塗りとフィルターが `draw_budget` に収まる大きさまで小さく描く。ただし
        // 画素の数が元の大きさの 16 分の 1 より小さくなるまではしない。
        let smallest = f64::from(intrinsic_scale(self.size)).powi(2) / 16.0;
        let floor = draw_work(self.paint_area * smallest, self.filter_area * smallest);
        let draw = draw_work(paint, filter).min(floor.max(draw_budget(self.work) as f64));
        out.saturating_add(self.raster_bytes)
            .saturating_add((self.data.len() as u64).saturating_mul(16))
            .saturating_add(draw as u64)
            .saturating_add(self.work)
            .max(MIN_SVG_COST)
    }

    /// 画素にする。`size` が `None` なら元の大きさ。画素の数やフィルターの上限を超えるときや、
    /// 塗る面積とフィルターが `draw_budget` を超えるときは、小さくして描く（呼んだ側が引き伸ばす）。
    pub(crate) fn render(&self, size: Option<(u32, u32)>) -> Option<Arc<DecodedImage>> {
        let lookup = |name: &str| {
            self.book_images
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, bytes)| Arc::clone(bytes))
        };
        let book_images = SvgBookImages {
            images: &lookup,
            chapter_href: &self.chapter_href,
            base: self.base.as_deref(),
        };
        let turned = Turned::new(self.turned.clone(), false);
        let document = super::svg_expand::read(&self.data).ok()?;
        let (tree, ..) = parse_svg(
            &document,
            self.fonts.as_ref(),
            self.book_names,
            Some(&book_images),
            self.draw_images,
            &turned,
        )?;
        let intrinsic = self.raster_size();
        let scales = |width: u32, height: u32| {
            if (width, height) == intrinsic {
                let scale = intrinsic_scale(self.size);
                (scale, scale)
            } else {
                (width as f32 / self.size.0, height as f32 / self.size.1)
            }
        };
        let budget = draw_budget(self.work) as f64;
        // 予算のためにはここより小さくしない（画素の数が元の 16 分の 1）。比を変えた大きさ
        // でも同じになるように、辺でなく面積で決める。`decode_cost` の下限と合う。
        let smallest_area = f64::from(intrinsic.0) * f64::from(intrinsic.1) / 16.0;
        let fit = |(width, height): (u32, u32)| {
            let side = f64::from(MAX_IMAGE_DIMENSION);
            let pixels = f64::from(width.max(1)) * f64::from(height.max(1));
            let mut shrink = 1.0f64
                .min(side / f64::from(width.max(1)))
                .min(side / f64::from(height.max(1)))
                .min((MAX_IMAGE_ALLOC as f64 / 4.0 / pixels).sqrt());
            let shrunk = |length: u32, by: f64| (f64::from(length) * by).floor().max(1.0) as u32;
            let lowest = (smallest_area / pixels).sqrt().min(1.0);
            // 塗りとフィルターは面積に比例するので、収まる倍率は 1 度で出る。見積もりが
            // 比例しない分で収まらなければ、続けて縮める。
            let by = f64::from(width.max(1)) / f64::from(self.size.0)
                * (f64::from(height.max(1)) / f64::from(self.size.1));
            let (paint, filter) = (self.paint_area * by, self.filter_area * by);
            let fits = |limit: f64, work: f64| (limit / work).sqrt().min(1.0);
            let estimate = fits(budget, draw_work(paint, filter))
                .min(fits(MAX_SVG_PAINT_PIXELS, paint))
                .min(fits(MAX_SVG_FILTER_COST, filter));
            shrink = shrink.min(estimate.max(lowest));
            loop {
                let at_smallest = shrink <= lowest;
                let size = (shrunk(width, shrink), shrunk(height, shrink));
                let (sx, sy) = scales(size.0, size.1);
                match svg_render_cost(&tree, (sx * sy).sqrt()) {
                    Some(cost) if at_smallest || draw_work(cost.paint, cost.filter) <= budget => {
                        return Some(size);
                    }
                    None if at_smallest => return None,
                    _ => shrink = (shrink * 0.8).max(lowest),
                }
            }
        };
        // 縦横の比を大きく変える大きさで上限を超えるときは、元の大きさから決め直す。
        let (width, height) = fit(size.unwrap_or(intrinsic)).or_else(|| fit(intrinsic))?;
        let (sx, sy) = scales(width, height);
        let mut pixmap = resvg::tiny_skia::Pixmap::new(width, height)?;
        resvg::render(
            &tree,
            resvg::tiny_skia::Transform::from_scale(sx, sy),
            &mut pixmap.as_mut(),
        );
        let mut pixels = DecodedImage::new(width, height, pixmap.take()).ok()?;
        // resvg は復号できない画像を黙って飛ばすので、こちらで確かめて控える。
        pixels.left_out = self
            .broken
            .get_or_init(|| {
                broken_images(&tree)
                    .into_iter()
                    .map(|id| self.left_out_image(id))
                    .collect()
            })
            .clone();
        Some(Arc::new(pixels))
    }

    /// 木の中の画像の指紋から、知らせに使う元の中身の指紋と本の中の名前を引く。
    fn left_out_image(&self, drawn: ImageId) -> LeftOutImage {
        let id = self
            .turned
            .iter()
            .find(|(_, png)| ImageId::of_bytes(png) == drawn)
            .map_or(drawn, |(original, _)| *original);
        let href = self
            .book_images
            .iter()
            .find(|(_, bytes)| ImageId::of_bytes(bytes) == id)
            .map(|(name, _)| name.clone());
        LeftOutImage { id, href }
    }
}

#[cfg(feature = "svg")]
fn picture_key(
    data: &[u8],
    book_images: &[(String, Arc<[u8]>)],
    draw_images: bool,
    book_names: bool,
    fonts: Option<&SvgFontDb>,
) -> u64 {
    let mut key = Vec::new();
    key.extend_from_slice(&ImageId::of_bytes(data).get().to_le_bytes());
    for (name, bytes) in book_images {
        key.extend_from_slice(name.as_bytes());
        key.extend_from_slice(&ImageId::of_bytes(bytes).get().to_le_bytes());
    }
    key.push(u8::from(draw_images));
    key.push(u8::from(book_names));
    if let Some(fonts) = fonts {
        key.extend_from_slice(&fonts.print.to_le_bytes());
    }
    ImageId::of_bytes(&key).get()
}

/// 向けて PNG にした画像の控え。`make` は、控えに無い画像を向けるか（組むときだけ）。
#[cfg(feature = "svg")]
struct Turned {
    list: std::sync::Mutex<Vec<(ImageId, Arc<Vec<u8>>)>>,
    make: bool,
}

#[cfg(feature = "svg")]
impl Turned {
    fn new(list: Vec<(ImageId, Arc<Vec<u8>>)>, make: bool) -> Self {
        Self {
            list: std::sync::Mutex::new(list),
            make,
        }
    }

    /// ここまでに向けた画像の控え。
    fn list(&self) -> Vec<(ImageId, Arc<Vec<u8>>)> {
        self.list
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// `bytes` を向けた PNG。向きが無ければ `None`。
    fn png(&self, bytes: &[u8]) -> Option<Arc<Vec<u8>>> {
        let mut list = self
            .list
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if list.is_empty() && !self.make {
            return None;
        }
        let id = ImageId::of_bytes(bytes);
        if let Some((_, png)) = list.iter().find(|(seen, _)| *seen == id) {
            return Some(Arc::clone(png));
        }
        if !self.make {
            return None;
        }
        let png = Arc::new(turned_png(bytes)?);
        list.push((id, Arc::clone(&png)));
        Some(png)
    }

    fn into_list(self) -> Vec<(ImageId, Arc<Vec<u8>>)> {
        self.list
            .into_inner()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// SVG の中の画像 1 つ。`frac` は SVG の大きさに対する位置と大きさ（x・y・幅・高さ）。
#[cfg(feature = "svg")]
pub(crate) struct SvgPicture {
    pub(super) frac: [f32; 4],
    /// 本の中の画像の名前。`data:` の画像は `None`。
    pub(super) href: Option<String>,
    /// 符号化されたままの中身。
    pub(super) bytes: Arc<Vec<u8>>,
}

/// `svg` の機能が無ければ、開く SVG も無い。
#[cfg(not(feature = "svg"))]
pub(crate) enum SvgPicture {}

/// `id` のある字の矩形を、絵に対する割合（左・上・右・下）にする。
#[cfg(feature = "svg")]
fn text_areas(
    tree: &resvg::usvg::Tree,
    group: &resvg::usvg::Group,
    (width, height): (f32, f32),
    depth: usize,
    out: &mut SvgDrawn,
) {
    for child in group.children() {
        match child {
            resvg::usvg::Node::Group(inner) if depth <= 64 => {
                text_areas(tree, inner, (width, height), depth + 1, out);
            }
            resvg::usvg::Node::Text(text) if !text.id().is_empty() => {
                let area = text.abs_bounding_box();
                let area = [area.left(), area.top(), area.right(), area.bottom()];
                let linked = out.linked.contains(text.id());
                let (written, letters) = if linked && text.layouted().len() > 1 {
                    letters_of(tree, text, (width, height))
                } else {
                    Default::default()
                };
                out.texts.push((
                    text.id().to_string(),
                    TextArea {
                        area: share_of(area, (width, height)),
                        linked,
                        letters,
                        written,
                    },
                ));
            }
            _ => {}
        }
    }
}

/// 絵の座標の矩形（左・上・右・下）を、絵に対する割合にする。
#[cfg(feature = "svg")]
fn share_of([left, top, right, bottom]: [f32; 4], (width, height): (f32, f32)) -> [f32; 4] {
    [
        (left / width).clamp(0.0, 1.0),
        (top / height).clamp(0.0, 1.0),
        (right / width).clamp(0.0, 1.0),
        (bottom / height).clamp(0.0, 1.0),
    ]
}

/// `text` の字ごとの矩形と、その字をつないだ物。字の送りと、字体の上下の幅を、置いた変換で
/// 絵の座標に移す。
#[cfg(feature = "svg")]
fn letters_of(
    tree: &resvg::usvg::Tree,
    text: &resvg::usvg::Text,
    size: (f32, f32),
) -> (String, Vec<Letter>) {
    use resvg::usvg::tiny_skia_path::Point;
    use skrifa::MetadataProvider as _;
    let mut written = String::new();
    let mut letters = Vec::new();
    for (run, span) in text.layouted().iter().enumerate() {
        if crate::cancel::is_cancelled() {
            break;
        }
        // 字を持たないグリフ（結合する記号など）の矩形は、次の字に含める。
        let mut pending: Option<[f32; 4]> = None;
        let mut glyphs = span.positioned_glyphs.iter().peekable();
        // 同じ字体が続く間は、字体を引き直さない。
        while let Some(key) = glyphs.peek().map(|glyph| glyph.font) {
            let Some(face) = tree.font(key).and_then(|font| {
                skrifa::FontRef::from_index((*font.data).as_ref(), font.index).ok()
            }) else {
                return Default::default();
            };
            let location = face.axes().location(
                span.variations
                    .iter()
                    .map(|v| (skrifa::Tag::new(&v.tag), v.value)),
            );
            let unscaled = skrifa::instance::Size::unscaled();
            let metrics = face.metrics(unscaled, &location);
            let advances = face.glyph_metrics(unscaled, &location);
            while let Some(glyph) = glyphs.next_if(|glyph| glyph.font == key) {
                let advance = advances
                    .advance_width(skrifa::GlyphId::new(glyph.id.0))
                    .unwrap_or(0.0);
                let mut corners = [
                    Point::from_xy(0.0, metrics.descent),
                    Point::from_xy(advance, metrics.descent),
                    Point::from_xy(0.0, metrics.ascent),
                    Point::from_xy(advance, metrics.ascent),
                ];
                text.abs_transform()
                    .pre_concat(glyph.outline_transform())
                    .map_points(&mut corners);
                let mut area = pending.unwrap_or([f32::MAX, f32::MAX, f32::MIN, f32::MIN]);
                for corner in corners {
                    area = [
                        area[0].min(corner.x),
                        area[1].min(corner.y),
                        area[2].max(corner.x),
                        area[3].max(corner.y),
                    ];
                }
                if glyph.text.is_empty() {
                    pending = Some(area);
                    continue;
                }
                pending = None;
                let start = written.len();
                written.push_str(&glyph.text);
                letters.push(Letter {
                    run,
                    text: start..written.len(),
                    area: share_of(area, size),
                });
            }
        }
    }
    (written, letters)
}

/// 画像を置くだけの SVG の木なら、画像ごとの位置と中身。図形・`clip-path`・マスク・フィルタ・
/// 透明度・回転やゆがみがあれば `None`（絵 1 枚に描く）。字のある SVG は呼ぶ側が外す。
/// `taken` は木の解析が引いた本の画像、`turned` は向きを直した画像。
#[cfg(feature = "svg")]
fn pictures_of(
    tree: &resvg::usvg::Tree,
    taken: &[(String, Arc<[u8]>)],
    turned: &[(ImageId, Arc<Vec<u8>>)],
) -> Option<Vec<SvgPicture>> {
    fn walk(
        group: &resvg::usvg::Group,
        depth: usize,
        out: &mut Vec<(resvg::usvg::Transform, resvg::usvg::Size, Arc<Vec<u8>>)>,
    ) -> Option<()> {
        use resvg::usvg::{BlendMode, ImageKind, Node};
        let plain = group.clip_path().is_none()
            && group.mask().is_none()
            && group.filters().is_empty()
            && group.opacity().get() == 1.0
            && group.blend_mode() == BlendMode::Normal;
        if !plain || depth > 64 {
            return None;
        }
        for child in group.children() {
            match child {
                Node::Group(inner) => walk(inner, depth + 1, out)?,
                Node::Image(image) => {
                    let (ImageKind::JPEG(data)
                    | ImageKind::PNG(data)
                    | ImageKind::GIF(data)
                    | ImageKind::WEBP(data)) = image.kind()
                    else {
                        return None;
                    };
                    let t = image.abs_transform();
                    if !image.is_visible()
                        || t.kx != 0.0
                        || t.ky != 0.0
                        || t.sx <= 0.0
                        || t.sy <= 0.0
                    {
                        return None;
                    }
                    out.push((t, image.size(), Arc::clone(data)));
                }
                _ => return None,
            }
        }
        Some(())
    }

    let mut found = Vec::new();
    walk(tree.root(), 0, &mut found)?;
    // 向きを直した画像を照らす指紋は、控えの 1 つにつき 1 度だけ求める。
    let ids: Vec<ImageId> = if turned.is_empty() {
        Vec::new()
    } else {
        taken.iter().map(|(_, b)| ImageId::of_bytes(b)).collect()
    };
    let canvas = tree.size();
    let pictures: Vec<SvgPicture> = found
        .into_iter()
        .map(|(t, size, data)| {
            // 向きを直した画像は PNG になっているので、元の中身の指紋で照らす。
            let original = turned
                .iter()
                .find(|(_, png)| Arc::ptr_eq(png, &data))
                .map(|(id, _)| *id);
            let href = match original {
                Some(id) => ids.iter().position(|&of| of == id).map(|i| &taken[i]),
                None => taken.iter().find(|(_, bytes)| bytes[..] == data[..]),
            }
            .map(|(name, _)| name.clone());
            SvgPicture {
                frac: [
                    t.tx / canvas.width(),
                    t.ty / canvas.height(),
                    t.sx * size.width() / canvas.width(),
                    t.sy * size.height() / canvas.height(),
                ],
                href,
                bytes: data,
            }
        })
        .collect();
    (!pictures.is_empty()).then_some(pictures)
}

/// SVG を usvg の木にする。2 つ目の値は、`<image>` が引いて受け取れた画像の数、3 つ目は、
/// 引けたのに形式かヘッダーが理由で受け取らなかった画像があるか、4 つ目は、受け取らなかった
/// 画像のうち名前で指されたもの。
///
/// SECURITY: usvg's default image-href resolver treats hrefs as
/// local file paths and reads them from disk, so a crafted EPUB
/// could display arbitrary local image files. Ours never opens a
/// path. With `raster` false every `<image>` resolves to nothing.
/// With `raster` true, a `data:` URI and (only when `book_images` is
/// given, i.e. the SVG is written in a chapter) a string href that
/// names an image of the book resolve to a JPEG/PNG/GIF/WebP, checked
/// by `SvgRasterUse::accept`; an `<image>` that holds an SVG, a path,
/// `file:` or a network URL resolves to nothing, so sub-documents
/// cannot recurse. Scripts, event handlers and foreignObject are
/// never executed/rendered by usvg in the first place.
#[cfg(feature = "svg")]
fn parse_svg(
    document: &resvg::usvg::roxmltree::Document<'_>,
    svg_fonts: Option<&Arc<SvgFontDb>>,
    book_names: bool,
    book_images: Option<&SvgBookImages<'_>>,
    raster: bool,
    turned: &Turned,
) -> Option<(resvg::usvg::Tree, usize, bool, Vec<String>)> {
    let used = SvgRasterUse::default();
    let image_href = resvg::usvg::ImageHrefResolver {
        resolve_data: Box::new(|_mime, data, _, _| {
            if !raster {
                return None;
            }
            if data.len() > MAX_SVG_BYTES {
                used.refuse();
                return None;
            }
            used.accept(&data, turned)
        }),
        resolve_string: Box::new(|href, _, _| {
            // 何も指さない値は、描けない画像に数えない。
            if !raster || !crate::html::names_an_image(&href) {
                return None;
            }
            // 本の外を指すもの、本に無いもの、単独の SVG ファイルから指すものは引かない。
            let found = book_images.and_then(|source| {
                let name = book_name(source.chapter_href, source.base, href)?;
                (source.images)(&name)
            });
            let Some(found) = found else {
                used.refuse();
                used.name(href);
                return None;
            };
            let kind = used.accept(&found, turned);
            if kind.is_none() {
                used.name(href);
            }
            kind
        }),
    };
    let empty_db = Arc::new(resvg::usvg::fontdb::Database::new());
    let db = svg_fonts.map_or(empty_db, |fonts| Arc::clone(&fonts.db));
    let fallback = svg_fonts.map(|fonts| &fonts.fallback);
    let font_resolver = super::svg_resolver::SvgResolver::new(db, fallback)
        .with_book_names(book_names)
        .with_text_of(document);
    let resolvers = resvg::usvg::Resolvers {
        image_href,
        font: &font_resolver,
    };
    let options = resvg::usvg::Options {
        max_depth: 256,
        ..Default::default()
    };
    let tree = resvg::usvg::Tree::from_xmltree(document, &options, &resolvers).ok()?;
    let refused = used.refused.load(std::sync::atomic::Ordering::Relaxed);
    drop(resolvers);
    drop(options);
    let resolved = used.resolved();
    let names = used
        .names
        .into_inner()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    Some((tree, resolved, refused, names))
}

/// ラスタ画像（JPEG・PNG・GIF・WebP）で、ヘッダーの縦横が上限の内側なら、その形式。
#[cfg(feature = "svg")]
fn usable_raster(bytes: &[u8]) -> Option<image::ImageFormat> {
    let format = image::guess_format(bytes).ok()?;
    if !matches!(
        format,
        image::ImageFormat::Jpeg
            | image::ImageFormat::Png
            | image::ImageFormat::Gif
            | image::ImageFormat::WebP
    ) {
        return None;
    }
    let (w, h) = image::ImageReader::with_format(std::io::Cursor::new(bytes), format)
        .into_dimensions()
        .ok()?;
    let fits = w != 0
        && h != 0
        && w <= MAX_IMAGE_DIMENSION
        && h <= MAX_IMAGE_DIMENSION
        && u64::from(w) * u64::from(h) * 4 <= MAX_IMAGE_ALLOC;
    fits.then_some(format)
}

/// 1 つの SVG が引いたラスタ画像の数と、写した符号化済みのバイト数。
#[derive(Default)]
#[cfg(feature = "svg")]
struct SvgRasterUse {
    count: std::sync::atomic::AtomicUsize,
    encoded: std::sync::atomic::AtomicUsize,
    refused: std::sync::atomic::AtomicBool,
    names: std::sync::Mutex<Vec<String>>,
}

#[cfg(feature = "svg")]
impl SvgRasterUse {
    fn refuse(&self) {
        self.refused
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// 受け取らなかった画像の名前を控える。長い名前は先頭だけ。
    fn name(&self, href: &str) {
        if href.starts_with("data:") {
            return;
        }
        let name: String = href.chars().take(200).collect();
        let mut names = self
            .names
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if names.len() < MAX_REFUSED_NAMES && !names.contains(&name) {
            names.push(name);
        }
    }

    fn resolved(&self) -> usize {
        self.count
            .load(std::sync::atomic::Ordering::Relaxed)
            .min(MAX_SVG_BOOK_IMAGES)
    }

    /// 画像の中身がラスタ画像（JPEG・PNG・GIF・WebP）で、辺と画素の上限の内側なら、
    /// usvg に渡す形にする。形式は先頭のバイトで決め（SVG・不明な形式は受けない）、
    /// 縦横はヘッダだけから読むので、画素は作らない。数と写すバイト数にも上限を置く。
    /// 描く費用は、木にした後に `svg_raster_bytes` で数える。
    fn accept(&self, bytes: &[u8], turned: &Turned) -> Option<resvg::usvg::ImageKind> {
        use std::sync::atomic::Ordering::Relaxed;
        let Some(format) = usable_raster(bytes) else {
            self.refuse();
            return None;
        };
        // 数える（同じ画像の繰り返しも 1 つずつ）。超えた分は引かず、先頭の分だけが描かれる。
        if self.count.fetch_add(1, Relaxed) >= MAX_SVG_BOOK_IMAGES {
            self.refuse();
            return None;
        }
        // usvg は所有する `Vec` を持つので写す。写す量の合計にも上限を置く。
        if self.encoded.fetch_add(bytes.len(), Relaxed) + bytes.len() > MAX_SVG_ENCODED_BYTES {
            self.refuse();
            return None;
        }
        // usvg は写真の向きの情報を読まないので、向きのあるものは向けた PNG にして渡す。
        if let Some(png) = turned.png(bytes) {
            return Some(resvg::usvg::ImageKind::PNG(png));
        }
        let data = Arc::new(bytes.to_vec());
        Some(match format {
            image::ImageFormat::Jpeg => resvg::usvg::ImageKind::JPEG(data),
            image::ImageFormat::Png => resvg::usvg::ImageKind::PNG(data),
            image::ImageFormat::Gif => resvg::usvg::ImageKind::GIF(data),
            _ => resvg::usvg::ImageKind::WEBP(data),
        })
    }
}

/// 向きの情報（EXIF）を持つ画像を、そのとおりに向けた PNG にする。向きが無いときと、
/// 画素にできないときは `None`。
#[cfg(feature = "svg")]
pub(super) fn turned_png(bytes: &[u8]) -> Option<Vec<u8>> {
    let orientation = super::exif_orientation(bytes);
    if orientation == image::metadata::Orientation::NoTransforms {
        return None;
    }
    let pixels = super::decode_raster(bytes, orientation).ok()?;
    match pixels.format() {
        crate::display::PixelFormat::Rgba8Premultiplied => resvg::tiny_skia::PixmapRef::from_bytes(
            pixels.pixels(),
            pixels.width(),
            pixels.height(),
        )?
        .encode_png()
        .ok(),
        // 灰は灰のまま書く。RGBA の写しを作らない。
        crate::display::PixelFormat::Gray8 => gray_png(&pixels),
    }
}

/// 灰の画素の PNG。色の絵と同じ圧縮の掛け方にする（中身は SVG が持ち続ける）。
#[cfg(feature = "svg")]
fn gray_png(pixels: &crate::display::DecodedImage) -> Option<Vec<u8>> {
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    use image::ImageEncoder as _;
    let mut png = Vec::new();
    PngEncoder::new_with_quality(&mut png, CompressionType::Default, FilterType::Sub)
        .write_image(
            pixels.pixels(),
            pixels.width(),
            pixels.height(),
            image::ExtendedColorType::L8,
        )
        .ok()?;
    png.shrink_to_fit();
    Some(png)
}

/// 木を描くときに復号するラスタ画像の画素のバイト数（RGBA）の合計。`<use>`・マスク・
/// クリップ・パターン・`feImage` が同じ画像を何度も指すときは、描くたびに復号するので、
/// 参照のたびに数える。たどる量が上限を超えるときは `None`。
#[cfg(feature = "svg")]
fn svg_raster_bytes(tree: &resvg::usvg::Tree) -> Option<u64> {
    let mut acc = SvgRasterWalk::default();
    acc.group(tree.root(), 0)?;
    Some(acc.bytes)
}

#[derive(Default)]
#[cfg(feature = "svg")]
struct SvgRasterWalk {
    bytes: u64,
    visits: usize,
    /// たどった、見えるラスタ画像（同じ中身は 1 つ）。
    images: Vec<(ImageId, resvg::usvg::ImageKind)>,
}

#[cfg(feature = "svg")]
impl SvgRasterWalk {
    fn keep(&mut self, kind: &resvg::usvg::ImageKind) {
        use resvg::usvg::ImageKind;
        let (ImageKind::JPEG(data)
        | ImageKind::PNG(data)
        | ImageKind::GIF(data)
        | ImageKind::WEBP(data)) = kind
        else {
            return;
        };
        let id = ImageId::of_bytes(data);
        if !self.images.iter().any(|(seen, _)| *seen == id) {
            self.images.push((id, kind.clone()));
        }
    }

    fn group(&mut self, group: &resvg::usvg::Group, depth: usize) -> Option<()> {
        use resvg::usvg::filtra_types::Primitive;
        self.visits += 1;
        if depth > 256 || self.visits > 4 * MAX_SVG_ELEMENTS || self.bytes > MAX_IMAGE_ALLOC {
            return None;
        }
        for filter in group.filters() {
            for node in filter.nodes() {
                if let Primitive::Image(root) = &node.primitive {
                    self.group(root, depth + 1)?;
                }
            }
        }
        if let Some(clip) = group.clip_path() {
            self.group(clip.root(), depth + 1)?;
        }
        if let Some(mask) = group.mask() {
            self.group(mask.root(), depth + 1)?;
        }
        for child in group.children() {
            match child {
                resvg::usvg::Node::Group(g) => self.group(g, depth + 1)?,
                resvg::usvg::Node::Image(image) => {
                    if !matches!(image.kind(), resvg::usvg::ImageKind::SVG(_)) {
                        if image.is_visible() {
                            self.keep(image.kind());
                        }
                        let size = image.size();
                        self.bytes += (f64::from(size.width()) * f64::from(size.height()) * 4.0)
                            .min(u64::MAX as f64 / 2.0)
                            as u64;
                    }
                }
                resvg::usvg::Node::Path(path) => {
                    for paint in [
                        path.fill().map(|f| f.paint()),
                        path.stroke().map(|s| s.paint()),
                    ]
                    .into_iter()
                    .flatten()
                    {
                        if let resvg::usvg::Paint::Pattern(pattern) = paint {
                            self.group(pattern.root(), depth + 1)?;
                        }
                    }
                }
                resvg::usvg::Node::Text(_) => {}
            }
        }
        Some(())
    }
}

/// 木の中のラスタ画像のうち、復号できないもの。PNG は resvg と同じ復号器で確かめる。
#[cfg(feature = "svg")]
fn broken_images(tree: &resvg::usvg::Tree) -> Vec<ImageId> {
    use resvg::usvg::ImageKind;
    let mut walk = SvgRasterWalk::default();
    // 上限を超えた木は、画像を引かずに組んでいる。
    let _ = walk.group(tree.root(), 0);
    walk.images
        .into_iter()
        .filter(|(_, kind)| match kind {
            ImageKind::PNG(data) => resvg::tiny_skia::Pixmap::decode_png(data).is_err(),
            ImageKind::JPEG(data) | ImageKind::GIF(data) | ImageKind::WEBP(data) => {
                super::decode_raster(data, image::metadata::Orientation::NoTransforms).is_err()
            }
            ImageKind::SVG(_) => false,
        })
        .map(|(id, _)| id)
        .collect()
}

/// 破線の線が作る刻みの数の見積もり。長さは制御点を結んだ長さ。
#[cfg(feature = "svg")]
fn path_dashes(path: &resvg::usvg::Path) -> u64 {
    use resvg::usvg::tiny_skia_path::{PathSegment, Point};
    let Some(array) = path.stroke().and_then(|stroke| stroke.dasharray()) else {
        return 0;
    };
    let period: f64 = array.iter().map(|&v| f64::from(v)).sum();
    if period <= 0.0 {
        return 0;
    }
    let distance = |a: Point, b: Point| f64::from(a.x - b.x).hypot(f64::from(a.y - b.y));
    let (mut start, mut at, mut length) = (Point::zero(), Point::zero(), 0.0);
    for segment in path.data().segments() {
        match segment {
            PathSegment::MoveTo(p) => (start, at) = (p, p),
            PathSegment::LineTo(p) => {
                length += distance(at, p);
                at = p;
            }
            PathSegment::QuadTo(a, p) => {
                length += distance(at, a) + distance(a, p);
                at = p;
            }
            PathSegment::CubicTo(a, b, p) => {
                length += distance(at, a) + distance(a, b) + distance(b, p);
                at = p;
            }
            PathSegment::Close => {
                length += distance(at, start);
                at = start;
            }
        }
    }
    let dashes = length * (array.len() / 2) as f64 / period;
    (dashes as u64).min(MAX_PATH_DASHES)
}

/// 塗る画素とフィルターを、描く重さのバイトにする。
#[cfg(feature = "svg")]
fn draw_work(paint: f64, filter: f64) -> f64 {
    paint / 4.0 + filter
}

/// グラデーションの止まりのうち、この数ごとに、塗る面積を 1 回分足す。
#[cfg(feature = "svg")]
const STOPS_AS_ONE_PAINT: usize = 256;

/// 重みが `work` の SVG で、塗る面積とフィルターに使える量。合わせて 1 枚が予算 1 つ分ほどになる。
#[cfg(feature = "svg")]
fn draw_budget(work: u64) -> u64 {
    MAX_SVG_WORK.saturating_sub(work).max(MIN_SVG_DRAW_WORK)
}

/// `scale` 倍で描くときの費用。上限を超えるときは `None`。
/// 参照の鎖（`clip-path`・`mask`）の深さと、塗る画素、フィルター、破線、重さの上限を調べる。
#[cfg(feature = "svg")]
fn svg_render_cost(tree: &resvg::usvg::Tree, scale: f32) -> Option<SvgFilterCost> {
    // 鎖の深さは、繰り返しで数える（木を再帰でたどる前に、深い鎖を断つ）。
    for clip in tree.clip_paths() {
        let mut depth = 1usize;
        let mut next = clip.clip_path();
        while let Some(c) = next {
            depth += 1;
            if depth > MAX_SVG_REFERENCE_DEPTH {
                return None;
            }
            next = c.clip_path();
        }
    }
    for mask in tree.masks() {
        let mut depth = 1usize;
        let mut next = mask.mask();
        while let Some(m) = next {
            depth += 1;
            if depth > MAX_SVG_REFERENCE_DEPTH {
                return None;
            }
            next = m.mask();
        }
    }
    let mut cost = SvgFilterCost {
        scale2: f64::from(scale).powi(2),
        filter: 0.0,
        paint: 0.0,
        canvas: (tree.size().width(), tree.size().height()),
        visits: 0,
        nodes: 0,
        chars: 0,
        dashes: 0,
    };
    let within = svg_filter_cost(tree.root(), &mut cost, 0)
        && cost.filter <= MAX_SVG_FILTER_COST
        && cost.paint <= MAX_SVG_PAINT_PIXELS
        && cost.dashes <= MAX_SVG_DASHES
        && cost.work() <= MAX_SVG_WORK;
    within.then_some(cost)
}

#[cfg(feature = "svg")]
struct SvgFilterCost {
    scale2: f64,
    filter: f64,
    /// 図形と重ね合わせの層を塗る画素の合計。
    paint: f64,
    canvas: (f32, f32),
    /// たどったグループの数。`clip-path`・`mask` の先は、参照のたびにたどるので、
    /// 枝分かれの多い入れ子で数が増えすぎないよう、上限を置く。
    visits: usize,
    /// たどった節、字、破線の刻みの数（参照のたびに数える）。
    nodes: u64,
    chars: u64,
    dashes: u64,
}

#[cfg(feature = "svg")]
impl SvgFilterCost {
    /// 描く大きさによらない仕事の重み。
    fn work(&self) -> u64 {
        self.nodes
            .saturating_mul(SVG_NODE_COST)
            .saturating_add(self.chars.saturating_mul(SVG_CHAR_COST))
            .saturating_add(self.dashes.saturating_mul(SVG_DASH_COST))
    }

    /// 塗り `paint` が止まりの多いグラデーションなら、`rect` の分を重ねて足す。tiny-skia は画素ごとに
    /// 止まりを順に見る。
    fn many_stops(&mut self, paint: &resvg::usvg::Paint, rect: resvg::usvg::Rect) {
        let stops = match paint {
            resvg::usvg::Paint::LinearGradient(gradient) => gradient.stops().len(),
            resvg::usvg::Paint::RadialGradient(gradient) => gradient.stops().len(),
            _ => 0,
        };
        // 手で書くグラデーションは 0 回。
        let times = (stops / STOPS_AS_ONE_PAINT).min(1024);
        if times > 0 {
            let before = self.paint;
            self.paint_over(rect);
            self.paint = before + (self.paint - before) * times as f64;
        }
    }

    /// 絵の中に入る分の面積を足す。
    fn paint_over(&mut self, rect: resvg::usvg::Rect) {
        let width = rect.right().min(self.canvas.0) - rect.left().max(0.0);
        let height = rect.bottom().min(self.canvas.1) - rect.top().max(0.0);
        self.paint += f64::from(width.max(0.0)) * f64::from(height.max(0.0)) * self.scale2;
    }
}

#[cfg(feature = "svg")]
fn svg_filter_cost(group: &resvg::usvg::Group, acc: &mut SvgFilterCost, depth: usize) -> bool {
    use resvg::usvg::filtra_types::Primitive;
    acc.visits += 1;
    if depth > 256 || acc.visits > 4 * MAX_SVG_ELEMENTS {
        return false;
    }
    for filter in group.filters() {
        let rect = filter.rect();
        let area = f64::from(rect.width()) * f64::from(rect.height()) * acc.scale2;
        let weight: f64 = filter
            .nodes()
            .iter()
            .map(|node| match &node.primitive {
                Primitive::Turbulence(t) => f64::from(t.num_octaves.max(1)),
                Primitive::ConvolveMatrix(c) => f64::from(c.order_x) * f64::from(c.order_y),
                Primitive::Morphology(m) => f64::from(m.radius_x.max(m.radius_y).max(1.0)),
                _ => 1.0,
            })
            .sum();
        acc.filter += area.min(1.0e8) * weight;
        if acc.filter > MAX_SVG_FILTER_COST {
            return false;
        }
    }
    for child in group.children() {
        use resvg::usvg::Node;
        acc.nodes += 1;
        match child {
            Node::Group(g) => {
                if g.should_isolate() {
                    if let Some(layer) = g.abs_layer_bounding_box() {
                        acc.paint_over(layer.to_rect());
                    }
                }
                if !svg_filter_cost(g, acc, depth + 1) {
                    return false;
                }
            }
            Node::Path(path) => {
                acc.dashes = acc.dashes.saturating_add(path_dashes(path));
                if acc.dashes > MAX_SVG_DASHES {
                    return false;
                }
                if let Some(rect) = path.abs_stroke_bounding_box() {
                    acc.paint_over(rect);
                }
                for paint in [
                    path.fill().map(|f| f.paint()),
                    path.stroke().map(|s| s.paint()),
                ]
                .into_iter()
                .flatten()
                {
                    if let Some(rect) = path.abs_stroke_bounding_box() {
                        acc.many_stops(paint, rect);
                    }
                    if !pattern_cost(paint, path.abs_transform(), acc, depth) {
                        return false;
                    }
                }
            }
            _ => {
                if let Node::Text(text) = child {
                    // resvg は字を図形にして描くので、字の塗りのパターンも升を作る。
                    let mut groups = vec![text.flattened()];
                    while let Some(group) = groups.pop() {
                        for child in group.children() {
                            match child {
                                Node::Group(g) => groups.push(g),
                                Node::Path(path) => {
                                    for paint in [
                                        path.fill().map(|f| f.paint()),
                                        path.stroke().map(|s| s.paint()),
                                    ]
                                    .into_iter()
                                    .flatten()
                                    {
                                        acc.many_stops(paint, text.abs_stroke_bounding_box());
                                        if !pattern_cost(paint, text.abs_transform(), acc, depth) {
                                            return false;
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    for chunk in text.chunks() {
                        acc.chars +=
                            chunk.text().chars().filter(|c| !c.is_whitespace()).count() as u64;
                    }
                }
                if let Some(rect) = child.abs_bounding_box() {
                    acc.paint_over(rect);
                }
            }
        }
        if acc.paint > MAX_SVG_PAINT_PIXELS {
            return false;
        }
    }
    if let Some(clip) = group.clip_path() {
        if !svg_filter_cost(clip.root(), acc, depth + 1) {
            return false;
        }
    }
    if let Some(mask) = group.mask() {
        if !svg_filter_cost(mask.root(), acc, depth + 1) {
            return false;
        }
    }
    true
}

/// `paint` がパターンなら、升の画素と中身の費用を足す。`at` は塗る図形の変換。
#[cfg(feature = "svg")]
fn pattern_cost(
    paint: &resvg::usvg::Paint,
    at: resvg::usvg::Transform,
    acc: &mut SvgFilterCost,
    depth: usize,
) -> bool {
    let resvg::usvg::Paint::Pattern(pattern) = paint else {
        return true;
    };
    // 升の大きさは、resvg と同じく、図形とパターンの変換を合わせた倍率で決める。
    let at = at.pre_concat(pattern.transform());
    let across = f64::from(at.sx).hypot(f64::from(at.kx));
    let down = f64::from(at.ky).hypot(f64::from(at.sy));
    let scale = acc.scale2.sqrt();
    let rect = pattern.rect();
    let width = (f64::from(rect.width()) * across * scale).round().max(1.0);
    let height = (f64::from(rect.height()) * down * scale).round().max(1.0);
    // 数でない大きさも断る。
    let cell = width * height;
    if cell.is_nan() || cell > MAX_SVG_PATTERN_PIXELS {
        return false;
    }
    acc.paint += width * height;
    if acc.paint > MAX_SVG_PAINT_PIXELS {
        return false;
    }
    // 升の中は、升の大きさまで塗る。
    let (canvas, scale2) = (acc.canvas, acc.scale2);
    acc.canvas = (rect.width(), rect.height());
    acc.scale2 = width / f64::from(rect.width()) * (height / f64::from(rect.height()));
    let within = svg_filter_cost(pattern.root(), acc, depth + 1);
    (acc.canvas, acc.scale2) = (canvas, scale2);
    within
}

/// True when the bytes are an SVG containing `<text>`, so
/// the font database copy is only built when actually needed.
pub(super) fn svg_has_text(bytes: &[u8]) -> bool {
    // SVG として開くのは最初の要素が `svg` のものだけ。ラスター画像は先頭の数バイトで終わる。
    if !crate::image::root_is_svg(bytes) {
        return false;
    }
    let text = String::from_utf8_lossy(bytes);
    text.contains("<svg") && text.contains("<text")
}

/// Font families an SVG document asks for (`font-family`
/// attributes and style declarations), lowercased.
pub(super) fn svg_font_families(bytes: &[u8]) -> std::collections::HashSet<String> {
    let text = String::from_utf8_lossy(bytes);
    let mut families = std::collections::HashSet::new();
    for marker in ["font-family=", "font-family:"] {
        let mut rest = text.as_ref();
        while let Some(pos) = rest.find(marker) {
            rest = &rest[pos + marker.len()..];
            let value = rest.trim_start_matches(['"', '\'', ' ']);
            let end = value.find(['"', '\'', ';', '}']).unwrap_or(value.len());
            for family in value[..end].split(',') {
                let family = family.trim().trim_matches(['"', '\'']).to_ascii_lowercase();
                if !family.is_empty() {
                    families.insert(family);
                }
            }
        }
    }
    families
}

/// Whether an SVG document asks for bold / italic text
/// (`font-weight` / `font-style` attributes and declarations).
/// Only then are the heavy bold/italic CJK collections loaded
/// into the SVG font database.
pub(super) fn svg_font_emphasis(bytes: &[u8]) -> (bool, bool) {
    const BOLD: [&[u8]; 11] = [
        b"font-weight=\"bold\"",
        b"font-weight='bold'",
        b"font-weight:bold",
        b"font-weight: bold",
        b"font-weight=\"700\"",
        b"font-weight:700",
        b"font-weight: 700",
        b"font-weight=\"800\"",
        b"font-weight:800",
        b"font-weight=\"900\"",
        b"font-weight:900",
    ];
    const ITALIC: [&[u8]; 6] = [
        b"font-style=\"italic\"",
        b"font-style='italic'",
        b"font-style:italic",
        b"font-style: italic",
        b"font-style=\"oblique\"",
        b"font-style:oblique",
    ];
    // 字面の写しを作らず、1 度の走査で、`font-` の所だけを大文字と小文字を区別せずに比べる。
    let (mut bold, mut italic) = (false, false);
    for (at, _) in bytes
        .iter()
        .enumerate()
        .filter(|(_, b)| matches!(b, b'f' | b'F'))
    {
        let rest = &bytes[at..];
        let starts = |needle: &&[u8]| {
            rest.get(..needle.len())
                .is_some_and(|head| head.eq_ignore_ascii_case(needle))
        };
        if starts(&&b"font-"[..]) {
            bold = bold || BOLD.iter().any(starts);
            italic = italic || ITALIC.iter().any(starts);
        }
    }
    (bold, italic)
}

/// 本文の家族のうち、SVG の字体の一覧へ必ず写して、家族を書いていない字も向けるもの。
#[derive(Clone, Copy)]
#[cfg_attr(not(feature = "svg"), allow(dead_code))]
pub(super) struct SvgPreferred<'a> {
    pub(super) name: &'a str,
    /// 漢字を持つ家族か（持つなら、漢字の代わりの面を別に足さない）。
    pub(super) covers_cjk: bool,
}

#[cfg(test)]
thread_local! {
    /// このスレッドで SVG の字体の一覧を作った回数。
    pub(super) static BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(all(test, feature = "svg"))]
thread_local! {
    /// このスレッドで作った一覧が、面ごとに持った範囲の数の合計。
    pub(crate) static RANGES_HELD: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// 字体の家族の名前の、`svg` の字面に書く形。本の字体の内部の名前は、先頭の制御文字を除く。
pub(super) fn written_family(name: &str) -> &str {
    name.strip_prefix('\u{1}').unwrap_or(name)
}

#[cfg(feature = "svg")]
/// `id` の面の写し（`ranges` の字だけを持つ）を一覧に足す。`number` は本の面の一覧の中の番号。
fn push_ranged(
    db: &mut resvg::usvg::fontdb::Database,
    book_data: &mut Vec<(*const u8, String)>,
    id: resvg::usvg::fontdb::ID,
    (number, alias): (usize, &FontAlias),
    ranges: super::svg_ranged::Ranges,
    copies: &Arc<super::svg_ranged::Copies>,
) -> Option<resvg::usvg::fontdb::ID> {
    use resvg::usvg::fontdb::{Language, Source, Weight};
    use std::hash::{Hash, Hasher};
    let mut info = db.face(id)?.clone();
    let Source::Binary(data) = &info.source else {
        return None;
    };
    #[cfg(test)]
    RANGES_HELD.set(RANGES_HELD.get() + ranges.len());
    let name = format!("{}#{}", written_family(&alias.actual), db.len());
    // 写しの中身を見分ける印。範囲は字でなく値にまとめる（面の数だけ長い字を作らない）。
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    ranges.hash(&mut hasher);
    let print = format!("{}@{number}:{:x}", alias.actual, hasher.finish());
    let source: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::new(super::svg_ranged::Ranged::new(
        Arc::clone(data),
        info.index,
        ranges,
        Arc::clone(copies),
    ));
    book_data.push((Arc::as_ptr(&source).cast::<u8>(), print));
    info.source = Source::Binary(source);
    info.families = vec![(name, Language::English_UnitedStates)];
    info.weight = Weight(alias.weight);
    Some(db.push_face_info(info))
}

/// Copy only the faces SVG `<text>` can actually select into a
/// usvg fontdb. RSS matters here: every system collection copied
/// in (Noto CJK TTCs are 18-27 MiB each) gets parsed face by
/// face, touching pages across the whole file, so copying
/// "every CJK/generic face" cost ~20 MiB of RSS for one badge.
/// Instead: embedded faces always (shared bytes), system faces
/// only for families the document (or the book settings) names,
/// generic keywords resolved to their single target family, and
/// at most one CJK fallback file when nothing named covers
/// Japanese. `preferred` (the family of the body: a Mincho family, or the generic
/// serif of a Latin book) is always copied
/// and takes the text that names no family. A Mincho family also stands in for
/// that fallback file.
/// Bold/italic collections load only when the
/// document asks for them. Built once per layout and cached by
/// the caller; the family set accumulates across documents.
#[cfg(feature = "svg")]
#[allow(clippy::too_many_arguments)]
pub(super) fn build_svg_font_db(
    fs: &mut FontSystem,
    own: &[FontAlias],
    wanted: &std::collections::HashSet<String>,
    bold: bool,
    italic: bool,
    preferred: Option<SvgPreferred<'_>>,
    han: Option<crate::font_order::HanForm>,
    chosen: &super::shaper::ChosenGenerics,
) -> Arc<SvgFontDb> {
    use fontdb::Source as Src;
    use resvg::usvg::fontdb::Source as Dst;
    #[cfg(test)]
    BUILDS.with(|builds| builds.set(builds.get() + 1));
    let mut db = resvg::usvg::fontdb::Database::new();
    // Resolve generic keywords to their target family; named
    // families pass through.
    let generics: [(&str, Family); 5] = [
        ("serif", Family::Serif),
        ("sans-serif", Family::SansSerif),
        ("monospace", Family::Monospace),
        ("cursive", Family::Cursive),
        ("fantasy", Family::Fantasy),
    ];
    let mut targets: std::collections::HashSet<String> = Default::default();
    let mut wants_generic_or_none = wanted.is_empty();
    // 総称の行き先は、アプリが選んだ家族があればそれ、無ければ字体の一覧の総称の名前。
    let generic_names: [String; 5] = std::array::from_fn(|i| {
        chosen[i]
            .clone()
            .unwrap_or_else(|| fs.db().family_name(&generics[i].1).to_string())
    });
    for name in wanted {
        match generics.iter().position(|(kw, _)| kw == name) {
            Some(i) => {
                wants_generic_or_none = true;
                targets.insert(generic_names[i].to_ascii_lowercase());
            }
            None => {
                targets.insert(name.clone());
            }
        }
    }
    // 本文の家族は、設定や文書がその名前を書いていなくても写す。
    targets.extend(preferred.map(|body| body.name.to_ascii_lowercase()));
    let face_key = |face: &fontdb::FaceInfo| match &face.source {
        Src::File(path) | Src::SharedFile(path, _) => format!("file:{}", path.display()),
        Src::Binary(arc) => format!("bin:{:p}", Arc::as_ptr(arc)),
    };
    // One CJK fallback file (regular, upright, serif preferred)
    // when the named families may not cover Japanese glyphs.
    let named_covers_cjk = fs.db().faces().any(|face| {
        face.families.iter().any(|(name, _)| {
            let name = name.to_ascii_lowercase();
            targets.contains(&name)
                && (name.ends_with("cjk jp") || name.contains("mincho") || name.contains("gothic"))
        })
    });
    // Windows と macOS の明朝の表の名前は、下の名前の見分けに当たらないものがある。本文の明朝を写すなら、
    // それを代わりにして、日本語の面を別に足さず、家族を書いていない字もそれに向ける。
    // 中国語・韓国語の本の代わりの面は、日本の面でなく、その地域の明朝、無ければ表の漢字の家族にする。
    let regional = han
        .filter(|&han| han != crate::font_order::HanForm::Ja)
        .and_then(|han| {
            let os = fs.os();
            crate::font_order::mincho(os, han)
                .chain(os.script(unicode_script::Script::Han, han).iter().copied())
                .find_map(|family| {
                    fs.db()
                        .faces()
                        .find(|face| {
                            face.weight.0 <= 500
                                && face.style == fontdb::Style::Normal
                                && face
                                    .families
                                    .iter()
                                    .any(|(name, _)| name.eq_ignore_ascii_case(family))
                        })
                        .map(|face| (family, face_key(face)))
                })
        });
    // 欧文の本の総称の serif は漢字を持たないので、代わりにしない。
    let preferred_covers = preferred
        .filter(|body| body.covers_cjk)
        .is_some_and(|body| {
            fs.db().faces().any(|face| {
                face.weight.0 < 600
                    && face.style == fontdb::Style::Normal
                    && face
                        .families
                        .iter()
                        .any(|(name, _)| name.eq_ignore_ascii_case(body.name))
            })
        });
    let fallback_key = if !preferred_covers && (wants_generic_or_none || !named_covers_cjk) {
        let mut candidates: Vec<_> = fs
            .db()
            .faces()
            .filter(|face| {
                face.weight.0 <= 500
                    && face.style == fontdb::Style::Normal
                    && face.families.iter().any(|(name, _)| {
                        let name = name.to_ascii_lowercase();
                        name.ends_with("cjk jp")
                            || name.contains("mincho")
                            || name.contains("gothic")
                    })
            })
            .collect();
        candidates.sort_by_key(|face| {
            let serif = face.families.iter().any(|(name, _)| {
                let name = name.to_ascii_lowercase();
                name.contains("serif") || name.contains("mincho")
            });
            !serif
        });
        regional
            .as_ref()
            .map(|(_, key)| key.clone())
            .or_else(|| candidates.first().map(|face| face_key(face)))
    } else {
        None
    };
    let mut seen: std::collections::HashSet<String> = Default::default();
    // 面の一覧を写して回る（回りながら、字体のファイルを `fs` に読ませるため）。
    let infos: Vec<fontdb::FaceInfo> = fs.db().faces().cloned().collect();
    for face in &infos {
        // The fonts of other open books stay out: the SVG text of this book must
        // not depend on which other books are open.
        if crate::fonts::is_book_face(face)
            && !face
                .families
                .first()
                .is_some_and(|(name, _)| own.iter().any(|alias| alias.actual == *name))
        {
            continue;
        }
        let embedded = matches!(face.source, Src::Binary(_));
        if !embedded {
            // Skip heavy emphasis collections unless asked for.
            if face.weight.0 >= 600 && !bold {
                continue;
            }
            if face.style != fontdb::Style::Normal && !italic {
                continue;
            }
            let named = face
                .families
                .iter()
                .any(|(name, _)| targets.contains(&name.to_ascii_lowercase()));
            if !named && fallback_key.as_deref() != Some(face_key(face).as_str()) {
                continue;
            }
        }
        if !seen.insert(face_key(face)) {
            continue;
        }
        // `load_font_source` は面の中身を読み、字体の中の名前を付ける。本の字体の面は、面の情報だけを
        // 内部の名前で写す。`svg` の字が字体の中の名前で引けると、後でほどく面（中の名前が分からない）
        // かどうかで絵が変わり、それは先に開いた本でも変わる。
        if let (true, Src::Binary(data), Some((name, _))) = (
            crate::fonts::is_book_face(face),
            &face.source,
            face.families.first(),
        ) {
            use resvg::usvg::fontdb;
            db.push_face_info(fontdb::FaceInfo {
                id: fontdb::ID::dummy(),
                source: Dst::Binary(Arc::clone(data)),
                index: face.index,
                families: vec![(name.clone(), fontdb::Language::English_UnitedStates)],
                post_script_name: name.clone(),
                style: match face.style {
                    ::fontdb::Style::Normal => fontdb::Style::Normal,
                    ::fontdb::Style::Italic => fontdb::Style::Italic,
                    ::fontdb::Style::Oblique => fontdb::Style::Oblique,
                },
                weight: fontdb::Weight(face.weight.0),
                stretch: fontdb::Stretch::Normal,
                monospaced: face.monospaced,
            });
            continue;
        }
        let source = match &face.source {
            Src::Binary(arc) => Dst::Binary(arc.clone()),
            // SharedFile (mmap) instead of File: usvg's resolver
            // copies File sources wholesale on load, which for a
            // 26 MiB CJK collection is the RSS spike. The mapping is the
            // one the glyph path uses (`FontSystem::get_font`).
            Src::File(path) => fs
                .get_font(face.id)
                .map(|font| Dst::SharedFile(path.clone(), font.shared()))
                .unwrap_or_else(|| Dst::File(path.clone())),
            Src::SharedFile(path, arc) => Dst::SharedFile(path.clone(), arc.clone()),
        };
        db.load_font_source(source);
    }
    // 本の字体の面は、字体の中の名前で読まれる。本文の字が引く内部の名前は先頭の制御文字を XML に
    // 書けないので、それを除いた名前の面を足して、`svg` の字から引けるようにする。
    let mut aliases = Vec::new();
    // 本の字体のバイトと、その内部の名前（中身の値と長さ）。`font_print` はバイトを読まずに済む。
    let mut book_data = Vec::new();
    for face in &infos {
        let (Src::Binary(data), Some((name, _))) = (&face.source, face.families.first()) else {
            continue;
        };
        if !crate::fonts::is_book_face(face) || !own.iter().any(|alias| alias.actual == *name) {
            continue;
        }
        let loaded = db.faces().find(|loaded| {
            loaded.index == face.index
                && matches!(&loaded.source, Dst::Binary(other)
                    if std::ptr::addr_eq(Arc::as_ptr(other), Arc::as_ptr(data)))
        });
        if let Some(loaded) = loaded {
            let mut info = loaded.clone();
            let language = info.families.first().map(|(_, language)| *language);
            let Some(language) = language else { continue };
            info.families = vec![(written_family(name).to_string(), language)];
            info.weight = resvg::usvg::fontdb::Weight(face.weight.0);
            info.style = match face.style {
                fontdb::Style::Normal => resvg::usvg::fontdb::Style::Normal,
                fontdb::Style::Italic => resvg::usvg::fontdb::Style::Italic,
                fontdb::Style::Oblique => resvg::usvg::fontdb::Style::Oblique,
            };
            book_data.push((
                Arc::as_ptr(data).cast::<u8>(),
                written_family(name).to_string(),
            ));
            aliases.push(info);
        }
    }
    for info in aliases {
        db.push_face_info(info);
    }
    type Setter = fn(&mut resvg::usvg::fontdb::Database, String);
    let setters: [Setter; 5] = [
        resvg::usvg::fontdb::Database::set_serif_family::<String>,
        resvg::usvg::fontdb::Database::set_sans_serif_family::<String>,
        resvg::usvg::fontdb::Database::set_monospace_family::<String>,
        resvg::usvg::fontdb::Database::set_cursive_family::<String>,
        resvg::usvg::fontdb::Database::set_fantasy_family::<String>,
    ];
    for (name, set) in generic_names.into_iter().zip(setters) {
        let present = db
            .faces()
            .any(|face| face.families.iter().any(|(n, _)| *n == name));
        if present {
            set(&mut db, name);
        } else {
            // usvg's resolver always appends the serif generic
            // as fallback; point absent generics at a present
            // family (CJK preferred) instead of loading the
            // generic target collection just for that.
            let present = db
                .faces()
                .flat_map(|face| face.families.iter().map(|(n, _)| n.clone()))
                .collect::<Vec<_>>();
            let pick = present
                .iter()
                .find(|n| preferred.is_some_and(|body| body.name.eq_ignore_ascii_case(n)))
                .or_else(|| {
                    present.iter().find(|n| {
                        regional
                            .as_ref()
                            .is_some_and(|(family, _)| n.eq_ignore_ascii_case(family))
                    })
                })
                .or_else(|| {
                    present
                        .iter()
                        .find(|n| n.to_ascii_lowercase().ends_with("cjk jp"))
                })
                .or_else(|| present.first());
            if let Some(pick) = pick {
                set(&mut db, pick.clone());
            }
        }
    }
    // `@font-face` の family の名前で引く面。絵が名指す family の面だけを扱う。範囲のある面は、
    // 範囲の字だけを持つ字体の写しを足す（写すのは、字を引くとき）。
    let mut named = Vec::new();
    let mut written = std::collections::HashMap::new();
    let mut loaded = std::collections::HashMap::new();
    for face in db.faces() {
        if let Some((name, _)) = face.families.first() {
            loaded.entry(name.clone()).or_insert(face.id);
        }
    }
    let copies = Arc::<super::svg_ranged::Copies>::default();
    // 本文の家族を継いだ字は面の内部の名前で来るので、その面の family の面をすべて扱う。
    let inherited: std::collections::HashSet<&str> = own
        .iter()
        .filter(|alias| {
            wanted.contains(written_family(&alias.actual).to_ascii_lowercase().as_str())
        })
        .map(|alias| alias.family.as_str())
        .collect();
    // 太さと傾きの指定が同じ面ごとの、先の面の範囲の和。
    let mut taken = std::collections::HashMap::new();
    for (number, alias) in own.iter().enumerate() {
        if crate::cancel::is_cancelled() {
            break;
        }
        let internal = written_family(&alias.actual);
        if !wanted.contains(&alias.family) && !inherited.contains(alias.family.as_str()) {
            continue;
        }
        let Some(&original) = loaded.get(internal) else {
            continue;
        };
        written.insert(internal.to_ascii_lowercase(), alias.family.clone());
        let ranges: super::svg_ranged::Ranges =
            super::svg_ranged::sorted(&alias.unicode_ranges).into();
        // この面を頭の面にするときに持つ字。先に引く面の範囲を除く。
        let spec = (&alias.family, alias.weight, alias.weight_max, alias.italic);
        let own_ranges = taken
            .entry(spec)
            .or_insert_with(super::svg_ranged::Taken::default)
            .take(&ranges);
        let numbered = (number, alias);
        let id = if ranges.is_empty() {
            original
        } else {
            let made = push_ranged(
                &mut db,
                &mut book_data,
                original,
                numbered,
                Arc::clone(&ranges),
                &copies,
            );
            let Some(made) = made else { continue };
            made
        };
        let whole = [(0, u32::from(char::MAX))];
        let declared = if ranges.is_empty() {
            &whole[..]
        } else {
            &ranges[..]
        };
        // usvg は頭の面に字があれば代わりを聞かないので、先の面の字を持たない写しを頭にする。
        // 持つ字の残らない面は、頭の面に選ばれない（先の面に字形が無いときの代わりにだけ引く）。
        let primary = if own_ranges.is_empty() || own_ranges == declared {
            id
        } else {
            push_ranged(
                &mut db,
                &mut book_data,
                original,
                numbered,
                own_ranges.clone().into(),
                &copies,
            )
            .unwrap_or(id)
        };
        #[cfg(test)]
        RANGES_HELD.set(RANGES_HELD.get() + ranges.len());
        named.push(super::svg_resolver::NamedFace {
            family: alias.family.clone(),
            weight: alias.weight,
            weight_max: alias.weight_max,
            italic: alias.italic,
            id,
            primary,
            ranges,
        });
    }
    let book = db
        .faces()
        .filter(|face| {
            matches!(&face.source, Dst::Binary(data)
                if book_data
                    .iter()
                    .any(|(ptr, _)| std::ptr::eq(*ptr, Arc::as_ptr(data).cast::<u8>())))
        })
        .map(|face| face.id)
        .collect();
    let mut order: Vec<String> = Vec::new();
    order.extend(regional.as_ref().map(|(family, _)| family.to_string()));
    order.extend(preferred.map(|body| body.name.to_string()));
    order.dedup();
    // 代わりを探す順が違えば、一覧が同じでも絵が違う。
    // 名前の引き方が違えば、面が同じでも絵が違う。
    let mut told = order.clone();
    told.extend(named.iter().map(|face| {
        format!(
            "{}/{}-{}/{}/{:?}",
            face.family, face.weight, face.weight_max, face.italic, face.ranges
        )
    }));
    let print = font_print(&db, &book_data, &told);
    let mut fallback = super::svg_resolver::Fallback::new(order, book);
    fallback.named = named;
    fallback.written = written;
    Arc::new(SvgFontDb {
        db: Arc::new(db),
        print,
        fallback,
        copies,
    })
}

/// 字体の表を見分ける値。名前が同じでも中身の違う字体（本ごとの部分の字体）は別の値にする。
#[cfg(feature = "svg")]
fn font_print(
    db: &resvg::usvg::fontdb::Database,
    book_data: &[(*const u8, String)],
    order: &[String],
) -> u64 {
    use resvg::usvg::fontdb::{Family, Source};
    let mut key = Vec::new();
    for face in db.faces() {
        key.extend_from_slice(face.post_script_name.as_bytes());
        key.extend_from_slice(&face.index.to_le_bytes());
        match &face.source {
            Source::Binary(data) => {
                let data_ptr = Arc::as_ptr(data).cast::<u8>();
                match book_data
                    .iter()
                    .find(|(ptr, _)| std::ptr::eq(*ptr, data_ptr))
                {
                    Some((_, name)) => key.extend_from_slice(name.as_bytes()),
                    None => key.extend_from_slice(
                        &ImageId::of_bytes(data.as_ref().as_ref())
                            .get()
                            .to_le_bytes(),
                    ),
                }
            }
            Source::File(path) | Source::SharedFile(path, _) => {
                key.extend_from_slice(path.as_os_str().as_encoded_bytes());
            }
        }
        key.push(0);
    }
    for generic in [
        Family::Serif,
        Family::SansSerif,
        Family::Monospace,
        Family::Cursive,
        Family::Fantasy,
    ] {
        key.extend_from_slice(db.family_name(&generic).as_bytes());
        key.push(0);
    }
    for name in order {
        key.extend_from_slice(name.as_bytes());
        key.push(0);
    }
    ImageId::of_bytes(&key).get()
}

#[cfg(all(test, feature = "svg"))]
mod book_font_name_tests {
    use super::*;

    /// `svg` の字の一覧の本の字体は内部の名前だけを持つ。字体の中の名前も、`@font-face` の family も
    /// 持たない。
    #[test]
    fn book_fonts_are_listed_only_by_their_internal_name() {
        let data: Arc<dyn AsRef<[u8]> + Send + Sync> =
            Arc::new(include_bytes!("../../tests/fonts/HayateTestSerif.ttf").to_vec());
        let mut db = fontdb::Database::new();
        let id = db.load_font_source(fontdb::Source::Binary(data))[0];
        let mut face = db.face(id).unwrap().clone();
        db.remove_face(id);
        let internal = "\u{1}kumihan-book-test";
        let english = fontdb::Language::English_UnitedStates;
        face.families = vec![
            (internal.to_string(), english),
            (crate::fonts::BOOK_FAMILY_MARKER.to_string(), english),
        ];
        db.push_face_info(face);
        let mut fs = crate::fonts::new_font_system("ja-JP".to_string(), db);
        let own = [FontAlias {
            family: "bk".to_string(),
            weight: 400,
            weight_max: 400,
            italic: false,
            actual: internal.to_string(),
            unicode_ranges: Default::default(),
            lazy: false,
            declared: Vec::new(),
        }];
        let list = build_svg_font_db(
            &mut fs,
            &own,
            &Default::default(),
            false,
            false,
            None,
            None,
            &Default::default(),
        );
        let names: Vec<&str> = list
            .db
            .faces()
            .flat_map(|face| face.families.iter().map(|(name, _)| name.as_str()))
            .collect();
        assert!(!names.is_empty());
        assert!(
            names.iter().all(|name| name.ends_with("kumihan-book-test")),
            "{names:?}"
        );
    }
}
