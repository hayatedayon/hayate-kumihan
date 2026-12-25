//! 字面の書き換え。読んだ結果（要素・属性・字）が同じになる書き方どうしを比べる。
//! どれも位置まで完全に同じはず。
//!
//! | 変換 | 掛ける所 | 根拠 |
//! |---|---|---|
//! | 字を数値参照・定義済みの実体参照に替える | 本文の字と属性の値の字（空白は除く） | XML 1.0 §4.1・§4.6。空白の字は §2.11・§3.3.3 で扱いが変わるので替えない |
//! | 注釈と処理命令をはさむ | `body` の中の字句の間と、字の間 | XML 1.0 §2.5・§2.6（字のデータでない）。EPUB CFI 1.1 §3.1.1（注釈は数えない） |
//! | 属性の順と引用符の種類を替える | `body` の中の要素 | XML 1.0 §3.1（順に意味は無い）・§2.3 の AttValue |
//! | 要素と属性の名前を大文字にする | HTML として読む本だけ | XML は大小を区別する（§1.2）ので、EPUB の章には掛けない。HTML は区別しない |

use super::xml::{tokens, Kind, Token};
use super::*;

/// `body` の中の字句の番号。
fn in_body(all: &[Token]) -> impl Iterator<Item = &Token> {
    all.iter()
        .filter(|t| super::xml::path(all, t).contains(&"body"))
}

/// 字の範囲を、参照（`&…;`）を 1 つの塊にして区切る。塊でない字は (始まり, 字)。
fn plain_chars(text: &str) -> Vec<(usize, char)> {
    let mut out = Vec::new();
    let mut skip = 0;
    for (at, c) in text.char_indices() {
        if at < skip {
            continue;
        }
        if c == '&' {
            if let Some(end) = text[at..].find(';') {
                skip = at + end + 1;
                continue;
            }
        }
        out.push((at, c));
    }
    out
}

fn reference(c: char, rng: &mut Rng) -> String {
    let named = match c {
        '>' => Some("&gt;"),
        '"' => Some("&quot;"),
        '\'' => Some("&apos;"),
        _ => None,
    };
    match (rng.below(3), named) {
        (0, Some(named)) => named.to_string(),
        (1, _) => format!("&#{};", c as u32),
        _ => format!("&#x{:x};", c as u32),
    }
}

struct References;

impl Transform for References {
    fn name(&self) -> &'static str {
        "references"
    }
    fn compare(&self) -> Compare {
        Compare::Exact
    }
    fn edits(&self, source: &Source, rng: &mut Rng) -> Vec<Edit> {
        let mut out = Vec::new();
        for (file, text) in chapters_of(source) {
            let all = tokens(text);
            for token in in_body(&all) {
                let spans: Vec<Range<usize>> = match &token.kind {
                    Kind::Text => vec![token.range.clone()],
                    Kind::Start { attrs, .. } => attrs.iter().map(|a| a.value.clone()).collect(),
                    _ => Vec::new(),
                };
                for span in spans {
                    for (at, c) in plain_chars(&text[span.clone()]) {
                        if c.is_whitespace() || c == '<' || rng.below(4) != 0 {
                            continue;
                        }
                        let start = span.start + at;
                        out.push(Edit {
                            file,
                            range: start..start + c.len_utf8(),
                            new: reference(c, rng),
                        });
                    }
                }
            }
        }
        out
    }
}

/// `body` の中の字句の間と字の間に、`inserts` のどれかをはさむ。`skipped` の要素の中には、はさまない。
fn between(source: &Source, rng: &mut Rng, inserts: &[&str], skipped: &[&str]) -> Vec<Edit> {
    let mut out = Vec::new();
    for (file, text) in chapters_of(source) {
        let all = tokens(text);
        for token in in_body(&all) {
            let path = super::xml::path(&all, token);
            if path.iter().any(|name| skipped.contains(name)) {
                continue;
            }
            let mut places = vec![token.range.start];
            if token.kind == Kind::Text {
                let here = &text[token.range.clone()];
                places.extend(
                    plain_chars(here)
                        .into_iter()
                        .skip(1)
                        // CR LF の間は割らない。
                        .filter(|(_, c)| *c != '\n')
                        .map(|(at, _)| token.range.start + at),
                );
            }
            for at in places {
                if rng.below(8) == 0 {
                    out.push(Edit {
                        file,
                        range: at..at,
                        new: rng.pick(inserts).to_string(),
                    });
                }
            }
        }
    }
    out
}

struct Comments;

impl Transform for Comments {
    fn name(&self) -> &'static str {
        "comments"
    }
    fn compare(&self) -> Compare {
        Compare::Exact
    }
    fn edits(&self, source: &Source, rng: &mut Rng) -> Vec<Edit> {
        between(
            source,
            rng,
            &["<!--c-->", "<!-- <p>の字</p> -->", "<!---->"],
            &[],
        )
    }
}

struct Instructions;

impl Transform for Instructions {
    fn name(&self) -> &'static str {
        "processing-instructions"
    }
    fn compare(&self) -> Compare {
        Compare::Exact
    }
    fn edits(&self, source: &Source, rng: &mut Rng) -> Vec<Edit> {
        // 式の中は、下の組の検査で見る。
        between(source, rng, &["<?pi?>", "<?pi data?>"], &["math"])
    }
}

struct Attributes;

