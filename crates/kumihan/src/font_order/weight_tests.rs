//! 指定の家族に求めた太さの面が無いときの、候補の順（太さの近さと、600 の線）。
//!
//! 試験用の面（`test_faces::FACES`）の持つ太さは、Noto Sans CJK JP が 400・700・900、Yu Gothic が 400・700、
//! Yu Mincho が 400、Hiragino Sans が 300・600、Hiragino Mincho ProN が 400、Segoe UI が 400・700、
//! DejaVu Serif が 400、DejaVu Sans が 400・700、Noto Sans Mono が 400・700。ほかの家族は 400 だけ。

use super::*;
use crate::test_faces;
use fontdb::FaceInfo;

fn database() -> Database {
    let mut db = Database::new();
    test_faces::install(&mut db);
    db.set_serif_family("DejaVu Serif");
    db.set_sans_serif_family("Open Sans");
    db.set_monospace_family("Noto Sans Mono");
    db
}

fn label(db: &Database, id: ID) -> String {
    let face = db.face(id).expect("面がある");
    format!("{}/{}", face.families[0].0, face.weight.0)
}

fn order(
    db: &Database,
    os: Os,
    han: HanForm,
    family: &str,
    weight: u16,
    scripts: &[Script],
    word: &str,
) -> Vec<String> {
    let request = Request {
        family: Family::Name(family),
        monospace: false,
        mincho: false,
        weight: Weight(weight),
        stretch: Stretch::Normal,
        style: Style::Normal,
    };
    candidates(db, os, &[], han, &request, scripts, word)
        .into_iter()
        .map(|id| label(db, id))
        .collect()
}

/// 漢字と、欧文（文字種の無い語）を組むとき、最初に使う面。
fn first_of(db: &Database, os: Os, han: HanForm, family: &str, weight: u16) -> (String, String) {
    let kanji = order(db, os, han, family, weight, &[Script::Han], "漢");
    let latin = order(db, os, han, family, weight, &[], "ab");
    (kanji[0].clone(), latin[0].clone())
}

#[test]
fn the_closeness_of_a_weight_follows_css() {
    let rank = |desired, lo, hi| css_weight_rank(desired, lo, hi);
    // 範囲に入れば 0（範囲が 1 点でも、可変の範囲でも）。
    assert_eq!(rank(400, 400, 400), 0);
    assert_eq!(rank(500, 100, 900), 0);
    assert_eq!(rank(300, 300, 300), 0);
    // 400 未満を求めるとき: 軽い面を近い順に、そのあと重い面。
    assert!(rank(300, 200, 200) < rank(300, 100, 100));
    assert!(rank(300, 100, 100) < rank(300, 400, 400));
    assert!(rank(300, 400, 400) < rank(300, 700, 700));
    // 500 より重く求めるとき: 重い面を近い順に、そのあと軽い面。
    assert!(rank(600, 700, 700) < rank(600, 900, 900));
    assert!(rank(600, 900, 900) < rank(600, 500, 500));
    assert!(rank(600, 500, 500) < rank(600, 400, 400));
    assert!(rank(900, 700, 700) < rank(900, 400, 400));
    // 400〜500 を求めるとき: 500 までの重い面 → 軽い面 → 500 より重い面。
    assert!(rank(400, 500, 500) < rank(400, 300, 300));
    assert!(rank(400, 300, 300) < rank(400, 600, 600));
    assert!(rank(500, 400, 400) < rank(500, 300, 300));
    assert!(rank(500, 300, 300) < rank(500, 600, 600));
    // 範囲が逆に書かれていても同じ。
    assert_eq!(rank(600, 900, 700), rank(600, 700, 900));
}

