//! 規則の宣言の値を、解析の時に 1 度だけ読んだ結果。
//!
//! 色は値の文字列だけで決まる。ほかの「読める」は、長さに掛ける大きさ（字の大きさと版面）が
//! [`MAX_BASE`] 以下なら変わらない。10 万 px を超える長さは読めない値になるので、超えうる値は
//! [`Read::Later`] にし、版面がそれより大きいときも、要素のスタイルを解くたびに今までどおり読む。

use std::sync::Arc;

use super::{parse_color, valid, ResolveContext};

/// 1 つの宣言の値を読んだ結果。宣言の中の詰め物に収まる大きさ。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Read {
    /// 解く時に読む。
    Later,
    /// このプロパティの文法で読める。[`bases_are_small`] なら、解く時に検査しない。
    Valid,
    /// `color` か `background-color` の色。
    Color([u8; 4]),
}

/// 長い値は解く時に読む。
const MAX_LEN: usize = 32;

/// 読んだ結果を使える、字の大きさと版面の上限（px）。巻物の版面はこれを超える。
const MAX_BASE: f32 = 10_000.0;

/// 長さに掛ける大きさが、どれも上限以下か。
pub(super) fn bases_are_small(em: f32, ctx: &ResolveContext) -> bool {
    [em, ctx.rem_font_size, ctx.page_width, ctx.page_height]
        .iter()
        .all(|&base| base <= MAX_BASE)
}

impl Read {
    /// プロパティ `prop` の値 `value` を読む。
    pub(super) fn of(prop: &str, value: &str) -> Read {
        let value = value.trim();
        let colour = matches!(prop, "color" | "background-color");
        // いちばん多い `var()` の値は、先に短く抜ける。
        if value.len() > MAX_LEN
            || prop.starts_with("--")
            || value.starts_with("var(")
            // 関数は色の関数だけ。`var()` は要素で値が変わり、`calc()` は版面で大きさが変わる。
            || !only_colour_functions(value)
            || has_exponent(value)
            || !colour && !lengths_stay_in_range(value)
            || !valid::is_valid(prop, value, 16.0, &probe_ctx())
        {
            return Read::Later;
        }
        match colour.then(|| parse_color(value)).flatten() {
            Some(c) => Read::Color(c),
            None => Read::Valid,
        }
    }
}

/// 同じ性質と値は同じ結果なので、解析の間、直近の分を覚える。本の CSS は同じ宣言を繰り返す。
#[derive(Debug, Default, Clone)]
pub(super) struct Memo(Vec<Option<Slot>>);

/// 覚えた性質・値と、その読み。
type Slot = (Arc<str>, Arc<str>, Read);

/// 覚える数（2 の冪）。
const MEMO_SLOTS: usize = 64;

impl Memo {
    /// [`Read::of`] と同じ結果。`prop` と `value` は、シートの中で同じ中身なら同じ置き場を指す。
    pub(super) fn read(&mut self, prop: &Arc<str>, value: &Arc<str>) -> Read {
        if self.0.is_empty() {
            self.0.resize(MEMO_SLOTS, None);
        }
        let address = |s: &Arc<str>| s.as_ptr() as usize >> 4;
        let slot = &mut self.0[(address(prop).wrapping_mul(31) ^ address(value)) % MEMO_SLOTS];
        match slot {
            Some((p, v, read)) if Arc::ptr_eq(p, prop) && Arc::ptr_eq(v, value) => *read,
            _ => {
                let read = Read::of(prop, value);
                *slot = Some((Arc::clone(prop), Arc::clone(value), read));
                read
            }
        }
    }
}

/// 値の中の関数が、色の関数だけか。
fn only_colour_functions(value: &str) -> bool {
    value.match_indices('(').all(|(at, _)| {
        let head = &value[..at];
        let start = head
            .rfind(|c: char| !(c.is_ascii_alphabetic() || c == '-'))
            .map_or(0, |i| i + 1);
        [
            "rgb",
            "rgba",
            "hsl",
            "hsla",
            "hwb",
            "lab",
            "lch",
            "oklab",
            "oklch",
            "color",
            "color-mix",
        ]
        .iter()
        .any(|name| head[start..].eq_ignore_ascii_case(name))
    })
}

