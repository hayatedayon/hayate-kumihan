//! PDF reading: text extraction, embedded page images, and
//! vector path drawing.
//!
//! The object layer (xref tables/streams, object streams) is
//! lopdf (MIT); extraction is our own code. This is not a full
//! PDF renderer: each page becomes a chapter of extracted text
//! (ToUnicode-aware, so Japanese CID fonts work when the file
//! carries a ToUnicode CMap, which most generators emit), the
//! largest embedded image on a page is also exposed as a
//! fixed-layout page, so scanned manga PDFs display as pages
//! while staying searchable where text exists, and path
//! painting operators (move/line/curve/rectangle, fill/stroke,
//! RGB/gray/CMYK colour, line width, `cm` transforms, `q`/`Q`)
//! are reproduced as a per-page SVG image in the chapter (and
//! as the fixed-layout page image when a page has vectors but
//! no text or raster image). Clipping paths, transparency,
//! dash/cap/join state, axial/radial shadings, tiling and
//! shading patterns, and Form XObject recursion are also
//! reproduced within explicit caps. Soft masks, blend modes,
//! mesh shadings, and text-as-vector glyphs are not. The empty
//! password is tried first: empty-password (permissions-only)
//! encryption opens. A PDF that needs a real password opens only
//! with the one the caller gives; none is guessed. No DRM
//! removal.

use crate::book::RenditionSpread;
use crate::book::{BookParts, ChapterPart};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek};
use std::ops::Deref;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use lopdf::{Dictionary, Document, Object, ObjectId};

use crate::book::Warnings;
use crate::book::{
    BookWarningKind, Cover, Error, FixedLayoutImage, FixedLayoutPage, Metadata,
    PublicationRendition, Rendition, Result, TocEntry,
};
use crate::pdf_tail::Tail;

mod column;
mod core14;
mod map;
mod position;
mod prescan;
mod text;
pub(crate) mod upright;
use position::{placement_of, MetricsCache, PageText, Positions};
use text::{decode_text, page_fonts, FontCache, FontInfo};

pub(crate) const MAX_PDF_BYTES: u64 = 512 * 1024 * 1024;
pub(crate) const MAX_PAGES: usize = 5_000;
const MAX_CONTENT_BYTES: usize = 32 * 1024 * 1024;
const MAX_TOTAL_TEXT_CHARS: usize = 64 * 1024 * 1024;
const MAX_TOTAL_IMAGE_BYTES: usize = 768 * 1024 * 1024;
const MAX_IMAGE_PIXELS: u64 = 8192 * 8192;
/// Vector drawing caps, per page. Past a cap, further vector
/// operators are ignored (the page text/images still load)
/// rather than failing the whole book.
const MAX_VECTOR_OPERATORS: usize = 100_000;
const MAX_VECTOR_POINTS: usize = 200_000;
const MAX_VECTOR_PATHS: usize = 20_000;
const MAX_VECTOR_SVG_BYTES: usize = 8 * 1024 * 1024;
const MAX_GRAPHICS_STACK: usize = 256;
const MAX_CLIP_PATHS: usize = 64;
const MAX_SVG_DEFS: usize = 4_096;
const MAX_FORM_DEPTH: usize = 8;
const MAX_FORM_INVOCATIONS: usize = 1_024;
const MAX_PATTERN_INVOCATIONS: usize = 256;
/// Transformed coordinates beyond this (points) are dropped:
/// real pages are a few thousand points across, and unbounded
/// values would only bloat or break the generated SVG.
const MAX_COORDINATE: f64 = 1_000_000.0;
/// 本 1 冊の字の位置に使うメモリの上限。超えた後のページには位置を作らない。
const MAX_TEXT_MAP_BYTES: usize = 64 * 1024 * 1024;
const TEXT_LIMIT: BookWarningKind = BookWarningKind::LimitReached(crate::Limit::TextPositions);

/// Open a PDF file as a book.
pub(crate) fn open_pdf(path: &Path, password: Option<&str>, positions: bool) -> Result<BookParts> {
    crate::book::guard(|| open_pdf_unguarded(path, password, positions))
}

fn open_pdf_unguarded(path: &Path, password: Option<&str>, positions: bool) -> Result<BookParts> {
    let meta = std::fs::metadata(path)?;
    if meta.len() > MAX_PDF_BYTES {
        return Err(Error::limit_exceeded("pdf file bytes"));
    }
    let bytes = crate::cancel::read_file(path)?;
    parse_pdf_book(&bytes, path, password, positions)
}

fn deref<'a>(doc: &'a Document, obj: &'a Object) -> Option<&'a Object> {
    doc.dereference(obj).ok().map(|(_, o)| o)
}

fn dict_of<'a>(doc: &'a Document, obj: &'a Object) -> Option<&'a Dictionary> {
    match deref(doc, obj)? {
        Object::Dictionary(d) => Some(d),
        Object::Stream(s) => Some(&s.dict),
        _ => None,
    }
}

fn get<'a>(doc: &'a Document, dict: &'a Dictionary, key: &str) -> Option<&'a Object> {
    dict.get(key.as_bytes()).ok().and_then(|o| deref(doc, o))
}

fn name_of(obj: &Object) -> Option<String> {
    match obj {
        Object::Name(n) => Some(String::from_utf8_lossy(n).into_owned()),
        _ => None,
    }
}

fn int_of(obj: &Object) -> Option<i64> {
    match obj {
        Object::Integer(i) => Some(*i),
        Object::Real(r) => Some(*r as i64),
        _ => None,
    }
}

/// PDF text string: UTF-16BE with BOM, else PDFDocEncoding
/// (approximated as Latin-1, exact for ASCII).
fn pdf_string(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let units: Vec<u16> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_be_bytes(*c))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    bytes.iter().map(|&b| b as char).collect()
}

fn info_string(doc: &Document, info: &Dictionary, key: &str) -> Option<String> {
    match get(doc, info, key)? {
        Object::String(bytes, _) => {
            let s = pdf_string(bytes).trim().to_string();
            (!s.is_empty()).then_some(s)
        }
        _ => None,
    }
}

#[derive(Debug, Clone)]
enum Operand {
    Str(Vec<u8>),
    Name(String),
    Num(f64),
    Array(Vec<Operand>),
    Other,
}

/// Affine transform `[a b c d e f]`: `x' = a*x + c*y + e`,
/// `y' = b*x + d*y + f` (PDF user space, y up).
type Matrix = [f64; 6];
const IDENTITY: Matrix = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

fn matrix_apply(m: &Matrix, x: f64, y: f64) -> (f64, f64) {
    (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5])
}

/// `outer ∘ inner`: apply `inner` first, then `outer`. This is
/// how `cm` concatenates onto the current transformation
/// matrix.
fn matrix_compose(outer: &Matrix, inner: &Matrix) -> Matrix {
    [
        outer[0] * inner[0] + outer[2] * inner[1],
        outer[1] * inner[0] + outer[3] * inner[1],
        outer[0] * inner[2] + outer[2] * inner[3],
        outer[1] * inner[2] + outer[3] * inner[3],
        outer[0] * inner[4] + outer[2] * inner[5] + outer[4],
        outer[1] * inner[4] + outer[3] * inner[5] + outer[5],
    ]
}

#[derive(Clone)]
enum Paint {
    Solid([u8; 3]),
    /// An SVG definition (gradient or pattern) by element id.
    Definition(String),
}

#[derive(Clone)]
struct ClipPath {
    d: String,
    even_odd: bool,
}

#[derive(Clone)]
struct GraphicsState {
    ctm: Matrix,
    fill: Paint,
    stroke: Paint,
    fill_alpha: f64,
    stroke_alpha: f64,
    line_width: f64,
    dash: Vec<f64>,
    dash_phase: f64,
    line_cap: u8,
    line_join: u8,
    miter_limit: f64,
    clips: Vec<ClipPath>,
    pending_clips: Vec<ClipPath>,
    blend_mode: Option<String>,
    soft_mask: Option<String>,
    fill_space: String,
    stroke_space: String,
}

impl Default for GraphicsState {
    fn default() -> Self {
        GraphicsState {
            ctm: IDENTITY,
            fill: Paint::Solid([0, 0, 0]),
            stroke: Paint::Solid([0, 0, 0]),
            fill_alpha: 1.0,
            stroke_alpha: 1.0,
            line_width: 1.0,
            dash: Vec::new(),
            dash_phase: 0.0,
            line_cap: 0,
            line_join: 0,
            miter_limit: 10.0,
            clips: Vec::new(),
            pending_clips: Vec::new(),
            blend_mode: None,
            soft_mask: None,
            fill_space: "DeviceGray".to_string(),
            stroke_space: "DeviceGray".to_string(),
        }
    }
}

/// One painted path, ready to emit as an SVG `<path>`.
struct PaintedPath {
    /// SVG path data, already y-flipped for SVG coordinates.
    d: String,
    /// (paint, even-odd rule) when filled.
    fill: Option<(Paint, bool)>,
    /// (paint, width in points) when stroked.
    stroke: Option<(Paint, f64)>,
    fill_alpha: f64,
    stroke_alpha: f64,
    dash: Vec<f64>,
    dash_phase: f64,
    line_cap: u8,
    line_join: u8,
    miter_limit: f64,
    clips: Vec<ClipPath>,
    blend_mode: Option<String>,
    soft_mask: Option<String>,
    /// Bounding box in PDF coordinates (x0, y0, x1, y1).
    bbox: (f64, f64, f64, f64),
    /// The path is a single `re` rectangle.
    rect: bool,
}

fn fmt_num(v: f64) -> String {
    let mut s = format!("{v:.2}");
    if s.contains('.') {
        while s.ends_with('0') {
            s.pop();
        }
        if s.ends_with('.') {
            s.pop();
        }
    }
    if s == "-0" {
        s = "0".to_string();
    }
    s
}

fn colour_component(v: f64) -> Option<u8> {
    v.is_finite()
        .then(|| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
}

/// Numeric operands of exactly `n`, all finite.
fn num_operands(operands: &[Operand], n: usize) -> Option<Vec<f64>> {
    if operands.len() != n {
        return None;
    }
    operands
        .iter()
        .map(|o| match o {
            Operand::Num(v) if v.is_finite() => Some(*v),
            _ => None,
        })
        .collect()
}

/// Accumulates the current path and painted paths for a page,
/// enforcing the vector caps.
#[derive(Default)]
struct VectorBuilder {
    state: GraphicsState,
    stack: Vec<GraphicsState>,
    /// Current path as SVG path data (y-flipped) plus its
    /// PDF-space bounding box.
    d: String,
    bbox: Option<(f64, f64, f64, f64)>,
    current: Option<(f64, f64)>,
    subpath_start: Option<(f64, f64)>,
    /// Segments in the current path, and whether it is exactly
    /// one rectangle.
    segments: usize,
    single_rect: bool,
    /// At least one line/curve/rectangle segment (a path of
    /// bare moves paints nothing).
    drawable: bool,
    painted: Vec<PaintedPath>,
    operators: usize,
    points: usize,
    svg_bytes: usize,
    defs: Vec<String>,
    next_def: usize,
    def_prefix: String,
    page_box: (f64, f64, f64, f64),
}

impl VectorBuilder {
    /// True while vector operators are still accepted.
    fn tick(&mut self) -> bool {
        self.operators += 1;
        self.operators <= MAX_VECTOR_OPERATORS
            && self.painted.len() < MAX_VECTOR_PATHS
            && self.svg_bytes <= MAX_VECTOR_SVG_BYTES
    }

    fn add_def(&mut self, make: impl FnOnce(&str) -> Option<String>) -> Option<String> {
        if self.defs.len() >= MAX_SVG_DEFS || self.svg_bytes > MAX_VECTOR_SVG_BYTES {
            return None;
        }
        let id = format!("{}d{}", self.def_prefix, self.next_def);
        let def = make(&id)?;
        if def.len() > MAX_VECTOR_SVG_BYTES || self.svg_bytes + def.len() > MAX_VECTOR_SVG_BYTES {
            return None;
        }
        self.next_def += 1;
        self.svg_bytes += def.len();
        self.defs.push(def);
        Some(id)
    }

    fn clip_current(&mut self, even_odd: bool) {
        if self.drawable
            && !self.d.is_empty()
            && self.state.clips.len() + self.state.pending_clips.len() < MAX_CLIP_PATHS
        {
            self.svg_bytes += self.d.len() + 64;
            self.state.pending_clips.push(ClipPath {
                d: self.d.clone(),
                even_odd,
            });
        }
    }

    fn apply_pending_clips(&mut self) {
        let pending = std::mem::take(&mut self.state.pending_clips);
        self.state.clips.extend(pending);
    }

    /// Paint a shading over the whole page box, subject to
    /// the current clipping path (the `sh` operator).
    fn paint_shading(&mut self, paint: Paint) {
        self.apply_pending_clips();
        let (x0, y0, x1, y1) = self.page_box;
        if !(x1 > x0 && y1 > y0) || self.painted.len() >= MAX_VECTOR_PATHS {
            return;
        }
        let d = format!(
            "M{} {}L{} {}L{} {}L{} {}Z",
            fmt_num(x0),
            fmt_num(-y0),
            fmt_num(x1),
            fmt_num(-y0),
            fmt_num(x1),
            fmt_num(-y1),
            fmt_num(x0),
            fmt_num(-y1)
        );
        self.svg_bytes += d.len() + 128;
        self.painted.push(PaintedPath {
            d,
            fill: Some((paint, false)),
            stroke: None,
            fill_alpha: self.state.fill_alpha,
            stroke_alpha: self.state.stroke_alpha,
            dash: Vec::new(),
            dash_phase: 0.0,
            line_cap: self.state.line_cap,
            line_join: self.state.line_join,
            miter_limit: self.state.miter_limit,
            clips: self.state.clips.clone(),
            blend_mode: self.state.blend_mode.clone(),
            soft_mask: self.state.soft_mask.clone(),
            bbox: self.page_box,
            rect: true,
        });
    }

    fn point(&mut self, x: f64, y: f64) -> Option<(f64, f64)> {
        let (x, y) = matrix_apply(&self.state.ctm, x, y);
        if !x.is_finite()
            || !y.is_finite()
            || x.abs() > MAX_COORDINATE
            || y.abs() > MAX_COORDINATE
            || self.points >= MAX_VECTOR_POINTS
        {
            return None;
        }
        self.points += 1;
        let bbox = self.bbox.get_or_insert((x, y, x, y));
        bbox.0 = bbox.0.min(x);
        bbox.1 = bbox.1.min(y);
        bbox.2 = bbox.2.max(x);
        bbox.3 = bbox.3.max(y);
        Some((x, y))
    }

    fn move_to(&mut self, x: f64, y: f64) {
        if let Some((x, y)) = self.point(x, y) {
            self.d.push_str(&format!("M{} {}", fmt_num(x), fmt_num(-y)));
            self.current = Some((x, y));
            self.subpath_start = Some((x, y));
            self.segments += 1;
            self.single_rect = false;
        }
    }

    fn line_to(&mut self, x: f64, y: f64) {
        if self.current.is_none() {
            self.move_to(x, y);
            return;
        }
        if let Some((x, y)) = self.point(x, y) {
            self.d.push_str(&format!("L{} {}", fmt_num(x), fmt_num(-y)));
            self.current = Some((x, y));
            self.segments += 1;
            self.single_rect = false;
            self.drawable = true;
        }
    }

    fn curve_to(&mut self, pts: [(f64, f64); 3]) {
        if self.current.is_none() {
            return;
        }
        let mut mapped = [(0.0, 0.0); 3];
        for (i, (x, y)) in pts.iter().enumerate() {
            match self.point(*x, *y) {
                Some(p) => mapped[i] = p,
                None => return,
            }
        }
        self.d.push_str(&format!(
            "C{} {} {} {} {} {}",
            fmt_num(mapped[0].0),
            fmt_num(-mapped[0].1),
            fmt_num(mapped[1].0),
            fmt_num(-mapped[1].1),
            fmt_num(mapped[2].0),
            fmt_num(-mapped[2].1)
        ));
        self.current = Some(mapped[2]);
        self.segments += 1;
        self.single_rect = false;
        self.drawable = true;
    }

    fn rect(&mut self, x: f64, y: f64, w: f64, h: f64) {
        let corners = [(x, y), (x + w, y), (x + w, y + h), (x, y + h)];
        let mut mapped = [(0.0, 0.0); 4];
        for (i, (cx, cy)) in corners.iter().enumerate() {
            match self.point(*cx, *cy) {
                Some(p) => mapped[i] = p,
                None => return,
            }
        }
        let first = self.segments == 0;
        self.d.push_str(&format!(
            "M{} {}L{} {}L{} {}L{} {}Z",
            fmt_num(mapped[0].0),
            fmt_num(-mapped[0].1),
            fmt_num(mapped[1].0),
            fmt_num(-mapped[1].1),
            fmt_num(mapped[2].0),
            fmt_num(-mapped[2].1),
            fmt_num(mapped[3].0),
            fmt_num(-mapped[3].1)
        ));
        self.current = Some(mapped[0]);
        self.subpath_start = Some(mapped[0]);
        self.segments += 1;
        self.single_rect = first;
        self.drawable = true;
    }

    fn close(&mut self) {
        if self.current.is_some() {
            self.d.push('Z');
            self.current = self.subpath_start;
            self.segments += 1;
            self.single_rect = false;
        }
    }

    fn clear(&mut self) {
        self.d.clear();
        self.bbox = None;
        self.current = None;
        self.subpath_start = None;
        self.segments = 0;
        self.single_rect = false;
        self.drawable = false;
    }

    /// Paint the current path. `fill` is `Some(even_odd)` when
    /// filling; the path is cleared either way.
    fn paint(&mut self, fill: Option<bool>, stroke: bool) {
        self.apply_pending_clips();
        if self.drawable && (fill.is_some() || stroke) {
            // Line width is in user space at painting time;
            // scale by the CTM's area factor (exact for uniform
            // scale/rotation, an approximation otherwise).
            let det = (self.state.ctm[0] * self.state.ctm[3]
                - self.state.ctm[1] * self.state.ctm[2])
                .abs();
            let scale = det.sqrt();
            let width = (self.state.line_width * scale).clamp(0.1, 1000.0);
            self.svg_bytes += self.d.len() + 192;
            self.painted.push(PaintedPath {
                d: std::mem::take(&mut self.d),
                fill: fill.map(|even_odd| (self.state.fill.clone(), even_odd)),
                stroke: stroke.then_some((self.state.stroke.clone(), width)),
                fill_alpha: self.state.fill_alpha,
                stroke_alpha: self.state.stroke_alpha,
                dash: self
                    .state
                    .dash
                    .iter()
                    .map(|v| (v * scale).clamp(0.0, 100_000.0))
                    .collect(),
                dash_phase: (self.state.dash_phase * scale).clamp(-100_000.0, 100_000.0),
                line_cap: self.state.line_cap,
                line_join: self.state.line_join,
                miter_limit: self.state.miter_limit,
                clips: self.state.clips.clone(),
                blend_mode: self.state.blend_mode.clone(),
                soft_mask: self.state.soft_mask.clone(),
                bbox: self.bbox.unwrap_or((0.0, 0.0, 0.0, 0.0)),
                rect: self.single_rect,
            });
        }
        self.clear();
    }
}

/// Render painted paths as a standalone SVG sized to the page
/// box (PDF points, y up; path data is already y-flipped).
fn paint_attr(paint: &Paint) -> String {
    match paint {
        Paint::Solid([r, g, b]) => format!("#{r:02x}{g:02x}{b:02x}"),
        Paint::Definition(id) => format!("url(#{id})"),
    }
}

fn path_svg(path: &PaintedPath) -> String {
    let mut out = format!("<path d=\"{}\"", path.d);
    match &path.fill {
        Some((paint, even_odd)) => {
            out.push_str(&format!(" fill=\"{}\"", paint_attr(paint)));
            if *even_odd {
                out.push_str(" fill-rule=\"evenodd\"");
            }
            if path.fill_alpha < 0.999 {
                out.push_str(&format!(" fill-opacity=\"{}\"", fmt_num(path.fill_alpha)));
            }
        }
        None => out.push_str(" fill=\"none\""),
    }
    if let Some((paint, width)) = &path.stroke {
        out.push_str(&format!(
            " stroke=\"{}\" stroke-width=\"{}\"",
            paint_attr(paint),
            fmt_num(*width)
        ));
        if path.stroke_alpha < 0.999 {
            out.push_str(&format!(
                " stroke-opacity=\"{}\"",
                fmt_num(path.stroke_alpha)
            ));
        }
        if !path.dash.is_empty() && path.dash.iter().any(|v| *v > 0.0) {
            let dash: Vec<String> = path.dash.iter().map(|v| fmt_num(*v)).collect();
            out.push_str(&format!(
                " stroke-dasharray=\"{}\" stroke-dashoffset=\"{}\"",
                dash.join(" "),
                fmt_num(path.dash_phase)
            ));
        }
        let cap = match path.line_cap {
            1 => "round",
            2 => "square",
            _ => "butt",
        };
        let join = match path.line_join {
            1 => "round",
            2 => "bevel",
            _ => "miter",
        };
        out.push_str(&format!(
            " stroke-linecap=\"{cap}\" stroke-linejoin=\"{join}\" stroke-miterlimit=\"{}\"",
            fmt_num(path.miter_limit.clamp(1.0, 1000.0))
        ));
    }
    if let Some(blend) = &path.blend_mode {
        out.push_str(&format!(" style=\"mix-blend-mode:{blend}\""));
    }
    if let Some(mask) = &path.soft_mask {
        out.push_str(&format!(" mask=\"url(#{mask})\""));
    }
    out.push_str("/>");
    out
}

/// Render painted paths as a standalone SVG sized to the page
/// box (PDF points, y up; path data is already y-flipped).
fn vector_svg(
    paths: &[PaintedPath],
    defs: &[String],
    page_box: (f64, f64, f64, f64),
) -> Option<String> {
    if paths.is_empty() {
        return None;
    }
    let (x0, y0, x1, y1) = page_box;
    let (w, h) = (x1 - x0, y1 - y0);
    let mut svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{}\" height=\"{}\" viewBox=\"{} {} {} {}\">",
        fmt_num(w),
        fmt_num(h),
        fmt_num(x0),
        fmt_num(-y1),
        fmt_num(w),
        fmt_num(h)
    );
    if !defs.is_empty() || paths.iter().any(|p| !p.clips.is_empty()) {
        svg.push_str("<defs>");
        for def in defs {
            svg.push_str(def);
        }
        for (pi, path) in paths.iter().enumerate() {
            for (ci, clip) in path.clips.iter().enumerate() {
                svg.push_str(&format!(
                    "<clipPath id=\"clip{pi}-{ci}\"><path d=\"{}\"",
                    clip.d
                ));
                if clip.even_odd {
                    svg.push_str(" clip-rule=\"evenodd\"");
                }
                svg.push_str("/></clipPath>");
            }
        }
        svg.push_str("</defs>");
    }
    for (pi, path) in paths.iter().enumerate() {
        for ci in 0..path.clips.len() {
            svg.push_str(&format!("<g clip-path=\"url(#clip{pi}-{ci})\">"));
        }
        svg.push_str(&path_svg(path));
        for _ in &path.clips {
            svg.push_str("</g>");
        }
        if svg.len() > MAX_VECTOR_SVG_BYTES {
            return None;
        }
    }
    svg.push_str("</svg>");
    Some(svg)
}

