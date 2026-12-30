//! 宣言の値が、そのプロパティの文法で読めるかを調べる。
//!
//! CSS では、読めない値の宣言は捨てられ、前の有効な宣言がそのまま残る。`apply_declaration` の
//! 入口でこの検査を通し、読めない値は何も変えずに終わる。キーワードを読む型の `Other` は、
//! 文法にあるが組版が扱わない値（`line-break` の将来の値など）を持つための値で、文法にない値は
//! ここで落ちるので `Other` にならない。

use super::{
    ascii_lower, parse_box_length, parse_color, parse_length, spaced_slashes, split_top_level,
    split_value_tokens, ResolveContext,
};

/// 線の幅の値（`thin`・`medium`・`thick` か長さ）。
fn line_width_ok(l: &str, v: &str, em: f32, ctx: &ResolveContext) -> bool {
    one_of(l, &["thin", "medium", "thick"]) || length_ok(v, em, ctx)
}

/// 宣言の値 `v`（`var()` を解き、前後の空白を除いたもの）が、`prop` の文法で読めるか。
/// 知らないプロパティと、値の文法を調べないプロパティは `true`。
pub(super) fn is_valid(prop: &str, v: &str, em: f32, ctx: &ResolveContext) -> bool {
    let lower = ascii_lower(v.trim());
    // 全部のプロパティで書ける値。ここでは「読めた」ことにして、今までの扱いを変えない。
    if matches!(
        &*lower,
        "inherit" | "initial" | "unset" | "revert" | "revert-layer"
    ) {
        return true;
    }
    let l = &*lower;
    match prop {
        // 行の組み方
        "text-align" => one_of(l, TEXT_ALIGN),
        "text-align-last" => one_of(l, TEXT_ALIGN_LAST),
        "white-space" => one_of(l, WHITE_SPACE) || all_in(l, WHITE_SPACE_4, 4),
        "word-break" => one_of(l, &["normal", "break-all", "keep-all", "break-word"]),
        "overflow-wrap" | "word-wrap" => one_of(l, &["normal", "break-word", "anywhere"]),
        "hyphens" | "-epub-hyphens" | "-webkit-hyphens" => one_of(l, &["none", "manual", "auto"]),
        "text-underline-position" => crate::css::parse_underline_position(l).is_some(),
        "hyphenate-limit-lines" => one_of(l, &["no-limit"]) || l.parse::<u32>().is_ok(),
        "font-size-adjust" => crate::css::SizeAdjust::parse(l).is_some(),
        "hanging-punctuation" => {
            one_of(l, &["none"]) || all_in(l, &["first", "last", "force-end", "allow-end"], 3)
        }
        "text-wrap" | "text-wrap-mode" | "text-wrap-style" => all_in(
            l,
            &["wrap", "nowrap", "balance", "pretty", "stable", "auto"],
            2,
        ),
        "line-break" => one_of(l, &["auto", "loose", "normal", "strict", "anywhere"]),
        "text-justify" => one_of(
            l,
            &[
                "auto",
                "none",
                "inter-word",
                "inter-character",
                "distribute",
                "inter-ideograph",
                "inter-cluster",
                "kashida",
            ],
        ),
        "text-overflow" => all_in_or_string(l, &["clip", "ellipsis", "fade"], 2),
        "direction" => one_of(l, &["ltr", "rtl"]),
        "unicode-bidi" => one_of(
            l,
            &[
                "normal",
                "embed",
                "isolate",
                "bidi-override",
                "isolate-override",
                "plaintext",
            ],
        ),
        "writing-mode" | "-epub-writing-mode" => one_of(
            l,
            &[
                "horizontal-tb",
                "vertical-rl",
                "vertical-lr",
                "sideways-rl",
                "sideways-lr",
                // 古い書き方（SVG 1.1 と WebKit）。組版は読み分けず、横として扱う。
                "lr",
                "lr-tb",
                "rl",
                "rl-tb",
                "tb",
                "tb-rl",
                "tb-lr",
            ],
        ),
        "image-orientation" => one_of(l, &["from-image", "none"]),
        "image-rendering" => one_of(
            l,
            &[
                "auto",
                "smooth",
                "high-quality",
                "pixelated",
                "crisp-edges",
                "-moz-crisp-edges",
                "-webkit-optimize-contrast",
            ],
        ),
        "text-orientation" => one_of(
            l,
            &[
                "mixed",
                "upright",
                "sideways",
                "sideways-right",
                "use-glyph-orientation",
            ],
        ),
        "text-transform" => all_in(
            l,
            &[
                "none",
                "uppercase",
                "lowercase",
                "capitalize",
                "full-width",
                "full-size-kana",
                "-epub-fullwidth",
            ],
            3,
        ),
        "text-spacing-trim" => one_of(
            l,
            &[
                "normal",
                "space-all",
                "space-first",
                "trim-start",
                "trim-all",
                "auto",
            ],
        ),
        "text-autospace" => all_in(
            l,
            &[
                "normal",
                "auto",
                "no-autospace",
                "ideograph-alpha",
                "ideograph-numeric",
                "punctuation",
                "insert",
                "replace",
            ],
            4,
        ),
        "ruby-align" => one_of(l, &["start", "center", "space-between", "space-around"]),
        "ruby-position" => all_in(
            l,
            &[
                "over",
                "under",
                "alternate",
                "inter-character",
                "left",
                "right",
                // `-webkit-ruby-position` の値。
                "before",
                "after",
            ],
            3,
        ),
        "ruby-overhang" => one_of(l, &["auto", "none", "start", "end"]),
        "word-spacing" | "letter-spacing" => l == "normal" || length_ok(v, em, ctx),
        "vertical-align" => {
            one_of(
                l,
                &[
                    "baseline",
                    "sub",
                    "super",
                    "text-top",
                    "text-bottom",
                    "middle",
                    "top",
                    "bottom",
                ],
            ) || length_ok(v, em, ctx)
        }
        "line-height" => {
            l == "normal"
                || !l.starts_with('-')
                    && l.parse::<f32>()
                        .map_or_else(|_| length_ok(v, em, ctx), f32::is_finite)
        }
        // 字体
        "font-style" => {
            let tokens: Vec<&str> = l.split_whitespace().collect();
            match tokens.as_slice() {
                ["normal" | "italic" | "oblique"] => true,
                ["oblique", angle] => length_free_angle(angle),
                _ => false,
            }
        }
        "font-weight" => {
            one_of(l, &["normal", "bold", "bolder", "lighter"])
                || l.parse::<f32>().is_ok_and(|n| (1.0..=1000.0).contains(&n))
                || is_function(l)
        }
        "font-stretch" | "font-width" => {
            one_of(
                l,
                &[
                    "ultra-condensed",
                    "extra-condensed",
                    "condensed",
                    "semi-condensed",
                    "normal",
                    "semi-expanded",
                    "expanded",
                    "extra-expanded",
                    "ultra-expanded",
                ],
            ) || l
                .strip_suffix('%')
                .is_some_and(|n| n.parse::<f32>().is_ok())
                || is_function(l)
        }
        "font-kerning" => one_of(l, &["auto", "normal", "none"]),
        "font-variant-position" => one_of(l, &["normal", "sub", "super"]),
        "font-variant-caps" => one_of(
            l,
            &[
                "normal",
                "small-caps",
                "all-small-caps",
                "petite-caps",
                "all-petite-caps",
                "unicase",
                "titling-caps",
            ],
        ),
        "font-variant-numeric" => {
            one_of(l, &["normal"])
                || all_in(
                    l,
                    &[
                        "lining-nums",
                        "oldstyle-nums",
                        "proportional-nums",
                        "tabular-nums",
                        "diagonal-fractions",
                        "stacked-fractions",
                        "ordinal",
                        "slashed-zero",
                    ],
                    8,
                )
        }
        "font-variant-ligatures" => {
            one_of(l, &["normal", "none"])
                || all_in(
                    l,
                    &[
                        "common-ligatures",
                        "no-common-ligatures",
                        "discretionary-ligatures",
                        "no-discretionary-ligatures",
                        "historical-ligatures",
                        "no-historical-ligatures",
                        "contextual",
                        "no-contextual",
                    ],
                    8,
                )
        }
        "font-variant-east-asian" => {
            one_of(l, &["normal"])
                || all_in(
                    l,
                    &[
                        "jis78",
                        "jis83",
                        "jis90",
                        "jis04",
                        "simplified",
                        "traditional",
                        "full-width",
                        "proportional-width",
                        "ruby",
                    ],
                    4,
                )
        }
        // 飾り
        "text-decoration-style" => one_of(l, &["solid", "double", "dotted", "dashed", "wavy"]),
        "text-decoration-line" => all_in(
            l,
            &[
                "none",
                "underline",
                "overline",
                "line-through",
                "blink",
                "spelling-error",
                "grammar-error",
            ],
            4,
        ),
        "background-repeat" => l
            .split(',')
            .all(|part| super::BackgroundRepeat::parse(part).is_some()),
        "background" if l == "none" || color_ok(l) => true,
        "background" => {
            let layers = split_top_level(l, ',');
            let count = layers.len();
            layers
                .iter()
                .enumerate()
                .all(|(at, layer)| background_layer_ok(layer, at + 1 == count, em, ctx))
        }
        "background-image" => split_top_level(l, ',')
            .iter()
            .all(|part| part.trim() == "none" || background_image_ok(part.trim(), em, ctx)),
        "background-size" => split_top_level(l, ',').iter().all(|part| {
            let tokens = split_value_tokens(part);
            matches!(tokens.as_slice(), [one] if one == "cover" || one == "contain")
                || ((1..=2).contains(&tokens.len())
                    && tokens.iter().all(|t| {
                        t == "auto" || (!t.starts_with('-') && background_length_ok(t, em, ctx))
                    }))
        }),
        "background-attachment" => l
            .split(',')
            .all(|part| one_of(part.trim(), BACKGROUND_ATTACHMENTS)),
        "background-origin" => l
            .split(',')
            .all(|part| one_of(part.trim(), BACKGROUND_BOXES)),
        "background-clip" | "-webkit-background-clip" => l
            .split(',')
            .all(|part| one_of(part.trim(), BACKGROUND_BOXES) || part.trim() == "text"),
        "text-fill-color" | "text-stroke-color" => color_ok(l),
        "text-stroke-width" => super::parse_stroke_width(l, em, ctx).is_some(),
        "text-stroke" => super::parse_text_stroke(l, em, ctx).is_some(),
        "paint-order" => super::parse_paint_order(l).is_some(),
        "object-fit" => one_of(l, &["fill", "contain", "cover", "none", "scale-down"]),
        "isolation" => one_of(l, &["auto", "isolate"]),
        "box-decoration-break" | "-webkit-box-decoration-break" => one_of(l, &["slice", "clone"]),
        "mix-blend-mode" => one_of(l, BLEND_MODES),
        "background-blend-mode" => l.split(',').all(|part| one_of(part.trim(), BLEND_MODES)),
        "background-color"
        | "text-decoration-color"
        | "text-emphasis-color"
        | "outline-color"
        | "border-top-color"
        | "border-right-color"
        | "border-bottom-color"
        | "border-left-color" => color_ok(l),
        "border-color" => {
            let tokens = split_value_tokens(l);
            (1..=4).contains(&tokens.len()) && tokens.iter().all(|t| color_ok(t))
        }
        "border-style" => {
            let tokens = split_value_tokens(l);
            (1..=4).contains(&tokens.len()) && tokens.iter().all(|t| one_of(t, LINE_STYLES))
        }
        "border-top-style" | "border-right-style" | "border-bottom-style" | "border-left-style" => {
            one_of(l, LINE_STYLES)
        }
        "border-inline-start-width"
        | "border-inline-end-width"
        | "border-block-start-width"
        | "border-block-end-width" => line_width_ok(l, v, em, ctx),
        "border-inline-width" | "border-block-width" => {
            let tokens = split_value_tokens(l);
            (1..=2).contains(&tokens.len()) && tokens.iter().all(|t| line_width_ok(t, t, em, ctx))
        }
        "border-inline-start-style"
        | "border-inline-end-style"
        | "border-block-start-style"
        | "border-block-end-style" => one_of(l, LINE_STYLES),
        "border-inline-style" | "border-block-style" => {
            let tokens = split_value_tokens(l);
            (1..=2).contains(&tokens.len()) && tokens.iter().all(|t| one_of(t, LINE_STYLES))
        }
        "border-inline-start-color"
        | "border-inline-end-color"
        | "border-block-start-color"
        | "border-block-end-color" => color_ok(l),
        "border-inline-color" | "border-block-color" => {
            let tokens = split_value_tokens(l);
            (1..=2).contains(&tokens.len()) && tokens.iter().all(|t| color_ok(t))
        }
        "outline-style" => one_of(l, LINE_STYLES) || l == "auto",
        "border-image-repeat" => all_in(l, &["stretch", "repeat", "round", "space"], 2),
        "outline-width" => line_width_ok(l, v, em, ctx),
        "outline-offset" => length_ok(v, em, ctx),
        "border"
        | "border-top"
        | "border-right"
        | "border-bottom"
        | "border-left"
        | "border-inline"
        | "border-block"
        | "border-inline-start"
        | "border-inline-end"
        | "border-block-start"
        | "border-block-end"
        | "outline"
        | "column-rule" => line_shorthand_ok(l, em, ctx),
        // 箱
        "box-sizing" => one_of(l, &["content-box", "border-box"]),
        "overflow" | "overflow-x" | "overflow-y" => all_in(
            l,
            &["visible", "hidden", "clip", "scroll", "auto", "overlay"],
            2,
        ),
        "display" => all_in(l, DISPLAY, 3),
        "position" => one_of(l, &["static", "relative", "absolute", "fixed", "sticky"]),
        "float" => one_of(l, &["none", "left", "right", "inline-start", "inline-end"]),
        "clear" => one_of(
            l,
            &[
                "none",
                "left",
                "right",
                "both",
                "inline-start",
                "inline-end",
            ],
        ),
        "visibility" => one_of(l, &["visible", "hidden", "collapse"]),
        "page-break-before" | "page-break-after" | "break-before" | "break-after" => one_of(
            l,
            &[
                "auto",
                "avoid",
                "always",
                "left",
                "right",
                "recto",
                "verso",
                "page",
                "column",
                "region",
                "avoid-page",
                "avoid-column",
                "avoid-region",
            ],
        ),
        "page-break-inside" | "break-inside" => one_of(
            l,
            &[
                "auto",
                "avoid",
                "avoid-page",
                "avoid-column",
                "avoid-region",
            ],
        ),
        "column-span" => one_of(l, &["none", "all"]),
        "z-index" => l == "auto" || l.parse::<i32>().is_ok() || is_function(l),
        "width" | "height" | "min-width" | "max-width" | "min-height" | "max-height"
        | "inline-size" | "block-size" | "min-inline-size" | "max-inline-size"
        | "min-block-size" | "max-block-size" | "flex-basis" => box_length_ok(v, em, ctx),
        "top" | "right" | "bottom" | "left" | "inset-block-start" | "inset-block-end"
        | "inset-inline-start" | "inset-inline-end" => l == "auto" || box_length_ok(v, em, ctx),
        // 表・リスト
        "table-layout" => one_of(l, &["auto", "fixed"]),
        "caption-side" => one_of(
            l,
            &[
                "top",
                "bottom",
                "block-start",
                "block-end",
                "inline-start",
                "inline-end",
            ],
        ),
        "empty-cells" => one_of(l, &["show", "hide"]),
        "border-collapse" => one_of(l, &["collapse", "separate"]),
        "list-style-position" => one_of(l, &["outside", "inside"]),
        // flex・grid
        "flex-direction" => one_of(l, &["row", "row-reverse", "column", "column-reverse"]),
        "flex-wrap" => one_of(l, &["nowrap", "wrap", "wrap-reverse"]),
        "justify-content" | "align-items" | "align-self" | "align-content" | "justify-items"
        | "justify-self" | "place-items" | "place-content" | "place-self" => {
            all_in(l, ALIGNMENT, 3)
        }
        "grid-auto-flow" => all_in(l, &["row", "column", "dense"], 2),
        _ => true,
    }
}

