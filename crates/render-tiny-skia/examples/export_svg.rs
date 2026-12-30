//! 本の 1 ページ目を SVG の文書にする。字は輪郭のパス、罫線や背景は図形、画像は `data:` の URL になる。
//!
//! 画像を文書に入れるので、書き出した 1 ファイルだけで表示できる。字はパスなので、SVG の文字としては
//! 選択も検索もできない。組版の結果は、公開の口だけで読んでいる。
//!
//! SVG に無いため省くのは `backdrop-filter`、この見本が省くのは内側の影（`inset`）である。
//!
//! `cargo run -p hayate-kumihan-render-tiny-skia --example export_svg -- [本] [--font 字体] [--out 書き出し先]`

pub mod sample;

use std::collections::HashMap;
use std::fmt::Write as _;

use hayate_kumihan::display::{
    ClipPath, DisplayEffects, FilterFn, GlyphOrientation, Gradient, GradientKind, ImagePlacement,
    ImageRendering, PaintTile, RectView, Shadow, StrokeOrder,
};
use hayate_kumihan::{
    CancelToken, Color, FontId, Fonts, Glyph, GlyphError, GlyphImageKind, ImageHandle, Item, Page,
    PathCommand, Rect, WritingMode,
};
use sample::{Args, Result};

pub fn run(args: &Args) -> Result<()> {
    let (engine, settings) = args.engine()?;
    let mut session = engine.session(args.open()?)?;
    std::fs::create_dir_all(&args.out)?;
    for (mode, name) in [
        (WritingMode::Horizontal, "horizontal.svg"),
        (WritingMode::Vertical, "vertical.svg"),
    ] {
        let settings = settings.clone().with_writing_mode(mode);
        let layout = session.layout(&settings)?;
        let page = layout.pages.first().ok_or("the book has no page")?;
        let path = args.out.join(name);
        std::fs::write(&path, svg(page, session.fonts())?)?;
        println!("wrote {}", path.display());
    }
    Ok(())
}

/// ページを 1 つの SVG の文書にする。
pub fn svg(page: &Page, fonts: &Fonts) -> Result<String> {
    let mut document = Document {
        fonts,
        width: page.width(),
        height: page.height(),
        defs: String::new(),
        body: String::new(),
        outlines: HashMap::new(),
        ids: 0,
    };
    let (width, height) = (page.width(), page.height());
    let background = page.background().unwrap_or(Color::rgb(255, 255, 255));
    writeln!(
        document.body,
        r#"<rect width="{width}" height="{height}" {}/>"#,
        fill(background)
    )?;
    // 項目は描く順に並んでいる。
    for item in page.items() {
        match item {
            // 同じ書式の字は 1 つの項目にまとまっている。飾りの基準は字ごとの箱なので、1 字ずつ書く。
            Item::Glyphs(run) => {
                for glyph in run.glyphs() {
                    document.item(Part::Glyph(glyph))?;
                }
            }
            item => document.item(Part::Other(item))?,
        }
    }
    Ok(format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 {width} {height}" color-interpolation-filters="sRGB">
<defs>
{}</defs>
{}</svg>
"#,
        document.defs, document.body
    ))
}

/// 飾りを掛ける単位。
#[derive(Clone, Copy)]
enum Part<'a> {
    Glyph(Glyph<'a>),
    Other(Item<'a>),
}

/// 同じ輪郭を使い回すための鍵。
type OutlineKey = (FontId, u16, u16, u32);

struct Document<'a> {
    fonts: &'a Fonts,
    width: f32,
    height: f32,
    defs: String,
    body: String,
    outlines: HashMap<OutlineKey, Option<usize>>,
    ids: usize,
}

