//! SVG の復号（resvg）と、SVG 用の字体の表、SVG に対する上限の検査。

use super::{charge_decoded_bytes, MAX_IMAGE_ALLOC, MAX_IMAGE_DIMENSION};
use crate::display::DecodedImage;
use crate::fonts::FontSystem;
use crate::FontAlias;
use fontdb::Family;
use std::sync::Arc;

/// The font database SVG `<text>` resolves its fonts from. Without the `svg`
/// feature no SVG is drawn, so this is an empty type that is never built.
#[cfg(feature = "svg")]
pub(crate) type SvgFontDb = resvg::usvg::fontdb::Database;
#[cfg(not(feature = "svg"))]
pub(crate) struct SvgFontDb;

/// Without the `svg` feature an SVG is not an image: the caller drops it, as it drops
/// any image it cannot decode.
#[cfg(not(feature = "svg"))]
pub(super) fn decode_svg(
    _bytes: &[u8],
    _svg_fonts: Option<&Arc<SvgFontDb>>,
    _book_images: Option<&SvgBookImages<'_>>,
) -> Option<Arc<DecodedImage>> {
    None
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

/// SVG documents above this size, or with more elements than
/// this, are not rendered (parser CPU/memory guard).
const MAX_SVG_BYTES: usize = 8 * 1024 * 1024;
pub(super) const MAX_SVG_ELEMENTS: usize = 100_000;
/// `clip-path`・`mask` が別の `clip-path`・`mask` を指す鎖の深さの上限。
/// 1 段ごとに、描く画像と同じ大きさのマスクが 1 枚（約 10 MB）要る。
const MAX_SVG_REFERENCE_DEPTH: usize = 8;
/// フィルターの費用（フィルターの項目の重み × 掛ける領域の画素数）の合計の上限。
/// 重みは、`feTurbulence` が octave の数、`feConvolveMatrix` が核の大きさ、
/// `feMorphology` が半径、そのほかは 1。ぼかしや影のような普通のフィルターは
/// 全面（1600×1600）でも、項目 1 つで 4×10⁶ ほど。上限は、最適化したビルドで 1 秒ほどかかる費用。
const MAX_SVG_FILTER_COST: f64 = 4.0e8;
/// 要素の外に書かれた文字（`<text>` の中身）の、空白を除いた字数の上限。
const MAX_SVG_TEXT_CHARS: usize = 20_000;

/// 1 つの `<svg>` が引けるラスタ画像（`<image>`）の数の上限。超えた分は描かず、
/// 文書の順で先頭の分だけを描く。
pub(super) const MAX_SVG_BOOK_IMAGES: usize = 16;
/// 1 つの `<svg>` が引く画像の、符号化されたままの大きさの合計の上限（usvg に渡すため写す）。
const MAX_SVG_ENCODED_BYTES: usize = 64 * 1024 * 1024;

/// 章の本文に書かれた `<svg>` の `<image>` が引く、本の中の画像。
pub(crate) struct SvgBookImages<'a> {
    /// 本の中の画像を、アーカイブの中の名前から引く（符号化されたままの中身）。引くのは本の中だけで、
    /// ファイルのパスとしては開かない。
    pub(crate) images: &'a (dyn Fn(&str) -> Option<Arc<[u8]>> + Send + Sync),
    /// `<svg>` を含む章の、アーカイブの中の名前（相対の参照の基準）。
    pub(crate) chapter_href: &'a str,
}

/// Cached SVG font database: (db, families covered, bold covered,
/// italic covered). Rebuilt only when a document asks for more.
pub(super) type SvgFontCache = Option<(
    Arc<SvgFontDb>,
    std::collections::HashSet<String>,
    bool,
    bool,
)>;

