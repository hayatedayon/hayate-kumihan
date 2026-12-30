//! 候補の順の試験。
//!
//! 順は、cosmic-text の `FontFallbackIter` と `get_font_matches` が決めていたものを写して作った。
//! 写したあと cosmic-text を外したので、そのときの結果を、控え（`GOLDEN_ORDERS`・`GOLDEN_UNIX_TABLE`）に
//! 残して比べている。控えは、全部の組み合わせ（OS 3 つ、ロケール 8 つ、家族・太さ・幅・傾き・文字種・語）で
//! 面の並びを、面の番号の並びにして FNV-1a 64 に通した値。`ja`・`zh-TW`・`zh-HK`・`ko`・`zh-CN` の 15 行は
//! cosmic-text が返した値で、`ja-JP`・`en-US`・空の 9 行は、言語の読みの結果が日本になるので `ja` の行と
//! 同じ値にしてある（漢字の字体を言語の主な部分で選ぶようにした）。等幅の指定の並びを変えたので、値は
//! そのあとに取り直している（等幅以外の指定の並びは変わっていない）。
//!
//! 面は `test_faces` の合成の一覧（太さ違い、傾き、幅、等幅、絵文字、OS 3 つの表に出る家族名）に、
//! 本の字体の印を持つ面を 1 つ足したもの。

use super::*;

/// ロケールの文字列から、地域（決まらなければ日本）。`FontSystem` が作るときと同じ決め方。
fn han_of(locale: &str) -> HanForm {
    HanForm::of_language(locale).unwrap_or(HanForm::DEFAULT)
}
use crate::fonts::BOOK_FAMILY_MARKER;
use crate::test_faces;
use fontdb::Language;
use std::collections::BTreeSet;
use unicode_script::UnicodeScript;

const OSES: &[Os] = &[Os::Unix, Os::Windows, Os::Macos];
const BOOK_NAME: &str = "\u{1}kumihan-book-test";

/// 合成の面と、本の字体の印を持つ面 1 つを入れたデータベース。ほかに macOS の表が禁じる
/// `.LastResort` の面も入れる。
fn database() -> Database {
    let mut db = Database::new();
    let ids = test_faces::install(&mut db);
    let template = db.face(ids[0]).expect("面がある").clone();
    for (families, post_script) in [
        (
            vec![
                (BOOK_NAME.to_string(), Language::English_UnitedStates),
                (
                    BOOK_FAMILY_MARKER.to_string(),
                    Language::English_UnitedStates,
                ),
            ],
            "BookFace",
        ),
        (
            vec![(".LastResort".to_string(), Language::English_UnitedStates)],
            "LastResort",
        ),
    ] {
        let mut info = template.clone();
        info.families = families;
        info.post_script_name = post_script.to_string();
        db.push_face_info(info);
    }
    db.set_monospace_family("Noto Sans Mono");
    db.set_sans_serif_family("Open Sans");
    db.set_serif_family("DejaVu Serif");
    db
}

fn families() -> Vec<Family<'static>> {
    let mut out: Vec<Family<'static>> = test_faces::FACES
        .iter()
        .map(|spec| Family::Name(spec.family))
        .collect();
    out.dedup();
    out.push(Family::Name("Nosuch"));
    out.push(Family::Name(BOOK_NAME));
    out.extend([
        Family::Serif,
        Family::SansSerif,
        Family::Monospace,
        Family::Cursive,
        Family::Fantasy,
    ]);
    out
}