#[test]
fn rows_of_the_weight_table_on_three_systems() {
    let db = database();
    let row = |os, family, weight| first_of(&db, os, HanForm::Ja, family, weight);
    let pair = |k: &str, l: &str| (k.to_string(), l.to_string());
    // 太さ 600 未満は、同じ家族の近い面（細いまま）。CSS と同じ選び方。
    assert_eq!(
        row(Os::Windows, "Yu Mincho", 500),
        pair("Yu Mincho/400", "Yu Mincho/400")
    );
    assert_eq!(
        row(Os::Unix, "DejaVu Serif", 500),
        pair("DejaVu Serif/400", "DejaVu Serif/400")
    );
    assert_eq!(
        row(Os::Macos, "Hiragino Mincho ProN", 300),
        pair("Hiragino Mincho ProN/400", "Hiragino Mincho ProN/400")
    );
    // 太さ 600〜900 で、指定の家族に 600 以上の面が無いときは、表の家族の太字（どの太さでもそろう）。
    for weight in [600, 700, 900] {
        assert_eq!(
            row(Os::Windows, "Yu Mincho", weight),
            pair("Yu Gothic/700", "Segoe UI/700"),
            "Windows {weight}"
        );
    }
    assert_eq!(
        row(Os::Unix, "DejaVu Serif", 600),
        pair("Noto Sans CJK JP/700", "DejaVu Sans/700")
    );
    assert_eq!(
        row(Os::Unix, "DejaVu Serif", 700),
        pair("Noto Sans CJK JP/700", "DejaVu Sans/700")
    );
    // 900 の面があれば漢字はそれ。欧文の表には 700 までしか無いので、近い 700。
    assert_eq!(
        row(Os::Unix, "DejaVu Serif", 900),
        pair("Noto Sans CJK JP/900", "DejaVu Sans/700")
    );
    // macOS: 太字（600 以上）は Hiragino Sans の 600。欧文の表に太字の面が無いので、指定の家族（細い）。
    for weight in [600, 700, 900] {
        assert_eq!(
            row(Os::Macos, "Hiragino Mincho ProN", weight),
            pair("Hiragino Sans/600", "Hiragino Mincho ProN/400"),
            "macOS {weight}"
        );
    }
    // 同じ家族に 600 以上の面があれば、その中でいちばん近い太さの面（求めた太さちょうどが無くても）。
    for weight in [600, 900] {
        assert_eq!(
            row(Os::Windows, "Yu Gothic", weight),
            pair("Yu Gothic/700", "Yu Gothic/700"),
            "Yu Gothic {weight}"
        );
    }
    // 指定の家族が太字の面を持つなら、漢字もその家族の太字（表に回さない）。
    assert_eq!(
        row(Os::Windows, "Segoe UI", 900),
        pair("Segoe UI/700", "Segoe UI/700")
    );
}

#[test]
fn a_family_with_a_bold_face_keeps_the_nearest_one() {
    let db = database();
    // Noto Sans CJK JP は 400・700・900。800 は 900 に近い（CSS: 500 より重い要求は、重い面を近い順に）。
    let order_800 = order(
        &db,
        Os::Unix,
        HanForm::Ja,
        "Noto Sans CJK JP",
        800,
        &[Script::Han],
        "漢",
    );
    assert_eq!(order_800[0], "Noto Sans CJK JP/900");
    // 600 は 700。
    let order_600 = order(
        &db,
        Os::Unix,
        HanForm::Ja,
        "Noto Sans CJK JP",
        600,
        &[Script::Han],
        "漢",
    );
    assert_eq!(order_600[0], "Noto Sans CJK JP/700");
}

/// `drop` が真の面を除いた一覧。
fn database_without(drop: impl Fn(&FaceInfo) -> bool) -> Database {
    let mut db = database();
    let ids: Vec<ID> = db.faces().filter(|f| drop(f)).map(|f| f.id).collect();
    for id in ids {
        db.remove_face(id);
    }
    db
}

fn has_name(face: &FaceInfo, family: &str) -> bool {
    face.families.iter().any(|(name, _)| name == family)
}

/// 合成の面を 1 つ足す（家族・太さ・幅・傾き。`monospaced` は等幅の印）。
fn add_face(
    db: &mut Database,
    family: &str,
    weight: u16,
    stretch: Stretch,
    style: Style,
    monospaced: bool,
) {
    let mut info = db.faces().next().expect("面がある").clone();
    info.families = vec![(family.to_string(), fontdb::Language::English_UnitedStates)];
    info.post_script_name = format!("{family}-{weight}-{stretch:?}-{style:?}");
    info.weight = Weight(weight);
    info.stretch = stretch;
    info.style = style;
    info.monospaced = monospaced;
    db.push_face_info(info);
}

