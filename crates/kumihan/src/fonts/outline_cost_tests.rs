//! 描く側の、たどる前の調べの試験。試験用の字体の字形の表を差し替えて使う。

use std::sync::Arc;

use super::*;
use crate::display::{DisplayItem, GlyphPlacement};
use crate::Glyph;
use crate::{Book, CancelToken, Engine, LayoutSettings};

const CFF_FONT: &[u8] = include_bytes!("../../tests/fonts/HayateTestCff.otf");
const TT_FONT: &[u8] = include_bytes!("../../tests/fonts/HayateTestSerif.ttf");
const TT_FONT_GLYPHS: usize = 698;

/// `font` の表を `tables` で差し替えるか、足す。
fn with_tables(font: &[u8], tables: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
    let count = usize::from(u16::from_be_bytes([font[4], font[5]]));
    let mut all = std::collections::BTreeMap::new();
    for record in font[12..12 + 16 * count].chunks(16) {
        let at = u32::from_be_bytes(record[8..12].try_into().unwrap()) as usize;
        let len = u32::from_be_bytes(record[12..16].try_into().unwrap()) as usize;
        let tag: [u8; 4] = record[..4].try_into().unwrap();
        all.insert(tag, font[at..at + len].to_vec());
    }
    for (tag, data) in tables {
        all.insert(**tag, data.clone());
    }
    let mut out = font[..4].to_vec();
    out.extend((all.len() as u16).to_be_bytes());
    out.extend([0; 6]);
    let mut at = 12 + 16 * all.len();
    let mut body = Vec::new();
    for (tag, data) in &all {
        out.extend(tag);
        out.extend([0; 4]);
        out.extend((at as u32).to_be_bytes());
        out.extend((data.len() as u32).to_be_bytes());
        body.extend(data);
        body.resize(body.len().next_multiple_of(4), 0);
        at = 12 + 16 * all.len() + body.len();
    }
    out.extend(body);
    out
}

fn index(items: &[Vec<u8>]) -> Vec<u8> {
    let mut out = (items.len() as u16).to_be_bytes().to_vec();
    if items.is_empty() {
        return out;
    }
    out.push(4);
    let mut at = 1u32;
    out.extend(at.to_be_bytes());
    for item in items {
        at += item.len() as u32;
        out.extend(at.to_be_bytes());
    }
    out.extend(items.concat());
    out
}

/// 字形と全体の部分手続きを持つ `CFF ` の表。
fn cff(glyphs: &[Vec<u8>], subrs: &[Vec<u8>]) -> Vec<u8> {
    let number = |v: usize| [vec![29], (v as i32).to_be_bytes().to_vec()].concat();
    let dict = |charstrings: usize, private: usize| {
        [
            number(charstrings),
            vec![17],
            number(0),
            number(private),
            vec![18],
        ]
        .concat()
    };
    let header = [1, 0, 4, 4];
    let name = index(&[b"t".to_vec()]);
    let strings = index(&[]);
    let subrs = index(subrs);
    let top = index(&[dict(0, 0)]).len();
    let charstrings = header.len() + name.len() + top + strings.len() + subrs.len();
    let glyphs = index(glyphs);
    let top = index(&[dict(charstrings, charstrings + glyphs.len())]);
    [header.to_vec(), name, top, strings, subrs, glyphs].concat()
}

/// 100 単位角の四角を描く命令。
const SQUARE: [u8; 13] = [149, 149, 21, 239, 139, 5, 139, 239, 5, 39, 139, 5, 14];

/// 何も描かない命令を `times` 回並べた後で四角を描く字形。
fn padded(times: usize) -> Vec<u8> {
    [[139, 139, 1].repeat(times), SQUARE.to_vec()].concat()
}

/// 全体の部分手続き `n` を呼ぶ。番号は 107 を引いて書く。
fn call(n: usize) -> [u8; 2] {
    [(139 + n - 107) as u8, 29]
}

