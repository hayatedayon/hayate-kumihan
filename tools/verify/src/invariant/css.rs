//! 同じ指定を 2 通りに書き出して、同じ紙面になるかを比べる。本の CSS を書き換えるのではなく、
//! 両方の書き方をここで作る。同じ指定を争う相手は置かない。
//!
//! | 組 | 根拠 |
//! |---|---|
//! | 短い書き方と、戻る分まで書いた長い書き方 | CSS Cascade（shorthand properties） |
//! | 単位と色の書き方 | CSS Values（絶対の長さ）、CSS Color |
//! | 物理の辺・寸法と、論理の辺・寸法（横書き・縦書き・右から左） | CSS Logical Properties、CSS Writing Modes |
//!
//! 値は 2 進で割り切れる px にする。縦書きは本の `writing-mode` で決め、設定では強制しない。

use super::*;

/// (名前, 書き方 1, 書き方 2)
type Case = (&'static str, &'static str, &'static str);

const SHORTHAND: &[Case] = &[
    ("margin-4", "margin:8px 16px 24px 32px", "margin-top:8px;margin-right:16px;margin-bottom:24px;margin-left:32px"),
    ("margin-1", "margin:16px", "margin-top:16px;margin-right:16px;margin-bottom:16px;margin-left:16px"),
    ("margin-3", "margin:8px 16px 24px", "margin-top:8px;margin-right:16px;margin-bottom:24px;margin-left:16px"),
    ("padding-4-no-left", "padding:8px 16px 24px 0", "padding-top:8px;padding-right:16px;padding-bottom:24px;padding-left:0"),
    ("padding-4", "padding:8px 16px 24px 32px", "padding-top:8px;padding-right:16px;padding-bottom:24px;padding-left:32px"),
    ("padding-1", "padding:16px", "padding-top:16px;padding-right:16px;padding-bottom:16px;padding-left:16px"),
    ("border", "border:2px solid #333", "border-width:2px;border-style:solid;border-color:#333"),
    ("border-sides", "border:2px solid #333", "border-top:2px solid #333;border-right:2px solid #333;border-bottom:2px solid #333;border-left:2px solid #333"),
    ("border-left", "border-left:4px solid #900", "border-left-width:4px;border-left-style:solid;border-left-color:#900"),
    ("background", "background:#fee", "background-color:#fee"),
    ("font", "font:italic bold 24px/2 serif", "font-style:italic;font-weight:bold;font-size:24px;line-height:2;font-family:serif"),
    ("text-decoration", "text-decoration:underline", "text-decoration-line:underline"),
    ("text-emphasis", "text-emphasis:filled sesame", "text-emphasis-style:filled sesame"),
    ("unit-pt", "font-size:24px", "font-size:18pt"),
    ("unit-in", "text-indent:96px", "text-indent:1in"),
    ("color-hex", "color:#333", "color:#333333"),
    ("color-rgb", "color:#333", "color:rgb(51,51,51)"),
];

/// 書き方 1 が物理、2 が論理。横書き（左から右）。
const HORIZONTAL: &[Case] = &[
    (
        "h-margin-block-start",
        "margin-top:32px",
        "margin-block-start:32px",
    ),
    (
        "h-margin-block-end",
        "margin-bottom:32px",
        "margin-block-end:32px",
    ),
    (
        "h-margin-block",
        "margin-top:16px;margin-bottom:32px",
        "margin-block:16px 32px",
    ),
    (
        "h-margin-inline-start",
        "margin-left:32px",
        "margin-inline-start:32px",
    ),
    (
        "h-padding-block-start",
        "padding-top:32px",
        "padding-block-start:32px",
    ),
    (
        "h-padding-block",
        "padding-top:16px;padding-bottom:32px",
        "padding-block:16px 32px",
    ),
    (
        "h-padding-inline-start",
        "padding-left:32px",
        "padding-inline-start:32px",
    ),
    (
        "h-padding-inline-end",
        "padding-right:160px",
        "padding-inline-end:160px",
    ),
    (
        "h-border-block-start",
        "border-top:4px solid #900",
        "border-block-start:4px solid #900",
    ),
    (
        "h-border-inline-start",
        "border-left:4px solid #900",
        "border-inline-start:4px solid #900",
    ),
];

const VERTICAL: &[Case] = &[
    (
        "v-margin-block-start",
        "margin-right:32px",
        "margin-block-start:32px",
    ),
    (
        "v-margin-block-end",
        "margin-left:32px",
        "margin-block-end:32px",
    ),
    (
        "v-margin-block",
        "margin-right:16px;margin-left:32px",
        "margin-block:16px 32px",
    ),
    (
        "v-margin-inline-start",
        "margin-top:32px",
        "margin-inline-start:32px",
    ),
    (
        "v-padding-block-start",
        "padding-right:32px",
        "padding-block-start:32px",
    ),
    (
        "v-padding-block",
        "padding-right:16px;padding-left:32px",
        "padding-block:16px 32px",
    ),
    (
        "v-padding-inline-start",
        "padding-top:32px",
        "padding-inline-start:32px",
    ),
    (
        "v-padding-inline-end",
        "padding-bottom:160px",
        "padding-inline-end:160px",
    ),
    (
        "v-border-block-start",
        "border-right:4px solid #900",
        "border-block-start:4px solid #900",
    ),
    (
        "v-border-inline-start",
        "border-top:4px solid #900",
        "border-inline-start:4px solid #900",
    ),
];

const RTL: &[Case] = &[
    (
        "r-margin-inline-start",
        "margin-right:32px",
        "margin-inline-start:32px",
    ),
    (
        "r-padding-inline-start",
        "padding-right:32px",
        "padding-inline-start:32px",
    ),
    (
        "r-border-inline-start",
        "border-right:4px solid #900",
        "border-inline-start:4px solid #900",
    ),
];

const HORIZONTAL_SIZES: &[Case] = &[
    ("h-inline-size", "width:64px", "inline-size:64px"),
    ("h-block-size", "height:64px", "block-size:64px"),
];

const VERTICAL_SIZES: &[Case] = &[
    ("v-inline-size", "height:64px", "inline-size:64px"),
    ("v-block-size", "width:64px", "block-size:64px"),
];

const VERTICAL_RL: &str = "html{writing-mode:vertical-rl}";
const RIGHT_TO_LEFT: &str = "html{direction:rtl}";

const TEXT: &str = "前の字と後の字が並び、行の端で折り返す段落。";

/// 指定を当てる物。段落か、画像（寸法の指定は段落には効かない）。
#[derive(Clone, Copy)]
enum Target {
    Paragraph,
    Image,
}

fn lay(name: &str, mode: &str, target: Target, declaration: &str) -> Source {
    let (base, middle) = match target {
        Target::Paragraph => ("background:#eef;", format!("<p class=\"t\">{TEXT}</p>")),
        Target::Image => (
            "",
            "<div><img class=\"t\" src=\"img/a.png\" alt=\"\"/></div>".to_string(),
        ),
    };
    let css = format!("{mode}p,div{{margin:0;padding:0}}.t{{{base}{declaration}}}");
    let body = format!("<p>{TEXT}</p>{middle}<p>{TEXT}</p>");
    let image = [("img/a.png", crate::png(32, 32, [200, 120, 80, 255]))];
    let book = epub("x", &css, &[body], &image, false);
    Source {
        name: name.to_string(),
        files: unzip(&book.epub),
        page: Some(BOX_PAGE),
        kind: LayoutKind::Pages,
        mode: None,
        html: false,
    }
}

fn pairs(mode: &str, target: Target, cases: &[Case], prefix: &str) -> Vec<(Source, Source)> {
    cases
        .iter()
        .map(|(name, a, b)| {
            let name = format!("{prefix}{name}");
            (lay(&name, mode, target, a), lay(&name, mode, target, b))
        })
        .collect()
}

/// どの組も、指定が紙面に効く。効かない指定どうしは、比べても何も確かめていない。
#[test]
fn every_declaration_changes_the_page() {
    use Target::{Image, Paragraph};
    let mut idle = Vec::new();
    for (mode, target, cases) in [
        ("", Paragraph, SHORTHAND),
        (VERTICAL_RL, Paragraph, SHORTHAND),
        ("", Paragraph, HORIZONTAL),
        (VERTICAL_RL, Paragraph, VERTICAL),
        (RIGHT_TO_LEFT, Paragraph, RTL),
        ("", Image, HORIZONTAL_SIZES),
        (VERTICAL_RL, Image, VERTICAL_SIZES),
    ] {
        for (name, a, b) in cases {
            let plain = lay(name, mode, target, "");
            let same = |declaration| {
                compare_books(
                    &plain,
                    &lay(name, mode, target, declaration),
                    Compare::Exact,
                )
                .is_empty()
            };
            if same(a) && same(b) {
                idle.push(format!("{mode} {name}"));
            }
        }
    }
    assert_eq!(idle, Vec::<String>::new());
}

/// 組の数やページ数は同じで、置いた物の場所が違う。
fn moved_items(d: &Difference) -> bool {
    d.kind == Kind::Pages && d.detail.contains("項目 が違う")
}

#[test]
fn a_shorthand_and_its_longhands_lay_out_alike() {
    let known = [Known {
        transform: "css-shorthand",
        books: &["h/padding-4", "h/padding-1", "v/padding-4", "v/padding-1"],
        matches: moved_items,
        reason: "padding の短い書き方は、左の辺が行の頭の字下げにも足される",
    }];
    let mut all = pairs("", Target::Paragraph, SHORTHAND, "h/");
    all.extend(pairs(VERTICAL_RL, Target::Paragraph, SHORTHAND, "v/"));
    assert_eq!(
        check_pairs("css-shorthand", &all, Compare::Exact, &known),
        Ok(())
    );
}

#[test]
fn a_logical_side_and_the_physical_side_lay_out_alike() {
    let known = [
        Known {
            transform: "css-logical",
            books: &["h-margin-inline-start", "v-margin-inline-start"],
            matches: moved_items,
            reason: "行の方向の margin は、論理の書き方だけが字下げとして効く",
        },
        Known {
            transform: "css-logical",
            books: &[
                "v-padding-block-start",
                "v-padding-block",
                "v-padding-inline-end",
            ],
            matches: moved_items,
            reason: "縦書きでも、padding の論理の辺が横書きの辺に当たる",
        },
        Known {
            transform: "css-logical",
            books: &["r-margin-inline-start", "r-padding-inline-start"],
            matches: moved_items,
            reason: "右から左でも、行の頭の側を左から読む",
        },
    ];
    let mut all = pairs("", Target::Paragraph, HORIZONTAL, "");
    all.extend(pairs(VERTICAL_RL, Target::Paragraph, VERTICAL, ""));
    all.extend(pairs(RIGHT_TO_LEFT, Target::Paragraph, RTL, ""));
    all.extend(pairs("", Target::Image, HORIZONTAL_SIZES, ""));
    all.extend(pairs(VERTICAL_RL, Target::Image, VERTICAL_SIZES, ""));
    assert_eq!(
        check_pairs("css-logical", &all, Compare::Exact, &known),
        Ok(())
    );
}

/// 辺の名前を選んで、値を乱数で決めた指定の組を作る。
/// 上の表の「分かっている違い」に当たる辺は、直るまで選ばない。
fn random_case(rng: &mut chapters::Rng, vertical: bool) -> (String, String) {
    const VALUES: &[&str] = &["8px", "16px", "24px", "32px"];
    let sides: &[(&str, &str)] = if vertical {
        &[
            ("margin-right", "margin-block-start"),
            ("margin-left", "margin-block-end"),
            ("padding-top", "padding-inline-start"),
            ("border-right", "border-block-start"),
            ("border-left", "border-block-end"),
            ("border-top", "border-inline-start"),
            ("border-bottom", "border-inline-end"),
        ]
    } else {
        &[
            ("margin-top", "margin-block-start"),
            ("margin-bottom", "margin-block-end"),
            ("padding-top", "padding-block-start"),
            ("padding-bottom", "padding-block-end"),
            ("padding-left", "padding-inline-start"),
            ("padding-right", "padding-inline-end"),
            ("border-top", "border-block-start"),
            ("border-bottom", "border-block-end"),
            ("border-left", "border-inline-start"),
            ("border-right", "border-inline-end"),
        ]
    };
    let mut chosen: Vec<(String, String)> = Vec::new();
    for (physical, logical) in sides {
        if rng.below(3) != 0 {
            continue;
        }
        let value = rng.pick(VALUES);
        let value = if physical.starts_with("border") {
            format!("{value} solid #900")
        } else {
            value.to_string()
        };
        chosen.push((format!("{physical}:{value}"), format!("{logical}:{value}")));
    }
    let a: Vec<&str> = chosen.iter().map(|c| c.0.as_str()).collect();
    // 論理の側は、書く順も入れ替える。辺が別なので、順で結果は変わらない。
    let b: Vec<&str> = chosen.iter().rev().map(|c| c.1.as_str()).collect();
    (a.join(";"), b.join(";"))
}

#[test]
fn random_sides_lay_out_alike() {
    let seed = env_number("VERIFY_INVARIANT_SEED", 1);
    let rounds = env_number("VERIFY_INVARIANT_CHAPTERS", 30);
    let mut all = Vec::new();
    for round in 0..rounds {
        let mut rng = chapters::Rng((seed + round).wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        let vertical = rng.below(2) == 1;
        let (a, b) = random_case(&mut rng, vertical);
        let mode = if vertical { VERTICAL_RL } else { "" };
        let name = format!("random-{} {a} / {b}", seed + round);
        all.push((
            lay(&name, mode, Target::Paragraph, &a),
            lay(&name, mode, Target::Paragraph, &b),
        ));
    }
    assert_eq!(check_pairs("css-random", &all, Compare::Exact, &[]), Ok(()));
}