/// Display box (CropBox, else MediaBox) following Parent
/// inheritance; defaults to US Letter.
fn page_box(doc: &Document, page_id: ObjectId) -> (f64, f64, f64, f64) {
    for key in ["CropBox", "MediaBox"] {
        let mut current = doc.get_object(page_id).ok();
        for _ in 0..32 {
            let Some(dict) = current.and_then(|o| dict_of(doc, o)) else {
                break;
            };
            if let Some(Object::Array(items)) = get(doc, dict, key) {
                let nums: Vec<f64> = items
                    .iter()
                    .filter_map(|o| match deref(doc, o) {
                        Some(Object::Integer(i)) => Some(*i as f64),
                        Some(Object::Real(r)) => Some(*r),
                        _ => None,
                    })
                    .collect();
                if nums.len() == 4 {
                    let (x0, y0, x1, y1) = (nums[0], nums[1], nums[2], nums[3]);
                    let (w, h) = (x1 - x0, y1 - y0);
                    if w > 0.0
                        && h > 0.0
                        && w <= 20_000.0
                        && h <= 20_000.0
                        && x0.abs() <= MAX_COORDINATE
                        && y0.abs() <= MAX_COORDINATE
                    {
                        return (x0, y0, x1, y1);
                    }
                }
            }
            current = dict.get(b"Parent").ok().and_then(|o| deref(doc, o));
        }
    }
    (0.0, 0.0, 612.0, 792.0)
}

fn obj_num(doc: &Document, obj: &Object) -> Option<f64> {
    match deref(doc, obj)? {
        Object::Integer(i) => Some(*i as f64),
        Object::Real(r) if r.is_finite() => Some(*r),
        _ => None,
    }
}

fn obj_nums(doc: &Document, obj: &Object) -> Option<Vec<f64>> {
    match deref(doc, obj)? {
        Object::Array(items) if items.len() <= 4096 => {
            items.iter().map(|o| obj_num(doc, o)).collect()
        }
        _ => None,
    }
}

fn dict_nums(doc: &Document, dict: &Dictionary, key: &str) -> Option<Vec<f64>> {
    get(doc, dict, key).and_then(|o| obj_nums(doc, o))
}

fn dict_num(doc: &Document, dict: &Dictionary, key: &str) -> Option<f64> {
    get(doc, dict, key).and_then(|o| obj_num(doc, o))
}

fn colour_from_components(space: &str, values: &[f64]) -> Option<[u8; 3]> {
    let c = |i: usize| values.get(i).copied().and_then(colour_component);
    match space {
        "DeviceGray" | "CalGray" | "G" => {
            let v = c(0)?;
            Some([v, v, v])
        }
        "DeviceRGB" | "CalRGB" | "RGB" => Some([c(0)?, c(1)?, c(2)?]),
        "DeviceCMYK" | "CMYK" => {
            let (cc, m, y, k) = (c(0)? as u32, c(1)? as u32, c(2)? as u32, c(3)? as u32);
            Some([
                ((255 - cc) * (255 - k) / 255) as u8,
                ((255 - m) * (255 - k) / 255) as u8,
                ((255 - y) * (255 - k) / 255) as u8,
            ])
        }
        _ => None,
    }
}

fn colour_space_name(doc: &Document, obj: Option<&Object>) -> String {
    match obj.and_then(|o| deref(doc, o)) {
        Some(Object::Name(n)) => String::from_utf8_lossy(n).into_owned(),
        Some(Object::Array(items)) => items
            .first()
            .and_then(|o| deref(doc, o))
            .and_then(name_of)
            .unwrap_or_else(|| "DeviceRGB".to_string()),
        _ => "DeviceRGB".to_string(),
    }
}

/// Evaluate a PDF function at `t` in its domain, returning raw
/// colour components. Supports sampled (type 0), exponential
/// interpolation (type 2), and stitching (type 3) functions.
fn function_eval(doc: &Document, obj: &Object, t: f64, depth: usize) -> Option<Vec<f64>> {
    if depth > 8 || !t.is_finite() {
        return None;
    }
    let dict = dict_of(doc, obj)?;
    let kind = dict_num(doc, dict, "FunctionType")? as i64;
    let domain = dict_nums(doc, dict, "Domain").unwrap_or_else(|| vec![0.0, 1.0]);
    let (d0, d1) = (
        domain.first().copied().unwrap_or(0.0),
        domain.get(1).copied().unwrap_or(1.0),
    );
    let x = t.clamp(d0.min(d1), d0.max(d1));
    match kind {
        2 => {
            let c0 = dict_nums(doc, dict, "C0").unwrap_or_else(|| vec![0.0]);
            let c1 = dict_nums(doc, dict, "C1").unwrap_or_else(|| vec![1.0]);
            let n = dict_num(doc, dict, "N").unwrap_or(1.0).clamp(-16.0, 16.0);
            let u = if (d1 - d0).abs() < f64::EPSILON {
                0.0
            } else {
                ((x - d0) / (d1 - d0)).clamp(0.0, 1.0)
            };
            let f = if n >= 0.0 {
                u.powf(n)
            } else if u > 0.0 {
                u.powf(n).min(1.0)
            } else {
                0.0
            };
            let len = c0.len().max(c1.len()).min(4);
            Some(
                (0..len)
                    .map(|i| {
                        let a = c0.get(i).copied().unwrap_or(0.0);
                        let b = c1.get(i).copied().unwrap_or(1.0);
                        a + f * (b - a)
                    })
                    .collect(),
            )
        }
        3 => {
            let functions = match get(doc, dict, "Functions") {
                Some(Object::Array(items)) if !items.is_empty() && items.len() <= 64 => items,
                _ => return None,
            };
            let bounds = dict_nums(doc, dict, "Bounds").unwrap_or_default();
            let encode = dict_nums(doc, dict, "Encode").unwrap_or_default();
            let mut idx = 0usize;
            while idx < bounds.len() && x > bounds[idx] {
                idx += 1;
            }
            idx = idx.min(functions.len() - 1);
            let lo = if idx == 0 { d0 } else { bounds[idx - 1] };
            let hi = bounds.get(idx).copied().unwrap_or(d1);
            let e0 = encode.get(idx * 2).copied().unwrap_or(0.0);
            let e1 = encode.get(idx * 2 + 1).copied().unwrap_or(1.0);
            let u = if (hi - lo).abs() < f64::EPSILON {
                e0
            } else {
                e0 + (x - lo) / (hi - lo) * (e1 - e0)
            };
            function_eval(doc, &functions[idx], u, depth + 1)
        }
        0 => {
            let stream = match deref(doc, obj)? {
                Object::Stream(s) => s,
                _ => return None,
            };
            let size = dict_nums(doc, dict, "Size")?;
            let samples = *size.first()? as usize;
            if samples == 0 || samples > 4096 {
                return None;
            }
            let bps = dict_num(doc, dict, "BitsPerSample").unwrap_or(8.0) as usize;
            if !matches!(bps, 1 | 2 | 4 | 8 | 16) {
                return None;
            }
            let decode = dict_nums(doc, dict, "Decode").unwrap_or_default();
            let outputs = if decode.len() >= 2 {
                (decode.len() / 2).min(4)
            } else {
                1
            };
            let data = stream
                .decompressed_content_with_limit(MAX_CONTENT_BYTES)
                .ok()?;
            let total_values = samples.checked_mul(outputs)?;
            if total_values > 65_536 {
                return None;
            }
            let read_value = |index: usize| -> Option<f64> {
                let bit = index.checked_mul(bps)?;
                let mut value = 0u32;
                for k in 0..bps {
                    let pos = bit + k;
                    let byte = *data.get(pos / 8)?;
                    value = (value << 1) | ((byte >> (7 - (pos % 8))) & 1) as u32;
                }
                Some(value as f64 / ((1u32 << bps) - 1) as f64)
            };
            let pos = if samples == 1 {
                0.0
            } else {
                let u = if (d1 - d0).abs() < f64::EPSILON {
                    0.0
                } else {
                    ((x - d0) / (d1 - d0)).clamp(0.0, 1.0)
                };
                u * (samples - 1) as f64
            };
            let i0 = pos.floor() as usize;
            let i1 = (i0 + 1).min(samples - 1);
            let frac = pos - i0 as f64;
            let mut out = Vec::new();
            for output in 0..outputs {
                let a = read_value(i0 * outputs + output)?;
                let b = read_value(i1 * outputs + output)?;
                let v = a + frac * (b - a);
                let lo = decode.get(output * 2).copied().unwrap_or(0.0);
                let hi = decode.get(output * 2 + 1).copied().unwrap_or(1.0);
                out.push(lo + v * (hi - lo));
            }
            Some(out)
        }
        _ => None,
    }
}

fn shading_stops(doc: &Document, dict: &Dictionary, space: &str) -> Vec<(f64, [u8; 3])> {
    let fallback = vec![(0.0, [0, 0, 0]), (1.0, [255, 255, 255])];
    let Some(function) = get(doc, dict, "Function") else {
        return fallback;
    };
    // A stitching function needs stops at its bounds as well
    // as a coarse sampling of each segment.
    let mut positions = vec![0.0, 0.125, 0.25, 0.375, 0.5, 0.625, 0.75, 0.875, 1.0];
    if let Some(fdict) = dict_of(doc, function) {
        if let Some(bounds) = dict_nums(doc, fdict, "Bounds") {
            for b in bounds.into_iter().take(64) {
                if b.is_finite() {
                    positions.push(b.clamp(0.0, 1.0));
                }
            }
        }
    }
    positions.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    positions.dedup_by(|a, b| (*a - *b).abs() < 0.0001);
    let stops: Vec<(f64, [u8; 3])> = positions
        .into_iter()
        .filter_map(|t| {
            let values = function_eval(doc, function, t, 0)?;
            Some((t, colour_from_components(space, &values)?))
        })
        .collect();
    if stops.len() >= 2 {
        stops
    } else {
        fallback
    }
}

/// Build an SVG gradient definition from a shading dictionary
/// and return it as a paint. Axial (type 2) and radial
/// (type 3) shadings only; mesh shadings return `None`.
fn shading_paint(
    doc: &Document,
    dict: &Dictionary,
    ctm: &Matrix,
    builder: &mut VectorBuilder,
) -> Option<Paint> {
    let kind = dict_num(doc, dict, "ShadingType")? as i64;
    if kind != 2 && kind != 3 {
        return None;
    }
    let coords = dict_nums(doc, dict, "Coords")?;
    let space = colour_space_name(doc, get(doc, dict, "ColorSpace"));
    let stops = shading_stops(doc, dict, &space);
    let stop_svg: String = stops
        .iter()
        .map(|(t, [r, g, b])| {
            format!(
                "<stop offset=\"{}\" stop-color=\"#{r:02x}{g:02x}{b:02x}\"/>",
                fmt_num(t.clamp(0.0, 1.0))
            )
        })
        .collect();
    let map = |x: f64, y: f64| {
        let (x, y) = matrix_apply(ctm, x, y);
        (fmt_num(x), fmt_num(-y))
    };
    let id = builder.add_def(|id| {
        if kind == 2 {
            if coords.len() < 4 {
                return None;
            }
            let (x1, y1) = map(coords[0], coords[1]);
            let (x2, y2) = map(coords[2], coords[3]);
            Some(format!(
                "<linearGradient id=\"{id}\" gradientUnits=\"userSpaceOnUse\" x1=\"{x1}\" y1=\"{y1}\" x2=\"{x2}\" y2=\"{y2}\">{stop_svg}</linearGradient>"
            ))
        } else {
            if coords.len() < 6 {
                return None;
            }
            let (fx, fy) = map(coords[0], coords[1]);
            let (cx, cy) = map(coords[3], coords[4]);
            let scale = (ctm[0] * ctm[3] - ctm[1] * ctm[2]).abs().sqrt();
            let r0 = (coords[2].abs() * scale).clamp(0.0, MAX_COORDINATE);
            let r1 = (coords[5].abs() * scale).clamp(0.0, MAX_COORDINATE);
            Some(format!(
                "<radialGradient id=\"{id}\" gradientUnits=\"userSpaceOnUse\" fx=\"{fx}\" fy=\"{fy}\" fr=\"{}\" cx=\"{cx}\" cy=\"{cy}\" r=\"{}\">{stop_svg}</radialGradient>",
                fmt_num(r0),
                fmt_num(r1)
            ))
        }
    })?;
    Some(Paint::Definition(id))
}

fn apply_ext_gstate(doc: &Document, dict: &Dictionary, state: &mut GraphicsState) {
    if let Some(bm) = get(doc, dict, "BM") {
        let name = name_of(bm).or_else(|| match deref(doc, bm) {
            Some(Object::Array(items)) => items.iter().find_map(name_of),
            _ => None,
        });
        state.blend_mode = name.and_then(|n| {
            let css = match n.as_str() {
                "Normal" | "Compatible" => return None,
                "Multiply" => "multiply",
                "Screen" => "screen",
                "Overlay" => "overlay",
                "Darken" => "darken",
                "Lighten" => "lighten",
                "ColorDodge" => "color-dodge",
                "ColorBurn" => "color-burn",
                "HardLight" => "hard-light",
                "SoftLight" => "soft-light",
                "Difference" => "difference",
                "Exclusion" => "exclusion",
                "Hue" => "hue",
                "Saturation" => "saturation",
                "Color" => "color",
                "Luminosity" => "luminosity",
                _ => return None,
            };
            Some(css.to_string())
        });
    }
    if let Some(v) = dict_num(doc, dict, "ca") {
        state.fill_alpha = v.clamp(0.0, 1.0);
    }
    if let Some(v) = dict_num(doc, dict, "CA") {
        state.stroke_alpha = v.clamp(0.0, 1.0);
    }
    if let Some(v) = dict_num(doc, dict, "LW") {
        state.line_width = if v <= 0.0 { 0.5 } else { v.min(1000.0) };
    }
    if let Some(v) = dict_num(doc, dict, "LC") {
        state.line_cap = (v as i64).clamp(0, 2) as u8;
    }
    if let Some(v) = dict_num(doc, dict, "LJ") {
        state.line_join = (v as i64).clamp(0, 2) as u8;
    }
    if let Some(v) = dict_num(doc, dict, "ML") {
        state.miter_limit = v.clamp(1.0, 1000.0);
    }
    if let Some(Object::Array(items)) = get(doc, dict, "D") {
        if let Some(dash) = items.first().and_then(|o| obj_nums(doc, o)) {
            if dash.len() <= 64 && dash.iter().all(|v| v.is_finite() && *v >= 0.0) {
                state.dash = dash;
            }
        }
        if let Some(phase) = items.get(1).and_then(|o| obj_num(doc, o)) {
            state.dash_phase = phase;
        }
    }
}

/// MSB-first bit reader for mesh shading streams.
/// Control grid `p[i][j]` (i, j in 0..=3) for a Coons/tensor
/// patch from its stream-order points. Tensor interior points
/// come from the stream; Coons interior points are derived
/// from the boundary curves (ISO 32000-1 §8.7.4.5.7).
fn patch_grid(pts: &[(f64, f64)], tensor: bool) -> [[(f64, f64); 4]; 4] {
    // Stream index of p[i][j] for the 12 boundary points.
    let mut grid = [[(0.0, 0.0); 4]; 4];
    let boundary = [
        (0, 0),
        (0, 1),
        (0, 2),
        (0, 3),
        (1, 3),
        (2, 3),
        (3, 3),
        (3, 2),
        (3, 1),
        (3, 0),
        (2, 0),
        (1, 0),
    ];
    for (index, (i, j)) in boundary.iter().enumerate() {
        grid[*i][*j] = pts[index];
    }
    if tensor && pts.len() >= 16 {
        grid[1][1] = pts[12];
        grid[1][2] = pts[13];
        grid[2][2] = pts[14];
        grid[2][1] = pts[15];
    } else {
        let p = grid;
        let combine = |terms: &[(f64, (f64, f64))]| -> (f64, f64) {
            let x: f64 = terms.iter().map(|(w, pt)| w * pt.0).sum::<f64>() / 9.0;
            let y: f64 = terms.iter().map(|(w, pt)| w * pt.1).sum::<f64>() / 9.0;
            (x, y)
        };
        grid[1][1] = combine(&[
            (-4.0, p[0][0]),
            (6.0, p[0][1]),
            (6.0, p[1][0]),
            (-2.0, p[0][3]),
            (-2.0, p[3][0]),
            (3.0, p[3][1]),
            (3.0, p[1][3]),
            (-1.0, p[3][3]),
        ]);
        grid[1][2] = combine(&[
            (-4.0, p[0][3]),
            (6.0, p[0][2]),
            (6.0, p[1][3]),
            (-2.0, p[0][0]),
            (-2.0, p[3][3]),
            (3.0, p[3][2]),
            (3.0, p[1][0]),
            (-1.0, p[3][0]),
        ]);
        grid[2][1] = combine(&[
            (-4.0, p[3][0]),
            (6.0, p[3][1]),
            (6.0, p[2][0]),
            (-2.0, p[3][3]),
            (-2.0, p[0][0]),
            (3.0, p[0][1]),
            (3.0, p[2][3]),
            (-1.0, p[0][3]),
        ]);
        grid[2][2] = combine(&[
            (-4.0, p[3][3]),
            (6.0, p[3][2]),
            (6.0, p[2][3]),
            (-2.0, p[3][0]),
            (-2.0, p[0][3]),
            (3.0, p[0][2]),
            (3.0, p[2][0]),
            (-1.0, p[0][0]),
        ]);
    }
    grid
}

