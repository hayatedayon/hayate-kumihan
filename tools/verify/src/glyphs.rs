//! 字形の画像と、描いた絵の基準。
//!
//! テスト用の字体だけで（OS の字体は使わない）、通常の字・合成の斜体・色の字形・色のビットマップ・命令を持つ字形・可変の字体の太さを
//! 倍率 1 と 2 で描き、字形の画像（種類・位置・大きさ・画素の hash）と、ページを描いた絵の画素の hash を
//! 表にする。字形を描く部品を入れ替える変更で、画素が 1 つも変わらないことを確かめる。

use std::collections::BTreeMap;
use std::fmt::Write as _;

use hayate_kumihan::display::DisplayItem;
use hayate_kumihan::{Book, Engine, GlyphImageKind};

use crate::{base_settings, fnv1a_64, font_name, FONT_NAMES, FORCE_FONT_NAMES};
use std::collections::HashMap;

const SERIF: &[u8] = include_bytes!("../../../crates/kumihan/tests/fonts/HayateTestSerif.ttf");
const COLOR: &[u8] = include_bytes!("../../../crates/kumihan/tests/fonts/HayateTestColor.ttf");
const VARIABLE: &[u8] =
    include_bytes!("../../../crates/kumihan/tests/fonts/HayateTestVariable.ttf");
const BITMAP: &[u8] = include_bytes!("../../../crates/kumihan/tests/fonts/HayateTestBitmap.ttf");
const CBDT: &[u8] = include_bytes!("../../../crates/kumihan/tests/fonts/HayateTestCbdt.ttf");
const CBDT_INDEX: &[u8] =
    include_bytes!("../../../crates/kumihan/tests/fonts/HayateTestCbdtIndex.ttf");
const BITMAP_PNG: &[u8] =
    include_bytes!("../../../crates/kumihan/tests/fonts/HayateTestBitmapPng.ttf");
const CFF: &[u8] = include_bytes!("../../../crates/kumihan/tests/fonts/HayateTestCff.otf");
const COLLECTION: &[u8] =
    include_bytes!("../../../crates/kumihan/tests/fonts/HayateTestCollection.ttc");
const HINTED: &[u8] = include_bytes!("../../../crates/kumihan/tests/fonts/HayateTestHinted.ttf");

/// 字形の種類を 1 ページずつに分けた本の HTML。
fn pages_html() -> Vec<String> {
    let mut pages = Vec::new();
    pages.push(
        r#"<p style="font-family:HayateTestSerif">吾輩は猫である。名前はまだ無い。ABC abc 0123</p>
<p style="font-family:HayateTestSerif;font-style:italic">吾輩は猫である。ABC abc</p>
<p style="font-family:HayateTestSerif;font-weight:700">吾輩は猫である。ABC abc</p>
<p style="font-family:HayateTestSerif;font-size:41px">吾輩猫ABC</p>"#
            .to_string(),
    );
    pages.push(
        r#"<p style="font-family:HayateTestColor">&#x1F600;&#x1F600;あ&#x1F600;</p>
<p style="font-family:HayateTestColor;font-size:37px">&#x1F600;○★</p>"#
            .to_string(),
    );
    let mut variable = String::new();
    for weight in [100, 250, 400, 650, 900] {
        let _ = write!(
            variable,
            r#"<p style="font-family:HayateTestVariable;font-weight:{weight}">あいう吾輩猫ABCabc</p>"#
        );
    }
    variable.push_str(
        r#"<p style="font-family:HayateTestVariable;font-style:italic;font-weight:300">あ吾輩猫ABC</p>"#,
    );
    pages.push(variable);
    // 色のビットマップ（sbix）。1 つ目は大きすぎて描かれない（`none`）、あとの 2 つは描かれる。
    pages.push(
        r#"<p style="font-family:HayateTestBitmap">&#x1F600;&#x1F601;&#x1F602;</p>
<p style="font-family:HayateTestBitmap;font-size:8px">&#x1F601;&#x1F602;</p>"#
            .to_string(),
    );
    // 色のビットマップ（CBLC・CBDT）。
    pages.push(
        r#"<p style="font-family:HayateTestCbdt">&#x1F600;&#x1F601;</p>
<p style="font-family:HayateTestCbdt;font-size:40px">&#x1F601;</p>"#
            .to_string(),
    );
    // 命令を持つ字形。ヒンティングで輪郭が変わる大きさをいくつか並べる。
    pages.push(
        r#"<p style="font-family:HayateTestHinted;font-size:11px">AB</p>
<p style="font-family:HayateTestHinted;font-size:13px">AB</p>
<p style="font-family:HayateTestHinted;font-size:17px">AB</p>
<p style="font-family:HayateTestHinted;font-size:23px">AB</p>"#
            .to_string(),
    );
    // 色のビットマップ（CBLC の索引の形式 1〜5、CBDT の形式 17・18・19）。
    pages.push(
        r#"<p style="font-family:HayateTestCbdtIndex;font-size:8px">&#x1F610;&#x1F611;&#x1F612;&#x1F613;&#x1F614;&#x1F615;&#x1F616;&#x1F617;&#x1F618;&#x1F619;&#x1F61A;&#x1F61C;</p>
<p style="font-family:HayateTestCbdtIndex;font-size:12px">&#x1F610;&#x1F613;&#x1F615;&#x1F618;&#x1F61C;</p>"#
            .to_string(),
    );
    // 色のビットマップ（sbix）の PNG の画素の種類（8・16 ビットの色、パレット、灰、灰と透明度）。
    pages.push(
        r#"<p style="font-family:HayateTestBitmapPng;font-size:8px">&#x1F600;&#x1F601;&#x1F602;&#x1F603;&#x1F604;&#x1F605;&#x1F606;&#x1F607;&#x1F608;&#x1F609;&#x1F60A;</p>
<p style="font-family:HayateTestBitmapPng;font-size:12px">&#x1F601;&#x1F604;&#x1F60A;</p>"#
            .to_string(),
    );
    // CFF の輪郭と、字体の集まり（TTC）の 2 つ目の面。
    pages.push(
        r#"<p style="font-family:HayateTestCff;font-size:13px">吾輩猫ABC</p>
<p style="font-family:HayateTestCff;font-size:30px;font-style:italic">吾輩猫ABC</p>
<p style="font-family:HayateTestCollA">吾輩猫ABC</p>
<p style="font-family:HayateTestCollB">吾輩猫ABC</p>
<p style="font-family:HayateTestCollB;font-size:23px">吾輩猫ABC</p>"#
            .to_string(),
    );
    pages
}

