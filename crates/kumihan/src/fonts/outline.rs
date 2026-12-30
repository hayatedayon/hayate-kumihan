//! 字形の輪郭。画素にしないで描く利用者（PDF の書き出し、GPU、印刷）のためのもの。

use std::sync::Arc;

use swash::zeno::Command;

use super::paint::{has_color_layers, plain_outline, PaintKey};
use super::{drawn_weight, render_font, FontState, Fonts, GlyphError};
use crate::display::{EffectsRef, Glyph, GlyphPlacement, Point, Rect};

/// 1 つの字形の輪郭の命令の上限。本物の字形は、多くても数千。
const MAX_OUTLINE_COMMANDS: usize = 65_536;

/// One step of the path of a glyph outline. The coordinates are in ems (1.0 is
/// the font size), down is positive, and the origin is the point of the
/// baseline where the glyph starts.
///
/// New steps may be added in a minor release, so a `match` needs a wildcard
/// arm.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum PathCommand {
    /// Start a new contour here.
    MoveTo(Point),
    /// A straight line to here.
    LineTo(Point),
    /// A quadratic Bézier curve: the control point, then the end.
    QuadTo(Point, Point),
    /// A cubic Bézier curve: the two control points, then the end.
    CurveTo(Point, Point, Point),
    /// Close the contour.
    Close,
}

/// The outline of a glyph, from [`Fonts::glyph_outline`]: the path to fill
/// with the nonzero rule, in ems. It does not depend on the font size, so one
/// outline serves every size of the glyph. Where it goes on the page, and at
/// what size, is [`Glyph::outline_transform`].
#[derive(Debug, Clone)]
pub struct GlyphOutline {
    commands: Arc<[PathCommand]>,
    min: Point,
    max: Point,
}

impl PartialEq for GlyphOutline {
    fn eq(&self, other: &Self) -> bool {
        self.min == other.min
            && self.max == other.max
            && (Arc::ptr_eq(&self.commands, &other.commands) || self.commands == other.commands)
    }
}

impl GlyphOutline {
    /// The steps of the path, contour by contour.
    pub fn commands(&self) -> &[PathCommand] {
        &self.commands
    }

    /// The smallest box that holds the path, curves included (not the box of
    /// their control points), in the units of the outline.
    pub fn bounds(&self) -> Rect {
        Rect::new(
            self.min.x,
            self.min.y,
            self.max.x - self.min.x,
            self.max.y - self.min.y,
        )
    }

    /// 1 em が `em` 単位の swash の命令（上が正）を、em 単位で下が正の列にする。線も曲線も
    /// 無ければ `None`。
    pub(super) fn from_commands(
        source: impl IntoIterator<Item = Command>,
        em: f32,
    ) -> Result<Option<Self>, GlyphError> {
        let mut commands = Vec::new();
        let mut extent = Extent::new();
        let mut finite = true;
        let mut at = |v: swash::zeno::Vector| {
            let point = Point {
                x: v.x / em,
                y: -v.y / em,
            };
            finite &= point.x.is_finite() && point.y.is_finite();
            point
        };
        let mut pen = Point { x: 0.0, y: 0.0 };
        let mut start = pen;
        let mut draws = false;
        for command in source {
            if commands.len() >= MAX_OUTLINE_COMMANDS {
                return Err(GlyphError::TooLarge);
            }
            let command = match command {
                Command::MoveTo(a) => PathCommand::MoveTo(at(a)),
                Command::LineTo(a) => PathCommand::LineTo(at(a)),
                Command::QuadTo(a, b) => PathCommand::QuadTo(at(a), at(b)),
                Command::CurveTo(a, b, c) => PathCommand::CurveTo(at(a), at(b), at(c)),
                Command::Close => PathCommand::Close,
            };
            match command {
                PathCommand::MoveTo(end) => {
                    start = end;
                    pen = end;
                    extent.add(end);
                }
                PathCommand::LineTo(end) => {
                    draws = true;
                    pen = end;
                    extent.add(end);
                }
                PathCommand::QuadTo(c, end) => {
                    draws = true;
                    extent.add_quad(pen, c, end);
                    pen = end;
                }
                PathCommand::CurveTo(c, d, end) => {
                    draws = true;
                    extent.add_cubic(pen, c, d, end);
                    pen = end;
                }
                PathCommand::Close => pen = start,
            }
            commands.push(command);
        }
        if !finite {
            return Err(GlyphError::Failed);
        }
        let Extent { min, max } = extent;
        Ok(draws.then(|| Self {
            commands: commands.into(),
            min,
            max,
        }))
    }
}