impl Document<'_> {
    fn id(&mut self) -> usize {
        self.ids += 1;
        self.ids
    }

    /// 項目を、飾りの入れ子で包んで書く。外から、変形と重ね方、マスク、切り抜き、フィルター。
    fn item(&mut self, item: Part<'_>) -> Result<()> {
        let (effects, bounds) = match item {
            Part::Glyph(glyph) => (glyph.effects(), glyph.cell()),
            Part::Other(item) => (item.effects(), item.bounds()),
        };
        let mut open = 0;
        let mut group = |body: &mut String, attributes: String| {
            let _ = writeln!(body, "<g {attributes}>");
            open += 1;
        };
        if effects.transform.is_some() || effects.blend_mode.is_some() {
            let mut attributes = String::new();
            if let Some(m) = effects.transform {
                // 行列は、項目の箱の左上を原点にする。
                let [a, b, c, d, e, f] = m.0;
                let (x, y) = (bounds.x, bounds.y);
                write!(
                    attributes,
                    r#"transform="translate({x} {y}) matrix({a} {b} {c} {d} {e} {f}) translate({} {})" "#,
                    -x, -y
                )?;
            }
            // 字の重ね方は、ページには載らない。
            if let (Some(mode), false) = (effects.blend_mode, matches!(item, Part::Glyph(_))) {
                write!(
                    attributes,
                    r#"style="mix-blend-mode:{}""#,
                    mode.css_keyword()
                )?;
            }
            group(&mut self.body, attributes);
        }
        // 切り抜きとマスクは、基準の箱があればそれで解く。
        let based = effects.reference_box.map_or(bounds, |r| {
            Rect::new(bounds.x + r.x, bounds.y + r.y, r.width, r.height)
        });
        if let Some(gradient) = &effects.mask {
            let id = self.mask(based, effects.mask_luminance, |document| {
                document.gradient(&rect_path(based, [0.0; 4]), based, gradient)
            })?;
            group(&mut self.body, format!(r#"mask="url(#i{id})""#));
        }
        if let Some(image) = &effects.mask_image {
            let id = self.mask(based, effects.mask_luminance, |document| {
                document.image_in(based, image, None, ImageRendering::Auto)
            })?;
            group(&mut self.body, format!(r#"mask="url(#i{id})""#));
        }
        if let Some(clip) = &effects.clip {
            let id = self.clip(based, clip)?;
            group(&mut self.body, format!(r#"clip-path="url(#i{id})""#));
        }
        for shadow in effects.shadow.iter().rev().filter(|s| !s.inset) {
            self.shadow(item, *shadow)?;
        }
        if !effects.filter.is_empty() {
            let functions: Vec<String> = effects.filter.iter().filter_map(filter).collect();
            group(
                &mut self.body,
                format!(r#"style="filter:{}""#, functions.join(" ")),
            );
        }
        match item {
            Part::Glyph(glyph) => self.glyph(glyph, glyph.color(), effects)?,
            Part::Other(Item::Rect(rect)) => self.rect(rect)?,
            Part::Other(Item::Image(image)) => self.image(image)?,
            _ => {}
        }
        for _ in 0..open {
            self.body.push_str("</g>\n");
        }
        Ok(())
    }

    fn glyph(&mut self, glyph: Glyph<'_>, color: Color, effects: &DisplayEffects) -> Result<()> {
        let Some(id) = self.outline(glyph)? else {
            return Ok(());
        };
        let Some(id) = id else {
            return self.bitmap_glyph(glyph, color);
        };
        let outline = self.fonts.glyph_outline(glyph)?;
        let Some(outline) = outline else {
            return Ok(());
        };
        let [a, b, c, d, e, f] = glyph.outline_transform(&outline).0;
        write!(
            self.body,
            r##"<use href="#i{id}" transform="matrix({a} {b} {c} {d} {e} {f})" {}"##,
            fill(color)
        )?;
        if let Some(stroke) = effects.stroke {
            // 線の太さはページの単位なので、字の大きさで伸ばされる前の値にする。
            write!(
                self.body,
                r#" stroke="{}" stroke-opacity="{}" stroke-width="{}" stroke-linejoin="round""#,
                rgb(stroke.color),
                f32::from(stroke.color.a) / 255.0,
                stroke.width / glyph.font_size()
            )?;
            if stroke.order == StrokeOrder::BelowFill {
                self.body.push_str(r#" paint-order="stroke""#);
            }
        }
        self.body.push_str("/>\n");
        Ok(())
    }

    /// 字形の輪郭を定義に 1 度だけ書き、番号を返す。描く物の無い字（空白）は `None`、輪郭の無い字
    /// （絵文字）は `Some(None)`。
    fn outline(&mut self, glyph: Glyph<'_>) -> Result<Option<Option<usize>>> {
        let key = (
            glyph.font(),
            glyph.glyph_id(),
            glyph.weight().0,
            glyph.flags().bits(),
        );
        if let Some(&known) = self.outlines.get(&key) {
            return Ok(Some(known));
        }
        let outline = match self.fonts.glyph_outline(glyph) {
            Ok(Some(outline)) => outline,
            Ok(None) => return Ok(None),
            Err(GlyphError::NoOutline) => {
                self.outlines.insert(key, None);
                return Ok(Some(None));
            }
            Err(error) => return Err(error.into()),
        };
        let mut path = String::new();
        for command in outline.commands() {
            match *command {
                PathCommand::MoveTo(p) => write!(path, "M{} {}", p.x, p.y)?,
                PathCommand::LineTo(p) => write!(path, "L{} {}", p.x, p.y)?,
                PathCommand::QuadTo(c, p) => write!(path, "Q{} {} {} {}", c.x, c.y, p.x, p.y)?,
                PathCommand::CurveTo(c, d, p) => {
                    write!(path, "C{} {} {} {} {} {}", c.x, c.y, d.x, d.y, p.x, p.y)?
                }
                PathCommand::Close => path.push('Z'),
                _ => return Err("an unknown path command".into()),
            }
        }
        let id = self.id();
        writeln!(self.defs, r#"<path id="i{id}" d="{path}"/>"#)?;
        self.outlines.insert(key, Some(id));
        Ok(Some(Some(id)))
    }

    /// 絵文字のように輪郭の無い字は、画素の画像にして置く。
    fn bitmap_glyph(&mut self, glyph: Glyph<'_>, color: Color) -> Result<()> {
        const SCALE: f32 = 4.0;
        let Some(image) = self.fonts.glyph_image(glyph, SCALE)? else {
            return Ok(());
        };
        let rgba: Vec<u8> = match image.kind {
            GlyphImageKind::Color => image
                .data()
                .as_chunks::<4>()
                .0
                .iter()
                .flat_map(|&p| premultiplied(p))
                .collect(),
            _ => image
                .data()
                .iter()
                .flat_map(|&cover| {
                    let alpha = u32::from(color.a) * u32::from(cover) / 255;
                    premultiplied([color.r, color.g, color.b, alpha as u8])
                })
                .collect(),
        };
        let url = png_url(rgba, image.width, image.height)?;
        let at = glyph.image_position(&image);
        let (x, y) = (at.x / SCALE, at.y / SCALE);
        let (w, h) = (image.width as f32 / SCALE, image.height as f32 / SCALE);
        // `image_position` は回した後の左上を返すので、回してからそこへ置く。
        let place = match glyph.orientation() {
            GlyphOrientation::Sideways | GlyphOrientation::TurnedRight => {
                format!("matrix(0 1 -1 0 {} {y})", x + h)
            }
            GlyphOrientation::TurnedLeft => format!("matrix(0 -1 1 0 {x} {})", y + w),
            _ => format!("translate({x} {y})"),
        };
        writeln!(
            self.body,
            r#"<image width="{w}" height="{h}" transform="{place}" href="{url}"/>"#
        )?;
        Ok(())
    }

    fn rect(&mut self, rect: RectView<'_>) -> Result<()> {
        let area = rect.rect();
        let path = rect_path(area, rect.corner_radii());
        match &rect.effects().gradient {
            Some(gradient) => match rect.effects().tile {
                Some(tile) => self.tiled(&path, area, tile, |document, one| {
                    document.gradient(&rect_path(one, [0.0; 4]), one, gradient)
                }),
                None => self.gradient(&path, area, gradient),
            },
            None => {
                writeln!(self.body, r#"<path d="{path}" {}/>"#, fill(rect.color()))?;
                Ok(())
            }
        }
    }

    /// `shape` を、`paint` が 1 枚の大きさに描いた物を並べた模様で塗る。`area` は項目の矩形。
    fn tiled(
        &mut self,
        shape: &str,
        area: Rect,
        tile: PaintTile,
        paint: impl FnOnce(&mut Self, Rect) -> Result<()>,
    ) -> Result<()> {
        let one = tile.rect;
        if !(one.width > 0.0 && one.height > 0.0) {
            return Ok(());
        }
        // 1 枚だけの向きは、次の 1 枚が項目に届かない間隔にする。
        let far = |start: f32, length: f32, size: f32| 2.0 * (start.abs() + length + size);
        let step = |step: Option<f32>, far: f32| step.filter(|&s| s > 0.0).unwrap_or(far);
        let width = step(tile.step_x, far(one.x, area.width, one.width));
        let height = step(tile.step_y, far(one.y, area.height, one.height));
        let body = std::mem::take(&mut self.body);
        paint(self, Rect::new(0.0, 0.0, one.width, one.height))?;
        let painted = std::mem::replace(&mut self.body, body);
        let id = self.id();
        writeln!(
            self.defs,
            r#"<pattern id="i{id}" patternUnits="userSpaceOnUse" x="{}" y="{}" width="{width}" height="{height}">
{painted}</pattern>"#,
            area.x + one.x,
            area.y + one.y
        )?;
        writeln!(self.body, r#"<path d="{shape}" fill="url(#i{id})"/>"#)?;
        Ok(())
    }

    /// `shape`（`area` の中の形）をグラデーションで塗る。位置は、箱の幅と高さを 1 とした割合で決まる。
    fn gradient(&mut self, shape: &str, area: Rect, gradient: &Gradient) -> Result<()> {
        let first = gradient.stops.first().map_or(0.0, |stop| stop.0);
        let last = gradient.stops.last().map_or(1.0, |stop| stop.0);
        let span = (last - first).max(1e-6);
        let id = self.id();
        match gradient.kind {
            GradientKind::Linear { angle_deg } => {
                let (dx, dy) = (angle_deg.to_radians().sin(), -angle_deg.to_radians().cos());
                // 繰り返すときは、最初の色から最後の色までを 1 回分にする。
                let (from, to) = if gradient.repeating {
                    (first, last)
                } else {
                    (0.0, 1.0)
                };
                let at = |t: f32| (0.5 + dx * (t - 0.5), 0.5 + dy * (t - 0.5));
                let ((x1, y1), (x2, y2)) = (at(from), at(to));
                writeln!(
                    self.defs,
                    r#"<linearGradient id="i{id}" x1="{x1}" y1="{y1}" x2="{x2}" y2="{y2}" spreadMethod="{}">"#,
                    if gradient.repeating { "repeat" } else { "pad" }
                )?;
                for &(offset, color) in &gradient.stops {
                    let offset = if gradient.repeating {
                        (offset - first) / span
                    } else {
                        offset
                    };
                    self.stop(offset, color)?;
                }
                self.defs.push_str("</linearGradient>\n");
            }
            GradientKind::Radial { cx, cy, radius } if !gradient.repeating => {
                writeln!(
                    self.defs,
                    r#"<radialGradient id="i{id}" cx="{cx}" cy="{cy}" r="{radius}">"#
                )?;
                for &(offset, color) in &gradient.stops {
                    self.stop(offset, color)?;
                }
                self.defs.push_str("</radialGradient>\n");
            }
            // 繰り返す円と扇形は、SVG に同じ物が無いので、色を引いて細かい形に分けて塗る。
            _ => return self.sampled(shape, area, gradient),
        }
        writeln!(self.body, r#"<path d="{shape}" fill="url(#i{id})"/>"#)?;
        Ok(())
    }

    fn stop(&mut self, offset: f32, color: Color) -> Result<()> {
        writeln!(
            self.defs,
            r#"<stop offset="{offset}" stop-color="{}" stop-opacity="{}"/>"#,
            rgb(color),
            f32::from(color.a) / 255.0
        )?;
        Ok(())
    }

    /// グラデーションの中心のまわりを、扇形（`conic`）か輪（`radial`）に分け、それぞれを 1 色で塗る。
    fn sampled(&mut self, shape: &str, area: Rect, gradient: &Gradient) -> Result<()> {
        const PARTS: u16 = 360;
        let clip = self.id();
        writeln!(
            self.defs,
            r#"<clipPath id="i{clip}"><path d="{shape}"/></clipPath>"#
        )?;
        // 細い形の境がぼけて下の色が透けないように、縁をぼかさない。
        writeln!(
            self.body,
            r#"<g clip-path="url(#i{clip})" shape-rendering="crispEdges">"#
        )?;
        let at = |fx: f32, fy: f32| (area.x + fx * area.width, area.y + fy * area.height);
        match gradient.kind {
            GradientKind::Conic { cx, cy, .. } => {
                // 半径は、箱のどの角よりも遠くまで届く長さ。
                let far = 2.0 + cx.abs() + cy.abs();
                let point = |turn: f32, reach: f32| {
                    let angle = turn * std::f32::consts::TAU;
                    (cx + angle.sin() * reach, cy - angle.cos() * reach)
                };
                for part in 0..PARTS {
                    let (from, to) = (
                        f32::from(part) / f32::from(PARTS),
                        f32::from(part + 1) / f32::from(PARTS),
                    );
                    let (mx, my) = point((from + to) / 2.0, 0.25);
                    let (ox, oy) = at(cx, cy);
                    let (ax, ay) = point(from, far);
                    let (ax, ay) = at(ax, ay);
                    // 隣の形との境に下の色が透けないように、少し重ねる。
                    let (bx, by) = point(to + 0.5 / f32::from(PARTS), far);
                    let (bx, by) = at(bx, by);
                    writeln!(
                        self.body,
                        r#"<path d="M{ox} {oy}L{ax} {ay}L{bx} {by}Z" {}/>"#,
                        fill(gradient.sample(mx, my))
                    )?;
                }
            }
            GradientKind::Radial { cx, cy, .. } => {
                let far = 1.5 + cx.abs() + cy.abs();
                let (ox, oy) = at(cx, cy);
                // 外の輪から描き、内の輪を重ねる。
                for part in (0..PARTS).rev() {
                    let outer = far * f32::from(part + 1) / f32::from(PARTS);
                    let middle = far * (f32::from(part) + 0.5) / f32::from(PARTS);
                    writeln!(
                        self.body,
                        r#"<ellipse cx="{ox}" cy="{oy}" rx="{}" ry="{}" {}/>"#,
                        outer * area.width,
                        outer * area.height,
                        fill(gradient.sample(cx + middle, cy))
                    )?;
                }
            }
            _ => return Err("an unknown gradient".into()),
        }
        self.body.push_str("</g>\n");
        Ok(())
    }

    fn image(&mut self, image: &ImagePlacement) -> Result<()> {
        let area = image.rect();
        let radius = image
            .corner_radius()
            .min(area.width / 2.0)
            .min(area.height / 2.0);
        let rounded = radius > 0.5;
        if rounded {
            let id = self.id();
            writeln!(
                self.defs,
                r#"<clipPath id="i{id}"><path d="{}"/></clipPath>"#,
                rect_path(area, [radius; 4])
            )?;
            writeln!(self.body, r#"<g clip-path="url(#i{id})">"#)?;
        }
        let (picture, crop, rendering) = (image.image(), image.crop(), image.image_rendering());
        match image.effects().tile {
            Some(tile) => self.tiled(&rect_path(area, [0.0; 4]), area, tile, |document, one| {
                document.image_in(one, picture, crop, rendering)
            })?,
            None => self.image_in(area, picture, crop, rendering)?,
        }
        if rounded {
            self.body.push_str("</g>\n");
        }
        Ok(())
    }

    /// 画像の `crop`（無ければ全体）を `area` に伸ばして置く。
    fn image_in(
        &mut self,
        area: Rect,
        image: &ImageHandle,
        crop: Option<Rect>,
        rendering: ImageRendering,
    ) -> Result<()> {
        let (width, height) = (image.width() as f32, image.height() as f32);
        let from = crop.unwrap_or(Rect::new(0.0, 0.0, width, height));
        let url = image_url(image)?;
        let style = match rendering {
            ImageRendering::Pixelated => r#" style="image-rendering:pixelated""#,
            _ => "",
        };
        writeln!(
            self.body,
            r#"<svg x="{}" y="{}" width="{}" height="{}" viewBox="{} {} {} {}" preserveAspectRatio="none"><image width="{width}" height="{height}" preserveAspectRatio="none" href="{url}"{style}/></svg>"#,
            area.x, area.y, area.width, area.height, from.x, from.y, from.width, from.height
        )?;
        Ok(())
    }

    /// `paint` が書いた形を、明るさと不透明度で隠し方にするマスク。
    fn mask(
        &mut self,
        area: Rect,
        luminance: bool,
        paint: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<usize> {
        let id = self.id();
        let body = std::mem::take(&mut self.body);
        paint(self)?;
        let painted = std::mem::replace(&mut self.body, body);
        // SVG の `<mask>` は明るさで隠すのが既定。
        let kind = if luminance { "luminance" } else { "alpha" };
        writeln!(
            self.defs,
            r#"<mask id="i{id}" style="mask-type:{kind}" maskUnits="userSpaceOnUse" x="{}" y="{}" width="{}" height="{}">
{painted}</mask>"#,
            area.x, area.y, area.width, area.height
        )?;
        Ok(id)
    }

    fn clip(&mut self, area: Rect, clip: &ClipPath) -> Result<usize> {
        let Rect {
            x,
            y,
            width: w,
            height: h,
        } = area;
        let shape = match clip {
            ClipPath::Inset {
                top,
                right,
                bottom,
                left,
                radius,
            } => {
                let inner = Rect::new(
                    x + left.resolve(w),
                    y + top.resolve(h),
                    (w - left.resolve(w) - right.resolve(w)).max(0.0),
                    (h - top.resolve(h) - bottom.resolve(h)).max(0.0),
                );
                format!(r#"<path d="{}"/>"#, rect_path(inner, [*radius; 4]))
            }
            ClipPath::Circle { radius, cx, cy } => format!(
                r#"<circle cx="{}" cy="{}" r="{}"/>"#,
                x + cx.resolve(w),
                y + cy.resolve(h),
                radius.resolve(w.hypot(h) / std::f32::consts::SQRT_2)
            ),
            ClipPath::Ellipse { rx, ry, cx, cy } => format!(
                r#"<ellipse cx="{}" cy="{}" rx="{}" ry="{}"/>"#,
                x + cx.resolve(w),
                y + cy.resolve(h),
                rx.resolve(w),
                ry.resolve(h)
            ),
            ClipPath::Polygon(points) | ClipPath::EvenOddPolygon(points) => {
                let points: Vec<String> = points
                    .iter()
                    .map(|(a, b)| format!("{},{}", x + a.resolve(w), y + b.resolve(h)))
                    .collect();
                let rule = match clip {
                    ClipPath::EvenOddPolygon(_) => "evenodd",
                    _ => "nonzero",
                };
                format!(
                    r#"<polygon clip-rule="{rule}" points="{}"/>"#,
                    points.join(" ")
                )
            }
            ClipPath::PageRect { x, y, w, h } => {
                format!(r#"<rect x="{x}" y="{y}" width="{w}" height="{h}"/>"#)
            }
            _ => return Err("an unknown clip shape".into()),
        };
        let id = self.id();
        writeln!(self.defs, r#"<clipPath id="i{id}">{shape}</clipPath>"#)?;
        Ok(id)
    }

    /// `box-shadow` と `text-shadow` の外側の影。
    fn shadow(&mut self, item: Part<'_>, shadow: Shadow) -> Result<()> {
        let blur = self.id();
        writeln!(
            self.defs,
            r#"<filter id="i{blur}" filterUnits="userSpaceOnUse" x="{}" y="{}" width="{}" height="{}"><feGaussianBlur stdDeviation="{}"/></filter>"#,
            -self.width,
            -self.height,
            self.width * 3.0,
            self.height * 3.0,
            shadow.blur / 2.0
        )?;
        writeln!(
            self.body,
            r#"<g transform="translate({} {})" filter="url(#i{blur})">"#,
            shadow.dx, shadow.dy
        )?;
        match item {
            Part::Glyph(glyph) => {
                self.glyph(glyph, shadow.color, &DisplayEffects::default())?;
            }
            Part::Other(item) => {
                let area = item.bounds();
                let spread = shadow.spread;
                let grown = Rect::new(
                    area.x - spread,
                    area.y - spread,
                    (area.width + spread * 2.0).max(0.0),
                    (area.height + spread * 2.0).max(0.0),
                );
                let radii = match item {
                    Item::Rect(rect) => rect.corner_radii(),
                    Item::Image(image) => [image.corner_radius(); 4],
                    _ => [0.0; 4],
                };
                writeln!(
                    self.body,
                    r#"<path d="{}" {}/>"#,
                    rect_path(grown, radii),
                    fill(shadow.color)
                )?;
            }
        }
        self.body.push_str("</g>\n");
        Ok(())
    }
}

fn filter(filter: &FilterFn) -> Option<String> {
    Some(match *filter {
        FilterFn::Blur(radius) => format!("blur({radius}px)"),
        FilterFn::Brightness(v) => format!("brightness({v})"),
        FilterFn::Contrast(v) => format!("contrast({v})"),
        FilterFn::Grayscale(v) => format!("grayscale({v})"),
        FilterFn::Sepia(v) => format!("sepia({v})"),
        FilterFn::Saturate(v) => format!("saturate({v})"),
        FilterFn::HueRotate(v) => format!("hue-rotate({v}deg)"),
        FilterFn::Invert(v) => format!("invert({v})"),
        FilterFn::Opacity(v) => format!("opacity({v})"),
        FilterFn::DropShadow(s) => format!(
            "drop-shadow({}px {}px {}px rgba({},{},{},{}))",
            s.dx,
            s.dy,
            s.blur,
            s.color.r,
            s.color.g,
            s.color.b,
            f32::from(s.color.a) / 255.0
        ),
        _ => return None,
    })
}

fn rgb(color: Color) -> String {
    format!("#{:02x}{:02x}{:02x}", color.r, color.g, color.b)
}

/// 塗りの色の属性。
fn fill(color: Color) -> String {
    let alpha = f32::from(color.a) / 255.0;
    format!(r#"fill="{}" fill-opacity="{alpha}""#, rgb(color))
}

/// 角の丸い四角のパス。半径は左上・右上・右下・左下の順。
fn rect_path(area: Rect, radii: [f32; 4]) -> String {
    let Rect {
        x,
        y,
        width: w,
        height: h,
    } = area;
    let [a, b, c, d] = radii.map(|r| r.min(w / 2.0).min(h / 2.0).max(0.0));
    let (right, bottom) = (x + w, y + h);
    format!(
        "M{} {y}H{}A{b} {b} 0 0 1 {right} {}V{}A{c} {c} 0 0 1 {} {bottom}H{}A{d} {d} 0 0 1 {x} {}V{}A{a} {a} 0 0 1 {} {y}Z",
        x + a,
        right - b,
        y + b,
        bottom - c,
        right - c,
        x + d,
        bottom - d,
        y + a,
        x + a,
    )
}

/// 本の画像のファイルをそのまま `data:` の URL にする。SVG は、本の画像を中に入れた 1 つの文書に
/// する。向きを掛ける必要のある画像と、本の画像と字の両方を持つ SVG（字を組む字体が、受け取った
/// 側と違う）は、画素にして PNG にする。
fn image_url(image: &ImageHandle) -> Result<String> {
    if let Some(file) = image.encoded()? {
        let has = |tag: &[u8]| file.bytes.windows(tag.len()).any(|w| w == tag);
        if file.media_type == "image/svg+xml" {
            if !(has(b"<text") && (has(b"<image") || has(b"eImage"))) {
                if let Some(svg) = image.self_contained_svg(&CancelToken::new())? {
                    return Ok(data_url("image/svg+xml", &svg.bytes));
                }
            }
        } else if matches!(
            file.media_type,
            "image/png" | "image/jpeg" | "image/gif" | "image/webp"
        ) && file.exif_orientation == 1
        {
            return Ok(data_url(file.media_type, &file.bytes));
        }
    }
    let pixels = image.decode()?;
    png_url(
        pixels.to_rgba().into_owned(),
        pixels.width(),
        pixels.height(),
    )
}

/// 不透明度を掛けた RGBA の画素を PNG にする。
fn png_url(rgba: Vec<u8>, width: u32, height: u32) -> Result<String> {
    let size = tiny_skia::IntSize::from_wh(width, height).ok_or("an empty image")?;
    let pixmap = tiny_skia::Pixmap::from_vec(rgba, size).ok_or("the pixels do not fit")?;
    Ok(data_url("image/png", &pixmap.encode_png()?))
}

fn premultiplied([r, g, b, a]: [u8; 4]) -> [u8; 4] {
    let scale = |c: u8| (u32::from(c) * u32::from(a) / 255) as u8;
    [scale(r), scale(g), scale(b), a]
}

/// `data:` の URL（base64）。
fn data_url(media_type: &str, bytes: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut url = format!("data:{media_type};base64,");
    url.reserve(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let mut group = [0u8; 3];
        group[..chunk.len()].copy_from_slice(chunk);
        let value = u32::from_be_bytes([0, group[0], group[1], group[2]]);
        for i in 0..4 {
            if i <= chunk.len() {
                url.push(DIGITS[(value >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                url.push('=');
            }
        }
    }
    url
}

fn main() -> Result<()> {
    run(&Args::from_env()?)
}