/// FNV-1a 64 に、文字列を足す。
fn feed(h: &mut u64, text: &str) {
    for byte in text.bytes() {
        *h ^= u64::from(byte);
        *h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
}

const FNV_START: u64 = 0xcbf2_9ce4_8422_2325;

/// OS とロケールごとの並びの控え（OS、ロケール、組み合わせの数、値）。上の説明のとおり、`ja`・`zh-TW`・
/// `zh-HK`・`ko`・`zh-CN` の行は cosmic-text が返した値、`ja-JP`・`en-US`・空の行は `ja` の行と同じ値。
const GOLDEN_ORDERS: &[(Os, &str, usize, u64)] = &[
    (Os::Unix, "ja", 10296, 0x9d00f5f313cf4221),
    (Os::Unix, "ja-JP", 10296, 0x9d00f5f313cf4221),
    (Os::Unix, "en-US", 10296, 0x9d00f5f313cf4221),
    (Os::Unix, "zh-TW", 10296, 0xf7e9a405c24d06e9),
    (Os::Unix, "zh-HK", 10296, 0xf7e9a405c24d06e9),
    (Os::Unix, "ko", 10296, 0xf7e9a405c24d06e9),
    (Os::Unix, "zh-CN", 10296, 0x0afa98ad81691665),
    (Os::Unix, "", 10296, 0x9d00f5f313cf4221),
    (Os::Windows, "ja", 10296, 0x4d3b29fa1445834d),
    (Os::Windows, "ja-JP", 10296, 0x4d3b29fa1445834d),
    (Os::Windows, "en-US", 10296, 0x4d3b29fa1445834d),
    (Os::Windows, "zh-TW", 10296, 0x9ddbc1c8c010e1f9),
    (Os::Windows, "zh-HK", 10296, 0x9ddbc1c8c010e1f9),
    (Os::Windows, "ko", 10296, 0x9ddbc1c8c010e1f9),
    (Os::Windows, "zh-CN", 10296, 0x31320f671932bf55),
    (Os::Windows, "", 10296, 0x4d3b29fa1445834d),
    (Os::Macos, "ja", 10296, 0xb5f109eab70bb669),
    (Os::Macos, "ja-JP", 10296, 0xb5f109eab70bb669),
    (Os::Macos, "en-US", 10296, 0xb5f109eab70bb669),
    (Os::Macos, "zh-TW", 10296, 0xc438c8ba6eeb2981),
    (Os::Macos, "zh-HK", 10296, 0xc438c8ba6eeb2981),
    (Os::Macos, "ko", 10296, 0xc438c8ba6eeb2981),
    (Os::Macos, "zh-CN", 10296, 0xc438c8ba6eeb2981),
    (Os::Macos, "", 10296, 0xb5f109eab70bb669),
];

/// 覚えを通る道（同じ `MatchCache` を使い続ける）と、通らない道（毎回新しい `MatchCache`）は、
/// 指定・文字種・語を混ぜて続けて呼んでも、覚えの上限を超えて捨てたあとも、同じ並びを返す。
#[test]
fn the_remembered_order_is_the_order_of_the_first_time() {
    let db = database();
    let mut cache = MatchCache::default();
    let scripts_pool = [
        Script::Han,
        Script::Hiragana,
        Script::Katakana,
        Script::Latin,
        Script::Arabic,
        Script::Hebrew,
        Script::Hangul,
        Script::Thai,
        Script::Common,
        Script::Yi,
    ];
    let words = ["見る", "", "abc", "あ"];
    let mut calls = 0usize;
    let mut check =
        |cache: &mut MatchCache, os, locale, request: &Request<'_>, scripts: &[Script], word| {
            let fresh = candidates(
                &db,
                os,
                &[BOOK_FAMILY_MARKER],
                han_of(locale),
                request,
                scripts,
                word,
            );
            let kept = candidates_cached(
                cache,
                &db,
                os,
                &[BOOK_FAMILY_MARKER],
                han_of(locale),
                request,
                scripts,
                word,
            )
            .to_vec();
            assert_eq!(fresh, kept, "{os:?} {locale:?} {scripts:?} {word:?}");
            calls += 1;
        };
    // 文字種の組を、先頭の並びの覚えの上限（64 組）を超えるほど変えて、同じ指定で何度も呼ぶ。
    for family in families() {
        let request = Request {
            family,
            monospace: family == Family::Monospace,
            mincho: false,
            weight: Weight(400),
            stretch: Stretch::Normal,
            style: Style::Normal,
        };
        for a in 0..scripts_pool.len() {
            for b in 0..scripts_pool.len() {
                for c in [None, Some(0usize), Some(3), Some(7)] {
                    let mut scripts = vec![scripts_pool[a], scripts_pool[b]];
                    scripts.extend(c.map(|c| scripts_pool[c]));
                    for word in words {
                        check(&mut cache, Os::Unix, "ja", &request, &scripts, word);
                    }
                }
            }
        }
    }
    // 指定を、指定の覚えの上限（256 通り）を超えるほど変える（太さを 1 通りずつ）。
    for weight in 1..=300u16 {
        let request = Request {
            family: Family::Serif,
            monospace: false,
            mincho: false,
            weight: Weight(weight),
            stretch: Stretch::Normal,
            style: Style::Normal,
        };
        for os in [Os::Unix, Os::Windows, Os::Macos] {
            check(&mut cache, os, "ja", &request, &[Script::Han], "見る");
            check(&mut cache, os, "en-US", &request, &[], "abc");
        }
    }
    assert!(calls > 3000, "{calls}");
}

/// `GOLDEN_ORDERS` から、等幅の指定を外した値。等幅の並びを変える前の作りで出した値なので、`GOLDEN_ORDERS` を
/// 取り直しても、この値は変えない（ほかの指定の並びを意図して変えたときだけ取り直す）。
const GOLDEN_ORDERS_WITHOUT_MONOSPACE: &[(Os, &str, u64)] = &[
    (Os::Unix, "ja", 0xe057_3abc_3307_97d9),
    (Os::Unix, "ja-JP", 0xe057_3abc_3307_97d9),
    (Os::Unix, "en-US", 0xe057_3abc_3307_97d9),
    (Os::Unix, "zh-TW", 0x502a_1ef0_5b39_53cd),
    (Os::Unix, "zh-HK", 0x502a_1ef0_5b39_53cd),
    (Os::Unix, "ko", 0x502a_1ef0_5b39_53cd),
    (Os::Unix, "zh-CN", 0xc500_2bf7_6592_dba5),
    (Os::Unix, "", 0xe057_3abc_3307_97d9),
    (Os::Windows, "ja", 0x5e38_6b5e_bc38_b599),
    (Os::Windows, "ja-JP", 0x5e38_6b5e_bc38_b599),
    (Os::Windows, "en-US", 0x5e38_6b5e_bc38_b599),
    (Os::Windows, "zh-TW", 0xd061_8157_d5e7_63d9),
    (Os::Windows, "zh-HK", 0xd061_8157_d5e7_63d9),
    (Os::Windows, "ko", 0xd061_8157_d5e7_63d9),
    (Os::Windows, "zh-CN", 0xb092_7c56_cb29_02c5),
    (Os::Windows, "", 0x5e38_6b5e_bc38_b599),
    (Os::Macos, "ja", 0xe0dc_ddac_d7ac_74b1),
    (Os::Macos, "ja-JP", 0xe0dc_ddac_d7ac_74b1),
    (Os::Macos, "en-US", 0xe0dc_ddac_d7ac_74b1),
    (Os::Macos, "zh-TW", 0x46ac_7925_65a7_1731),
    (Os::Macos, "zh-HK", 0x46ac_7925_65a7_1731),
    (Os::Macos, "ko", 0x46ac_7925_65a7_1731),
    (Os::Macos, "zh-CN", 0x46ac_7925_65a7_1731),
    (Os::Macos, "", 0xe0dc_ddac_d7ac_74b1),
];