#[test]
fn a_regular_request_uses_a_family_that_has_only_a_bold_face() {
    // 600 の線は太字を求めたときだけ。600 未満を求めたときは、太字の面しか無い指定の家族も使う。
    let db = database_without(|f| has_name(f, "Yu Mincho"));
    let mut db = db;
    add_face(
        &mut db,
        "Yu Mincho",
        700,
        Stretch::Normal,
        Style::Normal,
        false,
    );
    for weight in [100, 300, 400, 500, 550, 599] {
        for scripts in [&[Script::Han][..], &[]] {
            let o = order(
                &db,
                Os::Windows,
                HanForm::Ja,
                "Yu Mincho",
                weight,
                scripts,
                "漢",
            );
            assert_eq!(o[0], "Yu Mincho/700", "{weight} {scripts:?}");
        }
    }
    // Hiragino Sans は 300・600。400 を求めると 300、500 も 300、550 は 600（500 より重い要求は重い面から）。
    for (weight, want) in [(400, 300), (500, 300), (550, 600), (700, 600)] {
        let db = database();
        let o = order(
            &db,
            Os::Macos,
            HanForm::Ja,
            "Hiragino Sans",
            weight,
            &[Script::Han],
            "漢",
        );
        assert_eq!(o[0], format!("Hiragino Sans/{want}"), "{weight}");
    }
}

#[test]
fn a_weight_just_below_the_bold_line_follows_css_between_regular_and_semibold() {
    let mut db = database();
    add_face(
        &mut db,
        "Two Weights",
        400,
        Stretch::Normal,
        Style::Normal,
        false,
    );
    add_face(
        &mut db,
        "Two Weights",
        600,
        Stretch::Normal,
        Style::Normal,
        false,
    );
    let first =
        |weight| order(&db, Os::Unix, HanForm::Ja, "Two Weights", weight, &[], "a")[0].clone();
    assert_eq!(first(500), "Two Weights/400");
    assert_eq!(first(550), "Two Weights/600");
    assert_eq!(first(599), "Two Weights/600");
}

#[test]
fn a_regular_request_uses_a_bold_only_family_of_the_table_before_later_stages_and_other_regions() {
    // 表の家族も同じ。地域の家族が太字の面しか持たなくても、総当たりの別の地域の細い面より先。
    let mut db = database_with_regions();
    let ids: Vec<ID> = db
        .faces()
        .filter(|f| has_name(f, "Noto Sans CJK KR"))
        .map(|f| f.id)
        .collect();
    for id in ids {
        db.remove_face(id);
    }
    add_face(
        &mut db,
        "Noto Sans CJK KR",
        700,
        Stretch::Normal,
        Style::Normal,
        false,
    );
    let o = order(
        &db,
        Os::Unix,
        HanForm::Ko,
        "Nosuch",
        400,
        &[Script::Han],
        "漢",
    );
    assert_eq!(o[0], "Noto Sans CJK KR/700", "{o:?}");
    // 通常を求めたとき、太字の面しか無い家族は段の最後（香港の 2 段目が 400 を持てば、1 段目の太字より先）。
    let mut db = database();
    add_face(
        &mut db,
        "MingLiU_HKSCS",
        700,
        Stretch::Normal,
        Style::Normal,
        false,
    );
    add_face(
        &mut db,
        "Microsoft JhengHei UI",
        400,
        Stretch::Normal,
        Style::Normal,
        false,
    );
    let o = order(
        &db,
        Os::Windows,
        HanForm::Hk,
        "Nosuch",
        400,
        &[Script::Han],
        "漢",
    );
    assert_eq!(
        o[..2],
        ["Microsoft JhengHei UI/400", "MingLiU_HKSCS/700"],
        "{o:?}"
    );
}

#[test]
fn a_thin_face_of_a_stage_that_has_a_bold_face_comes_before_the_last_search() {
    // 段に太字の面があっても、細い面しか無い家族を落とさない。全部の段のあと、総当たりの前に来る。
    let mut db = database_with_regions();
    add_face(
        &mut db,
        "Noto Sans Devanagari",
        400,
        Stretch::Normal,
        Style::Normal,
        false,
    );
    let o = order(
        &db,
        Os::Unix,
        HanForm::Ja,
        "Nosuch",
        700,
        &[Script::Han, Script::Hangul],
        "漢",
    );
    let pos = |what: &str| o.iter().position(|l| l == what).expect(what);
    assert_eq!(o[0], "Noto Sans CJK JP/700");
    assert!(
        pos("Noto Sans CJK KR/400") > pos("DejaVu Sans/700"),
        "{o:?}"
    );
    // 総当たりの先頭（どの段にも無い家族の太字）より先。
    assert!(pos("Noto Sans CJK KR/400") < pos("Yu Gothic/700"), "{o:?}");
}