const TEXT_ALIGN: &[&str] = &[
    "start",
    "end",
    "left",
    "right",
    "center",
    "justify",
    "justify-all",
    "match-parent",
    // `th` の既定に使う内の値。
    // UA のシートだけで使う内の値（th の中央寄せ）。本の CSS に書いても通る。
    "-internal-center",
];

const TEXT_ALIGN_LAST: &[&str] = &[
    "auto",
    "start",
    "end",
    "left",
    "right",
    "center",
    "justify",
    "match-parent",
];

const WHITE_SPACE: &[&str] = &[
    "normal",
    "pre",
    "nowrap",
    "pre-wrap",
    "pre-line",
    "break-spaces",
];

/// CSS Text 4 の `white-space` の書き方（`collapse`・`preserve` などの組み合わせ）。
const WHITE_SPACE_4: &[&str] = &[
    "collapse",
    "preserve",
    "preserve-breaks",
    "preserve-spaces",
    "wrap",
    "nowrap",
    "break-spaces",
];

const LINE_STYLES: &[&str] = &[
    "none", "hidden", "dotted", "dashed", "solid", "double", "groove", "ridge", "inset", "outset",
];

const BLEND_MODES: &[&str] = &[
    "normal",
    "multiply",
    "screen",
    "overlay",
    "darken",
    "lighten",
    "color-dodge",
    "color-burn",
    "hard-light",
    "soft-light",
    "difference",
    "exclusion",
    "hue",
    "saturation",
    "color",
    "luminosity",
    "plus-lighter",
    "plus-darker",
];

