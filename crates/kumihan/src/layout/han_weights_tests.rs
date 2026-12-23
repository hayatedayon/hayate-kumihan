//! 太字（600〜900）を求めたとき、指定の家族に太字の面が無ければ、表の家族の太字で組まれる。
//! 同じ家族に 600 以上の面があれば、いちばん近い太さの面が使われる。
//!
//! 組んだ結果の面（家族と太さ）を見る。字体の一覧は `test_faces::FACES`（Noto Sans CJK JP は 400・700・900、
//! Yu Gothic は 400・700、Hiragino Sans は 300・600、そのほかの多くの家族は 400 だけ）。

use super::book_language_tests::font_system;
use super::element_language_tests::book_of;
use crate::font_order::Os;
use crate::{LayoutSettings, WritingMode};
use std::collections::HashMap;

/// 字（本文の字）ごとの、最初の字形の面（`家族/太さ`）。
fn faces_in(
    os: Os,
    family: &str,
    weight: u16,
    mode: WritingMode,
    text: &str,
) -> HashMap<char, String> {
    let book = book_of(&format!(
        "<html><body><p style=\"font-weight:{weight}\">{text}</p></body></html>"
    ));
    let mut fs = font_system(os, "ja");
    let plain: Vec<char> = crate::html::parse_chapter(&book.chapters[0].xhtml, "c.xhtml")
        .plain_text
        .chars()
        .collect();
    let settings = LayoutSettings {
        font_family: family.to_string(),
        writing_mode: Some(mode),
        ..LayoutSettings::default()
    };
    let outcome = super::layout_chapter(&mut fs, &book, 0, &settings, &[]);
    let mut out = HashMap::new();
    for page in &outcome.pages {
        for item in &page.items {
            let crate::display::DisplayItem::Glyph(glyph) = item else {
                continue;
            };
            if let Some(c) = plain.get(glyph.char_offset as usize) {
                let face = fs.db().face(glyph.font_id.0).expect("面がある");
                out.entry(*c)
                    .or_insert_with(|| format!("{}/{}", face.families[0].0, face.weight.0));
            }
        }
    }
    out
}

const MODES: [WritingMode; 2] = [WritingMode::Horizontal, WritingMode::Vertical];

/// 漢字（本）と欧文（a）の最初の面。
fn first_faces(os: Os, family: &str, weight: u16, mode: WritingMode) -> (String, String) {
    let got = faces_in(os, family, weight, mode, "本a");
    (got[&'本'].clone(), got[&'a'].clone())
}

fn pair(kanji: &str, latin: &str) -> (String, String) {
    (kanji.to_string(), latin.to_string())
}

/// 指定の家族に太字が無いとき、600〜900 のどれを求めても、表の太字がそろって出る（横書きも縦書きも）。
#[test]
fn bold_text_in_a_family_without_bold_gets_the_bold_of_the_table_at_every_weight() {
    for mode in MODES {
        for weight in [600, 700, 800, 900] {
            assert_eq!(
                first_faces(Os::Windows, "Yu Mincho", weight, mode),
                pair("Yu Gothic/700", "Segoe UI/700"),
                "Windows {weight} {mode:?}"
            );
            // 太さ 900 の面は漢字の表にだけある。欧文の表の家族には 700 しか無いので、近い 700。
            let (kanji, latin) = first_faces(Os::Unix, "DejaVu Serif", weight, mode);
            let kanji_want = if weight >= 800 {
                "Noto Sans CJK JP/900"
            } else {
                "Noto Sans CJK JP/700"
            };
            assert_eq!(kanji, kanji_want, "Unix {weight} {mode:?}");
            assert_eq!(latin, "DejaVu Sans/700", "Unix {weight} {mode:?}");
            // macOS の欧文の表には太字の面が無い。指定の家族（細い）のまま。
            assert_eq!(
                first_faces(Os::Macos, "Hiragino Mincho ProN", weight, mode),
                pair("Hiragino Sans/600", "Hiragino Mincho ProN/400"),
                "macOS {weight} {mode:?}"
            );
        }
    }
}

/// 太さ 600 未満（500 と、軽い 300）は、同じ家族の細い面のまま（CSS と同じ）。
#[test]
fn a_weight_below_the_bold_line_stays_in_the_family() {
    for mode in MODES {
        assert_eq!(
            first_faces(Os::Windows, "Yu Mincho", 500, mode),
            pair("Yu Mincho/400", "Yu Mincho/400")
        );
        assert_eq!(
            first_faces(Os::Unix, "DejaVu Serif", 500, mode),
            pair("DejaVu Serif/400", "DejaVu Serif/400")
        );
        assert_eq!(
            first_faces(Os::Macos, "Hiragino Mincho ProN", 300, mode),
            pair("Hiragino Mincho ProN/400", "Hiragino Mincho ProN/400")
        );
    }
}

/// 同じ家族に 600 以上の面があれば、求めた太さちょうどが無くても、いちばん近い面。
#[test]
fn a_family_with_a_bold_face_gives_the_nearest_bold_face() {
    for mode in MODES {
        for weight in [600, 700, 900] {
            assert_eq!(
                first_faces(Os::Windows, "Yu Gothic", weight, mode),
                pair("Yu Gothic/700", "Yu Gothic/700"),
                "{weight} {mode:?}"
            );
        }
        assert_eq!(
            first_faces(Os::Unix, "Noto Sans CJK JP", 800, mode).0,
            "Noto Sans CJK JP/900"
        );
        assert_eq!(
            first_faces(Os::Unix, "Noto Sans CJK JP", 600, mode).0,
            "Noto Sans CJK JP/700"
        );
    }
}