/// 字形 1 は四角、2 は上限より長く、3 は部分手続きを何度も呼び、4 は上限の内の長さ。
fn cff_font(tables: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
    let subrs = [
        [call(1).repeat(40), vec![11]].concat(),
        [call(2).repeat(40), vec![11]].concat(),
        [call(3).repeat(40), vec![11]].concat(),
        [[139, 139, 1].repeat(20), vec![11]].concat(),
    ];
    let glyphs = [
        vec![14],
        SQUARE.to_vec(),
        padded(22_000),
        [call(0).to_vec(), SQUARE.to_vec()].concat(),
        padded(20_000),
        padded(12_000),
        SQUARE.to_vec(),
        SQUARE.to_vec(),
        SQUARE.to_vec(),
        SQUARE.to_vec(),
    ];
    let mut all = vec![(b"CFF ", cff(&glyphs, &subrs))];
    all.extend(tables.iter().cloned());
    with_tables(CFF_FONT, &all)
}

/// `font` で "A" を組んで、その字形の置き場所を返す。
fn placed(font: Vec<u8>) -> (Engine, GlyphPlacement) {
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let family = engine
        .load_user_font_bytes(&font)
        .unwrap()
        .families
        .remove(0);
    let settings = LayoutSettings {
        font_family: family,
        ..Default::default()
    };
    let book = Book::from_html("<p style=\"-webkit-text-stroke: 1px\">A</p>", "t").unwrap();
    let pages = engine
        .session(book)
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages;
    let glyph = pages
        .iter()
        .flat_map(|page| &page.items)
        .find_map(|item| match item {
            DisplayItem::Glyph(glyph) => Some(glyph.clone()),
            _ => None,
        })
        .expect("a glyph");
    (engine, glyph)
}

fn numbered(glyph: &GlyphPlacement, id: u16) -> GlyphPlacement {
    let mut glyph = glyph.clone();
    glyph.glyph_id = id;
    glyph
}

fn measured(engine: &Engine) -> usize {
    engine.fonts().lock().scaling.costs.measured
}

#[test]
fn a_cff_glyph_over_the_limit_is_refused_by_every_way_of_drawing() {
    let (engine, glyph) = placed(cff_font(&[]));
    let fonts = engine.fonts();
    let square = fonts
        .glyph_image(Glyph::new(&numbered(&glyph, 1)), 4.0)
        .unwrap()
        .unwrap();
    let under = fonts
        .glyph_image(Glyph::new(&numbered(&glyph, 4)), 4.0)
        .unwrap()
        .unwrap();
    assert_eq!(
        (under.width, under.height, under.data()),
        (square.width, square.height, square.data())
    );
    for id in [2, 3] {
        let glyph = numbered(&glyph, id);
        let glyph = Glyph::new(&glyph);
        let refused = Err(GlyphError::TooLarge);
        assert_eq!(fonts.glyph_image(glyph, 4.0).map(|_| ()), refused, "{id}");
        assert_eq!(fonts.glyph_outline(glyph).map(|_| ()), refused, "{id}");
        assert_eq!(fonts.glyph_paint(glyph).map(|_| ()), refused, "{id}");
        assert_eq!(
            fonts.glyph_stroke_image(glyph, 4.0).map(|_| ()),
            refused,
            "{id}"
        );
    }
}

#[test]
fn a_glyph_is_measured_once_until_the_memory_is_released() {
    let (engine, glyph) = placed(cff_font(&[]));
    let glyph = numbered(&glyph, 1);
    let glyph = Glyph::new(&glyph);
    let fonts = engine.fonts();
    for scale in [1.0, 2.0, 3.0] {
        fonts.glyph_image(glyph, scale).unwrap().unwrap();
        fonts.glyph_outline(glyph).unwrap().unwrap();
    }
    assert_eq!(measured(&engine), 1);
    fonts.release_memory();
    fonts.glyph_image(glyph, 1.0).unwrap().unwrap();
    assert_eq!(measured(&engine), 1);
}

