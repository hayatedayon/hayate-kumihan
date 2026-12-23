//! 等幅の道の並び。

use super::*;
use crate::test_faces;

const MONO: &str = "Noto Sans Mono";

/// 合成の面に、表の繁体字・韓国の家族を足した一覧。
fn database() -> Database {
    let mut db = Database::new();
    test_faces::install(&mut db);
    add(&mut db, "Noto Sans CJK TC", 400, false);
    add(&mut db, "Noto Sans CJK KR", 400, false);
    db.set_monospace_family(MONO);
    db
}

fn add(db: &mut Database, family: &str, weight: u16, monospaced: bool) {
    let mut info = db.faces().next().expect("面がある").clone();
    info.families = vec![(family.to_string(), fontdb::Language::English_UnitedStates)];
    info.post_script_name = format!("{family}-{weight}");
    info.weight = Weight(weight);
    info.stretch = Stretch::Normal;
    info.style = Style::Normal;
    info.monospaced = monospaced;
    db.push_face_info(info);
}

fn remove(db: &mut Database, family: &str, weight: Option<u16>) {
    let ids: Vec<ID> = db
        .faces()
        .filter(|face| face.families.iter().any(|(name, _)| name == family))
        .filter(|face| weight.is_none_or(|w| face.weight.0 == w))
        .map(|face| face.id)
        .collect();
    for id in ids {
        db.remove_face(id);
    }
}

fn order(db: &Database, han: HanForm, weight: u16, scripts: &[Script], word: &str) -> Vec<String> {
    let request = Request {
        family: Family::Name(db.family_name(&Family::Monospace)),
        monospace: true,
        mincho: false,
        weight: Weight(weight),
        stretch: Stretch::Normal,
        style: Style::Normal,
    };
    candidates(db, Os::Unix, &[], han, &request, scripts, word)
        .into_iter()
        .map(|id| {
            let face = db.face(id).expect("面がある");
            format!("{}/{}", face.families[0].0, face.weight.0)
        })
        .collect()
}

fn position(order: &[String], label: &str) -> usize {
    order
        .iter()
        .position(|l| l == label)
        .unwrap_or_else(|| panic!("{label} が無い: {order:?}"))
}

#[test]
fn a_word_with_a_script_uses_the_tables_before_the_other_monospace_faces() {
    let db = database();
    for (han, gothic) in [
        (HanForm::Ja, "Noto Sans CJK JP/400"),
        (HanForm::Sc, "Noto Sans CJK SC/400"),
        (HanForm::Tc, "Noto Sans CJK TC/400"),
        (HanForm::Ko, "Noto Sans CJK KR/400"),
    ] {
        let o = order(&db, han, 400, &[Script::Han], "本");
        assert_eq!(o[0], "Noto Sans Mono/400", "{han:?}");
        assert_eq!(o[1], gothic, "{han:?}");
        assert!(position(&o, gothic) < position(&o, "Courier New/400"));
    }
    // ハングルの語は、本の言語によらず韓国の家族。
    let o = order(&db, HanForm::Ja, 400, &[Script::Hangul], "한");
    assert_eq!(o[1], "Noto Sans CJK KR/400");
    assert!(position(&o, "Noto Sans CJK KR/400") < position(&o, "Courier New/400"));
}

#[test]
fn a_latin_word_uses_the_other_monospace_faces_before_the_tables() {
    let db = database();
    let o = order(&db, HanForm::Ja, 400, &[], "ab");
    assert_eq!(o[0], "Noto Sans Mono/400");
    assert!(position(&o, "Courier New/400") < position(&o, "DejaVu Sans/400"));
}

#[test]
fn a_latin_word_with_full_width_punctuation_uses_the_region_table_before_other_monospace() {
    let db = database();
    let scripts = [Script::Unknown, Script::Han];
    let o = order(&db, HanForm::Ja, 400, &scripts, "a（");
    assert_eq!(o[0], "Noto Sans Mono/400");
    assert!(
        position(&o, "Noto Sans CJK JP/400") < position(&o, "Courier New/400"),
        "{o:?}"
    );
    // 総称の家族に太字が無いときは、欧文の頭はほかの等幅の太字で、約物はその次に地域の表。
    let mut db = database();
    remove(&mut db, MONO, Some(700));
    add(&mut db, "Other Mono", 700, true);
    let o = order(&db, HanForm::Ja, 700, &scripts, "a（");
    assert_eq!(o[0], "Other Mono/700");
    assert!(
        position(&o, "Noto Sans CJK JP/700") < position(&o, "Noto Sans Mono/400"),
        "{o:?}"
    );
}

#[test]
fn without_the_generic_family_another_monospace_face_heads_every_word() {
    let mut db = database();
    remove(&mut db, MONO, None);
    add(&mut db, "Other Mono", 400, true);
    db.set_monospace_family(MONO);
    for (scripts, word) in [
        (&[][..], "ab"),
        (&[Script::Cyrillic][..], "ж"),
        (&[Script::Unknown, Script::Han][..], "a（"),
    ] {
        let o = order(&db, HanForm::Ja, 400, scripts, word);
        assert!(
            o[0] == "Courier New/400" || o[0] == "Other Mono/400",
            "{word}: {o:?}"
        );
    }
}

