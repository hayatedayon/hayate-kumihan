//! 何も指定しない `span` で字を包む。組版は変わらないはず。要素が増えるので、CFI の文字列だけは変わる
//! （往復は比べる）。
//!
//! | 掛ける所 | 根拠 |
//! |---|---|
//! | 仮名・漢字・約物の並びの中の一部 | 書式に効く違いの無い要素の境目で、字の整形は切れない（CSS Text 3 §7.3） |
//!
//! 合字・カーニングのある境目は、今は切れるので、下の組の検査で見る。
//! 要素の並びを見るセレクタ（`span`・`*`・`>`・`+`・`~`・`:`）か `text-combine` を持つ本と、
//! `ruby`・`svg`・`math`・`pre` などの中と、行内の要素の中には掛けない。

use super::xml::{tokens, Kind, Token};
use super::*;

/// 直下の字を包む要素。行内の要素の中は、下の組の検査で見る。
const BLOCKS: &[&str] = &[
    "p",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "div",
    "blockquote",
    "li",
    "td",
    "th",
];

const KEPT: &[&str] = &[
    "pre", "textarea", "ruby", "rp", "rt", "script", "style", "math", "svg",
];

fn kana_or_kanji(c: char) -> bool {
    matches!(c, '\u{3041}'..='\u{3096}' | '\u{30a1}'..='\u{30fa}' | '\u{30fc}' | '\u{4e00}'..='\u{9fff}')
}

/// 約物の詰めの掛かりうる字。
fn yakumono(c: char) -> bool {
    "、。，．）〕］｝〉》」』】〙〗｠・：；（〔［｛〈《「『【〘〖｟".contains(c)
}

/// 前後とも仮名か漢字か約物の所。
fn cuts(text: &str) -> Vec<usize> {
    let mut out = Vec::new();
    let mut before = None;
    for (at, c) in text.char_indices() {
        let fits = |c| kana_or_kanji(c) || yakumono(c);
        if before.is_some_and(fits) && fits(c) {
            out.push(at);
        }
        before = Some(c);
    }
    out
}

/// 本の CSS のセレクタが、`span` を足すと当たり方を変えうるか。
fn selectors_see_the_tree(source: &Source) -> bool {
    source.files.iter().any(|(name, data)| {
        let text = String::from_utf8_lossy(data);
        if text.contains("text-combine") {
            return true;
        }
        let css = if name.ends_with(".css") {
            text.into_owned()
        } else {
            text.split("<style")
                .skip(1)
                .filter_map(|s| s.split_once('>')?.1.split_once("</style>"))
                .map(|(inside, _)| inside.to_string())
                .collect()
        };
        css.split('}')
            .filter_map(|rule| rule.split_once('{'))
            .any(|(selector, _)| {
                selector.contains("span") || selector.contains(['*', '>', '+', '~', ':'])
            })
    })
}

fn kept(all: &[Token], token: &Token) -> bool {
    let path = super::xml::path(all, token);
    !path.contains(&"body")
        || path.iter().any(|n| KEPT.contains(n))
        || !path.last().is_some_and(|n| BLOCKS.contains(n))
}

struct Wrap;

impl Transform for Wrap {
    fn name(&self) -> &'static str {
        "span"
    }
    fn compare(&self) -> Compare {
        Compare::NoCfi
    }
    fn edits(&self, source: &Source, rng: &mut Rng) -> Vec<Edit> {
        let mut out = Vec::new();
        if selectors_see_the_tree(source) {
            return out;
        }
        for (file, text) in chapters_of(source) {
            let all = tokens(text);
            for token in all
                .iter()
                .filter(|t| t.kind == Kind::Text && !kept(&all, t))
            {
                let here = &text[token.range.clone()];
                let cuts = cuts(here);
                if cuts.len() < 2 || rng.below(2) != 0 {
                    continue;
                }
                let from = rng.below(cuts.len() - 1);
                let to = from + 1 + rng.below(cuts.len() - from - 1);
                let range = token.range.start + cuts[from]..token.range.start + cuts[to];
                out.push(Edit {
                    file,
                    new: format!("<span>{}</span>", &text[range.clone()]),
                    range,
                });
            }
        }
        out
    }
}