/// Bicubic Bezier surface point at (u, v) in the unit square.
fn patch_point(grid: &[[(f64, f64); 4]; 4], u: f64, v: f64) -> (f64, f64) {
    let bernstein = |t: f64| -> [f64; 4] {
        let s = 1.0 - t;
        [s * s * s, 3.0 * s * s * t, 3.0 * s * t * t, t * t * t]
    };
    let bu = bernstein(u);
    let bv = bernstein(v);
    let mut x = 0.0;
    let mut y = 0.0;
    for i in 0..4 {
        for j in 0..4 {
            let w = bu[i] * bv[j];
            x += w * grid[i][j].0;
            y += w * grid[i][j].1;
        }
    }
    (x, y)
}

struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl BitReader<'_> {
    fn read(&mut self, bits: u32) -> Option<u64> {
        if bits == 0 || bits > 32 {
            return None;
        }
        let mut value = 0u64;
        for _ in 0..bits {
            let byte = self.data.get(self.pos / 8)?;
            let bit = (byte >> (7 - (self.pos % 8))) & 1;
            value = (value << 1) | bit as u64;
            self.pos += 1;
        }
        Some(value)
    }
}

struct PageInterpreter<'a> {
    doc: &'a Document,
    lines: Vec<String>,
    /// `lines` の字の数の合計。
    text_chars: usize,
    current: String,
    images: Vec<Object>,
    /// `images` と同じ並びの、置いた時の変形。
    draws: Vec<Option<Matrix>>,
    positions: Positions,
    column: column::Column,
    /// `lines` と同じ並びの、和文の 1 字だけの行を置いた所。
    marks: Vec<Option<column::Mark>>,
    vectors: VectorBuilder,
    total_content_bytes: usize,
    form_invocations: usize,
    pattern_invocations: usize,
    font_cache: FontCache,
}

impl<'a> PageInterpreter<'a> {
    fn new(doc: &'a Document, page_box: (f64, f64, f64, f64)) -> Self {
        let vectors = VectorBuilder {
            page_box,
            ..VectorBuilder::default()
        };
        PageInterpreter {
            doc,
            lines: Vec::new(),
            text_chars: 0,
            current: String::new(),
            images: Vec::new(),
            draws: Vec::new(),
            positions: Positions::default(),
            column: column::Column::default(),
            marks: Vec::new(),
            vectors,
            total_content_bytes: 0,
            form_invocations: 0,
            pattern_invocations: 0,
            font_cache: FontCache::default(),
        }
    }

    fn push_line(&mut self) {
        let line = self.current.trim().to_string();
        let kept = !line.is_empty() && self.lines.len() < 200_000;
        let lead = self.current.len() - self.current.trim_start().len();
        let lead = self.current[..lead].chars().count();
        let chars = kept.then(|| line.chars().count());
        self.text_chars += chars.unwrap_or(0);
        self.positions.end_line(lead, chars);
        let mark = self.column.end_line(&line);
        if kept {
            self.marks.push(mark);
            self.lines.push(line);
        }
        self.current.clear();
    }

    /// 字を描く文字列 1 つを、本文と字の場所に足す。
    fn show(&mut self, bytes: &[u8], font: Option<&FontInfo>) {
        self.column.shown();
        let positions = &mut self.positions;
        decode_text(&mut self.current, bytes, font, |code, single, text| {
            positions.glyph(code, single, text)
        });
    }