#[test]
fn near_faces_are_ordered_by_stretch_then_style_then_weight() {
    let mut db = database();
    // 求めるのは、通常の幅・立体・500。500 の面は無い。
    add_face(
        &mut db,
        "Mixed",
        400,
        Stretch::Condensed,
        Style::Normal,
        false,
    );
    add_face(&mut db, "Mixed", 400, Stretch::Normal, Style::Italic, false);
    add_face(&mut db, "Mixed", 900, Stretch::Normal, Style::Normal, false);
    let request = Request {
        family: Family::Name("Mixed"),
        monospace: false,
        mincho: false,
        weight: Weight(500),
        stretch: Stretch::Normal,
        style: Style::Normal,
    };
    let keys = match_keys(&db, &mut AxisCache::default(), &request);
    let near = near_faces(&db, &keys, &request, "Mixed");
    let names: Vec<String> = near
        .same
        .iter()
        .map(|id| {
            let f = db.face(*id).expect("面がある");
            format!("{:?}/{:?}/{}", f.stretch, f.style, f.weight.0)
        })
        .collect();
    assert_eq!(
        names,
        [
            "Normal/Normal/900",
            "Normal/Italic/400",
            "Condensed/Normal/400"
        ]
    );
    assert!(near.other.is_empty());
}

fn monospace_order(db: &Database, weight: u16) -> Vec<String> {
    let request = Request {
        family: Family::Monospace,
        monospace: true,
        mincho: false,
        weight: Weight(weight),
        stretch: Stretch::Normal,
        style: Style::Normal,
    };
    candidates(db, Os::Unix, &[], HanForm::Ja, &request, &[], "ab")
        .into_iter()
        .map(|id| label(db, id))
        .collect()
}

#[test]
fn a_monospace_request_without_the_exact_weight_keeps_the_monospace_family() {
    // 総称の等幅（Noto Sans Mono、400・700）のほかに、400 だけの等幅の家族がある。
    let mut db = database();
    add_face(
        &mut db,
        "Other Mono",
        400,
        Stretch::Normal,
        Style::Normal,
        true,
    );
    for weight in [100, 300, 500] {
        assert_eq!(
            monospace_order(&db, weight)[0],
            "Noto Sans Mono/400",
            "{weight}"
        );
    }
    for weight in [600, 900] {
        assert_eq!(
            monospace_order(&db, weight)[0],
            "Noto Sans Mono/700",
            "{weight}"
        );
    }
    // ちょうどの面があるときは、指定の家族の面が先頭のまま。
    assert_eq!(monospace_order(&db, 400)[0], "Noto Sans Mono/400");
    assert_eq!(monospace_order(&db, 700)[0], "Noto Sans Mono/700");
}

#[test]
fn a_monospace_request_orders_the_faces_by_css_closeness() {
    // 指定の家族が等幅の面を持たないときは、CSS の順（400 未満は軽い面から、500 より大きいと重い面から）。
    let mut db = database_without(|f| f.monospaced);
    for weight in [200, 400, 800] {
        add_face(
            &mut db,
            "Other Mono",
            weight,
            Stretch::Normal,
            Style::Normal,
            true,
        );
    }
    let first = |weight| monospace_order(&db, weight)[0].clone();
    assert_eq!(first(300), "Other Mono/200");
    assert_eq!(first(600), "Other Mono/800");
    assert_eq!(first(500), "Other Mono/400");
}

#[test]
fn a_machine_without_bold_faces_keeps_the_family_and_then_the_tables() {
    // 太字の面が 1 つも無い機械（400 の面だけ）で 700 を求めたときの並びを固定する。
    let mut db = Database::new();
    let ids = test_faces::install(&mut db);
    let keep: Vec<ID> = ids
        .iter()
        .copied()
        .filter(|id| db.face(*id).is_some_and(|f| f.weight.0 < 600))
        .collect();
    let mut thin = Database::new();
    for id in keep {
        let info = db.face(id).expect("面がある").clone();
        thin.push_face_info(info);
    }
    let kanji = order(
        &thin,
        Os::Windows,
        HanForm::Ja,
        "Yu Mincho",
        700,
        &[Script::Han],
        "漢",
    );
    let latin = order(&thin, Os::Windows, HanForm::Ja, "Yu Mincho", 700, &[], "ab");
    // 指定の家族（細い）、表の家族（細い。漢字の表が先）、総当たりの順。
    assert_eq!(
        kanji[..3],
        ["Yu Mincho/400", "Yu Gothic/400", "Segoe UI/400"]
    );
    assert_eq!(latin[..2], ["Yu Mincho/400", "Segoe UI/400"]);
    // 総当たり（残りの全部の面）は、この後ろに続く。
    assert!(kanji.len() > 3);
}