/// Rasterise an SVG image with resvg (tiny-skia based). Returns
/// None for non-SVG input. Rendered at intrinsic size, capped at
/// 1600px on the long side; pixmap data is premultiplied RGBA.
/// `<text>` elements resolve fonts from `svg_fonts` (the engine's
/// font database, system + embedded faces) when provided.
#[cfg(feature = "svg")]
pub(super) fn decode_svg(
    bytes: &[u8],
    svg_fonts: Option<&Arc<SvgFontDb>>,
    book_images: Option<&SvgBookImages<'_>>,
) -> Option<Arc<DecodedImage>> {
    // SVGZ is gzip-compressed SVG; expand bounded, then treat
    // as SVG. The cap is on the expanded size, so a zip bomb
    // cannot grow past the plain-SVG limit.
    if bytes.starts_with(&[0x1f, 0x8b]) {
        use std::io::Read;
        let mut expanded = Vec::new();
        flate2::read::GzDecoder::new(bytes)
            .take(MAX_SVG_BYTES as u64 + 1)
            .read_to_end(&mut expanded)
            .ok()?;
        if expanded.len() > MAX_SVG_BYTES {
            return None;
        }
        return decode_svg(&expanded, svg_fonts, book_images);
    }
    if bytes.len() > MAX_SVG_BYTES {
        return None;
    }
    let head = &bytes[..bytes.len().min(1024)];
    let head = String::from_utf8_lossy(head);
    if !head.contains("<svg") {
        return None;
    }
    if bytes.iter().filter(|&&b| b == b'<').count() > MAX_SVG_ELEMENTS {
        return None;
    }
    if svg_text_chars(bytes) > MAX_SVG_TEXT_CHARS {
        return None;
    }
    // ラスタ画像を引く解析を先に試す。引いた画像の復号の費用（下の `svg_raster_bytes`）が
    // 上限を超えるとき、または残りに収まらないときは、画像を引かずに解析し直す
    // （SVG の図形は描くが、ラスタ画像は描かない）。
    let (mut tree, resolved) = parse_svg(bytes, svg_fonts, book_images, true)?;
    if resolved > 0 {
        let fits = svg_raster_bytes(&tree)
            .filter(|&bytes| bytes <= MAX_IMAGE_ALLOC)
            .is_some_and(|bytes| charge_decoded_bytes(bytes as usize));
        if !fits {
            tree = parse_svg(bytes, svg_fonts, book_images, false)?.0;
        }
    }
    let size = tree.size();
    let scale = (1600.0 / size.width().max(size.height())).min(1.0);
    if !svg_render_cost_within_limits(&tree, scale) {
        return None;
    }
    let w = (size.width() * scale).ceil().max(1.0) as u32;
    let h = (size.height() * scale).ceil().max(1.0) as u32;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(w, h)?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    DecodedImage::new(w, h, pixmap.take()).ok().map(Arc::new)
}

/// SVG を usvg の木にする。2 つ目の値は、`<image>` が引いて受け取れた画像の数。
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
    bytes: &[u8],
    svg_fonts: Option<&Arc<SvgFontDb>>,
    book_images: Option<&SvgBookImages<'_>>,
    raster: bool,
) -> Option<(resvg::usvg::Tree, usize)> {
    let used = SvgRasterUse::default();
    let image_href = resvg::usvg::ImageHrefResolver {
        resolve_data: Box::new(|_mime, data, _, _| {
            if !raster || data.len() > MAX_SVG_BYTES {
                return None;
            }
            used.accept(&data)
        }),
        resolve_string: Box::new(|href, _, _| {
            if !raster {
                return None;
            }
            let source = book_images?;
            let name = crate::book::resolve_inside_book(source.chapter_href, href)?;
            used.accept(&(source.images)(&name)?)
        }),
    };
    let empty_db = Arc::new(resvg::usvg::fontdb::Database::new());
    let db = svg_fonts.cloned().unwrap_or(empty_db);
    let font_resolver = resvg::usvg::FontdbResolver::new(move || db);
    let resolvers = resvg::usvg::Resolvers {
        image_href,
        font: &font_resolver,
    };
    let options = resvg::usvg::Options {
        max_depth: 256,
        ..Default::default()
    };
    let tree = resvg::usvg::Tree::from_data(bytes, &options, &resolvers).ok()?;
    Some((tree, used.resolved()))
}

/// 1 つの SVG が引いたラスタ画像の数と、写した符号化済みのバイト数。
#[derive(Default)]
#[cfg(feature = "svg")]
struct SvgRasterUse {
    count: std::sync::atomic::AtomicUsize,
    encoded: std::sync::atomic::AtomicUsize,
}

#[cfg(feature = "svg")]
impl SvgRasterUse {
    fn resolved(&self) -> usize {
        self.count
            .load(std::sync::atomic::Ordering::Relaxed)
            .min(MAX_SVG_BOOK_IMAGES)
    }

