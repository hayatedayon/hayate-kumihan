//! 候補の順の突き合わせに使う、合成の字体の一覧（テスト専用）。
//!
//! OS ごとの代わりの字体の表（`Noto Sans CJK JP`・`Yu Gothic`・`Hiragino Sans`・`Segoe UI` など）は、
//! 手元の機械に入っている字体に頼ると、入っていない OS の道を試せない。そこで、リポジトリにある
//! テスト用の字体を、家族名・太さ・傾き・幅・等幅の印・PostScript 名だけ書き換えた面として
//! 登録する。`add_book_font` が内部の家族名に替えて登録するのと同じ方法（`push_face_info`）。
//!
//! 一覧の並びは固定で、同じ一覧からは同じ順に面の番号が付く。

use fontdb::{Database, Family, Language, Source, Stretch, Style, Weight, ID};
use std::sync::Arc;

/// 面の元にするテスト用の字体。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Base {
    /// 和文と欧文（`HayateTestSerif.ttf`）。
    Serif,
    /// アラビア文字。
    Arabic,
    /// ヘブライ文字。
    Hebrew,
    /// 色の字形（`HayateTestColor.ttf`）。
    Color,
}

impl Base {
    fn bytes(self) -> &'static [u8] {
        match self {
            Base::Serif => include_bytes!("../tests/fonts/HayateTestSerif.ttf"),
            Base::Arabic => include_bytes!("../tests/fonts/rtl/HayateTestArabic.ttf"),
            Base::Hebrew => include_bytes!("../tests/fonts/rtl/HayateTestHebrew.ttf"),
            Base::Color => include_bytes!("../tests/fonts/HayateTestColor.ttf"),
        }
    }
}

/// 合成の面 1 つ。
#[derive(Clone, Copy, Debug)]
pub(crate) struct FaceSpec {
    pub(crate) family: &'static str,
    pub(crate) weight: u16,
    pub(crate) italic: bool,
    pub(crate) stretch: Stretch,
    pub(crate) monospaced: bool,
    pub(crate) post_script: &'static str,
    pub(crate) base: Base,
}

const fn face(
    family: &'static str,
    weight: u16,
    post_script: &'static str,
    base: Base,
) -> FaceSpec {
    FaceSpec {
        family,
        weight,
        italic: false,
        stretch: Stretch::Normal,
        monospaced: false,
        post_script,
        base,
    }
}

/// 合成の字体の一覧。OS ごとの表に出てくる家族名、太さ違い、傾き、幅、等幅の印、
/// PostScript 名に `Emoji` を含む面を、それぞれ持つ。
pub(crate) const FACES: &[FaceSpec] = &[
    face(
        "Noto Sans CJK JP",
        400,
        "NotoSansCJKjp-Regular",
        Base::Serif,
    ),
    face("Noto Sans CJK JP", 700, "NotoSansCJKjp-Bold", Base::Serif),
    face("Noto Sans CJK JP", 900, "NotoSansCJKjp-Black", Base::Serif),
    face(
        "Noto Serif CJK JP",
        400,
        "NotoSerifCJKjp-Regular",
        Base::Serif,
    ),
    face(
        "Noto Sans CJK SC",
        400,
        "NotoSansCJKsc-Regular",
        Base::Serif,
    ),
    face("Yu Gothic", 400, "YuGothic-Regular", Base::Serif),
    face("Yu Gothic", 700, "YuGothic-Bold", Base::Serif),
    face("Yu Mincho", 400, "YuMincho-Regular", Base::Serif),
    face("Hiragino Sans", 300, "HiraginoSans-W3", Base::Serif),
    face("Hiragino Sans", 600, "HiraginoSans-W6", Base::Serif),
    face("Hiragino Mincho ProN", 400, "HiraMinProN-W3", Base::Serif),
    face("Segoe UI", 400, "SegoeUI", Base::Serif),
    face("Segoe UI", 700, "SegoeUI-Bold", Base::Serif),
    face("Microsoft YaHei UI", 400, "MicrosoftYaHeiUI", Base::Serif),
    face("DejaVu Serif", 400, "DejaVuSerif", Base::Serif),
    face("DejaVu Sans", 400, "DejaVuSans", Base::Serif),
    FaceSpec {
        italic: true,
        ..face("DejaVu Sans", 700, "DejaVuSans-BoldOblique", Base::Serif)
    },
    FaceSpec {
        stretch: Stretch::Condensed,
        ..face("Open Sans", 400, "OpenSans-Condensed", Base::Serif)
    },
    FaceSpec {
        monospaced: true,
        ..face("Noto Sans Mono", 400, "NotoSansMono-Regular", Base::Serif)
    },
    FaceSpec {
        monospaced: true,
        ..face("Noto Sans Mono", 700, "NotoSansMono-Bold", Base::Serif)
    },
    FaceSpec {
        monospaced: true,
        ..face("Courier New", 400, "CourierNewPSMT", Base::Serif)
    },
    face("Noto Color Emoji", 400, "NotoColorEmoji", Base::Color),
    face("Segoe UI Emoji", 400, "SegoeUIEmoji", Base::Color),
    face("Apple Color Emoji", 400, "AppleColorEmoji", Base::Color),
    face(
        "Noto Sans Arabic",
        400,
        "NotoSansArabic-Regular",
        Base::Arabic,
    ),
    face(
        "Noto Sans Hebrew",
        400,
        "NotoSansHebrew-Regular",
        Base::Hebrew,
    ),
];