/// 表が漢字に選ぶ家族（`FACES` に無いもの）を、400 の面として足したデータベース。
fn database_with_regions() -> Database {
    let mut db = database();
    let template = db.faces().next().expect("面がある").clone();
    for family in [
        "Noto Sans CJK KR",
        "Noto Sans CJK TC",
        "Noto Sans CJK HK",
        "Noto Sans CJK SC",
    ] {
        let known = db
            .faces()
            .any(|f| f.families.iter().any(|(n, _)| n == family));
        if known {
            continue;
        }
        let mut info = template.clone();
        info.families = vec![(family.to_string(), fontdb::Language::English_UnitedStates)];
        info.post_script_name = format!("{family}-400");
        info.weight = Weight(400);
        db.push_face_info(info);
    }
    db
}

#[test]
fn a_bold_request_prefers_the_family_of_the_region_over_a_bold_face_of_another_region() {
    let db = database_with_regions();
    let pos = |o: &[String], what: &str| o.iter().position(|l| l == what).expect(what);
    // 日本は、日本の家族に太字がある。
    let ja = order(
        &db,
        Os::Unix,
        HanForm::Ja,
        "Nosuch",
        700,
        &[Script::Han],
        "漢",
    );
    assert_eq!(ja[0], "Noto Sans CJK JP/700");
    // ほかの地域の家族には太字が無い（400 だけ）。地域の家族の細い面が、日本の太字（総当たり）より先。
    for (han, family) in [
        (HanForm::Ko, "Noto Sans CJK KR/400"),
        (HanForm::Tc, "Noto Sans CJK TC/400"),
        (HanForm::Hk, "Noto Sans CJK HK/400"),
        (HanForm::Sc, "Noto Sans CJK SC/400"),
    ] {
        let o = order(&db, Os::Unix, han, "Nosuch", 700, &[Script::Han], "漢");
        assert!(
            pos(&o, family) < pos(&o, "Noto Sans CJK JP/700"),
            "{han:?}: {o:?}"
        );
    }
}

#[test]
fn a_bold_face_in_a_later_stage_is_not_lost_to_a_thin_face_of_an_earlier_one() {
    // アラビア文字の表（Noto Sans Arabic、400 だけ）の細い面が、共通の表の太字（DejaVu Sans の 700）より
    // 先に来ない。括弧のように両方が持つ字が、太字から細字に変わらないようにする。
    let db = database();
    let o = order(
        &db,
        Os::Unix,
        HanForm::Ja,
        "Nosuch",
        700,
        &[Script::Arabic],
        "(",
    );
    assert_eq!(o[0], "DejaVu Sans/700");
    let thin = o
        .iter()
        .position(|l| l == "Noto Sans Arabic/400")
        .expect("面がある");
    assert!(thin > 0);
}

#[test]
fn the_same_family_in_the_table_is_not_repeated_for_other_weights_of_the_family() {
    // ちょうどの面がある家族には、同じ家族の別の太さを足さない（並びが今のままになる）。
    let db = database();
    let o = order(
        &db,
        Os::Unix,
        HanForm::Ja,
        "Nosuch",
        700,
        &[Script::Han],
        "漢",
    );
    assert_eq!(
        o.iter()
            .filter(|l| l.as_str() == "Noto Sans CJK JP/900")
            .count(),
        1
    );
    assert_eq!(o[0], "Noto Sans CJK JP/700");
}