    /// 画像の中身がラスタ画像（JPEG・PNG・GIF・WebP）で、辺と画素の上限の内側なら、
    /// usvg に渡す形にする。形式は先頭のバイトで決め（SVG・不明な形式は受けない）、
    /// 縦横はヘッダだけから読むので、画素は作らない。数と写すバイト数にも上限を置く。
    /// 描く費用は、木にした後に `svg_raster_bytes` で数える。
    fn accept(&self, bytes: &[u8]) -> Option<resvg::usvg::ImageKind> {
        use std::sync::atomic::Ordering::Relaxed;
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
        if w == 0
            || h == 0
            || w > MAX_IMAGE_DIMENSION
            || h > MAX_IMAGE_DIMENSION
            || u64::from(w) * u64::from(h) * 4 > MAX_IMAGE_ALLOC
        {
            return None;
        }
        // 数える（同じ画像の繰り返しも 1 つずつ）。超えた分は引かず、先頭の分だけが描かれる。
        if self.count.fetch_add(1, Relaxed) >= MAX_SVG_BOOK_IMAGES {
            return None;
        }
        // usvg は所有する `Vec` を持つので写す。写す量の合計にも上限を置く。
        if self.encoded.fetch_add(bytes.len(), Relaxed) + bytes.len() > MAX_SVG_ENCODED_BYTES {
            return None;
        }
        // usvg は写真の向きの情報を読まないので、向きのあるものは向けた PNG にして渡す。
        if let Some(turned) = turned_png(bytes) {
            return Some(resvg::usvg::ImageKind::PNG(Arc::new(turned)));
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
fn turned_png(bytes: &[u8]) -> Option<Vec<u8>> {
    let orientation = super::exif_orientation(bytes);
    if orientation == image::metadata::Orientation::NoTransforms {
        return None;
    }
    let pixels = super::decode_raster(bytes, orientation).ok()?;
    resvg::tiny_skia::PixmapRef::from_bytes(pixels.rgba(), pixels.width(), pixels.height())?
        .encode_png()
        .ok()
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
}

#[cfg(feature = "svg")]
impl SvgRasterWalk {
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

/// タグの外にある、空白を除いた文字のバイト数（CDATA の中身も数える）。
fn svg_text_chars(bytes: &[u8]) -> usize {
    let mut count = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            if bytes[i..].starts_with(b"<![CDATA[") {
                i += 9;
                let end = find_subslice(&bytes[i..], b"]]>").map_or(bytes.len(), |p| i + p);
                count += bytes[i..end]
                    .iter()
                    .filter(|b| !b.is_ascii_whitespace())
                    .count();
                i = (end + 3).min(bytes.len());
            } else if bytes[i..].starts_with(b"<!--") {
                i += 4;
                i = find_subslice(&bytes[i..], b"-->").map_or(bytes.len(), |p| i + p + 3);
            } else {
                i = bytes[i..]
                    .iter()
                    .position(|&b| b == b'>')
                    .map_or(bytes.len(), |p| i + p + 1);
            }
        } else {
            if !bytes[i].is_ascii_whitespace() {
                count += 1;
            }
            i += 1;
        }
    }
    count
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// `usvg` が木にした SVG を描く費用が上限の内側かを、描く前に見積もる。
/// 参照の鎖（`clip-path`・`mask`）の深さと、フィルターの費用の合計を調べる。
#[cfg(feature = "svg")]
fn svg_render_cost_within_limits(tree: &resvg::usvg::Tree, scale: f32) -> bool {
    // 鎖の深さは、繰り返しで数える（木を再帰でたどる前に、深い鎖を断つ）。
    for clip in tree.clip_paths() {
        let mut depth = 1usize;
        let mut next = clip.clip_path();
        while let Some(c) = next {
            depth += 1;
            if depth > MAX_SVG_REFERENCE_DEPTH {
                return false;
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
                return false;
            }
            next = m.mask();
        }
    }
    let mut cost = SvgFilterCost {
        scale2: f64::from(scale).powi(2),
        cost: 0.0,
        visits: 0,
    };
    svg_filter_cost(tree.root(), &mut cost, 0) && cost.cost <= MAX_SVG_FILTER_COST
}

#[cfg(feature = "svg")]
struct SvgFilterCost {
    scale2: f64,
    cost: f64,
    /// たどったグループの数。`clip-path`・`mask` の先は、参照のたびにたどるので、
    /// 枝分かれの多い入れ子で数が増えすぎないよう、上限を置く。
    visits: usize,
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
        acc.cost += area.min(1.0e8) * weight;
        if acc.cost > MAX_SVG_FILTER_COST {
            return false;
        }
    }
    for child in group.children() {
        if let resvg::usvg::Node::Group(g) = child {
            if !svg_filter_cost(g, acc, depth + 1) {
                return false;
            }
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

/// True when the bytes look like an SVG containing `<text>`, so
/// the font database copy is only built when actually needed.
pub(super) fn svg_has_text(bytes: &[u8]) -> bool {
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
    let text = String::from_utf8_lossy(bytes).to_ascii_lowercase();
    let bold = [
        "font-weight=\"bold\"",
        "font-weight='bold'",
        "font-weight:bold",
        "font-weight: bold",
        "font-weight=\"700\"",
        "font-weight:700",
        "font-weight: 700",
        "font-weight=\"800\"",
        "font-weight:800",
        "font-weight=\"900\"",
        "font-weight:900",
    ]
    .iter()
    .any(|m| text.contains(m));
    let italic = [
        "font-style=\"italic\"",
        "font-style='italic'",
        "font-style:italic",
        "font-style: italic",
        "font-style=\"oblique\"",
        "font-style:oblique",
    ]
    .iter()
    .any(|m| text.contains(m));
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
    Arc::new(db)
}