#[test]
fn the_near_face_of_the_generic_family_comes_before_other_monospace_families() {
    let mut db = database();
    for weight in [300, 500, 600, 800, 900] {
        add(&mut db, "Other Mono", weight, true);
    }
    for (weight, expected) in [
        (300, "Noto Sans Mono/400"),
        (400, "Noto Sans Mono/400"),
        (500, "Noto Sans Mono/400"),
        (600, "Noto Sans Mono/700"),
        (700, "Noto Sans Mono/700"),
        (800, "Noto Sans Mono/700"),
        (900, "Noto Sans Mono/700"),
    ] {
        for (scripts, word) in [(&[][..], "ab"), (&[Script::Han][..], "本")] {
            let o = order(&db, HanForm::Ja, weight, scripts, word);
            assert_eq!(o[0], expected, "{weight} {word}");
        }
    }
}

#[test]
fn a_bold_request_without_a_bold_generic_face_uses_another_bold() {
    // 総称の家族が細い面だけ。欧文は、ほかの等幅の家族の太字。漢字は、表の家族の太字。
    let mut db = database();
    remove(&mut db, MONO, Some(700));
    add(&mut db, "Other Mono", 700, true);
    let latin = order(&db, HanForm::Ja, 700, &[], "ab");
    assert_eq!(latin[0], "Other Mono/700");
    let kanji = order(&db, HanForm::Ja, 700, &[Script::Han], "本");
    assert_eq!(kanji[0], "Noto Sans CJK JP/700");
}

#[test]
fn without_any_monospace_bold_latin_stays_thin_and_a_script_word_takes_the_table_bold() {
    let mut db = database();
    remove(&mut db, MONO, Some(700));
    let latin = order(&db, HanForm::Ja, 700, &[], "ab");
    assert_eq!(latin[0], "Noto Sans Mono/400");
    let kanji = order(&db, HanForm::Ja, 700, &[Script::Han], "本");
    assert_eq!(kanji[0], "Noto Sans CJK JP/700");
    assert!(position(&kanji, "Noto Sans CJK JP/700") < position(&kanji, "Noto Sans Mono/400"));
}

#[test]
fn the_flag_decides_the_path_and_is_part_of_the_cache_key() {
    let db = database();
    let mut cache = MatchCache::default();
    let mut first = |monospace: bool| {
        let request = Request {
            family: Family::Name(MONO),
            monospace,
            mincho: false,
            weight: Weight(400),
            stretch: Stretch::Normal,
            style: Style::Normal,
        };
        candidates_cached(
            &mut cache,
            &db,
            Os::Unix,
            &[],
            HanForm::Ja,
            &request,
            &[Script::Arabic],
            "ab",
        )
        .to_vec()
    };
    let named = first(false);
    let mono = first(true);
    assert_ne!(named, mono);
    assert_eq!(first(false), named);
}

#[test]
fn the_macos_table_takes_the_added_families_only_where_the_first_has_no_face() {
    let mut db = Database::new();
    test_faces::install(&mut db);
    for (family, weight) in [
        ("Ayuthaya", 400),
        ("Thonburi", 400),
        ("Thonburi", 700),
        ("Telugu Sangam MN", 400),
        ("Kohinoor Telugu", 400),
        ("Kohinoor Telugu", 700),
        ("Kefa III", 400),
        ("Kefa", 400),
    ] {
        add(&mut db, family, weight, false);
    }
    let first = |db: &Database, script: Script, weight: u16| {
        let request = Request {
            family: Family::Serif,
            monospace: false,
            mincho: false,
            weight: Weight(weight),
            stretch: Stretch::Normal,
            style: Style::Normal,
        };
        // 指定の家族の面は除いて、文字種の表が選ぶ最初の面を見る。
        let spec = db.family_name(&Family::Serif);
        candidates(db, Os::Macos, &[], HanForm::Ja, &request, &[script], "x")
            .into_iter()
            .map(|id| db.face(id).expect("面がある"))
            .find(|face| face.families.iter().all(|(name, _)| name != spec))
            .map(|face| format!("{}/{}", face.families[0].0, face.weight.0))
            .expect("候補がある")
    };
    db.set_serif_family("Nosuch");
    assert_eq!(first(&db, Script::Thai, 400), "Ayuthaya/400");
    assert_eq!(first(&db, Script::Thai, 700), "Thonburi/700");
    assert_eq!(first(&db, Script::Telugu, 400), "Telugu Sangam MN/400");
    assert_eq!(first(&db, Script::Telugu, 700), "Kohinoor Telugu/700");
    assert_eq!(first(&db, Script::Ethiopic, 400), "Kefa/400");
    remove(&mut db, "Kefa", None);
    assert_eq!(first(&db, Script::Ethiopic, 400), "Kefa III/400");
}
