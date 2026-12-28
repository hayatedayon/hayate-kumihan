//! A formula whose fence is larger than the plain glyph of the font, drawn
//! from the glyph numbers of the display list.

use hayate_kumihan::{Book, Engine, Item, LayoutSettings};
use hayate_kumihan_render_tiny_skia::{RenderOptions, Renderer};

const SERIF: &[u8] = include_bytes!("../../kumihan/tests/fonts/HayateTestSerif.ttf");
const TABLE: &[u8] = include_bytes!("../../kumihan/tests/fonts/HayateTestMathTable.ttf");

#[test]
fn a_larger_glyph_of_the_font_is_drawn_for_a_tall_fence() {
    let mut engine = Engine::builder().system_fonts(false).build();
    let family = engine
        .load_user_font_bytes(SERIF)
        .expect("test font")
        .families
        .remove(0);
    engine.load_user_font_bytes(TABLE).expect("test font");
    let html = "<html><head><style>math { font-family: HayateTestMathTable }</style></head><body>\
                <math display=\"block\"><mo>(</mo><mfrac><mn>1</mn><mn>2</mn></mfrac></math>\
                </body></html>";
    let book = Book::from_html(html, "t").expect("book");
    let mut settings = LayoutSettings::default();
    settings.font_family = family;
    let layout = engine
        .session(book)
        .expect("session")
        .layout(&settings)
        .expect("layout");
    let page = &layout.pages[0];
    let fence = page
        .items()
        .filter_map(|item| match item {
            Item::Glyphs(run) => Some(run),
            _ => None,
        })
        .flat_map(|run| run.glyphs())
        .find(|g| g.source_char() == '(')
        .expect("the fence");
    let drawn = Renderer::new()
        .render(page, &RenderOptions::new(1.0))
        .expect("render");
    let width = drawn.width() as usize;
    let cell = fence.cell();
    let columns = cell.x.ceil() as usize..(cell.x + cell.width).floor() as usize;
    let dark: Vec<usize> = drawn
        .rgba_premultiplied()
        .as_chunks::<4>()
        .0
        .iter()
        .enumerate()
        .filter(|(at, p)| columns.contains(&(at % width)) && p[3] > 128 && p[0] < 128)
        .map(|(at, _)| at / width)
        .collect();
    let height = dark.iter().max().expect("ink") - dark.iter().min().expect("ink") + 1;
    // The plain glyph of the test font is 0.7em high, its first larger one 1.2em.
    assert!(
        height as f32 > fence.font_size(),
        "{height} {}",
        fence.font_size()
    );
}