const DISPLAY: &[&str] = &[
    "none",
    // MathML Core の `math`・`block math`・`inline math`。
    "math",
    "contents",
    "block",
    "inline",
    "inline-block",
    "run-in",
    "flow",
    "flow-root",
    "flex",
    "inline-flex",
    "grid",
    "inline-grid",
    "table",
    "inline-table",
    "list-item",
    "table-row-group",
    "table-header-group",
    "table-footer-group",
    "table-row",
    "table-column-group",
    "table-column",
    "table-cell",
    "table-caption",
    "ruby",
    "ruby-base",
    "ruby-text",
    "ruby-base-container",
    "ruby-text-container",
];

/// `justify-content`・`align-items` などに書けるキーワードの全部。
const ALIGNMENT: &[&str] = &[
    "normal",
    "stretch",
    "start",
    "end",
    "flex-start",
    "flex-end",
    "self-start",
    "self-end",
    "center",
    "left",
    "right",
    "baseline",
    "first",
    "last",
    "space-between",
    "space-around",
    "space-evenly",
    "safe",
    "unsafe",
    "auto",
];

fn one_of(value: &str, set: &[&str]) -> bool {
    set.contains(&value)
}

const BACKGROUND_ATTACHMENTS: &[&str] = &["scroll", "fixed", "local"];
const BACKGROUND_BOXES: &[&str] = &["border-box", "padding-box", "content-box"];