    fn resource_dict(
        &self,
        resources: Option<&'a Dictionary>,
        category: &str,
        name: &str,
    ) -> Option<&'a Dictionary> {
        resources
            .and_then(|r| get(self.doc, r, category))
            .and_then(|o| dict_of(self.doc, o))
            .and_then(|d| d.get(name.as_bytes()).ok())
            .and_then(|o| dict_of(self.doc, o))
    }

    fn pattern_paint(
        &mut self,
        resources: Option<&Dictionary>,
        name: &str,
        depth: usize,
    ) -> Option<Paint> {
        if depth > MAX_FORM_DEPTH || self.pattern_invocations >= MAX_PATTERN_INVOCATIONS {
            return None;
        }
        let obj = resources
            .and_then(|r| get(self.doc, r, "Pattern"))
            .and_then(|o| dict_of(self.doc, o))
            .and_then(|d| d.get(name.as_bytes()).ok())?
            .clone();
        let dict = dict_of(self.doc, &obj)?;
        let pattern_type = dict_num(self.doc, dict, "PatternType").unwrap_or(1.0) as i64;
        let matrix = dict_nums(self.doc, dict, "Matrix")
            .filter(|m| m.len() == 6)
            .map(|m| [m[0], m[1], m[2], m[3], m[4], m[5]])
            .unwrap_or(IDENTITY);
        let ctm = matrix_compose(&self.vectors.state.ctm, &matrix);
        self.pattern_invocations += 1;
        if pattern_type == 2 {
            let shading = get(self.doc, dict, "Shading").and_then(|o| dict_of(self.doc, o))?;
            return shading_paint(self.doc, shading, &ctm, &mut self.vectors);
        }
        if pattern_type != 1 {
            return None;
        }
        let stream = match deref(self.doc, &obj)? {
            Object::Stream(s) => s,
            _ => return None,
        };
        let bbox = dict_nums(self.doc, dict, "BBox").filter(|v| v.len() == 4)?;
        let (x0, y0, x1, y1) = (bbox[0], bbox[1], bbox[2], bbox[3]);
        if !(x1 > x0 && y1 > y0)
            || (x1 - x0) > 20_000.0
            || (y1 - y0) > 20_000.0
            || x0.abs() > MAX_COORDINATE
            || y0.abs() > MAX_COORDINATE
        {
            return None;
        }
        let x_step = dict_num(self.doc, dict, "XStep")
            .filter(|v| v.is_finite() && *v != 0.0)
            .map(|v| v.abs())
            .unwrap_or(x1 - x0);
        let y_step = dict_num(self.doc, dict, "YStep")
            .filter(|v| v.is_finite() && *v != 0.0)
            .map(|v| v.abs())
            .unwrap_or(y1 - y0);
        let content = stream
            .decompressed_content_with_limit(MAX_CONTENT_BYTES)
            .ok()?;
        let pattern_resources = get(self.doc, dict, "Resources")
            .and_then(|o| dict_of(self.doc, o))
            .or(resources);
        let fonts = page_fonts(self.doc, pattern_resources, &mut self.font_cache);
        let prefix = format!("p{}-", self.pattern_invocations);
        let mut sub = PageInterpreter::new(self.doc, (x0, y0, x1, y1));
        sub.vectors.def_prefix = prefix.clone();
        sub.total_content_bytes = self.total_content_bytes;
        sub.pattern_invocations = self.pattern_invocations;
        sub.run(&content, pattern_resources, &fonts, depth + 1);
        self.total_content_bytes = sub.total_content_bytes;
        self.pattern_invocations = sub.pattern_invocations;
        if sub.vectors.painted.is_empty() {
            return None;
        }
        let mut inner = String::new();
        if !sub.vectors.defs.is_empty() || sub.vectors.painted.iter().any(|p| !p.clips.is_empty()) {
            inner.push_str("<defs>");
            for def in &sub.vectors.defs {
                inner.push_str(def);
            }
            for (pi, path) in sub.vectors.painted.iter().enumerate() {
                for (ci, clip) in path.clips.iter().enumerate() {
                    inner.push_str(&format!(
                        "<clipPath id=\"{prefix}clip{pi}-{ci}\"><path d=\"{}\"",
                        clip.d
                    ));
                    if clip.even_odd {
                        inner.push_str(" clip-rule=\"evenodd\"");
                    }
                    inner.push_str("/></clipPath>");
                }
            }
            inner.push_str("</defs>");
        }
        for (pi, path) in sub.vectors.painted.iter().enumerate() {
            for ci in 0..path.clips.len() {
                inner.push_str(&format!("<g clip-path=\"url(#{prefix}clip{pi}-{ci})\">"));
            }
            inner.push_str(&path_svg(path));
            for _ in &path.clips {
                inner.push_str("</g>");
            }
        }
        // Normalise the tile content to local coordinates
        // (stored path data is (x, -y) in pattern space, so
        // translate by (-x0, y1)), then map local tile points
        // through the PDF matrix into SVG coordinates. Keeping
        // the tile rectangle at the origin also avoids SVG
        // renderers dropping tiles at negative coordinates.
        let inner = format!(
            "<g transform=\"translate({} {})\">{inner}</g>",
            fmt_num(-x0),
            fmt_num(y1)
        );
        let transform = format!(
            "matrix({} {} {} {} {} {})",
            fmt_num(ctm[0]),
            fmt_num(-ctm[1]),
            fmt_num(-ctm[2]),
            fmt_num(ctm[3]),
            fmt_num(ctm[4] + ctm[0] * x0 + ctm[2] * y1),
            fmt_num(-ctm[5] - ctm[1] * x0 - ctm[3] * y1)
        );
        let id = self.vectors.add_def(|id| {
            Some(format!(
                "<pattern id=\"{id}\" patternUnits=\"userSpaceOnUse\" x=\"0\" y=\"0\" width=\"{}\" height=\"{}\" patternTransform=\"{transform}\">{inner}</pattern>",
                fmt_num(x_step),
                fmt_num(y_step)
            ))
        })?;
        Some(Paint::Definition(id))
    }

    /// Build an SVG `<mask>` definition from an ExtGState
    /// `SMask` dictionary by interpreting its form XObject
    /// into a separate painted-path list. `None` clears it.
    fn soft_mask_def(
        &mut self,
        resources: Option<&Dictionary>,
        fonts: &HashMap<String, Rc<FontInfo>>,
        ext_gstate: &Dictionary,
        depth: usize,
    ) -> Option<Option<String>> {
        let smask = get(self.doc, ext_gstate, "SMask")?;
        if let Some(name) = name_of(smask) {
            if name == "None" {
                return Some(None);
            }
            return None;
        }
        let dict = dict_of(self.doc, smask)?;
        let subtype = get(self.doc, dict, "S")
            .and_then(name_of)
            .unwrap_or_else(|| "Luminosity".to_string());
        let group = get(self.doc, dict, "G")?.clone();
        let group_dict = dict_of(self.doc, &group)?;
        let stream = match deref(self.doc, &group)? {
            Object::Stream(s) => s,
            _ => return None,
        };
        if depth >= MAX_FORM_DEPTH || self.form_invocations >= MAX_FORM_INVOCATIONS {
            return None;
        }
        let content = stream
            .decompressed_content_with_limit(MAX_CONTENT_BYTES)
            .ok()?;
        self.form_invocations += 1;
        let matrix = dict_nums(self.doc, group_dict, "Matrix")
            .filter(|m| m.len() == 6)
            .map(|m| [m[0], m[1], m[2], m[3], m[4], m[5]])
            .unwrap_or(IDENTITY);
        let group_resources =
            get(self.doc, group_dict, "Resources").and_then(|o| dict_of(self.doc, o));
        let owned_fonts;
        let group_fonts = if group_resources.is_some() {
            owned_fonts = page_fonts(self.doc, group_resources, &mut self.font_cache);
            &owned_fonts
        } else {
            fonts
        };
        let saved_state = self.vectors.state.clone();
        let saved_stack = std::mem::take(&mut self.vectors.stack);
        let saved_painted = std::mem::take(&mut self.vectors.painted);
        let saved_path = (
            std::mem::take(&mut self.vectors.d),
            self.vectors.bbox.take(),
            self.vectors.current.take(),
            self.vectors.subpath_start.take(),
            self.vectors.segments,
            self.vectors.single_rect,
            self.vectors.drawable,
        );
        self.vectors.state = GraphicsState {
            ctm: matrix_compose(&saved_state.ctm, &matrix),
            ..GraphicsState::default()
        };
        self.vectors.clear();
        let saved_positions = self.positions.enter(&matrix, true);
        let saved_column = self.column.enter();
        self.run(
            &content,
            group_resources.or(resources),
            group_fonts,
            depth + 1,
        );
        self.positions.leave(saved_positions);
        self.column.leave(saved_column);
        let mask_paths = std::mem::replace(&mut self.vectors.painted, saved_painted);
        self.vectors.state = saved_state;
        self.vectors.stack = saved_stack;
        self.vectors.d = saved_path.0;
        self.vectors.bbox = saved_path.1;
        self.vectors.current = saved_path.2;
        self.vectors.subpath_start = saved_path.3;
        self.vectors.segments = saved_path.4;
        self.vectors.single_rect = saved_path.5;
        self.vectors.drawable = saved_path.6;
        if mask_paths.is_empty() {
            return None;
        }
        let (x0, y0, x1, y1) = self.vectors.page_box;
        let inner: String = mask_paths.iter().map(path_svg).collect();
        let mask_type = if subtype == "Alpha" {
            " style=\"mask-type:alpha\""
        } else {
            ""
        };
        let id = self.vectors.add_def(|id| {
            Some(format!(
                "<mask id=\"{id}\" maskUnits=\"userSpaceOnUse\" x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\"{mask_type}>{inner}</mask>",
                fmt_num(x0),
                fmt_num(-y1),
                fmt_num(x1 - x0),
                fmt_num(y1 - y0)
            ))
        })?;
        Some(Some(id))
    }

    /// Paint a mesh shading (ShadingType 4-7) as filled
    /// triangles/polygons with per-vertex colours averaged.
    /// Coons/tensor patches are subdivided over their bicubic
    /// surface (edge-reuse flags included) with bilinear
    /// corner colours. Vertex/triangle counts are capped.
    fn paint_mesh_shading(&mut self, obj: &Object, dict: &Dictionary) {
        const MAX_MESH_VERTICES: usize = 100_000;
        const MAX_MESH_TRIANGLES: usize = 50_000;
        let kind = dict_num(self.doc, dict, "ShadingType").unwrap_or(0.0) as i64;
        if !(4..=7).contains(&kind) {
            return;
        }
        let stream = match deref(self.doc, obj) {
            Some(Object::Stream(s)) => s,
            _ => return,
        };
        let Ok(data) = stream.decompressed_content_with_limit(MAX_CONTENT_BYTES) else {
            return;
        };
        let bits_coord = dict_num(self.doc, dict, "BitsPerCoordinate").unwrap_or(0.0) as u32;
        let bits_comp = dict_num(self.doc, dict, "BitsPerComponent").unwrap_or(0.0) as u32;
        let bits_flag = dict_num(self.doc, dict, "BitsPerFlag").unwrap_or(0.0) as u32;
        if !(1..=32).contains(&bits_coord) || !(1..=16).contains(&bits_comp) {
            return;
        }
        if kind != 5 && !(1..=8).contains(&bits_flag) {
            return;
        }
        let space = colour_space_name(self.doc, get(self.doc, dict, "ColorSpace"));
        let has_function = get(self.doc, dict, "Function").is_some();
        let components = if has_function {
            1
        } else {
            match space.as_str() {
                "DeviceGray" | "CalGray" => 1,
                "DeviceCMYK" => 4,
                _ => 3,
            }
        };
        let decode = dict_nums(self.doc, dict, "Decode").unwrap_or_default();
        let decode_pair = |index: usize| -> (f64, f64) {
            (
                decode.get(index * 2).copied().unwrap_or(0.0),
                decode.get(index * 2 + 1).copied().unwrap_or(1.0),
            )
        };
        let mut reader = BitReader {
            data: &data,
            pos: 0,
        };
        let read_vertex = |reader: &mut BitReader| -> Option<(f64, f64, [u8; 3])> {
            let max_coord = ((1u64 << bits_coord) - 1) as f64;
            let raw_x = reader.read(bits_coord)? as f64 / max_coord;
            let raw_y = reader.read(bits_coord)? as f64 / max_coord;
            let (xmin, xmax) = decode_pair(0);
            let (ymin, ymax) = decode_pair(1);
            let x = xmin + raw_x * (xmax - xmin);
            let y = ymin + raw_y * (ymax - ymin);
            if !x.is_finite()
                || !y.is_finite()
                || x.abs() > MAX_COORDINATE
                || y.abs() > MAX_COORDINATE
            {
                return None;
            }
            let max_comp = ((1u64 << bits_comp) - 1) as f64;
            let mut values = Vec::new();
            for c in 0..components {
                let raw = reader.read(bits_comp)? as f64 / max_comp;
                let (cmin, cmax) = decode_pair(2 + c);
                values.push(cmin + raw * (cmax - cmin));
            }
            let colour = if has_function {
                let function = get(self.doc, dict, "Function")?;
                let out = function_eval(self.doc, function, values[0], 0)?;
                colour_from_components(&space, &out)?
            } else {
                colour_from_components(&space, &values)?
            };
            Some((x, y, colour))
        };
        self.vectors.apply_pending_clips();
        let mut triangles = 0usize;
        let emit = |builder: &mut VectorBuilder, pts: &[(f64, f64, [u8; 3])]| {
            if pts.len() < 3 || builder.painted.len() >= MAX_VECTOR_PATHS {
                return;
            }
            let mut d = String::new();
            let mut bbox = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
            for (i, (x, y, _)) in pts.iter().enumerate() {
                let (mx, my) = matrix_apply(&builder.state.ctm, *x, *y);
                if !mx.is_finite()
                    || !my.is_finite()
                    || mx.abs() > MAX_COORDINATE
                    || my.abs() > MAX_COORDINATE
                {
                    return;
                }
                bbox.0 = bbox.0.min(mx);
                bbox.1 = bbox.1.min(my);
                bbox.2 = bbox.2.max(mx);
                bbox.3 = bbox.3.max(my);
                d.push_str(&format!(
                    "{}{} {}",
                    if i == 0 { "M" } else { "L" },
                    fmt_num(mx),
                    fmt_num(-my)
                ));
            }
            d.push('Z');
            let n = pts.len() as u32;
            let avg = [
                (pts.iter().map(|p| p.2[0] as u32).sum::<u32>() / n) as u8,
                (pts.iter().map(|p| p.2[1] as u32).sum::<u32>() / n) as u8,
                (pts.iter().map(|p| p.2[2] as u32).sum::<u32>() / n) as u8,
            ];
            builder.svg_bytes += d.len() + 128;
            builder.painted.push(PaintedPath {
                d,
                fill: Some((Paint::Solid(avg), false)),
                stroke: None,
                fill_alpha: builder.state.fill_alpha,
                stroke_alpha: builder.state.stroke_alpha,
                dash: Vec::new(),
                dash_phase: 0.0,
                line_cap: 0,
                line_join: 0,
                miter_limit: 10.0,
                clips: builder.state.clips.clone(),
                blend_mode: builder.state.blend_mode.clone(),
                soft_mask: builder.state.soft_mask.clone(),
                bbox,
                rect: false,
            });
        };
        match kind {
            4 => {
                let mut prev: Vec<(f64, f64, [u8; 3])> = Vec::new();
                let mut vertices = 0usize;
                while triangles < MAX_MESH_TRIANGLES && vertices < MAX_MESH_VERTICES {
                    let Some(flag) = reader.read(bits_flag) else {
                        break;
                    };
                    let tri: Vec<(f64, f64, [u8; 3])> = match flag {
                        0 => {
                            let mut tri = Vec::new();
                            for _ in 0..3 {
                                match read_vertex(&mut reader) {
                                    Some(v) => tri.push(v),
                                    None => break,
                                }
                                vertices += 1;
                            }
                            tri
                        }
                        1 if prev.len() == 3 => match read_vertex(&mut reader) {
                            Some(v) => {
                                vertices += 1;
                                vec![prev[1], prev[2], v]
                            }
                            None => break,
                        },
                        2 if prev.len() == 3 => match read_vertex(&mut reader) {
                            Some(v) => {
                                vertices += 1;
                                vec![prev[0], prev[2], v]
                            }
                            None => break,
                        },
                        _ => break,
                    };
                    if tri.len() != 3 {
                        break;
                    }
                    emit(&mut self.vectors, &tri);
                    prev = tri;
                    triangles += 1;
                }
            }
            5 => {
                let per_row = dict_num(self.doc, dict, "VerticesPerRow").unwrap_or(0.0) as usize;
                if !(2..=10_000).contains(&per_row) {
                    return;
                }
                let mut rows: Vec<Vec<(f64, f64, [u8; 3])>> = Vec::new();
                let mut vertices = 0usize;
                'rows: while vertices < MAX_MESH_VERTICES {
                    let mut row = Vec::new();
                    for _ in 0..per_row {
                        match read_vertex(&mut reader) {
                            Some(v) => row.push(v),
                            None => break 'rows,
                        }
                        vertices += 1;
                    }
                    rows.push(row);
                }
                for pair in rows.windows(2) {
                    for i in 0..per_row - 1 {
                        if triangles >= MAX_MESH_TRIANGLES {
                            return;
                        }
                        emit(&mut self.vectors, &[pair[0][i], pair[0][i + 1], pair[1][i]]);
                        emit(
                            &mut self.vectors,
                            &[pair[0][i + 1], pair[1][i + 1], pair[1][i]],
                        );
                        triangles += 2;
                    }
                }
            }
            _ => {
                // Coons (6): 12 boundary points. Tensor (7):
                // the same 12 plus 4 interior points. Stream
                // order is x00 x01 x02 x03 x13 x23 x33 x32 x31
                // x30 x20 x10 (x11 x12 x22 x21), then corner
                // colours c00 c03 c33 c30. Edge flags 1-3 reuse
                // the previous patch's edge starting at corner
                // `flag`: the first four points and first two
                // colours are implicit, the rest follow.
                let points_per_patch = if kind == 6 { 12 } else { 16 };
                type PrevPatch = (Vec<(f64, f64)>, Vec<[u8; 3]>);
                let mut prev: Option<PrevPatch> = None;
                let mut patches = 0usize;
                let mut emitted = 0usize;
                while patches < MAX_MESH_TRIANGLES && emitted < MAX_MESH_TRIANGLES {
                    let Some(flag) = reader.read(bits_flag) else {
                        break;
                    };
                    let flag = (flag & 3) as usize;
                    let (mut pts, mut colours, read_points, read_colours) = if flag == 0 {
                        (Vec::new(), Vec::new(), points_per_patch, 4)
                    } else {
                        let Some((prev_pts, prev_colours)) = &prev else {
                            break;
                        };
                        let shared_pts: Vec<(f64, f64)> =
                            (0..4).map(|i| prev_pts[(flag * 3 + i) % 12]).collect();
                        let shared_colours =
                            vec![prev_colours[flag % 4], prev_colours[(flag + 1) % 4]];
                        (shared_pts, shared_colours, points_per_patch - 4, 2)
                    };
                    for _ in 0..read_points {
                        let max_coord = ((1u64 << bits_coord) - 1) as f64;
                        let Some(raw_x) = reader.read(bits_coord) else {
                            break;
                        };
                        let Some(raw_y) = reader.read(bits_coord) else {
                            break;
                        };
                        let (xmin, xmax) = decode_pair(0);
                        let (ymin, ymax) = decode_pair(1);
                        let x = xmin + raw_x as f64 / max_coord * (xmax - xmin);
                        let y = ymin + raw_y as f64 / max_coord * (ymax - ymin);
                        if !x.is_finite()
                            || !y.is_finite()
                            || x.abs() > MAX_COORDINATE
                            || y.abs() > MAX_COORDINATE
                        {
                            break;
                        }
                        pts.push((x, y));
                    }
                    if pts.len() != points_per_patch {
                        break;
                    }
                    for _ in 0..read_colours {
                        let max_comp = ((1u64 << bits_comp) - 1) as f64;
                        let mut values = Vec::new();
                        for c in 0..components {
                            let Some(raw) = reader.read(bits_comp) else {
                                break;
                            };
                            let (cmin, cmax) = decode_pair(2 + c);
                            values.push(cmin + raw as f64 / max_comp * (cmax - cmin));
                        }
                        if values.len() != components {
                            break;
                        }
                        let colour = if has_function {
                            match get(self.doc, dict, "Function")
                                .and_then(|f| function_eval(self.doc, f, values[0], 0))
                                .and_then(|out| colour_from_components(&space, &out))
                            {
                                Some(c) => c,
                                None => break,
                            }
                        } else {
                            match colour_from_components(&space, &values) {
                                Some(c) => c,
                                None => break,
                            }
                        };
                        colours.push(colour);
                    }
                    if colours.len() != 4 {
                        break;
                    }
                    // Bicubic surface over the control grid;
                    // Coons interior points follow the spec
                    // equations from the boundary curves.
                    let grid = patch_grid(&pts, kind == 7);
                    const SUBDIV: usize = 8;
                    let colour_at = |u: f64, v: f64| -> [u8; 3] {
                        // Bilinear over c00 c03 c33 c30.
                        let mut out = [0u8; 3];
                        for (i, slot) in out.iter_mut().enumerate() {
                            let value = f64::from(colours[0][i]) * (1.0 - u) * (1.0 - v)
                                + f64::from(colours[1][i]) * (1.0 - u) * v
                                + f64::from(colours[2][i]) * u * v
                                + f64::from(colours[3][i]) * u * (1.0 - v);
                            *slot = value.round().clamp(0.0, 255.0) as u8;
                        }
                        out
                    };
                    for iu in 0..SUBDIV {
                        for iv in 0..SUBDIV {
                            if emitted >= MAX_MESH_TRIANGLES {
                                break;
                            }
                            let (u0, u1) =
                                (iu as f64 / SUBDIV as f64, (iu + 1) as f64 / SUBDIV as f64);
                            let (v0, v1) =
                                (iv as f64 / SUBDIV as f64, (iv + 1) as f64 / SUBDIV as f64);
                            let quad: Vec<(f64, f64, [u8; 3])> =
                                [(u0, v0), (u0, v1), (u1, v1), (u1, v0)]
                                    .iter()
                                    .map(|(u, v)| {
                                        let (x, y) = patch_point(&grid, *u, *v);
                                        (x, y, colour_at(*u, *v))
                                    })
                                    .collect();
                            emit(&mut self.vectors, &quad);
                            emitted += 1;
                        }
                    }
                    prev = Some((pts, colours));
                    patches += 1;
                }
            }
        }
    }

    fn do_xobject(
        &mut self,
        resources: Option<&Dictionary>,
        fonts: &HashMap<String, Rc<FontInfo>>,
        name: &str,
        depth: usize,
    ) {
        let Some(obj) = resources
            .and_then(|r| get(self.doc, r, "XObject"))
            .and_then(|o| dict_of(self.doc, o))
            .and_then(|d| d.get(name.as_bytes()).ok())
            .cloned()
        else {
            return;
        };
        let Some(dict) = dict_of(self.doc, &obj) else {
            return;
        };
        let subtype = get(self.doc, dict, "Subtype")
            .and_then(name_of)
            .unwrap_or_default();
        match subtype.as_str() {
            "Image" => {
                if self.images.len() < 4096 {
                    self.images.push(obj);
                    let placed = !self.positions.is_hidden();
                    self.draws.push(placed.then(|| self.positions.ctm()));
                }
            }
            "Form" => {
                if depth >= MAX_FORM_DEPTH || self.form_invocations >= MAX_FORM_INVOCATIONS {
                    return;
                }
                let Some(stream) = (match deref(self.doc, &obj) {
                    Some(Object::Stream(s)) => Some(s),
                    _ => None,
                }) else {
                    return;
                };
                let Ok(content) = stream.decompressed_content_with_limit(MAX_CONTENT_BYTES) else {
                    return;
                };
                self.form_invocations += 1;
                let matrix = dict_nums(self.doc, dict, "Matrix")
                    .filter(|m| m.len() == 6)
                    .map(|m| [m[0], m[1], m[2], m[3], m[4], m[5]])
                    .unwrap_or(IDENTITY);
                let form_resources =
                    get(self.doc, dict, "Resources").and_then(|o| dict_of(self.doc, o));
                let owned_fonts;
                let form_fonts = if form_resources.is_some() {
                    owned_fonts = page_fonts(self.doc, form_resources, &mut self.font_cache);
                    &owned_fonts
                } else {
                    fonts
                };
                // A form runs as if wrapped in q/Q: graphics
                // state, the operand stack of saved states, and
                // any path under construction are restored.
                let saved_state = self.vectors.state.clone();
                let saved_stack = std::mem::take(&mut self.vectors.stack);
                let saved_path = (
                    std::mem::take(&mut self.vectors.d),
                    self.vectors.bbox.take(),
                    self.vectors.current.take(),
                    self.vectors.subpath_start.take(),
                    self.vectors.segments,
                    self.vectors.single_rect,
                    self.vectors.drawable,
                );
                self.vectors.state.ctm = matrix_compose(&saved_state.ctm, &matrix);
                self.vectors.clear();
                let saved_positions = self.positions.enter(&matrix, false);
                let saved_column = self.column.enter();
                self.run(
                    &content,
                    form_resources.or(resources),
                    form_fonts,
                    depth + 1,
                );
                self.positions.leave(saved_positions);
                self.column.leave(saved_column);
                self.vectors.state = saved_state;
                self.vectors.stack = saved_stack;
                self.vectors.d = saved_path.0;
                self.vectors.bbox = saved_path.1;
                self.vectors.current = saved_path.2;
                self.vectors.subpath_start = saved_path.3;
                self.vectors.segments = saved_path.4;
                self.vectors.single_rect = saved_path.5;
                self.vectors.drawable = saved_path.6;
            }
            _ => {}
        }
    }

    /// Tokenise and interpret a content stream: text-showing
    /// and text-positioning operators, `Do` XObjects (self.images
    /// collected, forms recursed), and vector path painting.
    fn run(
        &mut self,
        content: &[u8],
        resources: Option<&Dictionary>,
        fonts: &HashMap<String, Rc<FontInfo>>,
        depth: usize,
    ) {
        self.total_content_bytes = self.total_content_bytes.saturating_add(content.len());
        if self.total_content_bytes > MAX_CONTENT_BYTES * 2 {
            return;
        }
        let mut font_name: Option<String> = None;
        let mut operands: Vec<Operand> = Vec::new();
        let mut i = 0usize;
        let bytes = content;
        // Look at the token once for every 64 KiB of the content.
        let mut next_look = 0usize;
        while i < bytes.len() {
            if i >= next_look {
                if crate::cancel::is_cancelled() {
                    return;
                }
                next_look = i + 64 * 1024;
            }
            let b = bytes[i];
            match b {
                b'%' => {
                    while i < bytes.len() && bytes[i] != b'\n' {
                        i += 1;
                    }
                }
                b'(' => {
                    let (s, next) = read_literal_string(bytes, i);
                    operands.push(Operand::Str(s));
                    i = next;
                }
                b'<' if bytes.get(i + 1) == Some(&b'<') => {
                    // Inline dict (marked content): skip to >>.
                    let mut depth = 1;
                    i += 2;
                    while i + 1 < bytes.len() && depth > 0 {
                        if &bytes[i..i + 2] == b"<<" {
                            depth += 1;
                            i += 2;
                        } else if &bytes[i..i + 2] == b">>" {
                            depth -= 1;
                            i += 2;
                        } else {
                            i += 1;
                        }
                    }
                    operands.push(Operand::Other);
                }
                b'<' => {
                    let mut hex = String::new();
                    i += 1;
                    while i < bytes.len() && bytes[i] != b'>' {
                        if bytes[i].is_ascii_hexdigit() {
                            hex.push(bytes[i] as char);
                        }
                        i += 1;
                    }
                    i += 1;
                    if hex.len() % 2 == 1 {
                        hex.push('0');
                    }
                    let data: Vec<u8> = (0..hex.len())
                        .step_by(2)
                        .filter_map(|j| u8::from_str_radix(&hex[j..j + 2], 16).ok())
                        .collect();
                    operands.push(Operand::Str(data));
                }
                b'[' => {
                    let (arr, next) = read_array(bytes, i);
                    operands.push(Operand::Array(arr));
                    i = next;
                }
                b'/' => {
                    let start = i + 1;
                    let mut j = start;
                    while j < bytes.len() && !is_delimiter(bytes[j]) {
                        j += 1;
                    }
                    operands.push(Operand::Name(
                        String::from_utf8_lossy(&bytes[start..j]).into_owned(),
                    ));
                    i = j;
                }
                b if b.is_ascii_whitespace() => i += 1,
                _ => {
                    let start = i;
                    let mut j = i;
                    while j < bytes.len() && !is_delimiter(bytes[j]) {
                        j += 1;
                    }
                    if j == start {
                        i += 1;
                        continue;
                    }
                    let word = String::from_utf8_lossy(&bytes[start..j]).into_owned();
                    i = j;
                    if let Ok(num) = word.parse::<f64>() {
                        operands.push(Operand::Num(num));
                        continue;
                    }
                    // Operator.
                    let font = font_name
                        .as_ref()
                        .and_then(|n| fonts.get(n).map(Rc::as_ref));
                    self.positions
                        .operator(self.doc, resources, &word, &operands);
                    // `'`・`"` は、行を切る前に置いた所を失わないよう、後で渡す。
                    if !matches!(word.as_str(), "'" | "\"") {
                        self.column.operator(&word, &operands);
                    }
                    match word.as_str() {
                        "Tf" => {
                            if let Some(Operand::Name(name)) = operands.first() {
                                font_name = Some(name.clone());
                            }
                        }
                        "Tj" | "'" | "\"" => {
                            if word != "Tj" {
                                self.push_line();
                                self.column.operator(&word, &operands);
                            }
                            if let Some(Operand::Str(s)) = operands.last() {
                                self.show(s, font);
                                self.positions.close_run();
                            }
                        }
                        "TJ" => {
                            if let Some(Operand::Array(items)) = operands.last() {
                                for item in items {
                                    match item {
                                        Operand::Str(s) => self.show(s, font),
                                        Operand::Num(adj) => {
                                            self.positions.adjust(*adj);
                                            if *adj < -250.0
                                                && !self.current.ends_with(' ')
                                                && !self.current.is_empty()
                                            {
                                                self.current.push(' ');
                                                self.positions.space();
                                            }
                                        }
                                        _ => {}
                                    }
                                }
                                self.positions.close_run();
                            }
                        }
                        "Td" | "TD" => {
                            // Vertical move starts a new line.
                            if matches!(operands.get(1), Some(Operand::Num(ty)) if ty.abs() > 0.01)
                            {
                                self.push_line();
                            }
                        }
                        "Tm" | "T*" | "ET" => self.push_line(),
                        "Do" => {
                            if let Some(Operand::Name(name)) = operands.first().cloned() {
                                self.do_xobject(resources, fonts, &name, depth);
                            }
                        }
                        "BI" => {
                            // Inline image: skip to EI.
                            while i + 1 < bytes.len() && &bytes[i..i + 2] != b"EI" {
                                i += 1;
                            }
                            i += 2;
                        }
                        // Vector path construction and painting.
                        // Past the caps `tick` stops accepting new
                        // vector work; text extraction continues.
                        "m" | "l" | "c" | "v" | "y" | "h" | "re" | "S" | "s" | "f" | "F" | "f*"
                        | "B" | "B*" | "b" | "b*" | "n" | "rg" | "RG" | "g" | "G" | "k" | "K"
                        | "w" | "cm" | "q" | "Q" | "W" | "W*" | "gs" | "d" | "J" | "j" | "M"
                        | "cs" | "CS" | "sc" | "scn" | "SC" | "SCN" | "sh"
                            if self.vectors.tick() =>
                        {
                            match word.as_str() {
                                "m" => {
                                    if let Some(n) = num_operands(&operands, 2) {
                                        self.vectors.move_to(n[0], n[1]);
                                    }
                                }
                                "l" => {
                                    if let Some(n) = num_operands(&operands, 2) {
                                        self.vectors.line_to(n[0], n[1]);
                                    }
                                }
                                "c" => {
                                    if let Some(n) = num_operands(&operands, 6) {
                                        self.vectors.curve_to([
                                            (n[0], n[1]),
                                            (n[2], n[3]),
                                            (n[4], n[5]),
                                        ]);
                                    }
                                }
                                "v" => {
                                    // First control point is the
                                    // self.current point (in PDF space it
                                    // round-trips through the CTM, so
                                    // pass the stored mapped point back
                                    // via a direct segment build).
                                    if let (Some(n), Some(cur)) =
                                        (num_operands(&operands, 4), self.vectors.current)
                                    {
                                        let start = self.vectors.points;
                                        if let (Some(c2), Some(end)) = (
                                            self.vectors.point(n[0], n[1]),
                                            self.vectors.point(n[2], n[3]),
                                        ) {
                                            self.vectors.d.push_str(&format!(
                                                "C{} {} {} {} {} {}",
                                                fmt_num(cur.0),
                                                fmt_num(-cur.1),
                                                fmt_num(c2.0),
                                                fmt_num(-c2.1),
                                                fmt_num(end.0),
                                                fmt_num(-end.1)
                                            ));
                                            self.vectors.current = Some(end);
                                            self.vectors.segments += 1;
                                            self.vectors.single_rect = false;
                                            self.vectors.drawable = true;
                                        } else {
                                            self.vectors.points = start;
                                        }
                                    }
                                }
                                "y" => {
                                    if let Some(n) = num_operands(&operands, 4) {
                                        self.vectors.curve_to([
                                            (n[0], n[1]),
                                            (n[2], n[3]),
                                            (n[2], n[3]),
                                        ]);
                                    }
                                }
                                "h" => self.vectors.close(),
                                "re" => {
                                    if let Some(n) = num_operands(&operands, 4) {
                                        self.vectors.rect(n[0], n[1], n[2], n[3]);
                                    }
                                }
                                "S" => self.vectors.paint(None, true),
                                "s" => {
                                    self.vectors.close();
                                    self.vectors.paint(None, true);
                                }
                                "f" | "F" => self.vectors.paint(Some(false), false),
                                "f*" => self.vectors.paint(Some(true), false),
                                "B" => self.vectors.paint(Some(false), true),
                                "B*" => self.vectors.paint(Some(true), true),
                                "b" => {
                                    self.vectors.close();
                                    self.vectors.paint(Some(false), true);
                                }
                                "b*" => {
                                    self.vectors.close();
                                    self.vectors.paint(Some(true), true);
                                }
                                "n" => self.vectors.paint(None, false),
                                "rg" | "RG" => {
                                    if let Some(n) = num_operands(&operands, 3) {
                                        if let (Some(r), Some(g), Some(b)) = (
                                            colour_component(n[0]),
                                            colour_component(n[1]),
                                            colour_component(n[2]),
                                        ) {
                                            if word == "rg" {
                                                self.vectors.state.fill = Paint::Solid([r, g, b]);
                                            } else {
                                                self.vectors.state.stroke = Paint::Solid([r, g, b]);
                                            }
                                        }
                                    }
                                }
                                "g" | "G" => {
                                    if let Some(n) = num_operands(&operands, 1) {
                                        if let Some(v) = colour_component(n[0]) {
                                            if word == "g" {
                                                self.vectors.state.fill = Paint::Solid([v, v, v]);
                                            } else {
                                                self.vectors.state.stroke = Paint::Solid([v, v, v]);
                                            }
                                        }
                                    }
                                }
                                "k" | "K" => {
                                    if let Some(n) = num_operands(&operands, 4) {
                                        let cmyk: Vec<Option<u8>> =
                                            n.iter().map(|v| colour_component(*v)).collect();
                                        if let [Some(c), Some(m), Some(y), Some(k)] = cmyk[..] {
                                            let rgb = [
                                                ((255 - c as u32) * (255 - k as u32) / 255) as u8,
                                                ((255 - m as u32) * (255 - k as u32) / 255) as u8,
                                                ((255 - y as u32) * (255 - k as u32) / 255) as u8,
                                            ];
                                            if word == "k" {
                                                self.vectors.state.fill = Paint::Solid(rgb);
                                            } else {
                                                self.vectors.state.stroke = Paint::Solid(rgb);
                                            }
                                        }
                                    }
                                }
                                "w" => {
                                    if let Some(n) = num_operands(&operands, 1) {
                                        // 0 is a hairline in PDF;
                                        // render it as a thin line.
                                        self.vectors.state.line_width =
                                            if n[0] <= 0.0 { 0.5 } else { n[0].min(1000.0) };
                                    }
                                }
                                "cm" => {
                                    if let Some(n) = num_operands(&operands, 6) {
                                        let m = [n[0], n[1], n[2], n[3], n[4], n[5]];
                                        self.vectors.state.ctm =
                                            matrix_compose(&self.vectors.state.ctm, &m);
                                    }
                                }
                                "q" => {
                                    if self.vectors.stack.len() < MAX_GRAPHICS_STACK {
                                        self.vectors.stack.push(self.vectors.state.clone());
                                    }
                                }
                                "Q" => {
                                    if let Some(state) = self.vectors.stack.pop() {
                                        self.vectors.state = state;
                                    }
                                }
                                "W" => self.vectors.clip_current(false),
                                "W*" => self.vectors.clip_current(true),
                                "gs" => {
                                    if let Some(Operand::Name(name)) = operands.first() {
                                        if let Some(dict) =
                                            self.resource_dict(resources, "ExtGState", name)
                                        {
                                            let dict = dict.clone();
                                            apply_ext_gstate(
                                                self.doc,
                                                &dict,
                                                &mut self.vectors.state,
                                            );
                                            if let Some(mask) =
                                                self.soft_mask_def(resources, fonts, &dict, depth)
                                            {
                                                self.vectors.state.soft_mask = mask;
                                            }
                                        }
                                    }
                                }
                                "d" => {
                                    if let (
                                        Some(Operand::Array(items)),
                                        Some(Operand::Num(phase)),
                                    ) = (operands.first(), operands.get(1))
                                    {
                                        let dash: Option<Vec<f64>> = items
                                            .iter()
                                            .map(|o| match o {
                                                Operand::Num(v) if v.is_finite() && *v >= 0.0 => {
                                                    Some(*v)
                                                }
                                                _ => None,
                                            })
                                            .collect();
                                        if let Some(dash) = dash.filter(|d| d.len() <= 64) {
                                            self.vectors.state.dash = dash;
                                            self.vectors.state.dash_phase = *phase;
                                        }
                                    }
                                }
                                "J" => {
                                    if let Some(n) = num_operands(&operands, 1) {
                                        self.vectors.state.line_cap =
                                            (n[0] as i64).clamp(0, 2) as u8;
                                    }
                                }
                                "j" => {
                                    if let Some(n) = num_operands(&operands, 1) {
                                        self.vectors.state.line_join =
                                            (n[0] as i64).clamp(0, 2) as u8;
                                    }
                                }
                                "M" => {
                                    if let Some(n) = num_operands(&operands, 1) {
                                        self.vectors.state.miter_limit = n[0].clamp(1.0, 1000.0);
                                    }
                                }
                                "cs" | "CS" => {
                                    let space = match operands.first() {
                                        Some(Operand::Name(name)) => Some(name.clone()),
                                        Some(Operand::Array(items)) => {
                                            items.iter().find_map(|o| match o {
                                                Operand::Name(name) => Some(name.clone()),
                                                _ => None,
                                            })
                                        }
                                        _ => None,
                                    };
                                    if let Some(space) = space {
                                        if word == "cs" {
                                            self.vectors.state.fill_space = space;
                                        } else {
                                            self.vectors.state.stroke_space = space;
                                        }
                                    }
                                }
                                "sc" | "scn" | "SC" | "SCN" => {
                                    let is_fill = word == "sc" || word == "scn";
                                    let pattern_name = operands.iter().find_map(|o| match o {
                                        Operand::Name(name) => Some(name.clone()),
                                        _ => None,
                                    });
                                    if let Some(name) = pattern_name {
                                        if let Some(paint) =
                                            self.pattern_paint(resources, &name, depth)
                                        {
                                            if is_fill {
                                                self.vectors.state.fill = paint;
                                            } else {
                                                self.vectors.state.stroke = paint;
                                            }
                                        }
                                    } else {
                                        let values: Option<Vec<f64>> = operands
                                            .iter()
                                            .map(|o| match o {
                                                Operand::Num(v) if v.is_finite() => Some(*v),
                                                _ => None,
                                            })
                                            .collect();
                                        if let Some(values) = values {
                                            let space = if is_fill {
                                                self.vectors.state.fill_space.clone()
                                            } else {
                                                self.vectors.state.stroke_space.clone()
                                            };
                                            if let Some(rgb) =
                                                colour_from_components(&space, &values)
                                            {
                                                if is_fill {
                                                    self.vectors.state.fill = Paint::Solid(rgb);
                                                } else {
                                                    self.vectors.state.stroke = Paint::Solid(rgb);
                                                }
                                            }
                                        }
                                    }
                                }
                                "sh" => {
                                    if let Some(Operand::Name(name)) = operands.first().cloned() {
                                        let obj = resources
                                            .and_then(|r| get(self.doc, r, "Shading"))
                                            .and_then(|o| dict_of(self.doc, o))
                                            .and_then(|d| d.get(name.as_bytes()).ok())
                                            .cloned();
                                        if let Some(obj) = obj {
                                            if let Some(dict) = dict_of(self.doc, &obj).cloned() {
                                                let kind = dict_num(self.doc, &dict, "ShadingType")
                                                    .unwrap_or(0.0)
                                                    as i64;
                                                if (4..=7).contains(&kind) {
                                                    self.paint_mesh_shading(&obj, &dict);
                                                } else {
                                                    let ctm = self.vectors.state.ctm;
                                                    if let Some(paint) = shading_paint(
                                                        self.doc,
                                                        &dict,
                                                        &ctm,
                                                        &mut self.vectors,
                                                    ) {
                                                        self.vectors.paint_shading(paint);
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                        _ => {}
                    }
                    operands.clear();
                }
            }
            if operands.len() > 4096 {
                operands.clear();
            }
        }
        self.push_line();
    }
}

/// What one page's content stream holds.
struct PageContent {
    lines: Vec<String>,
    /// `lines` の字の数の合計。
    text_chars: usize,
    /// Image XObjects in the order they are drawn.
    images: Vec<Object>,
    painted: Vec<PaintedPath>,
    defs: Vec<String>,
    /// 字の場所。行は `lines` と 1 対 1 に並ぶ。
    text: PageText,
    /// `images` と同じ並びの、置いた時の変形。
    draws: Vec<Option<Matrix>>,
}

/// 内容の流れが画像を置けるページか。置けないページは字の場所を追わない。
/// 画像は、資源の画像かフォームを `Do` で描いて置く。
fn may_place_picture(doc: &Document, resources: Option<&Dictionary>) -> bool {
    resources
        .and_then(|r| get(doc, r, "XObject"))
        .and_then(|o| dict_of(doc, o))
        .is_some_and(|objects| {
            objects.iter().any(|(_, obj)| {
                dict_of(doc, obj)
                    .and_then(|d| get(doc, d, "Subtype"))
                    .and_then(name_of)
                    .is_some_and(|subtype| subtype == "Image" || subtype == "Form")
            })
        })
}

/// Interpret one page content stream.
fn extract_page_text(
    doc: &Document,
    content: &[u8],
    resources: Option<&Dictionary>,
    page_box: (f64, f64, f64, f64),
    widths: Option<&mut MetricsCache>,
    font_cache: &mut FontCache,
) -> PageContent {
    let fonts = page_fonts(doc, resources, font_cache);
    let mut interpreter = PageInterpreter::new(doc, page_box);
    interpreter.font_cache = std::mem::take(font_cache);
    let mut widths = widths;
    if let Some(widths) = widths.as_deref_mut() {
        interpreter.positions = Positions::new(std::mem::take(widths));
    }
    interpreter.run(content, resources, &fonts, 0);
    *font_cache = std::mem::take(&mut interpreter.font_cache);
    let (mut text, cache) = interpreter.positions.finish();
    let groups = column::columns(&interpreter.marks);
    text.join(interpreter.lines.len(), &groups);
    column::join_lines(&mut interpreter.lines, &groups);
    if let Some(widths) = widths {
        *widths = cache.unwrap_or_default();
    }
    PageContent {
        lines: interpreter.lines,
        text_chars: interpreter.text_chars,
        images: interpreter.images,
        painted: interpreter.vectors.painted,
        defs: interpreter.vectors.defs,
        text,
        draws: interpreter.draws,
    }
}

fn is_delimiter(b: u8) -> bool {
    b.is_ascii_whitespace() || matches!(b, b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'/' | b'%')
}

fn read_literal_string(bytes: &[u8], start: usize) -> (Vec<u8>, usize) {
    let mut out = Vec::new();
    let mut depth = 1usize;
    let mut i = start + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => {
                i += 1;
                match bytes.get(i) {
                    Some(b'n') => out.push(b'\n'),
                    Some(b'r') => out.push(b'\r'),
                    Some(b't') => out.push(b'\t'),
                    Some(b'(') => out.push(b'('),
                    Some(b')') => out.push(b')'),
                    Some(b'\\') => out.push(b'\\'),
                    Some(&d) if (b'0'..=b'7').contains(&d) => {
                        let mut value = (d - b'0') as u32;
                        for _ in 0..2 {
                            match bytes.get(i + 1) {
                                Some(&d2) if (b'0'..=b'7').contains(&d2) => {
                                    value = value * 8 + (d2 - b'0') as u32;
                                    i += 1;
                                }
                                _ => break,
                            }
                        }
                        out.push(value as u8);
                    }
                    Some(b'\n') => {}
                    Some(b'\r') => {
                        if bytes.get(i + 1) == Some(&b'\n') {
                            i += 1;
                        }
                    }
                    Some(&other) => out.push(other),
                    None => break,
                }
                i += 1;
            }
            b'(' => {
                depth += 1;
                out.push(b'(');
                i += 1;
            }
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return (out, i + 1);
                }
                out.push(b')');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
        if out.len() > MAX_CONTENT_BYTES {
            break;
        }
    }
    (out, i)
}

fn read_array(bytes: &[u8], start: usize) -> (Vec<Operand>, usize) {
    read_array_depth(bytes, start, 0)
}

fn read_array_depth(bytes: &[u8], start: usize, depth: usize) -> (Vec<Operand>, usize) {
    let mut items = Vec::new();
    let mut i = start + 1;
    while i < bytes.len() && bytes[i] != b']' {
        match bytes[i] {
            b'(' => {
                let (s, next) = read_literal_string(bytes, i);
                items.push(Operand::Str(s));
                i = next;
            }
            b'<' if bytes.get(i + 1) != Some(&b'<') => {
                let mut hex = String::new();
                i += 1;
                while i < bytes.len() && bytes[i] != b'>' {
                    if bytes[i].is_ascii_hexdigit() {
                        hex.push(bytes[i] as char);
                    }
                    i += 1;
                }
                i += 1;
                if hex.len() % 2 == 1 {
                    hex.push('0');
                }
                let data: Vec<u8> = (0..hex.len())
                    .step_by(2)
                    .filter_map(|j| u8::from_str_radix(&hex[j..j + 2], 16).ok())
                    .collect();
                items.push(Operand::Str(data));
            }
            b'[' if depth < 16 => {
                let (arr, next) = read_array_depth(bytes, i, depth + 1);
                items.push(Operand::Array(arr));
                i = next;
            }
            b'/' => {
                let start = i + 1;
                let mut j = start;
                while j < bytes.len() && !is_delimiter(bytes[j]) {
                    j += 1;
                }
                items.push(Operand::Name(
                    String::from_utf8_lossy(&bytes[start..j]).into_owned(),
                ));
                i = j;
            }
            b if b.is_ascii_whitespace() => i += 1,
            _ => {
                let s = i;
                while i < bytes.len() && !is_delimiter(bytes[i]) {
                    i += 1;
                }
                if i == s {
                    i += 1;
                    continue;
                }
                let word = String::from_utf8_lossy(&bytes[s..i]).into_owned();
                if let Ok(num) = word.parse::<f64>() {
                    items.push(Operand::Num(num));
                } else {
                    items.push(Operand::Other);
                }
            }
        }
        if items.len() > 100_000 {
            break;
        }
    }
    (items, (i + 1).min(bytes.len()))
}

/// Resources for a page, following Parent inheritance.
fn page_resources(doc: &Document, page_id: ObjectId) -> Option<&Dictionary> {
    let mut current = doc.get_object(page_id).ok()?;
    for _ in 0..32 {
        let dict = dict_of(doc, current)?;
        if let Some(res) = get(doc, dict, "Resources").and_then(|o| dict_of(doc, o)) {
            return Some(res);
        }
        current = dict.get(b"Parent").ok()?;
        current = deref(doc, current)?;
    }
    None
}

/// The warning for an image that [`extract_image`] does not take out, or
/// `None` when `obj` is not a picture: no image at all, or a stencil mask,
/// which only says where to paint.
fn undrawn_picture(doc: &Document, obj: &Object) -> Option<BookWarningKind> {
    let Object::Stream(stream) = deref(doc, obj)? else {
        return None;
    };
    let dict = &stream.dict;
    if get(doc, dict, "Subtype").and_then(name_of).as_deref() != Some("Image")
        || matches!(get(doc, dict, "ImageMask"), Some(Object::Boolean(true)))
    {
        return None;
    }
    let side = |name| get(doc, dict, name).and_then(int_of).unwrap_or(0).max(0) as u64;
    Some(
        if side("Width").saturating_mul(side("Height")) > MAX_IMAGE_PIXELS {
            BookWarningKind::LimitReached(crate::Limit::EntryBytes)
        } else {
            BookWarningKind::ResourceUnsupported
        },
    )
}

/// Extract one image XObject as (bytes, media type, w, h).
/// DCTDecode passes JPEG through (its Exif orientation reset); FlateDecode raw rasters are
/// re-encoded as PNG. Other filters are skipped.
fn extract_image(doc: &Document, obj: &Object) -> Option<(Arc<[u8]>, String, u32, u32)> {
    let stream = match deref(doc, obj)? {
        Object::Stream(s) => s,
        _ => return None,
    };
    let dict = &stream.dict;
    if get(doc, dict, "Subtype").and_then(name_of).as_deref() != Some("Image") {
        return None;
    }
    let width = get(doc, dict, "Width").and_then(int_of)? as u32;
    let height = get(doc, dict, "Height").and_then(int_of)? as u32;
    if width == 0 || height == 0 || (width as u64) * (height as u64) > MAX_IMAGE_PIXELS {
        return None;
    }
    let filter = match get(doc, dict, "Filter") {
        Some(Object::Name(n)) => String::from_utf8_lossy(n).into_owned(),
        Some(Object::Array(items)) => items.first().and_then(name_of).unwrap_or_default(),
        _ => String::new(),
    };
    match filter.as_str() {
        "DCTDecode" => {
            let mut jpeg: Arc<[u8]> = Arc::from(&stream.content[..]);
            if let Some(bytes) = Arc::get_mut(&mut jpeg) {
                upright::upright(bytes);
            }
            Some((jpeg, "image/jpeg".to_string(), width, height))
        }
        "FlateDecode" | "" => {
            let raw = if filter.is_empty() {
                stream.content.clone()
            } else {
                stream
                    .decompressed_content_with_limit(MAX_CONTENT_BYTES * 4)
                    .ok()?
            };
            let bpc = get(doc, dict, "BitsPerComponent")
                .and_then(int_of)
                .unwrap_or(8);
            if bpc != 8 {
                return None;
            }
            let space = get(doc, dict, "ColorSpace")
                .and_then(name_of)
                .unwrap_or_default();
            let channels = match space.as_str() {
                "DeviceRGB" | "CalRGB" => 3,
                "DeviceCMYK" => 4,
                "DeviceGray" | "CalGray" => 1,
                _ => return None,
            };
            let expected = (width as usize) * (height as usize) * channels;
            if raw.len() < expected {
                return None;
            }
            let mut rgba = Vec::with_capacity((width as usize) * (height as usize) * 4);
            for px in raw[..expected].chunks_exact(channels) {
                match channels {
                    1 => rgba.extend_from_slice(&[px[0], px[0], px[0], 255]),
                    3 => rgba.extend_from_slice(&[px[0], px[1], px[2], 255]),
                    _ => {
                        let (c, m, y, k) = (px[0] as u32, px[1] as u32, px[2] as u32, px[3] as u32);
                        rgba.extend_from_slice(&[
                            ((255 - c) * (255 - k) / 255) as u8,
                            ((255 - m) * (255 - k) / 255) as u8,
                            ((255 - y) * (255 - k) / 255) as u8,
                            255,
                        ]);
                    }
                }
            }
            let img = image::RgbaImage::from_raw(width, height, rgba)?;
            let mut png = Vec::new();
            image::DynamicImage::ImageRgba8(img)
                .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
                .ok()?;
            Some((png.into(), "image/png".to_string(), width, height))
        }
        _ => None,
    }
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// 目次（アウトライン）で訪れる項目の総数の上限。題の有無によらず数える。
const MAX_OUTLINE_ITEMS: usize = 10_000;

/// 目次を読むのに要る、オブジェクトの引き方。開く道は読み込んだ文書から、
/// 一部読みはファイルの中の要る所から引く。
pub(crate) trait Objects {
    /// `value` そのもの。参照なら、その先。引けなければ `None`。写さずに返す。
    fn follow<'v>(&mut self, value: &'v Object) -> Option<Held<'v>>
    where
        Self: 'v;

    /// 引けない物があって、読み続けても答えに使わないか。
    fn stopped(&self) -> bool {
        false
    }
}

/// [`Objects::follow`] が返す物。
pub(crate) enum Held<'a> {
    Borrowed(&'a Object),
    Shared(Rc<Object>),
}

impl Deref for Held<'_> {
    type Target = Object;

    fn deref(&self) -> &Object {
        match self {
            Held::Borrowed(object) => object,
            Held::Shared(object) => object,
        }
    }
}

impl Objects for &Document {
    fn follow<'v>(&mut self, value: &'v Object) -> Option<Held<'v>>
    where
        Self: 'v,
    {
        deref(self, value).map(Held::Borrowed)
    }
}

/// `dictionary` の `key` の値。
fn entry<'v, O: Objects + 'v>(
    doc: &mut O,
    dictionary: &'v Dictionary,
    key: &str,
) -> Option<Held<'v>> {
    doc.follow(dictionary.get(key.as_bytes()).ok()?)
}

/// `object` が辞書かストリームなら、その辞書。
fn as_dictionary(object: &Object) -> Option<&Dictionary> {
    match object {
        Object::Dictionary(dictionary) => Some(dictionary),
        Object::Stream(stream) => Some(&stream.dict),
        _ => None,
    }
}

/// 目次の題で読むバイトの上限。同じ字の列を多くの項目が指せるので、短く切る。
const MAX_TITLE_BYTES: usize = 4096;
/// 1 つの目次の題の、元の長さの和の上限。超えた後の項目は読まない。
const MAX_TITLES_BYTES: usize = 4 * 1024 * 1024;

/// 名前の行き先の木で読む深さの上限。
const MAX_NAME_TREE_DEPTH: usize = 32;
/// 名前の行き先の木で読む節の数の上限。
const MAX_NAME_TREE_NODES: usize = 10_000;
/// 持つ名前の行き先の数の上限。
const MAX_DESTINATION_NAMES: usize = 100_000;
/// 行き先の名前の長さ（バイト）の上限。これより長い名前は解かない。
const MAX_NAME_BYTES: usize = 1024;

/// 行き先の値が指すページ。値は、初めの要素がページの配列か、`D` にその配列を持つ辞書。
fn page_of(destination: &Object) -> Option<ObjectId> {
    let array = match destination {
        Object::Dictionary(dictionary) => dictionary.get(b"D").ok()?,
        other => other,
    };
    array.as_array().ok()?.first()?.as_reference().ok()
}

/// 目次の項目の行き先。大きい値を項目ごとに持たないよう、要る物だけにする。
enum Target {
    Page(ObjectId),
    /// カタログの `/Dests` の辞書で引く名前。
    Name(Vec<u8>),
    /// `/Names` の `/Dests` の木で引く文字列。
    Text(Vec<u8>),
}

impl Target {
    fn of(destination: &Object) -> Option<Self> {
        match destination {
            Object::Name(name) => (name.len() <= MAX_NAME_BYTES).then(|| Self::Name(name.clone())),
            Object::String(name, _) => {
                (name.len() <= MAX_NAME_BYTES).then(|| Self::Text(name.clone()))
            }
            other => page_of(other).map(Self::Page),
        }
    }
}

/// 名前の木の葉が持つ行き先。
enum Named {
    Page(ObjectId),
    /// 行き先の値が別の物にある。名前を引かれたときに読む。
    Indirect(ObjectId),
}

/// カタログの `/Names` にある行き先の木から、`wanted` の名前の行き先だけを集める。
/// 持つ量は、目次が使う名前の数で決まり、木の大きさによらない。
fn name_tree<'c, O: Objects + 'c>(
    doc: &mut O,
    catalog: &'c Dictionary,
    wanted: &HashSet<&[u8]>,
) -> crate::book::Result<HashMap<Vec<u8>, Named>> {
    struct Tree<'w> {
        wanted: &'w HashSet<&'w [u8]>,
        names: HashMap<Vec<u8>, Named>,
        /// 訪れた節。2 度目は入らない。
        seen: HashSet<ObjectId>,
        nodes: usize,
        /// 見た名前の組の数。
        pairs: usize,
    }
    impl Tree<'_> {
        /// これ以上読んでも表が変わらないか、上限に達した。
        fn done(&self) -> bool {
            self.names.len() == self.wanted.len()
                || self.nodes >= MAX_NAME_TREE_NODES
                || self.pairs >= MAX_DESTINATION_NAMES
        }
    }
    fn walk<O: Objects>(
        doc: &mut O,
        node: &Object,
        depth: usize,
        tree: &mut Tree<'_>,
    ) -> crate::book::Result<()> {
        crate::cancel::check()?;
        if doc.stopped() {
            return Ok(());
        }
        tree.nodes += 1;
        if depth > MAX_NAME_TREE_DEPTH {
            return Ok(());
        }
        if let Object::Reference(id) = node {
            if !tree.seen.insert(*id) {
                return Ok(());
            }
        }
        let Some(held) = doc.follow(node) else {
            return Ok(());
        };
        let Some(node) = as_dictionary(&held) else {
            return Ok(());
        };
        if let Some(names) = entry(doc, node, "Names") {
            for pair in names
                .as_array()
                .map_or(&[][..], Vec::as_slice)
                .as_chunks::<2>()
                .0
                .iter()
            {
                if tree.names.len() == tree.wanted.len() || tree.pairs >= MAX_DESTINATION_NAMES {
                    break;
                }
                tree.pairs += 1;
                let Ok(name) = pair[0].as_str() else {
                    continue;
                };
                if !tree.wanted.contains(name) || tree.names.contains_key(name) {
                    continue;
                }
                let target = match &pair[1] {
                    Object::Reference(id) => Named::Indirect(*id),
                    value => match page_of(value) {
                        Some(page) => Named::Page(page),
                        None => continue,
                    },
                };
                tree.names.insert(name.to_vec(), target);
            }
        }
        // 子を指す値だけを写し、節を放してから降りる。深い木でも節は重ならない。
        let kids = entry(doc, node, "Kids")
            .and_then(|kids| kids.as_array().ok().cloned())
            .unwrap_or_default();
        drop(held);
        for kid in &kids {
            if tree.done() {
                break;
            }
            walk(doc, kid, depth + 1, tree)?;
        }
        Ok(())
    }
    let mut tree = Tree {
        wanted,
        names: HashMap::new(),
        seen: HashSet::new(),
        nodes: 0,
        pairs: 0,
    };
    if let Some(names) = entry(doc, catalog, "Names") {
        if let Some(root) = as_dictionary(&names).and_then(|d| d.get(b"Dests").ok()) {
            walk(doc, root, 0, &mut tree)?;
        }
    }
    Ok(tree.names)
}