/// 値の中の数が、上限以下の大きさに掛けても、長さの上限（10 万 px）を超えないか。
fn lengths_stay_in_range(value: &str) -> bool {
    let mut rest = value;
    while let Some(start) = rest.find(|c: char| c.is_ascii_digit()) {
        rest = &rest[start..];
        let end = rest
            .find(|c: char| !(c.is_ascii_digit() || c == '.'))
            .unwrap_or(rest.len());
        let number: f32 = match rest[..end].parse() {
            Ok(n) => n,
            Err(_) => return false,
        };
        rest = &rest[end..];
        let end = rest
            .find(|c: char| !(c.is_ascii_alphabetic() || c == '%'))
            .unwrap_or(rest.len());
        // 大文字で書いた単位は、下の「ほかの単位」の小さい上限になる（読みを後に回すだけ）。
        let unit = &rest[..end];
        rest = &rest[end..];
        let most = match unit {
            "" | "px" | "pt" | "pc" | "in" | "cm" | "mm" | "q" | "deg" => MAX_BASE,
            // 版面の 100 分の 1 を掛ける単位。
            "%" | "vw" | "vh" | "vi" | "vb" | "vmin" | "vmax" => 1000.0,
            // 行の高さは、字の大きさの何倍にもなる。
            "lh" | "rlh" => return false,
            _ => 10.0,
        };
        if number > most {
            return false;
        }
    }
    true
}

/// 指数で書いた数があるか。大きな指数の長さは、掛ける倍率で読めるかが変わりうる。
fn has_exponent(value: &str) -> bool {
    let b = value.as_bytes();
    b.windows(3).any(|w| {
        (w[0].is_ascii_digit() || w[0] == b'.')
            && matches!(w[1], b'e' | b'E')
            && (w[2].is_ascii_digit() || w[2] == b'+' || w[2] == b'-')
    })
}