/// 背景の絵の値（`url()` か、色でない関数。組版が描かないグラデーションなども読めた値にして、
/// 同じ宣言の色を残す）。
fn background_image_ok(value: &str, em: f32, ctx: &ResolveContext) -> bool {
    // 読めない絵の関数（描かない関数や古い書き方）は、宣言ごと捨てて前の宣言を残す。
    value.starts_with("url(")
        || image_set_ok(value)
        || super::parse_gradient(value, em, ctx).is_some()
}

fn image_set_ok(value: &str) -> bool {
    value
        .find('(')
        .is_some_and(|open| super::image_set::opens_image_set(&value.as_bytes()[..open]))
}

/// 背景の位置か大きさに書ける長さか割合。単位の無い数は 0 だけで、数でない値は書けない。
fn background_length_ok(value: &str, em: f32, ctx: &ResolveContext) -> bool {
    if let Some(Ok(percent)) = value.strip_suffix('%').map(str::parse::<f32>) {
        return percent.is_finite();
    }
    match value.parse::<f32>() {
        Ok(number) => number == 0.0,
        Err(_) => length_ok(value, em, ctx),
    }
}

/// `background` の 1 層。色は最後の層にだけ書ける。
fn background_layer_ok(layer: &str, last: bool, em: f32, ctx: &ResolveContext) -> bool {
    let tokens = split_value_tokens(&spaced_slashes(layer));
    let (mut images, mut colors, mut attachments, mut boxes, mut repeats) = (0, 0, 0, 0, 0);
    for token in &tokens {
        let t = token.as_str();
        if t == "/" {
        } else if t == "none" {
            images += 1;
        } else if color_ok(t) {
            colors += 1;
        } else if matches!(
            t,
            "repeat" | "no-repeat" | "repeat-x" | "repeat-y" | "space" | "round"
        ) {
            repeats += 1;
        } else if one_of(t, BACKGROUND_ATTACHMENTS) {
            attachments += 1;
        } else if one_of(t, BACKGROUND_BOXES) || t == "text" {
            boxes += 1;
        } else if matches!(
            t,
            "cover" | "contain" | "auto" | "left" | "right" | "top" | "bottom" | "center"
        ) || background_length_ok(t, em, ctx)
        {
        } else if background_image_ok(t, em, ctx) {
            images += 1;
        } else {
            return false;
        }
    }
    let written = tokens
        .iter()
        .filter(|t| {
            matches!(
                t.as_str(),
                "repeat" | "no-repeat" | "repeat-x" | "repeat-y" | "space" | "round"
            )
        })
        .map(String::as_str)
        .collect::<Vec<_>>();
    !tokens.is_empty()
        && (written.is_empty() || super::BackgroundRepeat::parse(&written.join(" ")).is_some())
        && images <= 1
        && colors <= u32::from(last)
        && attachments <= 1
        && boxes <= 2
        && repeats <= 2
}