#[test]
fn the_order_equals_the_recorded_order() {
    let script_sets: &[&[Script]] = &[
        &[],
        &[Script::Han],
        &[Script::Hiragana],
        &[Script::Han, Script::Latin],
        &[Script::Arabic],
        &[Script::Hebrew],
        &[Script::Hangul],
        &[Script::Common],
        &[Script::Han, Script::Hiragana, Script::Katakana],
        &[Script::Yi],
        &[Script::Thai],
    ];
    let words = ["見る", "", "abc"];
    let db = database();
    let face_ids: Vec<ID> = db.faces().map(|f| f.id).collect();
    let index = |id: ID| face_ids.iter().position(|f| *f == id).expect("面");
    let mut total = 0usize;
    for &(os, locale, cases_expected, expected) in GOLDEN_ORDERS {
        let mut h = FNV_START;
        // 等幅を外した値。等幅の並びを変えて `h` を取り直すときに、ほかの指定の並びが変わっていないことを
        // 確かめる。
        let mut others = FNV_START;
        let mut cases = 0usize;
        for family in families() {
            for weight in [300, 400, 700] {
                for stretch in [Stretch::Normal, Stretch::Condensed] {
                    for style in [Style::Normal, Style::Italic] {
                        let request = Request {
                            family,
                            monospace: family == Family::Monospace,
                            mincho: false,
                            weight: Weight(weight),
                            stretch,
                            style,
                        };
                        for &scripts in script_sets {
                            for word in words {
                                let order: Vec<usize> = candidates(
                                    &db,
                                    os,
                                    &[BOOK_FAMILY_MARKER],
                                    han_of(locale),
                                    &request,
                                    scripts,
                                    word,
                                )
                                .into_iter()
                                .map(index)
                                .collect();
                                feed(&mut h, &format!("{order:?}"));
                                if family != Family::Monospace {
                                    feed(&mut others, &format!("{order:?}"));
                                }
                                cases += 1;
                            }
                        }
                    }
                }
            }
        }
        // 控えを意図して変えるとき（字体の一覧や表を変えたとき）は、`HAYATE_PRINT_GOLDEN=1` で新しい行を出す。
        if std::env::var_os("HAYATE_PRINT_GOLDEN").is_some() {
            println!("    ({os:?}, {locale:?}, {cases}, {h:#018x}),");
            println!("    others ({os:?}, {locale:?}, {others:#018x}),");
            // 新しい行を全部出すため、比べずに次の行へ進む（出し終わってから、最後で落とす）。
            total += cases;
            continue;
        }
        assert_eq!(cases, cases_expected, "{os:?} locale={locale:?}");
        assert_eq!(h, expected, "{os:?} locale={locale:?} actual={h:#018x}");
        let expected_others = GOLDEN_ORDERS_WITHOUT_MONOSPACE
            .iter()
            .find(|row| row.0 == os && row.1 == locale)
            .map(|row| row.2);
        assert_eq!(
            Some(others),
            expected_others,
            "{os:?} locale={locale:?} actual={others:#018x}"
        );
        total += cases;
    }
    assert!(total > 100_000, "{total}");
    // この変数が立った環境で、何も比べずに通らないようにする。
    assert!(
        std::env::var_os("HAYATE_PRINT_GOLDEN").is_none(),
        "新しい行を出した。HAYATE_PRINT_GOLDEN を外して確かめる"
    );
}

#[test]
fn the_orders_are_not_all_the_same() {
    // 表が効いていること（3 つの OS と、ロケールで順が変わること）を確かめる。
    let db = database();
    let request = Request {
        family: Family::Name("Nosuch"),
        monospace: false,
        mincho: false,
        weight: Weight(400),
        stretch: Stretch::Normal,
        style: Style::Normal,
    };
    let order = |os, locale| {
        candidates(
            &db,
            os,
            &[BOOK_FAMILY_MARKER],
            han_of(locale),
            &request,
            &[Script::Han],
            "見",
        )
    };
    assert_ne!(order(Os::Unix, "ja"), order(Os::Windows, "ja"));
    assert_ne!(order(Os::Windows, "ja"), order(Os::Macos, "ja"));
    assert_ne!(order(Os::Unix, "ja"), order(Os::Unix, "zh-CN"));
    // 漢字の字体は、言語の主な部分で決まる（`ja-JP` も日本語）。言語が決まらないものも日本語。
    assert_eq!(order(Os::Unix, "ja"), order(Os::Unix, "ja-JP"));
    assert_eq!(order(Os::Unix, "ja"), order(Os::Unix, "en-US"));
    assert_eq!(order(Os::Unix, "ja"), order(Os::Unix, ""));
}

#[test]
fn a_book_face_is_never_a_fallback_but_can_be_named() {
    let db = database();
    let book = db
        .faces()
        .find(|face| face.post_script_name == "BookFace")
        .map(|face| face.id)
        .expect("本の面がある");
    for &os in OSES {
        let other = Request {
            family: Family::Name("Nosuch"),
            monospace: false,
            mincho: false,
            weight: Weight(400),
            stretch: Stretch::Normal,
            style: Style::Normal,
        };
        let order = candidates(
            &db,
            os,
            &[BOOK_FAMILY_MARKER],
            HanForm::Ja,
            &other,
            &[Script::Han],
            "見",
        );
        assert!(!order.contains(&book), "{os:?}");
        let named = Request {
            family: Family::Name(BOOK_NAME),
            ..other
        };
        let order = candidates(
            &db,
            os,
            &[BOOK_FAMILY_MARKER],
            HanForm::Ja,
            &named,
            &[Script::Han],
            "見",
        );
        assert_eq!(order.first(), Some(&book), "{os:?}");
    }
}