/// 目次の題。長い列は字の境で切る。
fn outline_title(bytes: &[u8]) -> String {
    let mut end = bytes.len().min(MAX_TITLE_BYTES);
    // UTF-16 は、対の字の前半で終わらせない。
    if end < bytes.len() && bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        // UTF-8 は、字の途中で切らない。
        while end > 3 && bytes[end] & 0xC0 == 0x80 {
            end -= 1;
        }
    } else if end < bytes.len() && bytes.starts_with(&[0xFE, 0xFF]) {
        end -= end % 2;
        if matches!(bytes.get(end - 2), Some(0xD8..=0xDB)) {
            end -= 2;
        }
    }
    pdf_string(&bytes[..end])
}

/// ページの番号から作る、章の名前。
pub(crate) fn page_href(index: usize) -> String {
    format!("page{:04}.xhtml", index + 1)
}

/// Outline (bookmarks) as TOC entries pointing at pages, and whether entries
/// past the cap on their number or on the length of the titles were left out.
///
/// 目次を先に歩いて行き先を集め、名前の行き先は使う物だけを後で引く。取り消しは
/// エラーにする。
pub(crate) fn outline_toc<'c, O: Objects + 'c>(
    doc: &mut O,
    catalog: &'c Dictionary,
    page_index: &HashMap<ObjectId, usize>,
) -> crate::book::Result<(Vec<TocEntry>, bool)> {
    let first = entry(doc, catalog, "Outlines")
        .and_then(|o| as_dictionary(&o)?.get(b"First").ok().cloned());
    /// 題のある項目。行き先は、`Dest` の物と、この本の中へ飛ぶ動作の物。
    struct Item {
        label: String,
        level: usize,
        targets: [Option<Target>; 2],
    }
    /// 目次をたどる間の状態。題の無い項目や、`First`・`Next` が自分や祖先を指す
    /// 循環でも、訪れた項目の数と間接参照の重複で必ず止める。
    struct Walk {
        /// 訪れた項目（間接参照）の番号。2 度目は入らない。
        seen: HashSet<ObjectId>,
        /// 題の有無によらない、訪れた項目の総数。
        visits: usize,
        /// 読んだ題の元の長さの和。
        titles: usize,
        /// 項目の数か題の長さの和の上限で、残りの項目を読まなかった。
        cut: bool,
        items: Vec<Item>,
    }
    // 深い目次でもスタックを使い切らないように、呼び出しを重ねずにたどる。積むのは
    // まだ読んでいない項目で、下の項目を次の項目より先に読む。
    fn walk<O: Objects>(
        doc: &mut O,
        first: Option<Object>,
        state: &mut Walk,
    ) -> crate::book::Result<()> {
        let mut pending: Vec<(Object, usize)> = first.into_iter().map(|obj| (obj, 0)).collect();
        while let Some((obj, level)) = pending.pop() {
            crate::cancel::check()?;
            if state.titles > MAX_TITLES_BYTES
                || state.items.len() >= MAX_OUTLINE_ITEMS
                || state.visits >= MAX_OUTLINE_ITEMS
            {
                state.cut = true;
                break;
            }
            if doc.stopped() {
                break;
            }
            state.visits += 1;
            if let Object::Reference(id) = &obj {
                if !state.seen.insert(*id) {
                    continue;
                }
            }
            let Some(held) = doc.follow(&obj) else {
                continue;
            };
            let Some(item) = as_dictionary(&held) else {
                continue;
            };
            let label = match entry(doc, item, "Title").as_deref() {
                Some(Object::String(bytes, _)) => {
                    state.titles += bytes.len().min(MAX_TITLE_BYTES);
                    outline_title(bytes)
                }
                _ => String::new(),
            };
            let direct = entry(doc, item, "Dest").and_then(|o| Target::of(&o));
            // `Dest` が名前なら引けないことがあるので、動作も見る。ページなら要らない。
            let action = match direct {
                Some(Target::Page(_)) => None,
                _ => entry(doc, item, "A").and_then(|action| {
                    let action = as_dictionary(&action)?;
                    // ほかの文書へ飛ぶ動作の行き先は、この本の名前ではない。
                    if let Some(kind) = entry(doc, action, "S") {
                        if kind.as_name().ok() != Some(b"GoTo") {
                            return None;
                        }
                    }
                    Target::of(&*entry(doc, action, "D")?)
                }),
            };
            if !label.is_empty() {
                state.items.push(Item {
                    label,
                    level,
                    targets: [direct, action],
                });
            }
            // 下と次を指す値だけを写し、項目を放してから降りる。
            let first = item.get(b"First").ok().cloned();
            let next = item.get(b"Next").ok().cloned();
            drop(held);
            pending.extend(next.map(|obj| (obj, level)));
            pending.extend(first.map(|obj| (obj, level + 1)));
        }
        Ok(())
    }
    let mut state = Walk {
        seen: HashSet::new(),
        visits: 0,
        titles: 0,
        cut: false,
        items: Vec::new(),
    };
    walk(doc, first, &mut state)?;

    let wanted: HashSet<&[u8]> = state
        .items
        .iter()
        .flat_map(|item| item.targets.iter())
        .filter_map(|target| match target {
            Some(Target::Text(name)) => Some(name.as_slice()),
            _ => None,
        })
        .collect();
    let tree = match wanted.is_empty() {
        true => HashMap::new(),
        false => name_tree(doc, catalog, &wanted)?,
    };
    let dests = entry(doc, catalog, "Dests");
    let mut toc = Vec::with_capacity(state.items.len());
    for item in state.items {
        crate::cancel::check()?;
        let dest_page = item
            .targets
            .iter()
            .flatten()
            .find_map(|target| match target {
                Target::Page(page) => Some(*page),
                Target::Name(name) => {
                    let value = as_dictionary(dests.as_deref()?)?.get(name).ok()?;
                    page_of(&*doc.follow(value)?)
                }
                Target::Text(name) => match tree.get(name)? {
                    Named::Page(page) => Some(*page),
                    Named::Indirect(id) => page_of(&*doc.follow(&Object::Reference(*id))?),
                },
            });
        let chapter_index = dest_page.and_then(|id| page_index.get(&id).copied());
        toc.push(TocEntry {
            label: item.label,
            href: chapter_index.map(page_href).unwrap_or_default(),
            fragment: None,
            level: item.level,
            chapter_index,
            at: None,
            epub_type: None,
        });
    }
    Ok((toc, state.cut))
}