#[test]
fn measuring_is_given_up_when_cancelled_and_not_remembered() {
    let font = cff_font(&[]);
    let mut db = fontdb::Database::new();
    db.load_font_data(font.clone());
    let id = db.faces().next().unwrap().id;
    let swash = swash::FontRef::from_index(&font, 0).unwrap();
    let prep = std::sync::OnceLock::new();
    let face = Face {
        id,
        data: &font,
        index: 0,
        weight: 400,
        swash,
        trusted: false,
        prep: &prep,
    };
    let mut costs = Costs::default();
    let asked = std::cell::Cell::new(0);
    // 部分手続きを 10 回引いた所で取り消される。
    let stopped = || {
        asked.set(asked.get() + 1);
        asked.get() > 10
    };
    assert_eq!(costs.of(&face, 3, &stopped), Err(GlyphError::Cancelled));
    assert!(asked.get() < 20, "{}", asked.get());
    assert!(costs.known.is_empty());
    assert_eq!(costs.of(&face, 3, &|| false), Err(GlyphError::TooLarge));
}

/// 字形の置き場所の字体を、面 `id` に差し替える。
fn faced(glyph: &GlyphPlacement, face: fontdb::ID) -> GlyphPlacement {
    let mut glyph = glyph.clone();
    glyph.font_id = crate::fonts::FontId(face);
    glyph
}

#[test]
fn a_font_of_a_book_is_measured() {
    let font = cff_font(&[]);
    let (engine, glyph) = placed(font.clone());
    let fonts = engine.fonts();
    let book = fonts
        .add_book_font((1, font.len()), Arc::new(font))
        .unwrap();
    let glyph = numbered(&faced(&glyph, book.ids[0]), 2);
    assert_eq!(
        fonts.glyph_image(Glyph::new(&glyph), 1.0).map(|_| ()),
        Err(GlyphError::TooLarge)
    );
}