/// 一覧の面を `db` に足し、足した面の番号を一覧の並びで返す。
pub(crate) fn install(db: &mut Database) -> Vec<ID> {
    FACES
        .iter()
        .map(|spec| {
            let mut scratch = Database::new();
            let ids =
                scratch.load_font_source(Source::Binary(Arc::new(spec.base.bytes().to_vec())));
            let mut info = scratch
                .face(ids[0])
                .expect("テスト用の字体は読める")
                .clone();
            info.families = vec![(spec.family.to_string(), Language::English_UnitedStates)];
            info.post_script_name = spec.post_script.to_string();
            info.weight = Weight(spec.weight);
            info.style = if spec.italic {
                Style::Italic
            } else {
                Style::Normal
            };
            info.stretch = spec.stretch;
            info.monospaced = spec.monospaced;
            db.push_face_info(info)
        })
        .collect()
}

/// 本文の明朝の表にある家族の面を外す。入っていない指定の家族が、代わりの字体の表で組まれることを
/// 確かめるテストで使う。
pub(crate) fn remove_mincho(db: &mut Database) {
    let names = [
        "Yu Mincho",
        "MS Mincho",
        "Hiragino Mincho ProN",
        "Noto Serif CJK JP",
        "Noto Serif CJK SC",
        "Noto Serif CJK TC",
        "Noto Serif CJK HK",
        "Noto Serif CJK KR",
        "Noto Serif JP",
        "Noto Serif SC",
        "Noto Serif TC",
        "Noto Serif KR",
    ];
    let ids: Vec<ID> = db
        .faces()
        .filter(|face| {
            face.families
                .iter()
                .any(|(n, _)| names.contains(&n.as_str()))
        })
        .map(|face| face.id)
        .collect();
    for id in ids {
        db.remove_face(id);
    }
}

/// 合成の面だけを持つ字体の一覧と、その上の `FontSystem`（ロケールを渡す）。
pub(crate) fn font_system(locale: &str) -> (crate::fonts::FontSystem, Vec<ID>) {
    let mut db = Database::new();
    let ids = install(&mut db);
    (crate::fonts::new_font_system(locale.to_string(), db), ids)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_faces_are_registered_with_the_names_and_marks_of_their_spec() {
        let (fs, ids) = font_system("ja");
        assert_eq!(ids.len(), FACES.len());
        let db = fs.db();
        for (spec, id) in FACES.iter().zip(&ids) {
            let face = db.face(*id).expect("面がある");
            assert_eq!(face.families[0].0, spec.family);
            assert_eq!(face.weight.0, spec.weight);
            assert_eq!(face.monospaced, spec.monospaced);
            assert_eq!(face.post_script_name, spec.post_script);
            assert_eq!(face.style == Style::Italic, spec.italic);
            assert_eq!(face.stretch, spec.stretch);
        }
    }

    #[test]
    fn the_list_has_what_the_candidate_order_needs() {
        let has = |f: &dyn Fn(&FaceSpec) -> bool| FACES.iter().any(f);
        // 太さ違い、傾き、幅、等幅の印、PostScript 名に `Emoji` を含む面。
        assert!(has(&|f| f.family == "Noto Sans CJK JP" && f.weight == 700));
        assert!(has(&|f| f.italic));
        assert!(has(&|f| f.stretch != Stretch::Normal));
        assert!(has(&|f| f.monospaced));
        assert!(has(&|f| f.post_script.contains("Emoji")));
        // OS 3 つの表に出てくる名前。
        for name in ["Yu Gothic", "Hiragino Sans", "Segoe UI", "Noto Sans CJK JP"] {
            assert!(has(&|f| f.family == name), "{name}");
        }
    }

    /// 同じ一覧からは、同じ順の面の番号が付く（番号の大小が最後の同点の決め手なので）。
    #[test]
    fn the_ids_follow_the_order_of_the_list() {
        let (fs, ids) = font_system("en-US");
        let mut sorted = ids.clone();
        sorted.sort();
        assert_eq!(ids, sorted);
        assert_eq!(fs.db().faces().count(), FACES.len());
        let generic = fs.db().family_name(&Family::Monospace).to_string();
        assert!(!generic.is_empty());
    }
}