/// 道の通る点の範囲。
struct Extent {
    min: Point,
    max: Point,
}

impl Extent {
    fn new() -> Self {
        Self {
            min: Point {
                x: f32::INFINITY,
                y: f32::INFINITY,
            },
            max: Point {
                x: f32::NEG_INFINITY,
                y: f32::NEG_INFINITY,
            },
        }
    }

    fn add(&mut self, p: Point) {
        self.min.x = self.min.x.min(p.x);
        self.min.y = self.min.y.min(p.y);
        self.max.x = self.max.x.max(p.x);
        self.max.y = self.max.y.max(p.y);
    }

    /// 2 次の曲線の端と、向きが変わる所を足す。
    fn add_quad(&mut self, a: Point, c: Point, b: Point) {
        self.add(b);
        let point = |t: f32| {
            let s = 1.0 - t;
            Point {
                x: s * s * a.x + 2.0 * s * t * c.x + t * t * b.x,
                y: s * s * a.y + 2.0 * s * t * c.y + t * t * b.y,
            }
        };
        for (p0, p1, p2) in [(a.x, c.x, b.x), (a.y, c.y, b.y)] {
            let t = (p0 - p1) / (p0 - 2.0 * p1 + p2);
            if t > 0.0 && t < 1.0 {
                self.add(point(t));
            }
        }
    }

    /// 3 次の曲線の端と、向きが変わる所を足す。
    fn add_cubic(&mut self, a: Point, c: Point, d: Point, b: Point) {
        self.add(b);
        let point = |t: f32| {
            let s = 1.0 - t;
            let (w, x, y, z) = (s * s * s, 3.0 * s * s * t, 3.0 * s * t * t, t * t * t);
            Point {
                x: w * a.x + x * c.x + y * d.x + z * b.x,
                y: w * a.y + x * c.y + y * d.y + z * b.y,
            }
        };
        for (p0, p1, p2, p3) in [(a.x, c.x, d.x, b.x), (a.y, c.y, d.y, b.y)] {
            // 微分は qa·t² + qb·t + qc（3 で割った形）。
            let qa = -p0 + 3.0 * p1 - 3.0 * p2 + p3;
            let qb = 2.0 * (p0 - 2.0 * p1 + p2);
            let qc = p1 - p0;
            let mut roots = [f32::NAN; 2];
            if qa.abs() < 1e-6 {
                roots[0] = -qc / qb;
            } else {
                let under = qb * qb - 4.0 * qa * qc;
                if under >= 0.0 {
                    let root = under.sqrt();
                    roots = [(-qb + root) / (2.0 * qa), (-qb - root) / (2.0 * qa)];
                }
            }
            for t in roots {
                if t > 0.0 && t < 1.0 {
                    self.add(point(t));
                }
            }
        }
    }
}