/// What keeps an encrypted PDF shut.
pub(crate) enum Lock {
    /// The standard security handler, in a version that can be decrypted: the
    /// right password opens it.
    Password,
    /// Something a password does not open, such as a certificate.
    Other,
}

/// What keeps the PDF `bytes` shut from the empty password and `password`.
/// `None` when it is not encrypted, when one of the two opens it, and when it
/// cannot be read far enough to tell.
pub(crate) fn lock(bytes: &[u8], password: Option<&str>) -> Option<Lock> {
    let tail = Tail::open(std::io::Cursor::new(bytes), MAX_PDF_BYTES);
    if let Some(told) = tail.and_then(|mut tail| lock_in_part(&mut tail, password)) {
        return told;
    }
    // Without a password a locked file is loaded no further than this needs.
    prescan::check(bytes, password).ok()?;
    lock_checked(bytes, password)
}

/// 前走査を済ませた `bytes` を読んで、[`lock`] の答えを出す。
fn lock_checked(bytes: &[u8], password: Option<&str>) -> Option<Lock> {
    let options = lopdf::LoadOptions {
        max_decompressed_size: Some(prescan::MAX_OBJECT_STREAM),
        ..Default::default()
    };
    let doc = Document::load_mem_with_options(bytes, options).ok()?;
    lock_of(&doc, password)
}

/// What [`lock`] says of an encrypted file, from its trailer and encryption
/// dictionary alone. `None` when those do not tell.
pub(crate) fn lock_in_part<R: Read + Seek>(
    tail: &mut Tail<R>,
    password: Option<&str>,
) -> Option<Option<Lock>> {
    let mut doc = Document::new();
    doc.trailer = tail.trailer().clone();
    let entry = doc.trailer.get(b"Encrypt").ok()?.clone();
    let entry = match entry {
        Object::Reference(id) => {
            let object = tail.object(id)?;
            doc.objects.insert(id, object.clone());
            object
        }
        object => object,
    };
    // A value kept in another object is not followed here.
    let dictionary = entry.as_dict().ok()?;
    if dictionary
        .iter()
        .any(|(_, value)| matches!(value, Object::Reference(_)))
    {
        return None;
    }
    Some(lock_of(&doc, password))
}

fn lock_of(doc: &Document, password: Option<&str>) -> Option<Lock> {
    let (_, entry) = doc.dereference(doc.trailer.get(b"Encrypt").ok()?).ok()?;
    let dictionary = entry.as_dict().ok()?;
    let standard = dictionary
        .get(b"Filter")
        .and_then(Object::as_name)
        .is_ok_and(|name| name == b"Standard");
    let known = dictionary
        .get(b"V")
        .and_then(Object::as_i64)
        .is_ok_and(|version| matches!(version, 1 | 2 | 4 | 5));
    if !(standard && known) {
        return Some(Lock::Other);
    }
    let opens = |password: &str| doc.authenticate_password(password).is_ok();
    (!opens("") && !password.is_some_and(opens)).then_some(Lock::Password)
}

/// Convert a PDF held in memory into a [`Book`]. `path` names the file for error messages and the title.
pub(crate) fn parse_pdf_book(
    bytes: &[u8],
    path: &Path,
    password: Option<&str>,
    positions: bool,
) -> Result<BookParts> {
    let budget = positions.then_some(MAX_TEXT_MAP_BYTES);
    crate::book::guard(|| parse_pdf_book_unguarded(bytes, path, password, budget))
}

/// `budget` は字の位置に使えるメモリの残り。`None` は作らない。
fn parse_pdf_book_unguarded(
    bytes: &[u8],
    path: &Path,
    password: Option<&str>,
    mut budget: Option<usize>,
) -> Result<BookParts> {
    if !bytes.starts_with(b"%PDF-") {
        return Err(Error::unsupported("not a pdf"));
    }
    // One load is enough: lopdf tries the empty password before the one
    // given, so permissions-only (empty user password) encryption opens
    // whatever is given. The empty one is given explicitly, as a load without
    // any reports a file that needs a password as a document without pages.
    prescan::check(bytes, password)?;
    let mut options = lopdf::LoadOptions::with_password(password.unwrap_or(""));
    // 後でページや画像のストリームを解くときの上限は、呼ぶ所ごとに別に渡す。
    options.max_decompressed_size = Some(prescan::MAX_OBJECT_STREAM);
    let doc = Document::load_mem_with_options(bytes, options).map_err(|error| {
        if matches!(
            error,
            lopdf::Error::Decompress(lopdf::DecompressError::MemoryLimitExceeded { .. })
        ) {
            return Error::limit_exceeded("pdf object stream bytes");
        }
        // 前走査は済んでいるので、もう一度はしない。
        let told = Tail::open(std::io::Cursor::new(bytes), MAX_PDF_BYTES)
            .and_then(|mut tail| lock_in_part(&mut tail, password));
        match told.unwrap_or_else(|| lock_checked(bytes, password)) {
            Some(Lock::Password) => Error::password_required("encrypted pdf"),
            Some(Lock::Other) => Error::protected(crate::info::Protection::Drm, "encrypted pdf"),
            None => Error::unsupported("unreadable pdf"),
        }
    })?;
    let pages = doc.get_pages();
    if pages.is_empty() {
        return Err(Error::missing("pdf pages"));
    }
    if pages.len() > MAX_PAGES {
        return Err(Error::limit_exceeded("pdf page count"));
    }
    let page_ids: Vec<ObjectId> = pages.values().copied().collect();
    let page_index: HashMap<ObjectId, usize> = page_ids
        .iter()
        .enumerate()
        .map(|(i, id)| (*id, i))
        .collect();

    let mut title = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut metadata = Metadata::default();
    if let Some(info) = doc.trailer.get(b"Info").ok().and_then(|o| dict_of(&doc, o)) {
        if let Some(t) = info_string(&doc, info, "Title") {
            title = t;
        }
        if let Some(author) = info_string(&doc, info, "Author") {
            metadata.creators = vec![author];
        }
        metadata.description = info_string(&doc, info, "Subject");
    }
    metadata.titles = vec![title.clone()];

    let mut chapters = Vec::new();
    let mut images: HashMap<String, Arc<[u8]>> = HashMap::new();
    let mut fixed_pages: Vec<FixedLayoutPage> = Vec::new();
    let mut total_text = 0usize;
    let mut total_image_bytes = 0usize;
    let mut image_only_pages = 0usize;
    let mut widths = MetricsCache::default();
    let mut font_cache = FontCache::default();
    let mut builder = map::Builder::default();
    let mut warnings = Warnings::default();

    for (index, page_id) in page_ids.iter().enumerate() {
        crate::cancel::check()?;
        let resources = page_resources(&doc, *page_id);
        let content = doc
            .get_page_content_with_limit(*page_id, MAX_CONTENT_BYTES)
            .unwrap_or_default();
        let page_box = page_box(&doc, *page_id);
        let PageContent {
            lines,
            text_chars,
            images: image_objects,
            mut painted,
            defs: vector_defs,
            text,
            draws,
        } = extract_page_text(
            &doc,
            &content,
            resources,
            page_box,
            (budget.is_some() && may_place_picture(&doc, resources)).then_some(&mut widths),
            &mut font_cache,
        );
        // A page-covering filled rectangle painted first is a
        // slide/page background. On a text page it would only
        // add a blank page-sized block after the text in
        // reflow, so drop it there; on a vector-only page it
        // is part of the picture and stays.
        if !lines.is_empty() {
            if let Some(first) = painted.first() {
                let (bx0, by0, bx1, by1) = first.bbox;
                let (px0, py0, px1, py1) = page_box;
                if first.rect
                    && first.fill.is_some()
                    && bx0 <= px0 + 1.0
                    && by0 <= py0 + 1.0
                    && bx1 >= px1 - 1.0
                    && by1 >= py1 - 1.0
                {
                    painted.remove(0);
                }
            }
        }
        total_text = total_text.saturating_add(text_chars);
        if total_text > MAX_TOTAL_TEXT_CHARS {
            return Err(Error::limit_exceeded("pdf text chars"));
        }

        // Largest embedded image on the page becomes its
        // fixed-layout page image.
        let xobjects = resources
            .and_then(|r| get(&doc, r, "XObject"))
            .and_then(|o| dict_of(&doc, o));
        let mut best: Option<(Arc<[u8]>, String, u32, u32)> = None;
        let mut candidates: Vec<Object> = image_objects;
        if candidates.is_empty() {
            if let Some(xobjects) = xobjects {
                candidates = xobjects.iter().map(|(_, obj)| obj.clone()).collect();
            }
        }
        // Why a picture of the page was not taken out, told only when
        // the page is left with none.
        let mut dropped = None;
        let mut best_object = None;
        for (at, obj) in candidates.iter().enumerate().take(256) {
            let extracted = extract_image(&doc, obj);
            if extracted.is_none() {
                dropped = dropped.or_else(|| undrawn_picture(&doc, obj));
            }
            if let Some(img) = extracted {
                let area = (img.2 as u64) * (img.3 as u64);
                let best_area = best
                    .as_ref()
                    .map(|b| (b.2 as u64) * (b.3 as u64))
                    .unwrap_or(0);
                if area > best_area {
                    best = Some(img);
                    best_object = Some(at);
                }
            }
        }
        if let (None, Some(kind)) = (&best, dropped) {
            warnings.push(kind, Some(&(index + 1).to_string()));
        }
        let has_raster = best.is_some();
        let mut img_tag = String::new();
        if let Some((bytes, media_type, width, height)) = best {
            total_image_bytes = total_image_bytes.saturating_add(bytes.len());
            if total_image_bytes > MAX_TOTAL_IMAGE_BYTES {
                return Err(Error::limit_exceeded("total image bytes"));
            }
            let ext = if media_type == "image/jpeg" {
                "jpg"
            } else {
                "png"
            };
            let href = format!("images/page{:04}.{ext}", index + 1);
            images.insert(href.clone(), bytes);
            fixed_pages.push(FixedLayoutPage {
                has_more_than_image: false,
                reflowable: false,
                stretched: Default::default(),
                spine_index: index,
                chapter_index: Some(index),
                href: href.clone(),
                idref: None,
                linear: true,
                width: Some(width),
                height: Some(height),
                image: Some(FixedLayoutImage {
                    href: href.clone(),
                    media_type: media_type.clone(),
                    width: Some(width),
                    height: Some(height),
                }),
                page_spread: None,
                text_map: None,
            });
            // 本文に入るのは字の無いページだけで、その絵がページの中身なので alt を付けない。
            img_tag = format!("<p><img src=\"{href}\"/></p>");
            if lines.is_empty() {
                image_only_pages += 1;
            }
        }

        // Vector drawing as a per-page SVG image in the
        // chapter, so figures/rules render in reflow too. On a
        // page with neither text nor a raster image it also
        // becomes the fixed-layout page image.
        let mut vector_tag = String::new();
        if let Some(svg) = vector_svg(&painted, &vector_defs, page_box) {
            total_image_bytes = total_image_bytes.saturating_add(svg.len());
            if total_image_bytes > MAX_TOTAL_IMAGE_BYTES {
                return Err(Error::limit_exceeded("total image bytes"));
            }
            let href = format!("images/page{:04}-vector.svg", index + 1);
            let width = ((page_box.2 - page_box.0).round() as u32).clamp(1, 10_000);
            let height = ((page_box.3 - page_box.1).round() as u32).clamp(1, 10_000);
            images.insert(href.clone(), svg.into_bytes().into());
            if lines.is_empty() && !has_raster {
                fixed_pages.push(FixedLayoutPage {
                    has_more_than_image: false,
                    reflowable: false,
                    stretched: Default::default(),
                    spine_index: index,
                    chapter_index: Some(index),
                    href: href.clone(),
                    idref: None,
                    linear: true,
                    width: Some(width),
                    height: Some(height),
                    image: Some(FixedLayoutImage {
                        href: href.clone(),
                        media_type: "image/svg+xml".to_string(),
                        width: Some(width),
                        height: Some(height),
                    }),
                    page_spread: None,
                    text_map: None,
                });
                image_only_pages += 1;
            }
            // 字か絵があれば飾りの扱い。どちらも無いページでは、この図が中身になる。
            let alt = if lines.is_empty() && !has_raster {
                ""
            } else {
                " alt=\"\""
            };
            vector_tag = format!("<p><img src=\"{href}\"{alt}/></p>");
        }

        let mut body = String::new();
        for line in &lines {
            body.push_str(&format!("<p>{}</p>", xml_escape(line)));
        }
        if lines.is_empty() {
            body.push_str(&img_tag);
        }
        body.push_str(&vector_tag);
        let xhtml = format!(
            "<html xmlns=\"http://www.w3.org/1999/xhtml\"><head><title>{} {}</title></head><body>{}</body></html>",
            xml_escape(&title),
            index + 1,
            body
        );
        // 内容の流れで描いた画像が固定のページの絵になる時だけ、字の位置を作る。
        let placement =
            best_object.and_then(|at| placement_of(&candidates, &draws, &candidates[at]));
        if let (Some(left), Some(placement), false) = (budget, placement, lines.is_empty()) {
            let href = page_href(index);
            if text.overflowed() {
                warnings.push(TEXT_LIMIT, Some(&href));
            }
            let built = map::build(&mut builder, &text, &lines, &placement, page_box);
            if let Some(map) = built {
                match left.checked_sub(map.bytes()) {
                    Some(rest) => {
                        budget = Some(rest);
                        if let Some(page) = fixed_pages.last_mut() {
                            page.text_map = Some(std::sync::Arc::new(map));
                        }
                    }
                    None => {
                        budget = None;
                        warnings.push(TEXT_LIMIT, Some(&href));
                    }
                }
            }
        }
        widths.recycle(text);
        chapters.push(ChapterPart {
            href: page_href(index),
            xhtml: xhtml.into(),
            linear: true,
            spine_index: index,
            idref: None,
            semantic_types: Vec::new(),
            continued: false,
            itemref_id: None,
            marks: Default::default(),
        });
    }

    let toc = match doc.catalog() {
        Ok(catalog) => {
            let (toc, cut) = outline_toc(&mut &doc, catalog, &page_index)?;
            if cut {
                let limit = BookWarningKind::LimitReached(crate::Limit::TocEntries);
                warnings.push(limit, None);
            }
            toc
        }
        Err(_) => Vec::new(),
    };
    let fixed_layout = image_only_pages == page_ids.len() && !fixed_pages.is_empty();
    let cover = fixed_pages.first().and_then(|page| {
        page.image
            .as_ref()
            .map(|image| Cover::new(image.href.clone(), image.media_type.clone()))
    });
    Ok(BookParts {
        warnings: warnings.0,
        title,
        chapters,
        metadata,
        images,
        cover,
        toc,
        fixed_layout,
        rendition: if fixed_layout {
            Rendition {
                layout: Some("pre-paginated".to_string()),
                spread: Some(RenditionSpread::Auto),
                ..Rendition::default()
            }
        } else {
            Rendition::default()
        },
        fixed_layout_pages: fixed_pages,
        renditions: vec![PublicationRendition {
            index: 0,
            media_type: "application/pdf".to_string(),
            layout: fixed_layout.then(|| "pre-paginated".to_string()),
            selected: true,
            ..PublicationRendition::default()
        }],
        ..BookParts::default()
    })
}