#[test]
fn a_variable_face_counts_as_exact_inside_its_range_and_near_outside() {
    let mut db = Database::new();
    db.load_font_data(include_bytes!("../../tests/fonts/HayateTestVariable.ttf").to_vec());
    // 範囲（100〜900）の内も外も、指定の家族の面が先頭に来る（外は、同じ側の近い面として）。
    for weight in [100, 400, 700, 900, 50, 1000] {
        let request = Request {
            family: Family::Name("HayateTestVariable"),
            monospace: false,
            mincho: false,
            weight: Weight(weight),
            stretch: Stretch::Normal,
            style: Style::Normal,
        };
        let first = candidates(&db, Os::Unix, &[], HanForm::Ja, &request, &[], "a");
        assert_eq!(label(&db, first[0]), "HayateTestVariable/400", "{weight}");
    }
    // 範囲は、軸の範囲を覚える。
    let mut axes = AxisCache::default();
    let request = Request {
        family: Family::Name("HayateTestVariable"),
        monospace: false,
        mincho: false,
        weight: Weight(1000),
        stretch: Stretch::Normal,
        style: Style::Normal,
    };
    let face = db.faces().next().expect("面がある");
    let key = MatchKey::new(&request, face, &db, &mut axes);
    assert_eq!(key.range, (100, 900));
    assert!(key.is_near());
    assert!(key.same_side(1000));
    assert!(key.same_side(50));
}

#[test]
fn a_monospace_request_breaks_a_tie_in_favour_of_the_monospace_family() {
    // 別の等幅の家族の面を、指定の家族より先に（番号が小さく）入れる。同じ順位なら指定の家族が先。
    let mut db = Database::new();
    db.set_monospace_family("Noto Sans Mono");
    let template = database().faces().next().expect("面がある").clone();
    for family in ["Other Mono", "Noto Sans Mono"] {
        let mut info = template.clone();
        info.families = vec![(family.to_string(), fontdb::Language::English_UnitedStates)];
        info.weight = Weight(400);
        info.monospaced = true;
        db.push_face_info(info);
    }
    assert_eq!(monospace_order(&db, 500)[0], "Noto Sans Mono/400");
}

#[test]
fn a_regular_request_also_keeps_the_family_of_the_table_before_an_exact_weight() {
    // 漢字とかなが混ざる簡体字の語。先の家族（YaHei UI）が 290・400、後ろの家族（Yu Gothic）が 300・500
    // を持っていても、300・500 は先の家族の近い太さになり、400 と同じ家族のままになる。
    let mut db = database();
    for (family, weight) in [
        ("Microsoft YaHei UI", 290),
        ("Yu Gothic", 300),
        ("Yu Gothic", 500),
    ] {
        add_face(
            &mut db,
            family,
            weight,
            Stretch::Normal,
            Style::Normal,
            false,
        );
    }
    for (weight, first) in [(300, 290), (500, 400)] {
        let o = order(
            &db,
            Os::Windows,
            HanForm::Sc,
            "Nosuch",
            weight,
            &[Script::Han, Script::Hiragana],
            "漢か",
        );
        assert_eq!(
            o[0],
            format!("Microsoft YaHei UI/{first}"),
            "{weight} {o:?}"
        );
    }
}

#[test]
fn the_first_family_of_the_table_wins_over_an_exact_weight_of_a_later_one() {
    // 香港の 1 段目が 600 だけ、2 段目が 700 だけのとき、700 を求めても、先の家族の近い太さを使う。
    let mut db = database();
    for (family, weight) in [("MingLiU_HKSCS", 600), ("Microsoft JhengHei UI", 700)] {
        add_face(
            &mut db,
            family,
            weight,
            Stretch::Normal,
            Style::Normal,
            false,
        );
    }
    let o = order(
        &db,
        Os::Windows,
        HanForm::Hk,
        "Nosuch",
        700,
        &[Script::Han],
        "漢",
    );
    assert_eq!(
        o[..2],
        ["MingLiU_HKSCS/600", "Microsoft JhengHei UI/700"],
        "{o:?}"
    );
}

/// PingFang が一覧に無い macOS の中国語の家族（太さは、実機の一覧のとおり）。
const MACOS_CHINESE_WITHOUT_PINGFANG: &[(&str, &[u16])] = &[
    ("Arial Unicode MS", &[400]),
    ("Hiragino Sans GB", &[300, 600]),
    ("Heiti SC", &[300, 400]),
    ("Heiti TC", &[300, 400]),
    ("Songti SC", &[300, 400, 700, 900]),
    ("Songti TC", &[300, 400, 700]),
];

fn macos_chinese_database(families: &[(&str, &[u16])]) -> Database {
    let mut db = database();
    for &(family, weights) in families {
        for &weight in weights {
            add_face(
                &mut db,
                family,
                weight,
                Stretch::Normal,
                Style::Normal,
                false,
            );
        }
    }
    db
}