#[test]
fn a_font_of_the_system_is_drawn_without_measuring() {
    let font = cff_font(&[]);
    let (engine, glyph) = placed(font.clone());
    let fonts = engine.fonts();
    let draw = |glyph: &GlyphPlacement, id: u16| {
        let image = fonts
            .glyph_image(Glyph::new(&numbered(glyph, id)), 4.0)
            .map(|image| image.map(|i| (i.width, i.height, i.data().to_vec())));
        image.unwrap().unwrap()
    };
    let given = draw(&glyph, 4);
    let measured_before = measured(&engine);

    // OS の字体は、ファイルのままで字体の一覧に入る。
    let path = std::env::temp_dir().join(format!("kumihan-os-font-{}.otf", std::process::id()));
    std::fs::write(&path, &font).unwrap();
    let id = fonts
        .lock()
        .system
        .db_mut()
        .load_font_source(fontdb::Source::File(path.clone()))[0];
    let system = faced(&glyph, id);

    assert_eq!(draw(&system, 4), given);
    // ほかの字体では上限を超える字形も描く。
    draw(&system, 2);
    assert_eq!(measured(&engine), measured_before);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn a_cancelled_token_draws_nothing() {
    let (engine, glyph) = placed(cff_font(&[]));
    let token = CancelToken::new();
    token.cancel();
    let drawn =
        engine
            .fonts()
            .glyph_image_with_cancel(Glyph::new(&numbered(&glyph, 2)), 1.0, &token);
    assert_eq!(drawn.map(|_| ()), Err(GlyphError::Cancelled));
}

/// `glyf` の単純な字形。点はすべて 1 つの輪郭にする。
fn simple(points: usize) -> Vec<u8> {
    let mut out = 1i16.to_be_bytes().to_vec();
    for v in [0i16, 0, 100, 100] {
        out.extend(v.to_be_bytes());
    }
    out.extend((points as u16 - 1).to_be_bytes());
    out.extend(0u16.to_be_bytes());
    // すべての点が線の上で、4 点ごとに 100 単位角の四角を回る。
    out.extend(vec![0x01; points]);
    let step = |i: usize, at: [usize; 2]| match i % 4 {
        n if n == at[0] => 100i16,
        n if n == at[1] && i > 0 => -100,
        _ => 0,
    };
    for at in [[1, 3], [2, 0]] {
        for i in 0..points {
            out.extend(step(i, at).to_be_bytes());
        }
    }
    out
}

/// 字形 `of` を `times` 個並べた合成の字形。
fn composite(of: u16, times: usize) -> Vec<u8> {
    let mut out = (-1i16).to_be_bytes().to_vec();
    for v in [0i16, 0, 100, 100] {
        out.extend(v.to_be_bytes());
    }
    for i in 0..times {
        let more = if i + 1 < times { 0x0020u16 } else { 0 };
        out.extend((more | 0x0002).to_be_bytes());
        out.extend(of.to_be_bytes());
        out.extend([0, 0]);
    }
    out
}

/// 2 は部品 50 個、3 は部品が 2,550 個、5 は点が 90,000 個になる。
fn truetype_font() -> Vec<u8> {
    let glyphs = [
        Vec::new(),
        simple(4),
        composite(1, 50),
        composite(2, 50),
        simple(30_000),
        composite(4, 3),
    ];
    let count = TT_FONT_GLYPHS;
    let mut glyf = Vec::new();
    let mut loca = 0u32.to_be_bytes().to_vec();
    for i in 0..count {
        if let Some(glyph) = glyphs.get(i) {
            glyf.extend(glyph);
            glyf.resize(glyf.len().next_multiple_of(4), 0);
        }
        loca.extend((glyf.len() as u32).to_be_bytes());
    }
    let font = skrifa::FontRef::new(TT_FONT).unwrap();
    let mut head = skrifa::raw::TableProvider::head(&font)
        .map(|head| head.offset_data().as_bytes().to_vec())
        .unwrap();
    head[50..52].copy_from_slice(&1u16.to_be_bytes());
    // 試験の組版には同じ名前の字体があるので、名前を変える。
    let mut name = skrifa::raw::TableProvider::name(&font)
        .map(|name| name.offset_data().as_bytes().to_vec())
        .unwrap();
    let wide = |s: &str| {
        s.encode_utf16()
            .flat_map(u16::to_be_bytes)
            .collect::<Vec<_>>()
    };
    for (from, to) in [
        (wide("HayateTest"), wide("BigGlyphs_")),
        (b"HayateTest".to_vec(), b"BigGlyphs_".to_vec()),
    ] {
        for at in 0..name.len().saturating_sub(from.len() - 1) {
            if name[at..].starts_with(&from) {
                name[at..at + to.len()].copy_from_slice(&to);
            }
        }
    }
    with_tables(
        TT_FONT,
        &[
            (b"glyf", glyf),
            (b"loca", loca),
            (b"head", head),
            (b"name", name),
        ],
    )
}

#[test]
fn a_composite_truetype_glyph_over_the_limit_is_refused() {
    let (engine, glyph) = placed(truetype_font());
    let fonts = engine.fonts();
    for id in [1, 2] {
        fonts
            .glyph_image(Glyph::new(&numbered(&glyph, id)), 8.0)
            .unwrap()
            .unwrap();
    }
    for id in [3, 5] {
        let glyph = numbered(&glyph, id);
        let glyph = Glyph::new(&glyph);
        let refused = Err(GlyphError::TooLarge);
        assert_eq!(fonts.glyph_image(glyph, 1.0).map(|_| ()), refused, "{id}");
        assert_eq!(fonts.glyph_outline(glyph).map(|_| ()), refused, "{id}");
    }
}

/// 版 0 の色の層を持つ `COLR` と、1 色の `CPAL`。`glyphs` は (元の字形, 層の字形の並び)。
fn colour_layers(glyphs: &[(u16, &[u16])]) -> Vec<(&'static [u8; 4], Vec<u8>)> {
    let layers: Vec<u16> = glyphs.iter().flat_map(|(_, l)| l.iter().copied()).collect();
    let layer_at = 14 + 6 * glyphs.len() as u32;
    let mut colr = [0u16, glyphs.len() as u16]
        .into_iter()
        .flat_map(u16::to_be_bytes)
        .collect::<Vec<_>>();
    colr.extend(14u32.to_be_bytes());
    colr.extend(layer_at.to_be_bytes());
    colr.extend((layers.len() as u16).to_be_bytes());
    let mut first = 0u16;
    for (base, of) in glyphs {
        for v in [*base, first, of.len() as u16] {
            colr.extend(v.to_be_bytes());
        }
        first += of.len() as u16;
    }
    for layer in layers {
        colr.extend(layer.to_be_bytes());
        colr.extend(0u16.to_be_bytes());
    }
    let mut cpal = [0u16, 1, 1, 1]
        .into_iter()
        .flat_map(u16::to_be_bytes)
        .collect::<Vec<_>>();
    cpal.extend(14u32.to_be_bytes());
    cpal.extend([0, 0, 0, 0, 0, 255, 255]);
    vec![(b"COLR", colr), (b"CPAL", cpal)]
}

#[cfg(feature = "color-glyphs")]
#[test]
fn the_layers_of_a_colour_glyph_share_the_limit_of_one_glyph() {
    use crate::glyph_paint::GlyphPaintFeatures;
    let tables = colour_layers(&[(6, &[5, 5]), (7, &[1, 5])]);
    let (engine, glyph) = placed(cff_font(&tables));
    let fonts = engine.fonts();
    let reduced = |id| {
        fonts
            .glyph_paint(Glyph::new(&numbered(&glyph, id)))
            .unwrap()
            .unwrap()
            .features()
            .contains(GlyphPaintFeatures::REDUCED)
    };
    assert!(!reduced(7));
    // 2 層で上限を超える字形は、自分の輪郭を単色で描く。
    assert!(reduced(6));
}

/// `of` の字形を部品に持つ `VARC`。部品は (字形, 個数)。
fn varc(glyphs: &[(u16, u16, usize)]) -> Vec<u8> {
    let mut coverage = [1u16, glyphs.len() as u16]
        .into_iter()
        .flat_map(u16::to_be_bytes)
        .collect::<Vec<_>>();
    for (glyph, _, _) in glyphs {
        coverage.extend(glyph.to_be_bytes());
    }
    let records: Vec<Vec<u8>> = glyphs
        .iter()
        .map(|&(_, part, times)| {
            [vec![0], part.to_be_bytes().to_vec()]
                .concat()
                .repeat(times)
        })
        .collect();
    let mut index = (records.len() as u32).to_be_bytes().to_vec();
    index.push(4);
    let mut at = 1u32;
    index.extend(at.to_be_bytes());
    for record in &records {
        at += record.len() as u32;
        index.extend(at.to_be_bytes());
    }
    index.extend(records.concat());
    let mut out = [1u16, 0]
        .into_iter()
        .flat_map(u16::to_be_bytes)
        .collect::<Vec<_>>();
    // `skrifa` は変形の値の表を要るので、中身の無い物を足す。
    let store = [0, 1, 0, 0, 0, 8, 0, 0, 0, 0];
    let at = 24 + coverage.len() as u32;
    for offset in [24, at, 0, 0, at + store.len() as u32] {
        out.extend(offset.to_be_bytes());
    }
    out.extend(coverage);
    out.extend(store);
    out.extend(index);
    out
}

#[test]
fn the_parts_of_a_varc_glyph_are_counted() {
    let tables = [(b"VARC", varc(&[(7, 5, 2), (8, 1, 10), (9, 1, 3_000)]))];
    let (engine, glyph) = placed(cff_font(&tables));
    let fonts = engine.fonts();
    fonts
        .glyph_image(Glyph::new(&numbered(&glyph, 8)), 4.0)
        .unwrap()
        .unwrap();
    // 部品が多い字形と、部品の字節の和が上限を超える字形。
    for id in [9, 7] {
        let glyph = numbered(&glyph, id);
        let glyph = Glyph::new(&glyph);
        let refused = Err(GlyphError::TooLarge);
        assert_eq!(fonts.glyph_image(glyph, 4.0).map(|_| ()), refused, "{id}");
        assert_eq!(fonts.glyph_outline(glyph).map(|_| ()), refused, "{id}");
    }
}

/// 辞書の項目が複数あるときは、いちばん長い物で確かめる。
#[test]
fn a_long_private_dict_is_refused_whichever_entry_is_read() {
    let number = |v: usize| [vec![29], (v as i32).to_be_bytes().to_vec()].concat();
    let table = |long: usize| {
        let range = |len: usize| [number(len), number(0), vec![18]].concat();
        let top = [range(long), range(0)].concat();
        [
            vec![1, 0, 4, 4],
            index(&[b"t".to_vec()]),
            index(&[top]),
            index(&[]),
            index(&[]),
            index(&[vec![14]]),
        ]
        .concat()
    };
    assert!(dictionaries(&table(4_096), false, 0).is_some());
    assert_eq!(dictionaries(&table(4_098), false, 0), None);
}