/// 表が引く文字種。控えの値は、この並びの番号（0 から）を使って作る（`unicode_script` の版で `Debug` の
/// 綴りが変わっても、控えの値が変わらない）。名前は読む人のため。表に文字種を足したら、最後に足す。
const TABLE_SCRIPTS: &[(Script, &str)] = &[
    (Script::Adlam, "Adlam"),
    (Script::Arabic, "Arabic"),
    (Script::Armenian, "Armenian"),
    (Script::Bengali, "Bengali"),
    (Script::Bopomofo, "Bopomofo"),
    (Script::Braille, "Braille"),
    (Script::Buhid, "Buhid"),
    (Script::Canadian_Aboriginal, "Canadian_Aboriginal"),
    (Script::Chakma, "Chakma"),
    (Script::Cherokee, "Cherokee"),
    (Script::Deseret, "Deseret"),
    (Script::Devanagari, "Devanagari"),
    (Script::Ethiopic, "Ethiopic"),
    (Script::Georgian, "Georgian"),
    (Script::Gothic, "Gothic"),
    (Script::Grantha, "Grantha"),
    (Script::Gujarati, "Gujarati"),
    (Script::Gurmukhi, "Gurmukhi"),
    (Script::Han, "Han"),
    (Script::Hangul, "Hangul"),
    (Script::Hanunoo, "Hanunoo"),
    (Script::Hebrew, "Hebrew"),
    (Script::Hiragana, "Hiragana"),
    (Script::Javanese, "Javanese"),
    (Script::Kannada, "Kannada"),
    (Script::Katakana, "Katakana"),
    (Script::Khmer, "Khmer"),
    (Script::Lao, "Lao"),
    (Script::Malayalam, "Malayalam"),
    (Script::Mongolian, "Mongolian"),
    (Script::Myanmar, "Myanmar"),
    (Script::Oriya, "Oriya"),
    (Script::Runic, "Runic"),
    (Script::Sinhala, "Sinhala"),
    (Script::Syriac, "Syriac"),
    (Script::Tagalog, "Tagalog"),
    (Script::Tagbanwa, "Tagbanwa"),
    (Script::Tai_Le, "Tai_Le"),
    (Script::Tai_Tham, "Tai_Tham"),
    (Script::Tai_Viet, "Tai_Viet"),
    (Script::Tamil, "Tamil"),
    (Script::Telugu, "Telugu"),
    (Script::Thaana, "Thaana"),
    (Script::Thai, "Thai"),
    (Script::Tibetan, "Tibetan"),
    (Script::Tifinagh, "Tifinagh"),
    (Script::Vai, "Vai"),
    (Script::Yi, "Yi"),
];

/// 表が言語で変わる所の引き方。控えの値には、`HanForm::code` の固定の番号を使う。
const TABLE_FORMS: &[HanForm] = &[
    HanForm::Ja,
    HanForm::Ko,
    HanForm::Sc,
    HanForm::Tc,
    HanForm::Hk,
];