#[test]
fn an_empty_span_changes_nothing() {
    check(&Wrap, &[]);
}

/// 要素の境目で整形と詰めが切れる。
fn cuts_the_shaping(d: &Difference) -> bool {
    d.kind == super::observe::Kind::Pages
}

#[test]
fn a_span_inside_a_shaping_pair_changes_nothing() {
    let known = [Known {
        transform: "span-at-shaping-pair",
        books: &["one"],
        matches: cuts_the_shaping,
        reason: "行内の要素ごとに整形をしている",
    }];
    for (plain, wrapped) in [("AV", "A<span>V</span>"), ("ffi", "f<span>f</span>i")] {
        let pair = [(
            super::tests::book(&format!("<p>{plain}</p>")),
            super::tests::book(&format!("<p>{wrapped}</p>")),
        )];
        assert_eq!(
            check_pairs("span-at-shaping-pair", &pair, Compare::NoCfi, &known),
            Ok(()),
            "{wrapped}"
        );
    }
}

/// 約物の詰めは、要素の境をまたいでも同じに掛かる。
#[test]
fn a_span_between_punctuation_changes_nothing() {
    let long = "あい。「うえ」。（お）・「か」、『き』くけこ。".repeat(20);
    let long_wrapped: String = long.chars().map(|c| format!("<span>{c}</span>")).collect();
    for (plain, wrapped) in [
        ("あい。「う", "あい。<span>「</span>う"),
        ("あ、（い」。う", "あ、<span>（</span>い」<span>。</span>う"),
        (
            "あ（「い」）・「う」",
            "あ（<span>「い」</span>）<span>・</span>「う」",
        ),
        (long.as_str(), long_wrapped.as_str()),
    ] {
        let pair = [(
            super::tests::book(&format!("<p>{plain}</p>")),
            super::tests::book(&format!("<p>{wrapped}</p>")),
        )];
        assert_eq!(
            check_pairs("span-between-punctuation", &pair, Compare::NoCfi, &[]),
            Ok(()),
            "{wrapped}"
        );
    }
}

/// 中の要素の字に、外側の行内の要素の飾りが無い。
fn loses_the_decoration(d: &Difference) -> bool {
    d.kind == super::observe::Kind::Pages
}

/// 飾りのある行内の要素の字を、何も指定しない `span` で包んだ組。
fn decorated_pair(decoration: &str) -> [(Source, Source); 1] {
    let css = format!("p{{margin:0}}.i{{{decoration}}}");
    let lay = |body: &str| {
        let book = epub("x", &css, &[body.to_string()], &[], false);
        Source {
            name: "one".into(),
            files: unzip(&book.epub),
            page: Some(BOX_PAGE),
            kind: LayoutKind::Pages,
            mode: Some(WritingMode::Horizontal),
            html: false,
        }
    };
    [(
        lay("<p><span class=\"i\">前の字</span></p>"),
        lay("<p><span class=\"i\">前<span>の</span>字</span></p>"),
    )]
}

#[test]
fn a_span_inside_a_background_inline_changes_nothing() {
    let known = [Known {
        transform: "span-inside-a-background-inline",
        books: &["one"],
        matches: loses_the_decoration,
        reason: "中の要素の字の後ろに、外側の行内の要素の背景を描かない",
    }];
    let pair = decorated_pair("background:#eef");
    assert_eq!(
        check_pairs(
            "span-inside-a-background-inline",
            &pair,
            Compare::NoCfi,
            &known
        ),
        Ok(())
    );
}

/// 枠の線は、今は包んでも変わらない。
#[test]
fn a_span_inside_a_bordered_inline_changes_nothing() {
    let pair = decorated_pair("border:1px solid #333");
    assert_eq!(
        check_pairs("span-inside-a-bordered-inline", &pair, Compare::NoCfi, &[]),
        Ok(())
    );
}