/// 空白で区切った語が 1 つ以上 `max` 個以下で、全部が `set` にあるか。
fn all_in(value: &str, set: &[&str], max: usize) -> bool {
    let mut count = 0;
    for token in value.split_whitespace() {
        if !set.contains(&token) {
            return false;
        }
        count += 1;
    }
    (1..=max).contains(&count)
}

/// `all_in` に加えて、引用符で囲んだ文字列の語も許す。
fn all_in_or_string(value: &str, set: &[&str], max: usize) -> bool {
    let mut count = 0;
    for token in split_value_tokens(value) {
        let quoted = token.starts_with(['"', '\'']);
        if !quoted && !set.contains(&token.as_str()) {
            return false;
        }
        count += 1;
    }
    (1..=max).contains(&count)
}

/// `calc()` のような関数の値（中身は調べない）。
fn is_function(value: &str) -> bool {
    value.contains('(')
        && [
            "calc",
            "min",
            "max",
            "clamp",
            "var",
            "env",
            "attr",
            "fit-content",
        ]
        .iter()
        .any(|name| value.starts_with(name))
}

fn length_ok(v: &str, em: f32, ctx: &ResolveContext) -> bool {
    parse_length(v, em, ctx).is_some() || is_function(&ascii_lower(v.trim()))
}

