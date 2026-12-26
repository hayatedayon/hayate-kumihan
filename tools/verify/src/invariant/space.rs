//! 空白の書き換え。折りたたんで同じになる書き方どうしを比べる。
//! ソースの字の位置は変わるので、位置を除いて比べる（[`Compare::NoPositions`]）。
//!
//! | 掛ける所 | 替える物 | 根拠 |
//! |---|---|---|
//! | 改行の無い空白の並び | タブ、2 つ以上の空白。前後が ASCII の字なら、改行と字下げも | CSS Text 3 §4.1.1・§4.1.2。CJK の字の間の改行は消えるので（§4.1.3、UA が決める）、空白を改行にしない |
//! | 改行のある空白の並び | 別の改行と字下げ、CRLF | XML 1.0 §2.11、CSS Text 3 §4.1.1 |
//! | ブロックの要素のタグの前と後 | 改行と字下げ、CRLF | ブロックの境目と行の頭・末の空白は消える（CSS Text 3 §4.1.2、CSS 2.1 §9.2.2.1） |
//!
//! `pre`・`textarea`・`ruby`・`script`・`style`・`math`・`svg` の中と、
//! `white-space` を指定した本には掛けない。

use super::xml::{tokens, Kind, Token};
use super::*;

/// 中の空白が折りたたまれない（か、別の決まりがある）要素。
const KEPT: &[&str] = &[
    "pre", "textarea", "ruby", "rp", "rt", "script", "style", "math", "svg",
];

/// 前と後に空白を足すブロックの要素。表の中の境目は、下の組の検査で見る。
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
    "ul",
    "ol",
    "li",
];

/// 本文の字は改行とタブを数えないので、区切りの空白が残るように、どの形にも半角の空白を入れる。
/// 空白の無い形は、下の組の検査で見る。
const BREAKS: &[&str] = &["\n    ", "\r\n  ", " \n ", "\n\t "];
const SPACES: &[&str] = &["  ", " \t ", "   "];

/// `text` の中の、空白が続く所。
fn runs(text: &str) -> Vec<Range<usize>> {
    let mut out: Vec<Range<usize>> = Vec::new();
    for (at, c) in text.char_indices() {
        if !matches!(c, ' ' | '\t' | '\r' | '\n') {
            continue;
        }
        match out.last_mut() {
            Some(run) if run.end == at => run.end = at + 1,
            _ => out.push(at..at + 1),
        }
    }
    out
}

/// 空白の前後が ASCII の字と分かるか。参照（`&…;`）と字句の端は、分からないので偽。
fn between_ascii(text: &str, run: &Range<usize>) -> bool {
    let plain = |c: Option<char>| c.is_some_and(|c| c.is_ascii_graphic() && c != ';' && c != '&');
    plain(text[..run.start].chars().next_back()) && plain(text[run.end..].chars().next())
}

fn kept(all: &[Token], token: &Token) -> bool {
    let path = super::xml::path(all, token);
    !path.contains(&"body") || path.iter().any(|n| KEPT.contains(n))
}

struct Whitespace;

impl Transform for Whitespace {
    fn name(&self) -> &'static str {
        "whitespace"
    }
    fn compare(&self) -> Compare {
        Compare::NoPositions
    }
    fn edits(&self, source: &Source, rng: &mut Rng) -> Vec<Edit> {
        let mut out = Vec::new();
        if source
            .files
            .iter()
            .any(|(_, data)| String::from_utf8_lossy(data).contains("white-space"))
        {
            return out;
        }
        for (file, text) in chapters_of(source) {
            let all = tokens(text);
            for token in all.iter().filter(|t| !kept(&all, t)) {
                match &token.kind {
                    Kind::Text => {
                        let here = &text[token.range.clone()];
                        for run in runs(here) {
                            if rng.below(2) != 0 {
                                continue;
                            }
                            // 改行のある並びは改行のまま替える。無い並びは、前後が ASCII の字の時だけ改行にする。
                            let new = if here[run.clone()].contains(['\r', '\n'])
                                || (between_ascii(here, &run) && rng.below(2) == 0)
                            {
                                rng.pick(BREAKS)
                            } else {
                                rng.pick(SPACES)
                            };
                            if &here[run.clone()] != new {
                                out.push(Edit {
                                    file,
                                    range: token.range.start + run.start
                                        ..token.range.start + run.end,
                                    new: new.to_string(),
                                });
                            }
                        }
                    }
                    Kind::Start { name, .. } | Kind::End { name }
                        if BLOCKS.contains(&name.as_str())
                            && !super::xml::path(&all, token).contains(&"table") =>
                    {
                        for at in [token.range.start, token.range.end] {
                            if rng.below(8) == 0 {
                                out.push(Edit {
                                    file,
                                    range: at..at,
                                    new: rng.pick(BREAKS).to_string(),
                                });
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        // 隣り合う 2 つのタグの間は、後ろの前と前の後が同じ所になる。
        out.dedup_by(|a, b| a.file == b.file && a.range == b.range);
        out
    }
}

#[test]
fn collapsible_whitespace_reads_as_one_space() {
    check(&Whitespace, &[]);
}

/// 表の升目の間の空白が次の升目に混ざり、升目の末の空白が列の幅に数えられる。
fn moves_the_columns(d: &Difference) -> bool {
    d.kind == super::observe::Kind::Pages
}

#[test]
fn whitespace_around_table_cells_changes_nothing() {
    let pair = |to: &str| {
        let table = |cells: &str| super::tests::book(&format!("<table><tr>{cells}</tr></table>"));
        (table("<td>abc名前</td><td>word</td>"), table(to))
    };
    let known = [Known {
        transform: "whitespace-in-table",
        books: &["one"],
        matches: moves_the_columns,
        reason: "升目の前後の空白が列の幅に入る",
    }];
    for to in [
        "<td>abc名前</td>\n    <td>word</td>",
        "<td>abc名前 </td><td>word</td>",
    ] {
        assert_eq!(
            check_pairs(
                "whitespace-in-table",
                &[pair(to)],
                Compare::NoPositions,
                &known
            ),
            Ok(()),
            "{to:?}"
        );
    }
}