impl Fonts {
    /// The outline of a glyph in ems, for a renderer that draws vectors (a PDF
    /// writer, a GPU, a printer) instead of the pixels of
    /// [`Fonts::glyph_image`]. Put it on the page with
    /// [`Glyph::outline_transform`], which also scales it to the font
    /// size.
    ///
    /// The outline is not hinted, and has the weight of the glyph and the slant
    /// of a face without italics already in it. It depends only on the font,
    /// the glyph number, the weight and the flags of the glyph, not on its size
    /// or place, so a PDF writer can define it once for all the places with the
    /// same values. It is not remembered inside: every call makes it again.
    ///
    /// Fill it with the [color](Glyph::color) of the glyph and the
    /// nonzero rule. Shadows, underlines and the other
    /// [effects](Glyph::effects) are not part of it: draw them
    /// yourself. For a [stroke](crate::DisplayEffects::stroke), place the path
    /// with [`Glyph::outline_transform`] and then draw a line of
    /// [`TextStroke::width`](crate::TextStroke::width) along it with round
    /// joins (if the line is drawn before the transform is applied, its width
    /// is `width / font_size`), over the fill or under it as
    /// [`TextStroke::order`](crate::TextStroke::order) says. In PDF that is
    /// `1 j` and `B`, or `S` then `f`. For glyphs shown as text, the
    /// rendering mode `2 Tr` with `w` draws the line over the fill.
    ///
    /// Returns `Ok(None)` when there is nothing to draw (a space).
    ///
    /// ```
    /// use hayate_kumihan::{Book, Engine, Item, LayoutSettings, PathCommand};
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut engine = Engine::new();
    /// # engine.load_user_font_bytes(include_bytes!(concat!(
    /// #     env!("CARGO_MANIFEST_DIR"),
    /// #     "/tests/fonts/HayateTestSerif.ttf"
    /// # )))?;
    /// let book = Book::from_html("<p>永い</p>", "title")?;
    /// let pages = engine.session(&book)?.layout(&LayoutSettings::default())?.pages;
    /// let runs = pages[0].items().filter_map(|item| match item {
    ///     Item::Glyphs(run) => Some(run),
    ///     _ => None,
    /// });
    /// for glyph in runs.flat_map(|run| run.glyphs()) {
    ///     let Some(outline) = engine.fonts().glyph_outline(glyph)? else {
    ///         continue;
    ///     };
    ///     let place = glyph.outline_transform(&outline);
    ///     for command in outline.commands() {
    ///         match *command {
    ///             PathCommand::MoveTo(to) => {
    ///                 let at = place.apply((to.x, to.y));
    ///                 // Start a path of your drawing surface at (at.x, at.y).
    /// #               assert!(at.x.is_finite() && at.y.is_finite());
    ///             }
    ///             // ...the lines, the curves and the closing alike.
    ///             _ => {}
    ///         }
    ///     }
    /// }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// [`GlyphError::NoOutline`] for a glyph drawn from colour layers or a
    /// bitmap (an emoji): draw it with [`Fonts::glyph_image`] instead.
    /// [`GlyphError::UnknownFont`] when the font is not in these `Fonts`,
    /// [`GlyphError::TooLarge`] when the path has more than 65,536 steps, and
    /// [`GlyphError::Failed`] when the font could not give the outline.
    pub fn glyph_outline(&self, glyph: Glyph<'_>) -> Result<Option<GlyphOutline>, GlyphError> {
        let glyph = glyph.placement();
        // 本が選んだ字形の番号と太さを字体のコードに渡すので、パニックは字形の失敗にする。
        crate::book::guarded(
            || Err(GlyphError::Failed),
            || self.glyph_outline_unguarded(glyph),
        )
    }