/// `width`・`height` などの箱の大きさ。`auto` と、組版が扱わない大きさのキーワードも読める値。
fn box_length_ok(v: &str, em: f32, ctx: &ResolveContext) -> bool {
    let l = ascii_lower(v.trim());
    one_of(
        &l,
        &[
            "auto",
            "none",
            "content",
            "min-content",
            "max-content",
            "fit-content",
            "stretch",
            "contain",
        ],
    ) || parse_box_length(v, em, ctx, ctx.page_width).is_some()
        || is_function(&l)
}

fn length_free_angle(token: &str) -> bool {
    token
        .strip_suffix("deg")
        .or_else(|| token.strip_suffix("rad"))
        .or_else(|| token.strip_suffix("grad"))
        .or_else(|| token.strip_suffix("turn"))
        .is_some_and(|n| n.parse::<f32>().is_ok())
}

/// 色として読める値か。`currentcolor` と `transparent`、色の関数（読めない色空間のものも）を含む。
fn color_ok(value: &str) -> bool {
    let l = ascii_lower(value.trim());
    if l.starts_with("light-dark(") {
        // カスケードは置き換えてから読む。`@supports` はここで、両方の色が読めるかを見る。
        return [crate::ColorScheme::Light, crate::ColorScheme::Dark]
            .iter()
            .all(|&scheme| {
                crate::css::resolve_light_dark(&l, scheme).is_some_and(|c| color_ok(&c))
            });
    }
    parse_color(&l).is_some()
        || l == "currentcolor"
        || [
            "rgb(",
            "rgba(",
            "hsl(",
            "hsla(",
            "hwb(",
            "lab(",
            "lch(",
            "oklab(",
            "oklch(",
            "color(",
            "color-mix(",
        ]
        .iter()
        .any(|prefix| l.starts_with(prefix))
        || is_function(&l)
}