/// 無い家族を指定した本で、漢字に最初に使う面。
fn first_chinese(db: &Database, han: HanForm, weight: u16) -> String {
    order(db, Os::Macos, han, "無い家族", weight, &[Script::Han], "漢")[0].clone()
}

#[test]
fn chinese_on_macos_without_pingfang() {
    let db = macos_chinese_database(MACOS_CHINESE_WITHOUT_PINGFANG);
    // 簡体字は、細いほうも太いほうも Hiragino Sans GB（400 の面は無いので 300）。
    assert_eq!(first_chinese(&db, HanForm::Sc, 400), "Hiragino Sans GB/300");
    assert_eq!(first_chinese(&db, HanForm::Sc, 700), "Hiragino Sans GB/600");
    // 繁体字と香港は、本文が Heiti TC、太字は（Heiti TC に無いので）Songti TC。
    for han in [HanForm::Tc, HanForm::Hk] {
        assert_eq!(first_chinese(&db, han, 400), "Heiti TC/400", "{han:?}");
        assert_eq!(first_chinese(&db, han, 700), "Songti TC/700", "{han:?}");
    }
}

#[test]
fn chinese_on_macos_prefers_pingfang() {
    let mut families = MACOS_CHINESE_WITHOUT_PINGFANG.to_vec();
    families.extend_from_slice(&[
        ("PingFang SC", &[400, 600]),
        ("PingFang TC", &[400, 600]),
        ("PingFang HK", &[400, 600]),
    ]);
    let db = macos_chinese_database(&families);
    for (han, family) in [
        (HanForm::Sc, "PingFang SC"),
        (HanForm::Tc, "PingFang TC"),
        (HanForm::Hk, "PingFang HK"),
    ] {
        assert_eq!(first_chinese(&db, han, 400), format!("{family}/400"));
        assert_eq!(first_chinese(&db, han, 700), format!("{family}/600"));
    }
}

#[test]
fn a_heavy_request_on_macos_stays_in_pingfang() {
    // PingFang の太さは 100〜600。800・900 を求めても、後ろの Songti の 700・900 に替えない。
    const PINGFANG: &[u16] = &[100, 200, 300, 400, 500, 600];
    let mut families = MACOS_CHINESE_WITHOUT_PINGFANG.to_vec();
    families.extend_from_slice(&[
        ("PingFang SC", PINGFANG),
        ("PingFang TC", PINGFANG),
        ("PingFang HK", PINGFANG),
    ]);
    let db = macos_chinese_database(&families);
    for (han, family) in [
        (HanForm::Sc, "PingFang SC"),
        (HanForm::Tc, "PingFang TC"),
        (HanForm::Hk, "PingFang HK"),
    ] {
        for weight in [800, 900] {
            assert_eq!(first_chinese(&db, han, weight), format!("{family}/600"));
        }
    }
}

#[test]
fn punctuation_after_latin_letters_uses_the_region_family_before_the_catch_all_on_macos() {
    // 欧文の字を含む語に付いた全角の約物（「Word、」）。地域の表は共通の表より後ろで引くが、何でも持つ
    // `Arial Unicode MS` は、その地域の表よりも後ろ。
    let db = macos_chinese_database(&[
        ("Arial Unicode MS", &[400]),
        ("Hiragino Sans GB", &[300, 600]),
    ]);
    for (han, family) in [
        (HanForm::Ja, "Hiragino Sans/"),
        (HanForm::Sc, "Hiragino Sans GB/"),
    ] {
        for weight in [400, 700] {
            let o = order(
                &db,
                Os::Macos,
                han,
                "Nosuch",
                weight,
                &[AFTER_COMMON, Script::Han],
                "Word、",
            );
            // 無い家族は `None` になり、`Option` の大小の比べを通ってしまうので、並びにあることを先に確かめる。
            let position = |name: &str| {
                let found = o.iter().position(|f| f.starts_with(name));
                found.unwrap_or_else(|| panic!("{name} is missing: {han:?} {weight} {o:?}"))
            };
            // 欧文の共通の家族は、地域の表より先のまま（太字では、細い面しか無いので後ろへ回る）。
            if weight == 400 {
                assert!(
                    position("Apple Color Emoji/") < position(family),
                    "{han:?} {o:?}"
                );
            }
            assert!(
                position(family) < position("Arial Unicode MS/"),
                "{han:?} {weight} {o:?}"
            );
        }
    }
}