/// FNV-1a 64 に、バイト列を足す。
fn feed_bytes(h: &mut u64, bytes: &[u8]) {
    for &byte in bytes {
        *h ^= u64::from(byte);
        *h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
}

/// 家族名の並びを足す（件数、続けて 1 つずつ長さと中身）。長さは 4 バイトのリトルエンディアン。
fn feed_families(h: &mut u64, families: &[&str]) {
    feed_bytes(h, &(families.len() as u32).to_le_bytes());
    for family in families {
        feed_bytes(h, &(family.len() as u32).to_le_bytes());
        feed_bytes(h, family.as_bytes());
    }
}

/// 表の全部（共通・禁じる家族・表が引く文字種と言語の組）を FNV-1a 64 に通した値。欄ごとのバイトから
/// 作るので、`Debug` の綴りや `unicode_script` の内部の番号に依らない。表が引かない文字種は、どの言語でも
/// 空を返すことを、ここで確かめる。
fn table_hash(os: Os) -> u64 {
    let mut h = FNV_START;
    feed_families(&mut h, os.common());
    feed_families(&mut h, os.forbidden());
    for (number, &(script, _)) in TABLE_SCRIPTS.iter().enumerate() {
        for &form in TABLE_FORMS {
            feed_bytes(&mut h, &[number as u8, form.code()]);
            feed_families(&mut h, os.script(script, form));
        }
    }
    let mut seen = BTreeSet::new();
    for code in 0..=0x10FFFFu32 {
        let Some(ch) = char::from_u32(code) else {
            continue;
        };
        let script = ch.script();
        if !seen.insert(script as u8) || TABLE_SCRIPTS.iter().any(|&(s, _)| s == script) {
            continue;
        }
        for &form in TABLE_FORMS {
            assert!(os.script(script, form).is_empty(), "{os:?} {script:?}");
        }
    }
    assert!(seen.len() > 100, "{}", seen.len());
    h
}

/// Unix の表の控え。作りを `Debug` の綴りから欄ごとのバイトに替えたとき、前の作りの値（cosmic-text の
/// `PlatformFallback`（Unix）が返した値と同じことを、外す前に確かめた 0x8fb1_d09c_3d56_42d6）が、同じ表に
/// 対して今の作りの値（0xb923_e65d_f0d2_e5b1）と同じ実行で合うことを確かめた。そのあと、香港の並びに
/// 台湾の家族を足して、次の値になった。
const GOLDEN_UNIX_TABLE: u64 = 0xe246_4196_d6eb_ff3b;
/// Windows・macOS の表の控え。作りを替えたときの値は 0x0786_5714_cf24_6113 と 0xd2d7_4620_2c63_6d0d
/// （前の作りの値は 0x1f0b_6e0b_2ad8_3d4e と 0x5673_780e_0bf3_4571）で、同じ確かめをした。並びの控えと
/// 合わせて、表が変わると落ちる。macOS の値は、エチオピア文字・タイ文字・テルグ文字に家族を足して取り直した。
const GOLDEN_WINDOWS_TABLE: u64 = 0xc57f_eb4b_1b24_8f69;
const GOLDEN_MACOS_TABLE: u64 = 0xd46d_44aa_1227_5c3e;

#[test]
fn the_tables_are_the_recorded_tables() {
    let (unix, windows, macos) = (
        table_hash(Os::Unix),
        table_hash(Os::Windows),
        table_hash(Os::Macos),
    );
    // 控えを意図して変えるとき（表を変えたとき）は、`HAYATE_PRINT_GOLDEN=1` で新しい値を出す。
    if std::env::var_os("HAYATE_PRINT_GOLDEN").is_some() {
        println!("unix={unix:#018x} windows={windows:#018x} macos={macos:#018x}");
    }
    assert_ne!(unix, windows);
    assert_ne!(windows, macos);
    assert_ne!(unix, macos);
    assert_eq!(unix, GOLDEN_UNIX_TABLE);
    assert_eq!(windows, GOLDEN_WINDOWS_TABLE);
    assert_eq!(macos, GOLDEN_MACOS_TABLE);
}

/// 言語ごとの代わりの字体の試験に使う字体の一覧。`test_faces::FACES` は変えず（足すと総当たりの並びが
/// 変わり、上の控えが全部変わる）、ここだけで、3 つの表が言語で選ぶ家族を全部そろえる。中身は同じ
/// 字体で、見るのは、どの家族の面が選ばれたか。
fn han_database() -> Database {
    let mut db = Database::new();
    let ids = test_faces::install(&mut db);
    let template = db.face(ids[0]).expect("面がある").clone();
    for (family, weight) in [
        // Unix
        ("Noto Sans CJK KR", 400),
        ("Noto Sans CJK HK", 400),
        ("Noto Sans CJK TC", 400),
        // Windows
        ("Malgun Gothic", 400),
        ("MingLiU_HKSCS", 400),
        ("Microsoft JhengHei UI", 400),
        // macOS（`Hiragino Sans` は、`FACES` では 300 と 600 だけなので、400 を足す）
        ("Hiragino Sans", 400),
        ("Apple SD Gothic Neo", 400),
        ("PingFang SC", 400),
        ("PingFang TC", 400),
        ("PingFang HK", 400),
    ] {
        let mut info = template.clone();
        info.families = vec![(family.to_string(), Language::English_UnitedStates)];
        info.post_script_name = format!("{family}-{weight}");
        info.weight = Weight(weight);
        db.push_face_info(info);
    }
    db
}

/// 家族名で面を引く。
fn family_of(db: &Database, id: ID) -> String {
    db.face(id).expect("面がある").families[0].0.clone()
}

/// 漢字だけを含む語の、指定の家族に字が無いとき（`Nosuch`）の最初の候補の家族。
fn first_han_family(db: &Database, os: Os, han: HanForm) -> String {
    let request = Request {
        family: Family::Name("Nosuch"),
        monospace: false,
        mincho: false,
        weight: Weight(400),
        stretch: Stretch::Normal,
        style: Style::Normal,
    };
    let order = candidates(
        db,
        os,
        &[BOOK_FAMILY_MARKER],
        han,
        &request,
        &[Script::Han],
        "見",
    );
    family_of(db, *order.first().expect("候補がある"))
}

#[test]
fn each_table_picks_the_family_of_the_han_form() {
    let db = han_database();
    let expected: &[(Os, HanForm, &str)] = &[
        (Os::Unix, HanForm::Ja, "Noto Sans CJK JP"),
        (Os::Unix, HanForm::Ko, "Noto Sans CJK KR"),
        (Os::Unix, HanForm::Sc, "Noto Sans CJK SC"),
        (Os::Unix, HanForm::Tc, "Noto Sans CJK TC"),
        (Os::Unix, HanForm::Hk, "Noto Sans CJK HK"),
        (Os::Windows, HanForm::Ja, "Yu Gothic"),
        (Os::Windows, HanForm::Ko, "Malgun Gothic"),
        (Os::Windows, HanForm::Sc, "Microsoft YaHei UI"),
        (Os::Windows, HanForm::Tc, "Microsoft JhengHei UI"),
        (Os::Windows, HanForm::Hk, "MingLiU_HKSCS"),
        (Os::Macos, HanForm::Ja, "Hiragino Sans"),
        (Os::Macos, HanForm::Ko, "Apple SD Gothic Neo"),
        (Os::Macos, HanForm::Sc, "PingFang SC"),
        (Os::Macos, HanForm::Tc, "PingFang TC"),
        (Os::Macos, HanForm::Hk, "PingFang HK"),
    ];
    for &(os, han, family) in expected {
        assert_eq!(first_han_family(&db, os, han), family, "{os:?} {han:?}");
    }
}

/// ロケールの文字列から、3 つの OS で選ばれる漢字の家族（`FontSystem` が作るときと同じ決め方）。
#[test]
fn a_locale_picks_the_family_by_the_main_part_of_the_language() {
    let db = han_database();
    // (ロケール, Unix, Windows, macOS)
    let expected: &[(&str, &str, &str, &str)] = &[
        ("ja", "Noto Sans CJK JP", "Yu Gothic", "Hiragino Sans"),
        ("ja-JP", "Noto Sans CJK JP", "Yu Gothic", "Hiragino Sans"),
        ("ja_JP", "Noto Sans CJK JP", "Yu Gothic", "Hiragino Sans"),
        (
            "ko-KR",
            "Noto Sans CJK KR",
            "Malgun Gothic",
            "Apple SD Gothic Neo",
        ),
        (
            "zh-CN",
            "Noto Sans CJK SC",
            "Microsoft YaHei UI",
            "PingFang SC",
        ),
        (
            "zh-Hans",
            "Noto Sans CJK SC",
            "Microsoft YaHei UI",
            "PingFang SC",
        ),
        (
            "zh-TW",
            "Noto Sans CJK TC",
            "Microsoft JhengHei UI",
            "PingFang TC",
        ),
        (
            "zh-Hant",
            "Noto Sans CJK TC",
            "Microsoft JhengHei UI",
            "PingFang TC",
        ),
        (
            "zh-Hant-TW",
            "Noto Sans CJK TC",
            "Microsoft JhengHei UI",
            "PingFang TC",
        ),
        ("zh-HK", "Noto Sans CJK HK", "MingLiU_HKSCS", "PingFang HK"),
        ("zh-MO", "Noto Sans CJK HK", "MingLiU_HKSCS", "PingFang HK"),
        ("yue", "Noto Sans CJK HK", "MingLiU_HKSCS", "PingFang HK"),
        // 言語が決まらないものは日本語。
        ("en-US", "Noto Sans CJK JP", "Yu Gothic", "Hiragino Sans"),
        ("", "Noto Sans CJK JP", "Yu Gothic", "Hiragino Sans"),
        ("und", "Noto Sans CJK JP", "Yu Gothic", "Hiragino Sans"),
        ("C", "Noto Sans CJK JP", "Yu Gothic", "Hiragino Sans"),
    ];
    for &(locale, unix, windows, macos) in expected {
        let han = han_of(locale);
        assert_eq!(first_han_family(&db, Os::Unix, han), unix, "{locale:?}");
        assert_eq!(
            first_han_family(&db, Os::Windows, han),
            windows,
            "{locale:?}"
        );
        assert_eq!(first_han_family(&db, Os::Macos, han), macos, "{locale:?}");
    }
}

/// かなとハングルは言語によらず固定で、注音は Unix の表だけが言語で選ぶ（今までの動き）。
#[test]
fn only_han_and_bopomofo_follow_the_han_form() {
    let db = han_database();
    let request = Request {
        family: Family::Name("Nosuch"),
        monospace: false,
        mincho: false,
        weight: Weight(400),
        stretch: Stretch::Normal,
        style: Style::Normal,
    };
    let first = |os, han, script| {
        let order = candidates(
            &db,
            os,
            &[BOOK_FAMILY_MARKER],
            han,
            &request,
            &[script],
            "あ",
        );
        family_of(&db, *order.first().expect("候補がある"))
    };
    for os in OSES {
        for han in [
            HanForm::Ja,
            HanForm::Ko,
            HanForm::Sc,
            HanForm::Tc,
            HanForm::Hk,
        ] {
            assert_eq!(
                first(*os, han, Script::Hiragana),
                first(*os, HanForm::Ja, Script::Hiragana)
            );
            assert_eq!(
                first(*os, han, Script::Katakana),
                first(*os, HanForm::Ja, Script::Katakana)
            );
            assert_eq!(
                first(*os, han, Script::Hangul),
                first(*os, HanForm::Ko, Script::Hangul)
            );
        }
    }
    assert_eq!(
        first(Os::Unix, HanForm::Tc, Script::Bopomofo),
        "Noto Sans CJK TC"
    );
    assert_eq!(
        first(Os::Unix, HanForm::Ja, Script::Bopomofo),
        "Noto Sans CJK JP"
    );
}

/// 同じ覚えで地域を替えながら呼んでも、先頭の並びは地域ごとに正しく、覚えを通る道と通らない道が
/// 同じ。かなだけの語は、地域によらず同じ並びを共有する。
#[test]
fn the_remembered_head_follows_the_han_form() {
    let db = han_database();
    let mut cache = MatchCache::default();
    let request = Request {
        family: Family::Name("Nosuch"),
        monospace: false,
        mincho: false,
        weight: Weight(400),
        stretch: Stretch::Normal,
        style: Style::Normal,
    };
    let forms = [
        HanForm::Ja,
        HanForm::Ko,
        HanForm::Sc,
        HanForm::Tc,
        HanForm::Hk,
    ];
    for round in 0..3 {
        for han in forms {
            for (scripts, word) in [
                (&[Script::Han][..], "見"),
                (&[Script::Hiragana][..], "あ"),
                (&[Script::Han, Script::Hiragana][..], "見あ"),
                (&[Script::Bopomofo][..], "ㄅ"),
            ] {
                let fresh = candidates(
                    &db,
                    Os::Unix,
                    &[BOOK_FAMILY_MARKER],
                    han,
                    &request,
                    scripts,
                    word,
                );
                let kept = candidates_cached(
                    &mut cache,
                    &db,
                    Os::Unix,
                    &[BOOK_FAMILY_MARKER],
                    han,
                    &request,
                    scripts,
                    word,
                )
                .to_vec();
                assert_eq!(fresh, kept, "round {round} {han:?} {scripts:?}");
            }
        }
    }
    // かなだけの並びは 1 つの覚えを共有し、漢字を含む並びは地域ごとに持つ。
    let entry = cache.matches.first().expect("指定の覚えがある");
    assert_eq!(entry.heads.len(), 4);
    let slots = |scripts: &[Script]| {
        let slots = &entry.heads[scripts];
        (
            slots.by_form.iter().filter(|slot| slot.is_some()).count(),
            slots.shared.is_some(),
        )
    };
    assert_eq!(slots(&[Script::Hiragana]), (0, true));
    assert_eq!(slots(&[Script::Han]), (HanForm::COUNT, false));
    assert_eq!(
        slots(&[Script::Han, Script::Hiragana]),
        (HanForm::COUNT, false)
    );
}

/// 地域の枠の数と添字は、地域が増えても、共有の枠や別の地域の枠と重ならない。`code` は保存する鍵の番号で、
/// 枠の添字とは別。
#[test]
fn every_form_has_its_own_slot_and_its_own_code() {
    // 地域を足すと、ここが（網羅の検査で）コンパイルエラーになる。足したら、`ALL` と `COUNT` も直す。
    let covered = |form: HanForm| match form {
        HanForm::Ja | HanForm::Ko | HanForm::Sc | HanForm::Tc | HanForm::Hk => (),
    };
    let all = [
        HanForm::Ja,
        HanForm::Ko,
        HanForm::Sc,
        HanForm::Tc,
        HanForm::Hk,
    ];
    all.iter().for_each(|&form| covered(form));
    assert_eq!(all.len(), HanForm::COUNT);
    let mut indexes: Vec<usize> = all.iter().map(|form| form.index()).collect();
    indexes.sort_unstable();
    assert_eq!(indexes, (0..HanForm::COUNT).collect::<Vec<_>>());
    let mut codes: Vec<u8> = all.iter().map(|form| form.code()).collect();
    codes.sort_unstable();
    codes.dedup();
    assert_eq!(codes.len(), HanForm::COUNT);
    // 保存する鍵の番号は固定（一度決めたら変えない）。
    assert_eq!(
        all.map(HanForm::code),
        [1, 2, 3, 4, 5],
        "保存する鍵に書く番号を変えると、保存したページ割りの鍵が合わなくなる"
    );
    // 並びは、`TABLE_FORMS` とも合う。
    assert_eq!(TABLE_FORMS, &all);
}

/// 覚えてある組に別の地域の枠を足すときは、上限に達していても、ほかの組を捨てない。新しい組を足すときだけ、
/// いちばん先に足した組を 1 つ捨てる。
#[test]
fn a_new_set_past_the_limit_drops_only_the_oldest_set() {
    let db = han_database();
    let mut cache = MatchCache::default();
    let request = Request {
        family: Family::Name("Nosuch"),
        monospace: false,
        mincho: false,
        weight: Weight(400),
        stretch: Stretch::Normal,
        style: Style::Normal,
    };
    let call = |cache: &mut MatchCache, han, scripts: &[Script]| {
        candidates_cached(
            cache,
            &db,
            Os::Unix,
            &[BOOK_FAMILY_MARKER],
            han,
            &request,
            scripts,
            "見",
        )
        .to_vec()
    };
    // 漢字を含む、文字種の組を、上限の数だけ作る（異なる組）。
    let sets: Vec<Vec<Script>> = TABLE_SCRIPTS
        .iter()
        .flat_map(|&(a, _)| {
            TABLE_SCRIPTS
                .iter()
                .map(move |&(b, _)| vec![Script::Han, a, b])
        })
        .filter(|set| set[1] != set[2])
        .take(HEADS_LIMIT)
        .collect();
    assert_eq!(sets.len(), HEADS_LIMIT);
    for scripts in &sets {
        call(&mut cache, HanForm::Ja, scripts);
    }
    let heads = |cache: &MatchCache| cache.matches.first().expect("覚え").heads.len();
    assert_eq!(heads(&cache), HEADS_LIMIT);
    // 覚えてある組の別の地域: 捨てない。
    call(&mut cache, HanForm::Ko, &sets[0]);
    assert_eq!(heads(&cache), HEADS_LIMIT);
    // 新しい組: いちばん先に足した 1 つだけを捨てる。
    let added = [Script::Han, Script::Hiragana, Script::Katakana];
    assert!(!sets.iter().any(|set| set[..] == added));
    call(&mut cache, HanForm::Ja, &added);
    assert_eq!(heads(&cache), HEADS_LIMIT);
    let kept = &cache.matches.first().expect("覚え").heads;
    assert!(!kept.contains_key(&sets[0]));
    assert!(sets[1..].iter().all(|set| kept.contains_key(set)));
    assert!(kept.contains_key(&added[..]));
}

/// 表が地域で変えるのは漢字と注音だけで、ほかの文字種は、5 つの地域で同じ並びを返す（先頭の並びの覚えが
/// 地域に依らない組として共有できる前提）。表に地域で変わる文字種を足したら、ここで落ちる。
#[test]
fn only_han_and_bopomofo_in_the_tables_depend_on_the_han_form() {
    for os in [Os::Unix, Os::Windows, Os::Macos] {
        for &(script, name) in TABLE_SCRIPTS {
            let follows = matches!(script, Script::Han | Script::Bopomofo);
            assert_eq!(depends_on_han(&[script]), follows, "{name}");
            if !follows {
                for &form in TABLE_FORMS {
                    assert_eq!(
                        os.script(script, form),
                        os.script(script, HanForm::Ja),
                        "{os:?} {name} {form:?}"
                    );
                }
            }
        }
    }
}

/// 香港の家族が入っていない機械では、香港の言語も、近い繁体字（台湾）の家族に落ちる（言語を見ない総当たりに
/// 落ちない）。
#[test]
fn hong_kong_falls_back_to_the_taiwan_family() {
    for (os, hong_kong, taiwan) in [
        (Os::Unix, "Noto Sans CJK HK", "Noto Sans CJK TC"),
        (Os::Windows, "MingLiU_HKSCS", "Microsoft JhengHei UI"),
        (Os::Macos, "PingFang HK", "PingFang TC"),
    ] {
        let mut db = han_database();
        assert_eq!(first_han_family(&db, os, HanForm::Hk), hong_kong);
        let ids: Vec<ID> = db
            .faces()
            .filter(|face| face.families[0].0 == hong_kong)
            .map(|face| face.id)
            .collect();
        assert!(!ids.is_empty());
        for id in ids {
            db.remove_face(id);
        }
        assert_eq!(first_han_family(&db, os, HanForm::Hk), taiwan, "{os:?}");
        // 台湾の言語は、香港の家族の有無に関わらない。
        assert_eq!(first_han_family(&db, os, HanForm::Tc), taiwan, "{os:?}");
    }
}

/// 文字種が空の語を、どの文字種の表で引くか。
#[test]
fn a_word_of_punctuation_is_looked_up_as_han_or_katakana() {
    use super::punctuation_script;
    for decided in [false, true] {
        // Script_Extensions が Han を含む字（欧文と共用でないもの）。
        for word in [
            "、",
            "。",
            "「」",
            "『』",
            "【】",
            "〔〕",
            "・",
            "〜",
            "〆",
            "｡｢｣､･",
        ] {
            assert_eq!(
                punctuation_script(word, decided),
                Some(Script::Han),
                "{word}"
            );
        }
        // 拡張が Common だけの全角の記号・数字・英字・空白、小さい形の約物、CJK の単位の記号は、範囲で拾う。
        for word in [
            "！",
            "？",
            "（）",
            "：；",
            "，．",
            "［］",
            "｛｝",
            "～",
            "１００％",
            "ＡＢ",
            "　",
            "〒",
            "︰",
            "﹐﹑﹒﹔﹕﹖﹗",
            "﹙﹚﹛﹜﹝﹞",
            "﹟﹠﹡",
            "﹨﹩﹪﹫",
            "㎏",
            "㎝",
            "㏄",
            "㌀",
            "㍿",
            // 丸数字の続きなど、拡張が Han のほかに Latin も含む字。
            "㉑",
            "㉟",
            "㊱",
            "㊿",
            "㉿",
            "㋌",
            "㋏",
            "㊀",
        ] {
            assert_eq!(
                punctuation_script(word, decided),
                Some(Script::Han),
                "{word}"
            );
        }
        // 小さい形の約物のうち、割り当てのない U+FE53・FE67 は対象外。
        for word in ["\u{FE53}", "\u{FE67}"] {
            assert_eq!(punctuation_script(word, decided), None, "{word:?}");
        }
        // かなだけを拡張に持つ字。
        for word in ["ー", "゛", "゜", "ーー"] {
            assert_eq!(
                punctuation_script(word, decided),
                Some(Script::Katakana),
                "{word}"
            );
        }
        // 漢字の約物と一緒なら Han（かなの約物より優先）。
        assert_eq!(punctuation_script("ー、", decided), Some(Script::Han));
        // 欧文と共用の字、範囲の外の記号、ASCII だけ、何も無い語は対象外。
        for word in ["·", "※", ",.!?()", "", "-", "•"] {
            assert_eq!(punctuation_script(word, decided), None, "{word}");
        }
    }
    // 欧文と共用の約物は、言語が漢字の地域を決めているときだけ対象。
    for word in ["“”", "‘’", "…", "‥", "—", "―", "……", "——"] {
        assert_eq!(punctuation_script(word, false), None, "{word}");
        assert_eq!(punctuation_script(word, true), Some(Script::Han), "{word}");
    }
    // 「”」だけの語を ASCII の引用符と取り違えない。
    assert_eq!(punctuation_script("\"'", true), None);
}

/// 語が欧文の字を含むか。
#[test]
fn a_word_with_latin_letters_is_told_from_punctuation() {
    use super::has_latin_letters;
    for word in ["Apple。", "iPhone（", "v1．", "x、", "Café。", "1、"] {
        assert!(has_latin_letters(word), "{word}");
    }
    for word in ["、", "。", "（）", "……", "ー", "“”", "１００％"] {
        assert!(!has_latin_letters(word), "{word}");
    }
}

/// `AFTER_COMMON` より後ろの文字種は、共通の表の後ろで引く。前の文字種は共通の表の前。
#[test]
fn scripts_after_the_marker_come_after_the_common_table() {
    let db = han_database();
    let request = Request {
        family: Family::Name("Nosuch"),
        monospace: false,
        mincho: false,
        weight: Weight(400),
        stretch: Stretch::Normal,
        style: Style::Normal,
    };
    for os in OSES {
        let han_family = expected_han(*os);
        let common_family = os.common().iter().copied().find(|f| {
            db.faces()
                .any(|face| face.weight == Weight(400) && face.families.iter().any(|(n, _)| n == f))
        });
        let order = |scripts: &[Script]| -> Vec<String> {
            let ordered = candidates(
                &db,
                *os,
                &[BOOK_FAMILY_MARKER],
                HanForm::Ja,
                &request,
                scripts,
                "x",
            );
            ordered.iter().map(|id| family_of(&db, *id)).collect()
        };
        let before = order(&[Script::Han]);
        let after = order(&[AFTER_COMMON, Script::Han]);
        let position = |list: &[String], name: &str| list.iter().position(|f| f == name);
        assert_eq!(position(&before, han_family), Some(0), "{os:?}");
        let common = common_family.expect("共通の表の家族が一覧にある");
        let (h, c) = (position(&after, han_family), position(&after, common));
        assert!(c < h, "{os:?}: {after:?}");
        // 前の文字種だけを並べたときは、共通の表の前に地域の表が来る。
        assert!(
            position(&before, han_family) < position(&before, common),
            "{os:?}"
        );
    }
}

fn expected_han(os: Os) -> &'static str {
    match os {
        Os::Unix => "Noto Sans CJK JP",
        Os::Windows => "Yu Gothic",
        Os::Macos => "Hiragino Sans",
    }
}

/// 前置きの検査は、`punctuation_script` が拾う字を 1 字も落とさない（全部の字で確かめる）。
#[test]
fn the_cheap_check_does_not_miss_a_character_the_lookup_takes() {
    use super::{may_have_punctuation, punctuation_script};
    let mut taken = 0;
    for u in 0..=0x10FFFFu32 {
        let Some(c) = char::from_u32(u) else { continue };
        let word = c.to_string();
        if punctuation_script(&word, true).is_some() {
            taken += 1;
            assert!(may_have_punctuation(&word), "U+{u:04X}");
        }
    }
    assert!(taken > 500, "{taken}");
    // 欧文以外の字だけの語は、前置きで外れる。
    for word in ["Москва", "Αθήνα", "مرحبا", "שלום", "สวัสดี", "नमस्ते", "한글"]
    {
        assert!(!may_have_punctuation(word), "{word}");
    }
}