/// `border`・`outline`・`column-rule` の一括指定。全部の語が、線の種類・太さ・色のどれかで読めること。
fn line_shorthand_ok(value: &str, em: f32, ctx: &ResolveContext) -> bool {
    let tokens = split_value_tokens(value);
    if tokens.is_empty() {
        return false;
    }
    tokens.iter().all(|t| {
        one_of(t, LINE_STYLES)
            || one_of(t, &["auto", "thin", "medium", "thick"])
            || length_ok(t, em, ctx)
            || color_ok(t)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> ResolveContext<'static> {
        ResolveContext {
            root_font_size: 16.0,
            rem_font_size: 16.0,
            page_width: 1200.0,
            font_size_cap: 1200.0,
            page_height: 1600.0,
            line_height: 1.8,
            root_line_height: 1.8,
            abs_scale: 1.0,
            color_scheme: crate::ColorScheme::Light,
            match_work: None,
            media_answers: None,
            forced_vertical: None,
            setting_vertical: None,
            unmarked_vertical: false,
            turned: false,
        }
    }

    fn ok(prop: &str, v: &str) -> bool {
        is_valid(prop, v, 16.0, &ctx())
    }

    #[test]
    fn keyword_values_outside_the_grammar_are_invalid() {
        assert!(ok("text-align", "center"));
        assert!(ok("text-align", "JUSTIFY"));
        assert!(!ok("text-align", "-webkit-center"));
        assert!(ok("white-space", "pre-wrap"));
        assert!(!ok("white-space", "-moz-pre-wrap"));
        assert!(ok("white-space", "preserve nowrap"));
        assert!(!ok("white-space", "pre bogus"));
        assert!(ok("display", "inline flow-root"));
        assert!(!ok("display", "-webkit-box"));
        assert!(ok("position", "sticky"));
        assert!(!ok("position", "-webkit-sticky"));
    }

    #[test]
    fn css_wide_keywords_are_always_accepted() {
        for prop in [
            "text-align",
            "white-space",
            "display",
            "line-height",
            "width",
        ] {
            for v in ["inherit", "initial", "unset", "revert", "revert-layer"] {
                assert!(ok(prop, v), "{prop}: {v}");
            }
        }
    }

    #[test]
    fn lengths_numbers_and_functions_are_checked() {
        assert!(ok("line-height", "1.5"));
        assert!(ok("line-height", "normal"));
        assert!(ok("line-height", "24px"));
        assert!(ok("line-height", "calc(1em + 2px)"));
        assert!(!ok("line-height", "tall"));
        assert!(ok("width", "50%"));
        assert!(ok("width", "auto"));
        assert!(ok("width", "fit-content"));
        assert!(!ok("width", "wide"));
        assert!(ok("z-index", "-3"));
        assert!(!ok("z-index", "front"));
        assert!(ok("font-weight", "600"));
        assert!(!ok("font-weight", "heavy"));
        assert!(ok("word-spacing", "0.1em"));
        assert!(!ok("word-spacing", "wide"));
    }

    #[test]
    fn colours_and_line_shorthands_are_checked() {
        assert!(ok("background-color", "#fff"));
        assert!(ok("background-color", "transparent"));
        assert!(ok("background-color", "currentColor"));
        assert!(ok("background-color", "oklch(0.7 0.1 200)"));
        assert!(!ok("background-color", "bogus"));
        assert!(ok("border", "1px solid #000"));
        assert!(ok("border", "none"));
        assert!(!ok("border", "1px bogus #000"));
        assert!(ok("border-style", "solid none"));
        assert!(!ok("border-style", "solid wiggly"));
    }

    #[test]
    fn properties_without_a_checked_grammar_are_accepted() {
        assert!(ok("font-family", "anything at all"));
        assert!(ok("margin", "1em bogus"));
        assert!(ok("no-such-property", "x"));
    }
}