/// 検査に渡す版面。結果はこの値に依らない（試験で確かめる）。
fn probe_ctx() -> ResolveContext<'static> {
    ResolveContext {
        root_font_size: 16.0,
        rem_font_size: 16.0,
        page_width: 600.0,
        page_height: 800.0,
        font_size_cap: 800.0,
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

#[cfg(test)]
mod tests {
    use super::super::{ComputedStyle, StyleSheet};
    use super::*;
    use crate::html::ElemRef;

    /// 宣言は、値を読んだ結果を足しても大きくならない。
    #[test]
    fn a_declaration_does_not_grow() {
        assert_eq!(
            std::mem::size_of::<super::super::Declaration>(),
            std::mem::size_of::<(std::sync::Arc<str>, std::sync::Arc<str>, bool)>()
        );
    }

    struct Rng(u64);

    impl Rng {
        fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            items[(self.0 >> 33) as usize % items.len()]
        }
    }

    const PROPERTIES: &[&str] = &[
        "color",
        "background-color",
        "background",
        "border-color",
        "border",
        "margin",
        "margin-left",
        "margin-inline",
        "padding-top",
        "text-indent",
        "letter-spacing",
        "line-height",
        "font-size",
        "font-weight",
        "text-align",
        "display",
        "width",
        "height",
        "writing-mode",
        "visibility",
        "vertical-align",
        "text-emphasis-color",
        "outline-width",
        "--c",
    ];

    const VALUES: &[&str] = &[
        "#f00",
        "#12345678",
        "red",
        "transparent",
        "currentColor",
        "RGB(1, 2, 3)",
        "rgb(1 2 3 / 50%)",
        "light-dark(red, blue)",
        "var(--c)",
        "var(--c, 2em)",
        "env(safe-area-inset-top)",
        "calc(1em + 2px)",
        "1em",
        "2px",
        "-3px",
        "50%",
        "1.5",
        "0",
        "1e39px",
        "99999px",
        "900%",
        "5000%",
        "200em",
        "3vw",
        "2lh",
        "bold",
        "center",
        "block",
        "none",
        "hidden",
        "vertical-rl",
        "inherit",
        "initial",
        "unset",
        "revert",
        "1px solid red",
        "1px solid rgb(1,2,3)",
        "2em dashed hsl(10 50% 50%)",
        "1px solid var(--c)",
        "rgb(calc(1px),0,0)",
        "1px 2px 3px 4px",
        "nonsense",
    ];

    fn sheet_text(rng: &mut Rng) -> String {
        let selectors = ["html", "div", "p", ".c", "div p", "p.c", "#i"];
        let mut css = String::from("@layer a, b; :root { --c: #abc }");
        for _ in 0..12 {
            let mut body = String::new();
            for _ in 0..4 {
                let important = rng.pick(&["", "", "", " !important"]);
                body.push_str(&format!(
                    "{}: {}{important};",
                    rng.pick(PROPERTIES),
                    rng.pick(VALUES)
                ));
            }
            let rule = format!("{} {{{body}}}", rng.pick(&selectors));
            match rng.pick(&["", "", "@media (min-width: 700px)", "@layer a", "@layer b"]) {
                "" => css.push_str(&rule),
                wrapper => css.push_str(&format!("{wrapper} {{{rule}}}")),
            }
        }
        css
    }

    /// 全部の宣言を、解く時に読むシートにする。
    fn read_later(sheet: &mut StyleSheet) {
        for rule in &mut sheet.rules {
            for decl in rule.decls.iter_mut() {
                decl.3 = Read::Later;
            }
        }
        for inner in [&mut sheet.ua, &mut sheet.user].into_iter().flatten() {
            read_later(std::sync::Arc::make_mut(inner));
        }
    }

    fn chain() -> Vec<ElemRef> {
        let mut div = ElemRef::bare("div");
        div.class = Some("c".into());
        let mut p = ElemRef::bare("p");
        p.class = Some("c".into());
        vec![ElemRef::bare("html"), ElemRef::bare("body"), div, p]
    }

    fn resolved(sheet: &StyleSheet, page: f32, size: f32) -> Vec<String> {
        let ctx = ResolveContext {
            root_font_size: size,
            rem_font_size: size,
            page_width: page,
            page_height: page * 1.4,
            font_size_cap: page,
            ..probe_ctx()
        };
        let chain = chain();
        (1..=chain.len())
            .map(|n| {
                let style: ComputedStyle = sheet.resolve_path(&chain[..n], &ctx);
                format!("{style:?}")
            })
            .collect()
    }

    /// 値を解析の時に読んでも、解く時に読むのと全部の欄が同じ。
    #[test]
    fn reading_at_parse_time_changes_no_style() {
        let mut rng = Rng(1);
        let mut read_early = 0;
        for _ in 0..1500 {
            let css = sheet_text(&mut rng);
            let sheet = StyleSheet::parse(&css);
            read_early += sheet
                .rules
                .iter()
                .flat_map(|rule| rule.decls.iter())
                .filter(|decl| decl.3 != Read::Later)
                .count();
            let mut later = sheet.clone();
            read_later(&mut later);
            for (page, size) in [(600.0, 16.0), (1200.0, 40.0), (2_000_000.0, 16.0)] {
                assert_eq!(
                    resolved(&sheet, page, size),
                    resolved(&later, page, size),
                    "{css}"
                );
            }
        }
        assert!(read_early > 1000, "{read_early}");
    }

    /// 解析の時に「読める」とした値は、上限以下のどの字の大きさや版面でも読める。
    #[test]
    fn what_was_read_does_not_depend_on_the_page() {
        for prop in PROPERTIES {
            for value in VALUES {
                if Read::of(prop, value) == Read::Later {
                    continue;
                }
                for (em, page) in [(0.0, 0.0), (1.0, 100.0), (MAX_BASE, MAX_BASE)] {
                    let ctx = ResolveContext {
                        root_font_size: em,
                        rem_font_size: em,
                        page_width: page,
                        page_height: page,
                        font_size_cap: page,
                        abs_scale: 4.0,
                        ..probe_ctx()
                    };
                    assert!(bases_are_small(em, &ctx));
                    assert!(
                        valid::is_valid(prop, value, em, &ctx),
                        "{prop}: {value} ({em}, {page})"
                    );
                }
            }
        }
    }
}