#[cfg(test)]
pub(crate) mod tests {

    /// 長い題は字の途中で切らない。
    #[test]
    fn a_long_title_is_cut_between_characters() {
        let mut bytes = vec![0xFE, 0xFF];
        for _ in 0..(MAX_TITLE_BYTES - 4) / 2 {
            bytes.extend_from_slice(&[0, b'a']);
        }
        bytes.extend_from_slice(&[0xD8, 0x3D, 0xDE, 0x00]);
        let title = outline_title(&bytes);
        assert!(title.ends_with('a'), "{title:?}");
    }

    #[test]
    fn pdf_patch_shading_curved_and_edge_reuse() {
        // ShadingType 6 (Coons): one full patch, then a second
        // patch reusing edge 1 of the first. 8-bit fields.
        let mut data: Vec<u8> = vec![0];
        for (x, y) in [
            (10u8, 10u8),
            (40, 0),
            (70, 0),
            (100, 10),
            (110, 40),
            (110, 70),
            (100, 100),
            (70, 110),
            (40, 110),
            (10, 100),
            (0, 70),
            (0, 40),
        ] {
            data.extend_from_slice(&[x, y]);
        }
        for (r, g, b) in [(255u8, 0u8, 0u8), (0, 255, 0), (0, 0, 255), (255, 255, 255)] {
            data.extend_from_slice(&[r, g, b]);
        }
        data.push(1);
        for (x, y) in [
            (140u8, 40u8),
            (140, 70),
            (130, 100),
            (120, 110),
            (110, 110),
            (100, 100),
            (105, 70),
            (105, 40),
        ] {
            data.extend_from_slice(&[x, y]);
        }
        for (r, g, b) in [(255u8, 255u8, 0u8), (0, 255, 255)] {
            data.extend_from_slice(&[r, g, b]);
        }
        let mut mesh_obj = format!(
            "<< /ShadingType 6 /ColorSpace /DeviceRGB /BitsPerCoordinate 8 /BitsPerComponent 8 /BitsPerFlag 8 /Decode [0 255 0 255 0 1 0 1 0 1] /Length {} >>\nstream\n",
            data.len()
        )
        .into_bytes();
        mesh_obj.extend_from_slice(&data);
        mesh_obj.extend_from_slice(b"\nendstream");
        let objects: Vec<Vec<u8>> = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /Shading << /Sh1 5 0 R >> >> /Contents 4 0 R >>".to_vec(),
            stream("/Sh1 sh").into_bytes(),
            mesh_obj,
        ];
        let book = parse_pdf_book(
            &assemble(&objects, "/Root 1 0 R"),
            Path::new("patch.pdf"),
            None,
            true,
        )
        .unwrap();
        let svg = String::from_utf8_lossy(&book.images["images/page0001-vector.svg"]);
        // Curved subdivision: far more than one quad per patch.
        assert!(svg.matches("<path").count() >= 100, "{svg}");
        // Both patches painted (second reaches x=140 area).
        assert!(svg.contains("14"), "{svg}");
    }
    use super::*;

    /// Minimal self-generated PDF: two pages, WinAnsi text on
    /// page 1, a ToUnicode CID font with Japanese on page 2,
    /// an outline, and Info metadata. Built by hand so the
    /// fixture needs no external tool.
    pub(crate) fn sample_pdf() -> Vec<u8> {
        let objects: Vec<String> = vec![
            "<< /Type /Catalog /Pages 2 0 R /Outlines 9 0 R >>".into(),
            "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".into(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /Font << /F1 5 0 R >> >> /Contents 6 0 R >>".into(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /Font << /F2 7 0 R >> >> /Contents 8 0 R >>".into(),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".into(),
            stream("BT /F1 24 Tf 72 720 Td (Hello PDF) Tj T* (Second line) Tj ET"),
            "<< /Type /Font /Subtype /Type0 /BaseFont /FakeCID /Encoding /Identity-H /DescendantFonts [10 0 R] /ToUnicode 11 0 R >>".into(),
            stream("BT /F2 24 Tf 72 720 Td <00010002> Tj ET"),
            "<< /Type /Outlines /First 12 0 R /Last 12 0 R /Count 1 >>".into(),
            "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /FakeCID /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> >>".into(),
            stream("/CIDInit /ProcSet findresource begin 12 dict begin begincmap 1 begincodespacerange <0000> <FFFF> endcodespacerange 2 beginbfchar <0001> <671D> <0002> <304C> endbfchar endcmap CMapName currentdict /CMap defineresource pop end end"),
            "<< /Title (Chapter One) /Parent 9 0 R /Dest [3 0 R /XYZ 0 842 0] >>".into(),
            "<< /Title (Self Made PDF) /Author (Self Author) >>".into(),
        ];
        let mut out = String::from("%PDF-1.4\n");
        let mut offsets = Vec::new();
        for (i, obj) in objects.iter().enumerate() {
            offsets.push(out.len());
            out.push_str(&format!("{} 0 obj\n{}\nendobj\n", i + 1, obj));
        }
        let xref = out.len();
        out.push_str(&format!("xref\n0 {}\n", objects.len() + 1));
        out.push_str("0000000000 65535 f \n");
        for off in &offsets {
            out.push_str(&format!("{off:010} 00000 n \n"));
        }
        out.push_str(&format!(
            "trailer\n<< /Size {} /Root 1 0 R /Info 13 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        ));
        out.into_bytes()
    }

    pub(super) fn stream(content: &str) -> String {
        format!(
            "<< /Length {} >>\nstream\n{}\nendstream",
            content.len(),
            content
        )
    }

    #[test]
    fn pdf_text_tounicode_outline_metadata() {
        let book = parse_pdf_book(&sample_pdf(), Path::new("sample.pdf"), None, true).unwrap();
        assert_eq!(book.title, "Self Made PDF");
        assert_eq!(book.metadata.creators, vec!["Self Author"]);
        assert_eq!(book.chapters.len(), 2);
        assert!(book.chapters[0].xhtml.contains("Hello PDF"));
        assert!(book.chapters[0].xhtml.contains("Second line"));
        assert!(
            book.chapters[1].xhtml.contains("朝が"),
            "{}",
            book.chapters[1].xhtml
        );
        assert_eq!(book.toc.len(), 1);
        assert_eq!(book.toc[0].label, "Chapter One");
        assert_eq!(book.toc[0].chapter_index, Some(0));
        assert!(!book.fixed_layout);
        // Garbage errors, never panics.
        assert!(parse_pdf_book(b"%PDF- garbage", Path::new("x.pdf"), None, true).is_err());
        assert!(parse_pdf_book(b"not pdf", Path::new("x.pdf"), None, true).is_err());
    }

    /// Assemble a PDF from raw object bodies (1-based) and a
    /// trailer dictionary body.
    pub(super) fn assemble(objects: &[Vec<u8>], trailer: &str) -> Vec<u8> {
        let mut out = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        for (i, obj) in objects.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
            out.extend_from_slice(obj);
            out.extend_from_slice(b"\nendobj\n");
        }
        let xref = out.len();
        out.extend_from_slice(format!("xref\n0 {}\n", objects.len() + 1).as_bytes());
        out.extend_from_slice(b"0000000000 65535 f \n");
        for off in &offsets {
            out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(
            format!(
                "trailer\n<< /Size {} {trailer} >>\nstartxref\n{xref}\n%%EOF\n",
                objects.len() + 1
            )
            .as_bytes(),
        );
        out
    }

    #[test]
    fn a_pdf_page_left_without_a_picture_is_told() {
        let image = |extra: &str| {
            format!("<< /Type /XObject /Subtype /Image {extra} /Length 1 >>\nstream\nx\nendstream")
                .into_bytes()
        };
        let page = |images: &str| {
            format!("<< /Type /Page /Parent 2 0 R /Resources << /XObject << {images} >> >> >>")
                .into_bytes()
        };
        let small = "/Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray";
        let objects = [
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Count 4 /Kids [3 0 R 4 0 R 5 0 R 6 0 R] /MediaBox [0 0 100 100] >>"
                .to_vec(),
            page("/A 7 0 R"),
            page("/B 8 0 R"),
            page("/A 7 0 R /C 9 0 R"),
            page("/D 10 0 R"),
            image("/Width 1 /Height 1 /Filter /CCITTFaxDecode"),
            image("/Width 1 /Height 1 /BitsPerComponent 1 /ImageMask true /Filter /CCITTFaxDecode"),
            image(small),
            image("/Width 100000 /Height 100000"),
        ];
        let bytes = assemble(&objects, "/Root 1 0 R");
        let book = parse_pdf_book(&bytes, Path::new("a.pdf"), None, true)
            .unwrap()
            .into_book();
        let told: Vec<_> = book
            .warnings()
            .iter()
            .map(|warning| (warning.kind, warning.href.as_deref()))
            .collect();
        assert_eq!(
            told,
            [
                (BookWarningKind::ResourceUnsupported, Some("1")),
                (
                    BookWarningKind::LimitReached(crate::Limit::EntryBytes),
                    Some("4")
                ),
            ]
        );
    }

    fn vector_pdf() -> Vec<u8> {
        let page1 = concat!(
            "BT /F1 24 Tf 72 720 Td (Vector Page) Tj ET ",
            // Page background: dropped on a text page.
            "1 g 0 0 595 842 re f ",
            "1 0 0 rg 72 600 200 80 re f ",
            "0 0 1 RG 3 w 72 560 m 272 560 l S ",
            "q 1 0 0 1 100 0 cm 0 1 0 rg 0 400 50 50 re f Q ",
            // Fill colour restored by Q (red again).
            "0 300 10 10 re f ",
            "1 0 0 0 k 72 200 m 172 300 272 100 372 200 c h f* ",
            "0.5 g 0 G 400 600 m 500 600 l 500 700 l h B ",
            "72 100 m 172 100 l 122 160 l b"
        );
        let objects: Vec<Vec<u8>> = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /Font << /F1 5 0 R >> >> /Contents 6 0 R >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Contents 7 0 R >>".to_vec(),
            b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".to_vec(),
            stream(page1).into_bytes(),
            stream("0 0 1 rg 100 100 300 200 re f").into_bytes(),
        ];
        assemble(&objects, "/Root 1 0 R")
    }

    #[test]
    fn pdf_vector_paths_become_page_svg() {
        let book = parse_pdf_book(&vector_pdf(), Path::new("v.pdf"), None, true)
            .unwrap()
            .into_book();
        assert!(book.chapters[0].xhtml.contains("Vector Page"));
        assert!(book.chapters[0]
            .xhtml
            .contains("images/page0001-vector.svg"));
        let svg =
            String::from_utf8(book.image("images/page0001-vector.svg").unwrap().to_vec()).unwrap();
        assert!(svg.contains("viewBox=\"0 -842 595 842\""), "{svg}");
        // Background rectangle dropped, seven painted paths left.
        assert!(!svg.contains("#ffffff"), "{svg}");
        assert_eq!(svg.matches("<path").count(), 7, "{svg}");
        // Red rectangle, y-flipped.
        assert!(svg.contains("M72 -600L272 -600L272 -680L72 -680Z"), "{svg}");
        assert!(svg.contains("fill=\"#ff0000\""), "{svg}");
        // Blue stroked line with width.
        assert!(svg.contains("M72 -560L272 -560"), "{svg}");
        assert!(
            svg.contains("stroke=\"#0000ff\" stroke-width=\"3\""),
            "{svg}"
        );
        // cm translation applied inside q/Q; green fill there,
        // red again after Q.
        assert!(svg.contains("M100 -400L150 -400"), "{svg}");
        assert!(svg.contains("fill=\"#00ff00\""), "{svg}");
        assert!(svg.contains("M0 -300L10 -300"), "{svg}");
        // CMYK cyan curve with even-odd fill.
        assert!(svg.contains("C172 -300 272 -100 372 -200"), "{svg}");
        assert!(
            svg.contains("fill=\"#00ffff\" fill-rule=\"evenodd\""),
            "{svg}"
        );
        // Gray fill + black stroke via B.
        assert!(svg.contains("fill=\"#808080\""), "{svg}");
        assert!(svg.contains("stroke=\"#000000\""), "{svg}");
        // Vector-only page 2 is a fixed-layout SVG page.
        let fixed = book
            .fixed_layout_pages
            .iter()
            .find(|p| p.spine_index == 1)
            .expect("vector-only page is fixed layout");
        assert_eq!(fixed.href, "images/page0002-vector.svg");
        assert_eq!(fixed.image.as_ref().unwrap().media_type, "image/svg+xml");
        assert_eq!((fixed.width, fixed.height), (Some(595), Some(842)));
        assert!(book.chapters[1]
            .xhtml
            .contains("images/page0002-vector.svg"));
    }

    /// 字の無いページの中身の絵は、名前の無い画像になる (`alt` が無い)。ほかの絵は飾り
    /// (`alt=""`)。どちらでも、字と字の位置は変わらない。
    #[test]
    fn only_the_picture_of_a_page_without_text_is_not_decoration() {
        let page = |resources: &str, contents: &str| {
            format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << {resources} >> {contents} >>")
                .into_bytes()
        };
        let objects = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R 4 0 R 5 0 R] /Count 3 >>".to_vec(),
            page(
                "/Font << /F1 6 0 R >> /XObject << /A 7 0 R >>",
                "/Contents 8 0 R",
            ),
            page("", "/Contents 9 0 R"),
            page("/XObject << /A 7 0 R >>", "/Contents 9 0 R"),
            b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
            b"<< /Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 \
               /ColorSpace /DeviceGray /Length 1 >>\nstream\nx\nendstream"
                .to_vec(),
            stream("BT /F1 12 Tf 10 100 Td (Text) Tj ET 0 0 50 50 re f").into_bytes(),
            stream("0 0 50 50 re f").into_bytes(),
        ];
        let book = parse_pdf_book(
            &assemble(&objects, "/Root 1 0 R"),
            Path::new("a.pdf"),
            None,
            true,
        )
        .unwrap()
        .into_book();
        let images = |at: usize| {
            let xhtml = &book.chapters[at].xhtml;
            xhtml
                .split("<img ")
                .skip(1)
                .map(|tag| tag.split("/>").next().unwrap().contains("alt=\"\""))
                .collect::<Vec<_>>()
        };
        assert_eq!(images(0), [true], "字のあるページの図");
        assert_eq!(images(1), [false], "図だけのページ");
        assert_eq!(images(2), [false, true], "絵と図のページ");
        for chapter in &book.chapters {
            let named = chapter.xhtml.replace("\"/></p>", "\" alt=\"\"/></p>");
            let named = named.replace("alt=\"\" alt=\"\"", "alt=\"\"");
            assert_eq!(
                crate::html::plain_text_of_markup(&chapter.xhtml, &chapter.href),
                crate::html::plain_text_of_markup(&named, &chapter.href),
            );
        }
    }

    #[test]
    fn pdf_vector_only_book_is_fixed_layout() {
        let objects: Vec<Vec<u8>> = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R >>".to_vec(),
            stream("1 0 0 rg 10 10 180 180 re f").into_bytes(),
        ];
        let book = parse_pdf_book(
            &assemble(&objects, "/Root 1 0 R"),
            Path::new("v.pdf"),
            None,
            true,
        )
        .unwrap();
        assert!(book.fixed_layout);
        assert_eq!(book.fixed_layout_pages.len(), 1);
    }

    #[test]
    fn pdf_vector_caps_truncate_not_fail() {
        let doc = Document::new();
        // Painted-path cap.
        let content = "0 0 10 10 re f ".repeat(MAX_VECTOR_PATHS + 100);
        let painted = extract_page_text(
            &doc,
            content.as_bytes(),
            None,
            (0.0, 0.0, 200.0, 200.0),
            Some(&mut MetricsCache::default()),
            &mut Default::default(),
        )
        .painted;
        assert_eq!(painted.len(), MAX_VECTOR_PATHS);
        // Point cap: 3 points per curve, operator cap is
        // higher, so the point cap is what stops growth.
        let mut content = String::from("0 0 m ");
        content.push_str(&"1 1 2 2 3 3 c ".repeat(70_000));
        content.push('f');
        let painted = extract_page_text(
            &doc,
            content.as_bytes(),
            None,
            (0.0, 0.0, 200.0, 200.0),
            Some(&mut MetricsCache::default()),
            &mut Default::default(),
        )
        .painted;
        assert_eq!(painted.len(), 1);
        assert!(painted[0].d.len() < 1_200_000, "{}", painted[0].d.len());
        // Deep q nesting is capped and Q underflow is harmless;
        // drawing afterwards still works.
        let mut content = "q ".repeat(1_000);
        content.push_str(&"Q ".repeat(1_000));
        content.push_str("1 0 0 rg 0 0 10 10 re f");
        let painted = extract_page_text(
            &doc,
            content.as_bytes(),
            None,
            (0.0, 0.0, 200.0, 200.0),
            Some(&mut MetricsCache::default()),
            &mut Default::default(),
        )
        .painted;
        assert_eq!(painted.len(), 1);
        // Non-finite / absurd coordinates are dropped, not
        // emitted into the SVG.
        let painted = extract_page_text(
            &doc,
            b"1e999 0 m 0 0 l S 99999999 0 m 0 0 l S 0 0 10 10 re f",
            None,
            (0.0, 0.0, 200.0, 200.0),
            Some(&mut MetricsCache::default()),
            &mut Default::default(),
        )
        .painted;
        assert_eq!(painted.len(), 1);
    }

    #[test]
    fn pdf_clipping_transparency_pattern_shading_and_form() {
        let pattern = format!(
            "<< /Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 20 20] /XStep 20 /YStep 20 /Resources << >> /Length {} >>\nstream\n1 0 0 rg 0 0 10 20 re f\nendstream",
            "1 0 0 rg 0 0 10 20 re f".len()
        );
        let form = format!(
            "<< /Type /XObject /Subtype /Form /BBox [0 0 100 100] /Matrix [1 0 0 1 20 20] /Resources << /Font << /F1 5 0 R >> >> /Length {} >>\nstream\n0 0 1 rg 0 0 50 50 re f BT /F1 12 Tf 0 60 Td (Form Text) Tj ET\nendstream",
            "0 0 1 rg 0 0 50 50 re f BT /F1 12 Tf 0 60 Td (Form Text) Tj ET".len()
        );
        let content = concat!(
            "q 10 10 80 80 re W n /GS1 gs 1 0 0 rg 0 0 100 100 re f Q ",
            "[6 3] 1 d 1 J 2 j 0 0 0 RG 4 w 10 120 m 110 120 l S ",
            "/Pattern cs /P1 scn 10 140 100 40 re f ",
            "q 10 200 100 40 re W n /Sh1 sh Q ",
            "/Fm1 Do"
        );
        let objects: Vec<Vec<u8>> = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 300] /Resources << /Font << /F1 5 0 R >> /ExtGState << /GS1 6 0 R >> /Pattern << /P1 7 0 R >> /Shading << /Sh1 8 0 R >> /XObject << /Fm1 9 0 R >> >> /Contents 4 0 R >>".to_vec(),
            stream(content).into_bytes(),
            b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".to_vec(),
            b"<< /Type /ExtGState /ca 0.5 /CA 0.25 >>".to_vec(),
            pattern.into_bytes(),
            b"<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [10 200 110 200] /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> /Extend [true true] >>".to_vec(),
            form.into_bytes(),
        ];
        let book = parse_pdf_book(
            &assemble(&objects, "/Root 1 0 R"),
            Path::new("advanced.pdf"),
            None,
            true,
        )
        .unwrap();
        assert!(
            book.chapters[0].xhtml.contains("Form Text"),
            "{}",
            book.chapters[0].xhtml
        );
        let svg = String::from_utf8_lossy(&book.images["images/page0001-vector.svg"]);
        for needle in [
            "<clipPath",
            "clip-path=\"url(#clip",
            "fill-opacity=\"0.5\"",
            "stroke-dasharray=\"6 3\"",
            "stroke-linecap=\"round\"",
            "stroke-linejoin=\"bevel\"",
            "<pattern",
            "fill=\"url(#d",
            "<linearGradient",
            "stop-color=\"#ff0000\"",
            "stop-color=\"#0000ff\"",
            "fill=\"#0000ff\"",
        ] {
            assert!(svg.contains(needle), "missing {needle}: {svg}");
        }
    }

    #[test]
    fn pdf_blend_soft_mask_and_mesh_shading() {
        // Mesh shading type 4: one triangle, 8-bit fields.
        let mut mesh_data: Vec<u8> = vec![0];
        for (x, y, r, g, b) in [
            (10u8, 10u8, 255u8, 0u8, 0u8),
            (100, 10, 0, 255, 0),
            (10, 100, 0, 0, 255),
        ] {
            mesh_data.extend_from_slice(&[x, y, r, g, b]);
        }
        let mut mesh_obj = format!(
            "<< /ShadingType 4 /ColorSpace /DeviceRGB /BitsPerCoordinate 8 /BitsPerComponent 8 /BitsPerFlag 8 /Decode [0 255 0 255 0 1 0 1 0 1] /Length {} >>\nstream\n",
            mesh_data.len()
        )
        .into_bytes();
        mesh_obj.extend_from_slice(&mesh_data);
        mesh_obj.extend_from_slice(b"\nendstream");
        let mask_form = format!(
            "<< /Type /XObject /Subtype /Form /BBox [0 0 200 300] /Group << /S /Transparency /CS /DeviceGray >> /Resources << >> /Length {} >>\nstream\n1 g 0 0 100 150 re f\nendstream",
            "1 g 0 0 100 150 re f".len()
        );
        let content = "/GS1 gs 1 0 0 rg 0 0 100 100 re f /ShMesh sh";
        let objects: Vec<Vec<u8>> = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 300] /Resources << /ExtGState << /GS1 6 0 R >> /Shading << /ShMesh 7 0 R >> >> /Contents 4 0 R >>".to_vec(),
            stream(content).into_bytes(),
            b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
            b"<< /Type /ExtGState /BM /Multiply /SMask << /S /Alpha /G 8 0 R >> >>".to_vec(),
            mesh_obj,
            mask_form.into_bytes(),
        ];
        let book = parse_pdf_book(
            &assemble(&objects, "/Root 1 0 R"),
            Path::new("mesh.pdf"),
            None,
            true,
        )
        .unwrap();
        let svg = String::from_utf8_lossy(&book.images["images/page0001-vector.svg"]);
        for needle in [
            "mix-blend-mode:multiply",
            "<mask",
            "mask-type:alpha",
            "mask=\"url(#",
            // Averaged triangle colour (255+0+0)/3 = 85 = 0x55.
            "fill=\"#555555\"",
        ] {
            assert!(svg.contains(needle), "missing {needle}: {svg}");
        }
    }

    // --- Empty-password encryption fixture -----------------
    // Standard security handler V2/R3 (RC4-128), generated
    // here with a hand-written MD5 + RC4 so the fixture needs
    // no external tool or third-party file. The user password
    // is empty (permissions-only encryption, owner password
    // set); a variant with a real user password must be
    // rejected. tools/make_sample_pdf.py --encrypted makes
    // the same file shape from Python.

    fn md5(data: &[u8]) -> [u8; 16] {
        const S: [u32; 64] = [
            7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, //
            5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, //
            4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, //
            6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
        ];
        const K: [u32; 64] = [
            0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613,
            0xfd469501, 0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193,
            0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d,
            0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed,
            0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122,
            0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa,
            0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244,
            0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
            0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb,
            0xeb86d391,
        ];
        let mut msg = data.to_vec();
        let bit_len = (data.len() as u64) * 8;
        msg.push(0x80);
        while msg.len() % 64 != 56 {
            msg.push(0);
        }
        msg.extend_from_slice(&bit_len.to_le_bytes());
        let (mut a0, mut b0, mut c0, mut d0) =
            (0x67452301u32, 0xefcdab89u32, 0x98badcfeu32, 0x10325476u32);
        for chunk in msg.as_chunks::<64>().0 {
            let m: Vec<u32> = chunk
                .as_chunks::<4>()
                .0
                .iter()
                .map(|c| u32::from_le_bytes(*c))
                .collect();
            let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
            for i in 0..64 {
                let (f, g) = match i / 16 {
                    0 => ((b & c) | (!b & d), i),
                    1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                    2 => (b ^ c ^ d, (3 * i + 5) % 16),
                    _ => (c ^ (b | !d), (7 * i) % 16),
                };
                let tmp = f.wrapping_add(a).wrapping_add(K[i]).wrapping_add(m[g]);
                a = d;
                d = c;
                c = b;
                b = b.wrapping_add(tmp.rotate_left(S[i]));
            }
            a0 = a0.wrapping_add(a);
            b0 = b0.wrapping_add(b);
            c0 = c0.wrapping_add(c);
            d0 = d0.wrapping_add(d);
        }
        let mut out = [0u8; 16];
        for (i, v) in [a0, b0, c0, d0].iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
        }
        out
    }

    fn rc4(key: &[u8], data: &[u8]) -> Vec<u8> {
        let mut s: Vec<u8> = (0..=255).collect();
        let mut j = 0usize;
        for i in 0..256 {
            j = (j + s[i] as usize + key[i % key.len()] as usize) & 0xFF;
            s.swap(i, j);
        }
        let (mut i, mut j) = (0usize, 0usize);
        data.iter()
            .map(|b| {
                i = (i + 1) & 0xFF;
                j = (j + s[i] as usize) & 0xFF;
                s.swap(i, j);
                b ^ s[(s[i] as usize + s[j] as usize) & 0xFF]
            })
            .collect()
    }

    pub(crate) fn encrypted_pdf(user_password: &[u8]) -> Vec<u8> {
        encrypted_with(user_password, &[])
    }

    /// [`encrypted_pdf`] に、`streams` を中身にする束を足した物。番号の表は先頭の 4 バイト。
    pub(crate) fn encrypted_with(user_password: &[u8], streams: &[Vec<u8>]) -> Vec<u8> {
        const PADDING: [u8; 32] = [
            0x28, 0xBF, 0x4E, 0x5E, 0x4E, 0x75, 0x8A, 0x41, 0x64, 0x00, 0x4E, 0x56, 0xFF, 0xFA,
            0x01, 0x08, 0x2E, 0x2E, 0x00, 0xB6, 0xD0, 0x68, 0x3E, 0x80, 0x2F, 0x0C, 0xA9, 0xFE,
            0x64, 0x53, 0x69, 0x7A,
        ];
        let pad = |pw: &[u8]| -> Vec<u8> {
            let mut v = pw[..pw.len().min(32)].to_vec();
            v.extend_from_slice(&PADDING);
            v.truncate(32);
            v
        };
        let file_id: Vec<u8> = (0..16).collect();
        let permissions: i32 = -3904;
        // /O: owner password encrypts the padded user password.
        let mut digest = md5(&pad(b"owner-secret"));
        for _ in 0..50 {
            digest = md5(&digest);
        }
        let mut o_value = rc4(&digest, &pad(user_password));
        for i in 1..20u8 {
            let key: Vec<u8> = digest.iter().map(|b| b ^ i).collect();
            o_value = rc4(&key, &o_value);
        }
        // File encryption key from the user password.
        let mut seed = pad(user_password);
        seed.extend_from_slice(&o_value);
        seed.extend_from_slice(&permissions.to_le_bytes());
        seed.extend_from_slice(&file_id);
        let mut key = md5(&seed);
        for _ in 0..50 {
            key = md5(&key);
        }
        // /U: hash of padding + file ID, RC4 iterations.
        let mut u_seed = PADDING.to_vec();
        u_seed.extend_from_slice(&file_id);
        let mut u_value = rc4(&key, &md5(&u_seed));
        for i in 1..20u8 {
            let k: Vec<u8> = key.iter().map(|b| b ^ i).collect();
            u_value = rc4(&k, &u_value);
        }
        u_value.extend_from_slice(&[0u8; 16]);
        let crypt = |obj: u32, data: &[u8]| -> Vec<u8> {
            let mut seed = key.to_vec();
            seed.extend_from_slice(&obj.to_le_bytes()[..3]);
            seed.extend_from_slice(&[0, 0]);
            rc4(&md5(&seed), data)
        };
        let hex = |b: &[u8]| -> String { b.iter().map(|x| format!("{x:02X}")).collect() };
        let content = crypt(
            6,
            b"BT /F1 24 Tf 72 720 Td (Encrypted Hello) Tj ET 1 0 0 rg 72 600 200 80 re f",
        );
        let mut content_obj = format!("<< /Length {} >>\nstream\n", content.len()).into_bytes();
        content_obj.extend_from_slice(&content);
        content_obj.extend_from_slice(b"\nendstream");
        let mut objects: Vec<Vec<u8>> = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /Font << /F1 5 0 R >> >> /Contents 6 0 R >>".to_vec(),
            format!(
                "<< /Filter /Standard /V 2 /R 3 /Length 128 /P {permissions} /O <{}> /U <{}> >>",
                hex(&o_value),
                hex(&u_value)
            )
            .into_bytes(),
            b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".to_vec(),
            content_obj,
            format!("<< /Title <{}> >>", hex(&crypt(7, b"Empty Password PDF")))
                .into_bytes(),
        ];
        for (number, content) in (8..).zip(streams) {
            use std::io::Write as _;
            let mut encoder =
                flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
            encoder.write_all(content).unwrap();
            let data = crypt(number, &encoder.finish().unwrap());
            let mut object = format!(
                "<< /N 1 /First 4 /Filter /FlateDecode /Length {} >>\nstream\n",
                data.len()
            )
            .into_bytes();
            object.extend_from_slice(&data);
            object.extend_from_slice(b"\nendstream");
            objects.push(object);
        }
        assemble(
            &objects,
            &format!(
                "/Root 1 0 R /Info 7 0 R /Encrypt 4 0 R /ID [<{}> <{}>]",
                hex(&file_id),
                hex(&file_id)
            ),
        )
    }

    #[test]
    fn pdf_empty_password_encryption_opens_real_password_rejected() {
        // Fixture generator sanity: known MD5 of the empty string.
        assert_eq!(
            md5(b"")
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>(),
            "d41d8cd98f00b204e9800998ecf8427e"
        );
        let book = parse_pdf_book(&encrypted_pdf(b""), Path::new("enc.pdf"), None, true)
            .unwrap()
            .into_book();
        assert_eq!(book.title, "Empty Password PDF");
        assert!(book.chapters[0].xhtml.contains("Encrypted Hello"));
        // Vector drawing survives decryption too.
        let svg =
            String::from_utf8(book.image("images/page0001-vector.svg").unwrap().to_vec()).unwrap();
        assert!(svg.contains("fill=\"#ff0000\""), "{svg}");
        // A real user password is never tried or bypassed.
        let locked = std::io::Cursor::new(encrypted_pdf(b"secret"));
        let info = crate::open_info_reader(locked, crate::Format::Pdf).unwrap();
        assert_eq!(info.protection(), crate::Protection::PasswordRequired);
        assert_eq!(info.chapter_count(), None);
        match parse_pdf_book(&encrypted_pdf(b"secret"), Path::new("enc.pdf"), None, true) {
            Err(e) if e.to_string() == "password required: encrypted pdf" => {}
            other => panic!("expected encrypted-pdf error, got {other:?}"),
        }
    }

    #[test]
    fn a_pdf_is_stopped() {
        let bytes = sample_pdf();
        crate::open_cancel_tests::looks("Pdf", |options| {
            options
                .open_bytes(&bytes, crate::formats::Format::Pdf)
                .map(|_| ())
        });
    }

    #[test]
    fn pdf_password_opens_what_it_locks() {
        use crate::{ErrorKind, Format, OpenOptions, Protection};

        let locked = encrypted_pdf(b"sesame-4821");
        let right = OpenOptions::default().with_password(Some("sesame-4821".to_string()));
        let wrong = OpenOptions::default().with_password(Some("guess-9977".to_string()));
        for options in [OpenOptions::default(), wrong.clone()] {
            let error = options.open_bytes(&locked, Format::Pdf).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::PasswordRequired);
            assert!(!format!("{error} {error:?}").contains("guess-9977"));
            let info = options
                .open_info_reader(std::io::Cursor::new(&locked), Format::Pdf)
                .unwrap();
            assert_eq!(info.protection(), Protection::PasswordRequired);
            assert_eq!(info.chapter_count(), None);
        }

        // Only what both passwords fail to open counts as locked.
        assert!(super::lock(&locked, Some("sesame-4821")).is_none());
        assert!(matches!(
            super::lock(&locked, None),
            Some(super::Lock::Password)
        ));
        let book = right.open_bytes(&locked, Format::Pdf).unwrap();
        assert!(book.chapters[0].xhtml.contains("Encrypted Hello"));
        let read = right
            .open_reader(std::io::Cursor::new(locked.clone()), Format::Pdf)
            .unwrap();
        assert_eq!(read.title, book.title);
        let info = right
            .open_info_reader(std::io::Cursor::new(&locked), Format::Pdf)
            .unwrap();
        assert_eq!(info.title(), "Empty Password PDF");
        assert_eq!(info.chapter_count(), Some(1));
        assert_eq!(info.protection(), Protection::Unprotected);

        // A file that the empty password opens is not shut by another one.
        assert!(wrong.open_bytes(&encrypted_pdf(b""), Format::Pdf).is_ok());

        let shown = format!("{right:?}");
        // A failure shows no value, as it would hold the password.
        assert!(!shown.contains("sesame-4821"));
        assert!(shown.contains("hidden"));
    }

    #[test]
    fn a_pdf_that_no_password_opens_does_not_ask_for_one() {
        use crate::{ErrorKind, Format, OpenOptions, Protection};

        // The same length keeps the offsets of the cross reference table.
        let mut other = encrypted_pdf(b"secret");
        let at = other.windows(9).position(|w| w == b"/Standard").unwrap();
        other[at..at + 9].copy_from_slice(b"/Unknownn");
        let given = OpenOptions::default().with_password(Some("secret".to_string()));
        for options in [OpenOptions::default(), given] {
            let error = options.open_bytes(&other, Format::Pdf).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::Unsupported, "{error}");
            let info = options
                .open_info_reader(std::io::Cursor::new(&other), Format::Pdf)
                .unwrap();
            assert_eq!(info.protection(), Protection::Drm);
        }

        // The word in a broken file does not make it an encrypted one.
        let broken = b"%PDF-1.7\nstream /Encrypt endstream\n".to_vec();
        let error = OpenOptions::default()
            .open_bytes(&broken, Format::Pdf)
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Unsupported, "{error}");
    }

    #[test]
    fn pdf_facts_read_in_part_agree_with_the_book() {
        use crate::Format;

        let bytes = sample_pdf();
        let info = crate::open_info_reader(std::io::Cursor::new(&bytes), Format::Pdf).unwrap();
        let book = crate::open_bytes(&bytes, Format::Pdf).unwrap().info();
        assert_eq!(info.title(), book.title());
        assert_eq!(info.metadata(), book.metadata());
        assert_eq!(info.chapter_count(), book.chapter_count());
        assert_eq!(info.writing_mode(), book.writing_mode());
        assert_eq!(info.page_progression(), book.page_progression());
        assert_eq!(info.cover(), None);
        assert_eq!(info.is_fixed_layout(), None);
    }
}