impl Transform for Attributes {
    fn name(&self) -> &'static str {
        "attribute-order-and-quotes"
    }
    fn compare(&self) -> Compare {
        Compare::Exact
    }
    fn edits(&self, source: &Source, rng: &mut Rng) -> Vec<Edit> {
        let mut out = Vec::new();
        for (file, text) in chapters_of(source) {
            let all = tokens(text);
            for token in in_body(&all) {
                let Kind::Start { attrs, .. } = &token.kind else {
                    continue;
                };
                let (Some(first), Some(last)) = (attrs.first(), attrs.last()) else {
                    continue;
                };
                let mut written: Vec<String> = attrs
                    .iter()
                    .map(|a| {
                        let value = &text[a.value.clone()];
                        let now = &text[a.value.start - 1..a.value.start];
                        let other = if now == "\"" { "'" } else { "\"" };
                        let quote = if rng.below(2) == 0 && !value.contains(other) {
                            other
                        } else {
                            now
                        };
                        format!("{}={quote}{value}{quote}", a.name)
                    })
                    .collect();
                for i in (1..written.len()).rev() {
                    written.swap(i, rng.below(i + 1));
                }
                let new = written.join(" ");
                let range = first.span.start..last.span.end;
                if new != text[range.clone()] {
                    out.push(Edit { file, range, new });
                }
            }
        }
        out
    }
}

struct NameCase;

impl Transform for NameCase {
    fn name(&self) -> &'static str {
        "name-case"
    }
    fn compare(&self) -> Compare {
        Compare::Exact
    }
    fn edits(&self, source: &Source, rng: &mut Rng) -> Vec<Edit> {
        let mut out = Vec::new();
        if !source.html {
            return out;
        }
        for (file, text) in chapters_of(source) {
            for token in &tokens(text) {
                let mut names = Vec::new();
                match &token.kind {
                    Kind::Start { name, attrs, .. } => {
                        names.push(token.range.start + 1..token.range.start + 1 + name.len());
                        names.extend(
                            attrs
                                .iter()
                                .map(|a| a.span.start..a.span.start + a.name.len()),
                        );
                    }
                    Kind::End { name } => {
                        names.push(token.range.start + 2..token.range.start + 2 + name.len());
                    }
                    _ => {}
                }
                for range in names {
                    if rng.below(2) == 0 {
                        out.push(Edit {
                            file,
                            new: text[range.clone()].to_ascii_uppercase(),
                            range,
                        });
                    }
                }
            }
        }
        out
    }
}

#[test]
fn character_and_entity_references_read_as_the_characters() {
    check(&References, &[]);
}

#[test]
fn comments_change_nothing() {
    check(&Comments, &[]);
}

/// 処理命令は閉じない開始タグとして読まれ、後ろの字の並びが分かれて表示リストが変わる。
/// 行はこの変換の表示リストの違いを全部通すので、直したら行を消して、ほかの違いが無いかを見る。
const INSTRUCTIONS: &[Known] = &[Known {
    transform: "processing-instructions",
    books: &[
        "v-kinsoku-tcy",
        "v-monospace",
        "h-wm-1",
        "h-table-wrap-1",
        "v-table-wrap-1",
    ],
    matches: |d| d.kind == super::observe::Kind::Pages,
    reason: "処理命令を開始タグとして読み、字の並びが分かれる",
}];

#[test]
fn processing_instructions_change_nothing() {
    check(&Instructions, INSTRUCTIONS);
}

/// `>` を含む処理命令は、最初の `>` で切れて、残りが本文になる。
fn leaks_into_the_text(d: &Difference) -> bool {
    d.kind == super::observe::Kind::Text && d.detail.contains("b?>")
}

/// 漏れた字があるので、本文より後の比べも違う。
fn follows_the_leak(d: &Difference) -> bool {
    use super::observe::Kind;
    matches!(
        d.kind,
        Kind::Pages | Kind::Search | Kind::Speech | Kind::Cfi
    )
}

#[test]
fn an_instruction_with_a_greater_than_sign_is_not_text() {
    let pair = [(
        super::tests::book("<p>本文の字。</p>"),
        super::tests::book("<p>本文の<?pi a>b?>字。</p>"),
    )];
    let row = |matches: fn(&Difference) -> bool| Known {
        transform: "instruction-with-a-greater-than-sign",
        books: &["one"],
        matches,
        reason: "処理命令が最初の `>` で切れる",
    };
    let known = [row(leaks_into_the_text), row(follows_the_leak)];
    assert_eq!(
        check_pairs(
            "instruction-with-a-greater-than-sign",
            &pair,
            Compare::Exact,
            &known
        ),
        Ok(())
    );
}

#[test]
fn an_instruction_inside_a_formula_changes_nothing() {
    let formula = |inside: &str| {
        super::tests::book(&format!(
            "<p>式<math xmlns=\"http://www.w3.org/1998/Math/MathML\"><mfrac>{inside}<mn>1</mn><mn>2</mn></mfrac></math>の後。</p>"
        ))
    };
    let known = [Known {
        transform: "instruction-inside-a-formula",
        books: &["one"],
        matches: |_| true,
        reason: "処理命令を開始タグとして読み、式の組み立てが変わる",
    }];
    assert_eq!(
        check_pairs(
            "instruction-inside-a-formula",
            &[(formula(""), formula("<?pi?>"))],
            Compare::Exact,
            &known
        ),
        Ok(())
    );
}

#[test]
fn attribute_order_and_quotes_change_nothing() {
    check(&Attributes, &[]);
}

#[test]
fn html_names_are_read_in_either_case() {
    check(&NameCase, &[]);
}