/// 表の本文。先頭は書式の行。
pub(crate) fn render_glyph_images() -> Result<String, String> {
    let mut engine = Engine::builder().system_fonts(false).build();
    for font in [
        SERIF, COLOR, VARIABLE, BITMAP, CBDT, CBDT_INDEX, BITMAP_PNG, HINTED, CFF, COLLECTION,
    ] {
        engine
            .load_user_font_bytes(font)
            .map_err(|e| format!("字体を読めない: {e:?}"))?;
    }
    let mut out = String::from(
        "# G 字形の画像: 字体の面/字形/大きさ/太さ/旗 @倍率 種類 left top 幅x高さ 画素の hash\n# S ページの絵: ページ @倍率 画素の hash\n",
    );
    let mut renderer = hayate_kumihan_render_tiny_skia::Renderer::new();
    for (n, html) in pages_html().iter().enumerate() {
        let book = Book::from_html(html, "t").map_err(|e| format!("本を作れない: {e:?}"))?;
        let mut session = engine.session(book).map_err(|e| format!("{e:?}"))?;
        let mut settings = base_settings(None);
        settings.font_family = "HayateTestSerif".to_string();
        let laid = session.layout(&settings).map_err(|e| format!("{e:?}"))?;
        FORCE_FONT_NAMES.with(|f| f.set(true));
        FONT_NAMES.with(|f| *f.borrow_mut() = Some((session.fonts().clone(), HashMap::new())));
        let mut seen: BTreeMap<String, String> = BTreeMap::new();
        for page in &laid.pages {
            for item in page.items() {
                let DisplayItem::Glyph(g) = item else {
                    continue;
                };
                for scale in [1.0f32, 2.0] {
                    let key = format!(
                        "G\t{}\t{}\t{}\t{}\t{}\t@{scale}",
                        font_name(g.font()),
                        g.glyph_id(),
                        g.font_size(),
                        g.weight().0,
                        g.flags().bits(),
                    );
                    if seen.contains_key(&key) {
                        continue;
                    }
                    let value = match session.fonts().glyph_image(g, scale) {
                        Ok(None) | Err(_) => "none".to_string(),
                        Ok(Some(image)) => format!(
                            "{} {} {} {}x{} {:016x}",
                            match image.kind {
                                GlyphImageKind::Mask => "mask",
                                GlyphImageKind::Color => "color",
                                _ => "other",
                            },
                            image.left,
                            image.top,
                            image.width,
                            image.height,
                            fnv1a_64(image.data()),
                        ),
                    };
                    seen.insert(key, value);
                }
            }
        }
        for (key, value) in &seen {
            let _ = writeln!(out, "{key}\t{value}");
        }
        for (i, page) in laid.pages.iter().enumerate() {
            for scale in [1.0f32, 2.0] {
                let pixmap = renderer
                    .render(
                        page,
                        &hayate_kumihan_render_tiny_skia::RenderOptions::new(scale),
                    )
                    .map_err(|e| format!("{e:?}"))?
                    .into_pixmap();
                let _ = writeln!(
                    out,
                    "S\t{n}.{i}\t@{scale}\t{:016x}",
                    fnv1a_64(pixmap.data())
                );
            }
        }
        FORCE_FONT_NAMES.with(|f| f.set(false));
    }
    Ok(out)
}