/// 太さを求めても、字体が持つ太さを超えない。太字の面を持たない家族の 400 の字は、太くならない（合成の太字は無い）。
#[test]
fn there_is_no_synthetic_bold() {
    let got = faces_in(Os::Unix, "Nosuch", 900, WritingMode::Horizontal, "ab");
    // どの面も、字体の持つ太さ（700 以下の欧文の面）。900 を求めても、面は 700 か 400。
    for face in got.values() {
        let weight: u16 = face.rsplit('/').next().unwrap().parse().unwrap();
        assert!(weight == 700 || weight == 400, "{face}");
    }
}

/// 家族の 400 か 700 の合成の面を足す。
fn add_face(fs: &mut crate::fonts::FontSystem, family: &str, weight: u16) {
    let mut info = fs
        .db()
        .faces()
        .find(|f| f.weight == fontdb::Weight(400) && !f.monospaced)
        .expect("面がある")
        .clone();
    info.families = vec![(family.to_string(), fontdb::Language::English_UnitedStates)];
    info.post_script_name = format!("{family}-{weight}");
    info.weight = fontdb::Weight(weight);
    fs.db_mut().push_face_info(info);
}

/// 条件に合う面の字形を、欧文だけ（漢字は無い）の字体に替える。合成の面はどれも同じ字体なので、
/// 「持たない字」はこうして作る。
fn without_han(fs: &mut crate::fonts::FontSystem, which: impl Fn(&fontdb::FaceInfo) -> bool) {
    let latin: std::sync::Arc<dyn AsRef<[u8]> + Send + Sync> =
        std::sync::Arc::new(include_bytes!("../../tests/fonts/HayateTestHinted.ttf").to_vec());
    let ids: Vec<fontdb::ID> = fs.db().faces().filter(|f| which(f)).map(|f| f.id).collect();
    assert!(!ids.is_empty());
    for id in ids {
        let mut info = fs.db().face(id).expect("面がある").clone();
        info.source = fontdb::Source::Binary(latin.clone());
        info.index = 0;
        fs.db_mut().remove_face(id);
        fs.db_mut().push_face_info(info);
    }
}

/// `text` の `target` の字の面（太さ 700）。
fn bold_face_of(fs: &mut crate::fonts::FontSystem, lang: &str, text: &str, target: char) -> String {
    let book = book_of(&format!(
        "<html><body><p lang=\"{lang}\" style=\"font-weight:700\">{text}</p></body></html>"
    ));
    let plain: Vec<char> = crate::html::parse_chapter(&book.chapters[0].xhtml, "c.xhtml")
        .plain_text
        .chars()
        .collect();
    let settings = LayoutSettings {
        font_family: "Nosuch".to_string(),
        writing_mode: Some(WritingMode::Horizontal),
        ..LayoutSettings::default()
    };
    let outcome = super::layout_chapter(fs, &book, 0, &settings, &[]);
    outcome
        .pages
        .iter()
        .flat_map(|page| &page.items)
        .find_map(|item| match item {
            crate::display::DisplayItem::Glyph(g)
                if plain.get(g.char_offset as usize) == Some(&target) =>
            {
                let face = fs.db().face(g.font_id.0).expect("面がある");
                Some(format!("{}/{}", face.families[0].0, face.weight.0))
            }
            _ => None,
        })
        .expect("字がある")
}

/// 香港の 2 段（MingLiU_HKSCS → JhengHei）で、太字の JhengHei が字を持たないとき、総当たりの別の地域の
/// 太字ではなく、MingLiU の細い面で出る。
#[test]
fn a_thin_face_of_the_region_is_used_when_the_bold_family_lacks_the_character() {
    let mut fs = font_system(Os::Windows, "ja");
    crate::test_faces::remove_mincho(fs.db_mut());
    add_face(&mut fs, "MingLiU_HKSCS", 400);
    add_face(&mut fs, "Microsoft JhengHei UI", 700);
    without_han(&mut fs, |f| {
        f.families.iter().any(|(n, _)| {
            n == "Microsoft JhengHei UI" || Os::Windows.common().contains(&n.as_str())
        })
    });
    assert_eq!(
        bold_face_of(&mut fs, "zh-HK", "本", '本'),
        "MingLiU_HKSCS/400"
    );
}

/// 漢字とハングルが混ざる語で、太字の漢字の家族が字を持たないとき、総当たりの前に、ハングルの表の家族の
/// 細い面が使われる。
#[test]
fn a_thin_face_of_a_later_script_is_used_when_the_bold_family_lacks_the_character() {
    let mut fs = font_system(Os::Unix, "ja");
    crate::test_faces::remove_mincho(fs.db_mut());
    add_face(&mut fs, "Noto Sans CJK KR", 400);
    without_han(&mut fs, |f| {
        f.families.iter().any(|(n, _)| {
            (n == "Noto Sans CJK JP" && f.weight.0 >= 600)
                || Os::Unix.common().contains(&n.as_str())
        })
    });
    assert_eq!(
        bold_face_of(&mut fs, "ja", "本\u{2060}한", '本'),
        "Noto Sans CJK KR/400"
    );
}