    fn glyph_outline_unguarded<E: EffectsRef>(
        &self,
        glyph: &GlyphPlacement<E>,
    ) -> Result<Option<GlyphOutline>, GlyphError> {
        // 持ち手は、ロックより後に落ちるように先に置く。
        let held;
        let mut state = self.lock();
        held = state.held(glyph.font_id.0);
        let FontState {
            system,
            scaling,
            render_fonts,
            ..
        } = &mut *state;
        #[cfg(test)]
        crate::book::fault::check("glyph_outline");
        let Some(font) = render_font(system, render_fonts, held.as_deref(), glyph.font_id.0)?
        else {
            return Err(GlyphError::Failed);
        };
        if has_color_layers(font, glyph.glyph_id) {
            return Err(GlyphError::NoOutline);
        }
        let weight = drawn_weight(Some(font), glyph);
        let key = PaintKey::new(glyph.font_id.0, glyph.glyph_id, weight, glyph.flags());
        let never = || false;
        let mut gate = super::outline_cost::Gate::new(
            &mut scaling.costs,
            font,
            glyph.font_id.0,
            weight,
            &never,
        );
        plain_outline(
            &mut scaling.context,
            &mut scaling.outline,
            font,
            key,
            &mut gate,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::display::DisplayItem;
    use crate::{Book, Engine, FontId, GlyphFlags, GlyphImage, LayoutSettings};

    const SERIF: &[u8] = include_bytes!("../../tests/fonts/HayateTestSerif.ttf");
    const COLOR: &[u8] = include_bytes!("../../tests/fonts/HayateTestColor.ttf");
    const BITMAP: &[u8] = include_bytes!("../../tests/fonts/HayateTestBitmapPng.ttf");

    fn glyphs(font: &[u8], html: &str) -> (Engine, Vec<GlyphPlacement>) {
        let mut engine = Engine::builder().system_fonts(false).build();
        let family = engine
            .load_user_font_bytes(font)
            .unwrap()
            .families
            .remove(0);
        let settings = LayoutSettings {
            font_family: family,
            font_size: 40.0,
            ..LayoutSettings::default()
        };
        let book = Book::from_html(html, "t").unwrap();
        let pages = engine
            .session(book)
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages;
        let glyphs = pages
            .iter()
            .flat_map(|page| page.items.iter())
            .filter_map(|item| match item {
                DisplayItem::Glyph(g) => Some(g.clone()),
                _ => None,
            })
            .collect();
        (engine, glyphs)
    }

    /// 画像の墨がページの上で占める範囲（左、上、右、下）。画像そのものは制御点の範囲で
    /// 作るので、墨より広いことがある。
    fn image_box(glyph: &GlyphPlacement, image: &GlyphImage) -> [f32; 4] {
        let at = glyph.image_position(image);
        let scale = image.scale();
        let (width, height) = (image.width as usize, image.height as usize);
        let mut ink = [usize::MAX, usize::MAX, 0, 0];
        for (n, _) in image.data().iter().enumerate().filter(|(_, a)| **a > 0) {
            let (x, y) = (n % width, n / width);
            // 横倒しの画像は、右に 90 度回して置く。
            let (x, y) = if glyph.rotate_cw() {
                (height - 1 - y, x)
            } else {
                (x, y)
            };
            ink = [
                ink[0].min(x),
                ink[1].min(y),
                ink[2].max(x + 1),
                ink[3].max(y + 1),
            ];
        }
        let [left, top, right, bottom] = ink.map(|v| v as f32);
        [at.x + left, at.y + top, at.x + right, at.y + bottom].map(|v| v / scale)
    }

    fn outline_box(glyph: &GlyphPlacement, outline: &GlyphOutline) -> [f32; 4] {
        let transform = glyph.outline_transform(outline);
        let ink = outline.bounds();
        let a = transform.apply((ink.x, ink.y));
        let b = transform.apply((ink.x + ink.width, ink.y + ink.height));
        [a.x.min(b.x), a.y.min(b.y), a.x.max(b.x), a.y.max(b.y)]
    }

    /// 画像の墨の箱と、輪郭の箱が 0.3 以内で重なるか。
    fn assert_same_box(fonts: &Fonts, glyph: &GlyphPlacement) {
        let image = fonts
            .glyph_image(crate::Glyph::new(glyph), 8.0)
            .unwrap()
            .expect("an image");
        let outline = fonts
            .glyph_outline(crate::Glyph::new(glyph))
            .unwrap()
            .expect("an outline");
        let (image, outline) = (image_box(glyph, &image), outline_box(glyph, &outline));
        for (a, b) in image.iter().zip(outline) {
            assert!((a - b).abs() < 0.3, "{:?}: {image:?} {outline:?}", glyph.ch);
        }
    }

    /// ページの点 (x, y) から 1 以内に、画像の墨があるか。
    fn ink_near(glyph: &GlyphPlacement, image: &GlyphImage, x: f32, y: f32) -> bool {
        let at = glyph.image_position(image);
        let (x, y) = (x - at.x, y - at.y);
        let (width, height) = (image.width as i32, image.height as i32);
        (-2..=2).any(|di| {
            (-2..=2).any(|dj| {
                let (i, j) = (x.floor() as i32 + di, y.floor() as i32 + dj);
                let dx = (i as f32 - x).max(x - (i + 1) as f32).max(0.0);
                let dy = (j as f32 - y).max(y - (j + 1) as f32).max(0.0);
                // 横倒しの画像は、右に 90 度回して置く。
                let (sx, sy) = if glyph.rotate_cw() {
                    (j, height - 1 - i)
                } else {
                    (i, j)
                };
                dx.hypot(dy) <= 1.0
                    && (0..width).contains(&sx)
                    && (0..height).contains(&sy)
                    && image.data()[(sy * width + sx) as usize] > 0
            })
        })
    }

    #[test]
    fn the_points_of_an_outline_land_on_the_ink() {
        let text = "g」永（あゃ、。jy7L<i>g永Lあ</i>";
        let (mut across, mut upright, mut sideways, mut slanted) = (0, 0, 0, 0);
        for mode in ["horizontal-tb", "vertical-rl"] {
            let html = format!("<style>html{{writing-mode:{mode}}}</style><p>{text}</p>");
            let (engine, glyphs) = glyphs(SERIF, &html);
            let fonts = engine.fonts();
            for glyph in &glyphs {
                let Some(outline) = fonts.glyph_outline(crate::Glyph::new(glyph)).unwrap() else {
                    continue;
                };
                let image = fonts
                    .glyph_image(crate::Glyph::new(glyph), 1.0)
                    .unwrap()
                    .expect("an image");
                let place = glyph.outline_transform(&outline);
                for command in outline.commands() {
                    let end = match *command {
                        PathCommand::MoveTo(end)
                        | PathCommand::LineTo(end)
                        | PathCommand::QuadTo(_, end)
                        | PathCommand::CurveTo(_, _, end) => end,
                        PathCommand::Close => continue,
                    };
                    let Point { x, y } = place.apply((end.x, end.y));
                    assert!(
                        ink_near(glyph, &image, x, y),
                        "{mode} {:?} ({x}, {y})",
                        glyph.ch
                    );
                }
                if glyph.flags().contains(GlyphFlags::FAKE_ITALIC) {
                    slanted += 1;
                } else if glyph.rotate_cw() {
                    sideways += 1;
                } else if mode == "vertical-rl" {
                    upright += 1;
                } else {
                    across += 1;
                }
            }
        }
        assert!(
            across > 0 && upright > 0 && sideways > 0 && slanted > 0,
            "{across} {upright} {sideways} {slanted}"
        );
    }

    #[test]
    fn an_outline_lands_where_the_image_does() {
        let text = "あい。、ー—…「」（）Agjy1<i>Ag永</i>ゃっ永";
        let mut sideways = 0;
        for mode in ["horizontal-tb", "vertical-rl"] {
            let html = format!("<style>html{{writing-mode:{mode}}}</style><p>{text}</p>");
            let (engine, glyphs) = glyphs(SERIF, &html);
            let fonts = engine.fonts();
            for glyph in &glyphs {
                if fonts
                    .glyph_outline(crate::Glyph::new(glyph))
                    .unwrap()
                    .is_none()
                {
                    assert_eq!(
                        fonts.glyph_image(crate::Glyph::new(glyph), 8.0),
                        Ok(None),
                        "{:?}",
                        glyph.ch
                    );
                    continue;
                }
                sideways += usize::from(glyph.rotate_cw());
                assert_same_box(fonts, glyph);
            }
        }
        assert!(sideways > 4, "{sideways}");
    }

    #[test]
    fn a_shifted_glyph_and_a_turned_mark_without_an_advance() {
        const OFFSETS: &[u8] = include_bytes!("../../tests/fonts/HayateTestOffsets.ttf");
        let html = "<style>html{writing-mode:vertical-rl}</style><p>あ\u{3099}「A</p>";
        let (engine, glyphs) = glyphs(OFFSETS, html);
        let mut turned = 0;
        for glyph in &glyphs {
            let mut shifted = glyph.clone();
            shifted.offset = [128, -64];
            assert_same_box(engine.fonts(), glyph);
            assert_same_box(engine.fonts(), &shifted);
            if glyph.rotate_cw() {
                turned += 1;
                shifted.cell_h = 0.0;
                assert_same_box(engine.fonts(), &shifted);
            }
        }
        assert!(turned > 0);
    }

    #[test]
    fn one_outline_serves_every_size() {
        let (engine, glyphs) = glyphs(SERIF, "<p>永</p>");
        let outline = engine
            .fonts()
            .glyph_outline(crate::Glyph::new(&glyphs[0]))
            .unwrap()
            .unwrap();
        for size in [1.0, 1.0e6] {
            let mut other = glyphs[0].clone();
            other.font_size = size;
            let same = engine
                .fonts()
                .glyph_outline(crate::Glyph::new(&other))
                .unwrap()
                .unwrap();
            assert_eq!(same, outline);
        }
        let ink = outline.bounds();
        assert!(ink.width > 0.5 && ink.width <= 1.0, "{ink:?}");
    }

    #[test]
    fn what_has_no_outline_says_so_and_a_plain_letter_beside_it_has_one() {
        for font in [COLOR, BITMAP] {
            let (engine, glyphs) = glyphs(font, "<p>\u{1F600}a</p>");
            let results: Vec<_> = glyphs
                .iter()
                .map(|g| {
                    (
                        g.ch,
                        engine
                            .fonts()
                            .glyph_outline(crate::Glyph::new(g))
                            .map(|o| o.is_some()),
                    )
                })
                .collect();
            assert!(
                results
                    .iter()
                    .any(|(_, r)| *r == Err(GlyphError::NoOutline)),
                "{results:?}"
            );
            assert!(results.contains(&('a', Ok(true))), "{results:?}");
        }
    }

    #[test]
    fn a_space_an_unknown_font_and_a_glyph_that_is_not_there() {
        let (engine, glyphs) = glyphs(SERIF, "<p>a b</p>");
        let fonts = engine.fonts();
        let space = glyphs.iter().find(|g| g.ch == ' ').expect("a space");
        assert_eq!(fonts.glyph_outline(crate::Glyph::new(space)), Ok(None));
        let a = glyphs.iter().find(|g| g.ch == 'a').expect("the letter");
        let mut unknown = a.clone();
        unknown.font_id = FontId(fontdb::ID::dummy());
        assert_eq!(
            fonts.glyph_outline(crate::Glyph::new(&unknown)),
            Err(GlyphError::UnknownFont)
        );
        let mut past = a.clone();
        past.glyph_id = u16::MAX;
        assert_eq!(
            fonts.glyph_outline(crate::Glyph::new(&past)),
            Err(GlyphError::Failed)
        );
    }

    #[test]
    fn a_released_book_font_is_unknown() {
        let (engine, glyphs) = glyphs(SERIF, "<p>a</p>");
        let fonts = engine.fonts();
        let key = (1, SERIF.len());
        let font = fonts
            .add_book_font(key, std::sync::Arc::new(SERIF.to_vec()))
            .expect("the test font");
        let mut glyph = glyphs[0].clone();
        glyph.font_id = FontId(font.ids[0]);
        assert!(fonts
            .glyph_outline(crate::Glyph::new(&glyph))
            .unwrap()
            .is_some());
        fonts.release_book_fonts(&[key]);
        assert_eq!(
            fonts.glyph_outline(crate::Glyph::new(&glyph)),
            Err(GlyphError::UnknownFont)
        );
    }

    #[test]
    fn a_panic_in_the_font_code_fails_the_glyph() {
        let (engine, glyphs) = glyphs(SERIF, "<p>a</p>");
        crate::book::fault::arm("glyph_outline");
        let failed = engine.fonts().glyph_outline(crate::Glyph::new(&glyphs[0]));
        crate::book::fault::disarm();
        assert_eq!(failed, Err(GlyphError::Failed));
        assert!(engine
            .fonts()
            .glyph_outline(crate::Glyph::new(&glyphs[0]))
            .unwrap()
            .is_some());
    }

    #[test]
    fn a_weight_changes_the_outline_of_a_variable_font() {
        const VARIABLE: &[u8] = include_bytes!("../../tests/fonts/HayateTestVariable.ttf");
        let (engine, glyphs) = glyphs(VARIABLE, "<p>A</p>");
        let draw = |weight| {
            let mut glyph = glyphs[0].clone();
            glyph.weight = crate::FontWeight(weight);
            engine
                .fonts()
                .glyph_outline(crate::Glyph::new(&glyph))
                .unwrap()
                .unwrap()
        };
        assert_ne!(draw(100), draw(900));
    }

    #[test]
    fn a_cff_font_gives_cubic_curves() {
        const CFF: &[u8] = include_bytes!("../../tests/fonts/HayateTestCff.otf");
        let (engine, glyphs) = glyphs(CFF, "<p>\u{3042}</p>");
        let outline = engine
            .fonts()
            .glyph_outline(crate::Glyph::new(&glyphs[0]))
            .unwrap()
            .unwrap();
        assert!(outline
            .commands()
            .iter()
            .any(|c| matches!(c, PathCommand::CurveTo(..))));
        assert_same_box(engine.fonts(), &glyphs[0]);
    }

    #[test]
    fn the_fonts_made_to_be_heavy_stay_inside_the_limits() {
        const FONTS: [&[u8]; 3] = [
            include_bytes!("../../tests/fonts/HayateTestBomb.ttf"),
            include_bytes!("../../tests/fonts/HayateTestBombSmall.ttf"),
            include_bytes!("../../tests/fonts/HayateTestBombVar.ttf"),
        ];
        for font in FONTS {
            let (engine, glyphs) = glyphs(font, "<p>A</p>");
            for glyph in &glyphs {
                let outline = engine.fonts().glyph_outline(crate::Glyph::new(glyph));
                if let Ok(Some(outline)) = outline {
                    assert!(outline.commands().len() <= MAX_OUTLINE_COMMANDS);
                }
            }
        }
    }

    #[test]
    fn a_path_that_is_too_long_or_not_finite_is_refused() {
        use swash::zeno::Vector;

        let at = |x: f32, y: f32| Vector::new(x, y);
        let long = std::iter::repeat_n(Command::MoveTo(at(0.0, 0.0)), MAX_OUTLINE_COMMANDS + 1);
        assert_eq!(
            GlyphOutline::from_commands(long, 1.0),
            Err(GlyphError::TooLarge)
        );
        assert_eq!(
            GlyphOutline::from_commands([Command::LineTo(at(f32::NAN, 0.0))], 1.0),
            Err(GlyphError::Failed)
        );
        assert_eq!(
            GlyphOutline::from_commands([Command::MoveTo(at(1.0, 1.0))], 1.0),
            Ok(None)
        );
        // 箱は曲線の通る所で、制御点の所ではない。
        let curve = [
            Command::MoveTo(at(0.0, 0.0)),
            Command::QuadTo(at(1.0, 2.0), at(2.0, 0.0)),
            Command::CurveTo(at(2.0, -4.0), at(0.0, -4.0), at(0.0, 0.0)),
        ];
        let outline = GlyphOutline::from_commands(curve, 1.0).unwrap().unwrap();
        assert_eq!(outline.bounds(), Rect::new(0.0, -1.0, 2.0, 4.0));
    }
}
