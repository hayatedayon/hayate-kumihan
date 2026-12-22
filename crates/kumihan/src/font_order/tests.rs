//! 候補の順の試験。
//!
//! 順は、cosmic-text の `FontFallbackIter` と `get_font_matches` が決めていたものを写して作った。
//! 写したあと cosmic-text を外したので、そのときの結果を、控え（`GOLDEN_ORDERS`・`GOLDEN_UNIX_TABLE`）に
//! 残して比べている。控えは、全部の組み合わせ（OS 3 つ、ロケール 8 つ、家族・太さ・幅・傾き・文字種・語）で
//! cosmic-text が返した面の並びを、面の番号の並びにして FNV-1a 64 に通した値。
//!
//! 面は `test_faces` の合成の一覧（太さ違い、傾き、幅、等幅、絵文字、OS 3 つの表に出る家族名）に、
//! 本の字体の印を持つ面を 1 つ足したもの。

use super::*;
use crate::fonts::BOOK_FAMILY_MARKER;
use crate::test_faces;
use fontdb::Language;
use unicode_script::UnicodeScript;

const LOCALES: &[&str] = &["ja", "ja-JP", "en-US", "zh-TW", "zh-HK", "ko", "zh-CN", ""];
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

/// OS とロケールごとの、cosmic-text が返した並びの控え（OS、ロケール、組み合わせの数、値）。
const GOLDEN_ORDERS: &[(Os, &str, usize, u64)] = &[
    (Os::Unix, "ja", 10296, 0x5e0b0e3c4a81d429),
    (Os::Unix, "ja-JP", 10296, 0xcb8bf374f3d48919),
    (Os::Unix, "en-US", 10296, 0xcb8bf374f3d48919),
    (Os::Unix, "zh-TW", 10296, 0x4783119ef9cb240d),
    (Os::Unix, "zh-HK", 10296, 0x4783119ef9cb240d),
    (Os::Unix, "ko", 10296, 0x4783119ef9cb240d),
    (Os::Unix, "zh-CN", 10296, 0xcb8bf374f3d48919),
    (Os::Unix, "", 10296, 0xcb8bf374f3d48919),
    (Os::Windows, "ja", 10296, 0x82d3e38527b57ca5),
    (Os::Windows, "ja-JP", 10296, 0x716a9b0575626495),
    (Os::Windows, "en-US", 10296, 0x716a9b0575626495),
    (Os::Windows, "zh-TW", 10296, 0xa7f4d81d510f405d),
    (Os::Windows, "zh-HK", 10296, 0xa7f4d81d510f405d),
    (Os::Windows, "ko", 10296, 0xa7f4d81d510f405d),
    (Os::Windows, "zh-CN", 10296, 0x716a9b0575626495),
    (Os::Windows, "", 10296, 0x716a9b0575626495),
    (Os::Macos, "ja", 10296, 0x2a17b1c1d7ff89dd),
    (Os::Macos, "ja-JP", 10296, 0xfb29955a9a18ede1),
    (Os::Macos, "en-US", 10296, 0xfb29955a9a18ede1),
    (Os::Macos, "zh-TW", 10296, 0xfb29955a9a18ede1),
    (Os::Macos, "zh-HK", 10296, 0xfb29955a9a18ede1),
    (Os::Macos, "ko", 10296, 0xfb29955a9a18ede1),
    (Os::Macos, "zh-CN", 10296, 0xfb29955a9a18ede1),
    (Os::Macos, "", 10296, 0xfb29955a9a18ede1),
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
                locale,
                request,
                scripts,
                word,
            );
            let kept = candidates_cached(
                cache,
                &db,
                os,
                &[BOOK_FAMILY_MARKER],
                locale,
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

#[test]
fn the_order_equals_the_recorded_order_of_cosmic_text() {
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
        let mut cases = 0usize;
        for family in families() {
            for weight in [300, 400, 700] {
                for stretch in [Stretch::Normal, Stretch::Condensed] {
                    for style in [Style::Normal, Style::Italic] {
                        let request = Request {
                            family,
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
                                    locale,
                                    &request,
                                    scripts,
                                    word,
                                )
                                .into_iter()
                                .map(index)
                                .collect();
                                feed(&mut h, &format!("{order:?}"));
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
        }
        assert_eq!(cases, cases_expected, "{os:?} locale={locale:?}");
        assert_eq!(h, expected, "{os:?} locale={locale:?} actual={h:#018x}");
        total += cases;
    }
    assert!(total > 100_000, "{total}");
}

#[test]
fn the_orders_are_not_all_the_same() {
    // 表が効いていること（3 つの OS と、ロケールで順が変わること）を確かめる。
    let db = database();
    let request = Request {
        family: Family::Name("Nosuch"),
        weight: Weight(400),
        stretch: Stretch::Normal,
        style: Style::Normal,
    };
    let order = |os, locale| {
        candidates(
            &db,
            os,
            &[BOOK_FAMILY_MARKER],
            locale,
            &request,
            &[Script::Han],
            "見",
        )
    };
    assert_ne!(order(Os::Unix, "ja"), order(Os::Windows, "ja"));
    assert_ne!(order(Os::Windows, "ja"), order(Os::Macos, "ja"));
    assert_ne!(order(Os::Unix, "ja"), order(Os::Unix, "en-US"));
    // 漢字は、ロケールがちょうど `ja` でないと中国語の字体に行く（今の動きをそのまま写した）。
    assert_ne!(order(Os::Unix, "ja"), order(Os::Unix, "ja-JP"));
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
            weight: Weight(400),
            stretch: Stretch::Normal,
            style: Style::Normal,
        };
        let order = candidates(
            &db,
            os,
            &[BOOK_FAMILY_MARKER],
            "ja",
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
            "ja",
            &named,
            &[Script::Han],
            "見",
        );
        assert_eq!(order.first(), Some(&book), "{os:?}");
    }
}

/// 表が引く文字種。名前は、`unicode_script` の版で `Debug` の綴りが変わっても控えの値が変わらないように、
/// ここに書いた固定の文字列を使う。控えの値は、この並びの番号（0 から）を使って作る。表に文字種を足したら、
/// 最後に足す。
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

/// 表が言語で変わる所の引き方（言語の名前、控えの値に使う固定の番号）。
/// どの文字列も、表の中では次の 5 通りのどれかと同じ家族を返す。
const TABLE_FORMS: &[(&str, u8)] = &[
    ("ja", 1),
    ("ko", 2),
    ("zh-CN", 3),
    ("zh-TW", 4),
    ("zh-HK", 5),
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
        for &(locale, form) in TABLE_FORMS {
            feed_bytes(&mut h, &[number as u8, form]);
            feed_families(&mut h, os.script(script, locale));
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
        for locale in LOCALES {
            assert!(os.script(script, locale).is_empty(), "{os:?} {script:?}");
        }
    }
    assert!(seen.len() > 100, "{}", seen.len());
    h
}

/// Unix の表の控え。`Debug` の綴りで作っていた前の作りの値（cosmic-text の `PlatformFallback`（Unix）が返した
/// 値と同じことを、外す前に確かめた）が、同じ表に対して 0x8fb1_d09c_3d56_42d6 だったことを、作りを替える
/// 前の同じ実行で確かめて、そのときの今の作りの値を控えた。
const GOLDEN_UNIX_TABLE: u64 = 0xb923_e65d_f0d2_e5b1;
/// Windows・macOS の表の控え。前の作りの値は 0x1f0b_6e0b_2ad8_3d4e と 0x5673_780e_0bf3_4571 で、同じ確かめを
/// した。並びの控えと合わせて、表が変わると落ちる。
const GOLDEN_WINDOWS_TABLE: u64 = 0x0786_5714_cf24_6113;
const GOLDEN_MACOS_TABLE: u64 = 0xd2d7_4620_2c63_6d0d;

#[test]
fn the_tables_are_the_recorded_tables() {
    let (unix, windows, macos) = (
        table_hash(Os::Unix),
        table_hash(Os::Windows),
        table_hash(Os::Macos),
    );
    assert_ne!(unix, windows);
    assert_ne!(windows, macos);
    assert_ne!(unix, macos);
    assert_eq!(unix, GOLDEN_UNIX_TABLE);
    assert_eq!(windows, GOLDEN_WINDOWS_TABLE);
    assert_eq!(macos, GOLDEN_MACOS_TABLE);
}
