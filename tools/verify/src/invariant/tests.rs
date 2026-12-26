//! 検査そのものの検査。

use super::observe::Miss;
use super::*;

/// 意味を変える書き換え（本文のかなを別の字にする）。落ちなければ検査は効いていない。
struct ChangesAChar(Compare);

impl Transform for ChangesAChar {
    fn name(&self) -> &'static str {
        "changes-a-char"
    }
    fn compare(&self) -> Compare {
        self.0
    }
    fn edits(&self, source: &Source, _: &mut Rng) -> Vec<Edit> {
        let mut out = Vec::new();
        for (file, text) in chapters_of(source) {
            let all = xml::tokens(text);
            for token in body_text(&all, &["rt"]) {
                for (at, c) in text[token.range.clone()].char_indices() {
                    if c == 'の' {
                        let start = token.range.start + at;
                        out.push(Edit {
                            file,
                            range: start..start + c.len_utf8(),
                            new: "は".to_string(),
                        });
                    }
                }
            }
        }
        out
    }
}

/// 意味を変えない書き換え（本文の頭に注釈を足す）。
struct AddsAComment;

impl Transform for AddsAComment {
    fn name(&self) -> &'static str {
        "adds-a-comment"
    }
    fn compare(&self) -> Compare {
        Compare::Exact
    }
    fn edits(&self, source: &Source, _: &mut Rng) -> Vec<Edit> {
        chapters_of(source)
            .filter_map(|(file, text)| {
                let at = text.find("<body>")? + "<body>".len();
                Some(Edit {
                    file,
                    range: at..at,
                    new: "<!-- c -->".to_string(),
                })
            })
            .collect()
    }
}

struct Nothing;

impl Transform for Nothing {
    fn name(&self) -> &'static str {
        "nothing"
    }
    fn compare(&self) -> Compare {
        Compare::Exact
    }
    fn edits(&self, _: &Source, _: &mut Rng) -> Vec<Edit> {
        Vec::new()
    }
}

pub(super) fn book(body: &str) -> Source {
    Source {
        name: "one".to_string(),
        files: unzip(&epub("t", RANDOM_CSS, &[body.to_string()], &[], false).epub),
        page: Some(BOX_PAGE),
        kind: LayoutKind::Pages,
        mode: Some(WritingMode::Horizontal),
        html: false,
    }
}

fn run_one(t: &dyn Transform, body: &str, known: &[Known]) -> Result<(), String> {
    let source = book(body);
    let before = Arc::new(observe(&source, &[]));
    run(t, &mut std::iter::once((&source, before)), known, 1, 1)
}

const TWO: &str = "<p>ここの段落。</p><p>別の段落の文。</p>";

#[test]
fn a_change_of_meaning_is_found_by_every_comparison() {
    for compare in [Compare::Exact, Compare::NoPositions, Compare::CharsOnly] {
        let report = run_one(&ChangesAChar(compare), TWO, &[]).expect_err("落ちる");
        assert!(report.contains("掛けた所 1 個"), "{compare:?} {report}");
    }
}

#[test]
fn a_failing_book_is_made_small() {
    let source = book(TWO);
    let edits = ChangesAChar(Compare::Exact).edits(&source, &mut Rng(1));
    let before = Arc::new(observe(&source, &[]));
    let fails = |s: &Source, e: &[Edit]| {
        let before = Arc::new(observe(s, &[]));
        before.is_ok() && !differences(s, &before, e, Compare::Exact).is_empty()
    };
    let one = narrow(&edits, &|e| {
        !differences(&source, &before, e, Compare::Exact).is_empty()
    });
    assert_eq!(one.len(), 1);
    let (small, _) = shrink(&source, &one, &fails);
    let (_, text) = chapters_of(&small).next().expect("章");
    assert_eq!(text.matches("<p>").count(), 1, "{text}");
}

#[test]
fn two_empty_books_are_not_the_same() {
    let empty = observe(&book("<p></p>"), &[]).expect("組める");
    for compare in [Compare::Exact, Compare::NoPositions, Compare::CharsOnly] {
        let found = difference(&empty, &empty, compare);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].kind, Kind::Empty);
    }
}

#[test]
fn a_transform_that_touches_nothing_is_reported() {
    let report = run_one(&Nothing, TWO, &[]).expect_err("落ちる");
    assert!(report.contains("掛からなかった"), "{report}");
}

fn any_difference(_: &Difference) -> bool {
    true
}

fn is_a_speech_difference(d: &Difference) -> bool {
    d.kind == Kind::Speech
}

#[test]
fn a_known_difference_hides_only_what_matches_it() {
    let known = [Known {
        transform: "changes-a-char",
        books: &["one"],
        matches: any_difference,
        reason: "意味を変えている",
    }];
    assert_eq!(run_one(&ChangesAChar(Compare::Exact), TWO, &known), Ok(()));
    // 同じ本でも、違いの形が合わなければ落ちる。
    let known = [Known {
        transform: "changes-a-char",
        books: &["one"],
        matches: is_a_speech_difference,
        reason: "読み上げだけ",
    }];
    let report = run_one(&ChangesAChar(Compare::Exact), TWO, &known).expect_err("落ちる");
    assert!(report.contains("表示リストが違う"), "{report}");
    let known = [Known {
        transform: "adds-a-comment",
        books: &["one"],
        matches: any_difference,
        reason: "起きない",
    }];
    let report = run_one(&AddsAComment, TWO, &known).expect_err("落ちる");
    assert!(report.contains("表から消す"), "{report}");
}

#[test]
fn a_miss_that_disappears_or_moves_is_a_difference() {
    let mut a = observe(&book(TWO), &[]).expect("組める");
    a.roundtrip = vec![miss(1), miss(2)];
    let mut b = a.clone();
    b.roundtrip = vec![miss(1)];
    for compare in [Compare::Exact, Compare::NoPositions] {
        let found = difference(&a, &b, compare);
        assert!(
            found
                .iter()
                .any(|d| d.miss.is_none() && d.kind == Kind::Roundtrip),
            "{compare:?} {found:?}"
        );
    }
}

#[test]
fn pairs_are_held_against_the_table() {
    let pair = [(book(TWO), book("<p>別の本。</p>"))];
    assert!(check_pairs("pairs", &pair, Compare::Exact, &[]).is_err());
    let known = [Known {
        transform: "pairs",
        books: &["one"],
        matches: any_difference,
        reason: "別の本",
    }];
    assert_eq!(check_pairs("pairs", &pair, Compare::Exact, &known), Ok(()));
    let same = [(book(TWO), book(TWO))];
    let report = check_pairs("pairs", &same, Compare::Exact, &known).expect_err("落ちる");
    assert!(report.contains("表から消す"), "{report}");
}

/// 比べ方ごとに、違いを見つける欄と見ない欄。
#[test]
fn every_field_is_compared_as_the_comparison_says() {
    type Change = fn(&mut Observation);
    let base = observe(&book(TWO), &[]).expect("組める");
    let (exact, loose, chars) = (Compare::Exact, Compare::NoPositions, Compare::CharsOnly);
    let table: [(&str, Change, &[Compare]); 14] = [
        ("位置を含む表示リスト", |o| o.exact[0].push(0), &[exact]),
        ("位置を除く表示リスト", |o| o.bare[0].push(0), &[loose]),
        ("置いた字", |o| o.chars.push('字'), &[chars]),
        (
            "本文の字",
            |o| o.plain[0].push('字'),
            &[exact, loose, chars],
        ),
        (
            "本文の空白の数",
            |o| o.plain[0] = o.plain[0].replacen('\n', "\n\n", 1),
            &[exact],
        ),
        ("検索の全部", |o| o.search[0].push('x'), &[exact]),
        ("検索の位置の外", |o| o.search_loose[0].push('x'), &[loose]),
        ("読み上げの全部", |o| o.speech[0].push('x'), &[exact]),
        (
            "読み上げの位置の外",
            |o| o.speech_loose[0].push('x'),
            &[loose],
        ),
        ("CFI の文字列", |o| o.cfi[0].push('x'), &[exact]),
        (
            "字形と本文の対応",
            |o| o.misplaced.push("x".into()),
            &[exact, loose, chars],
        ),
        (
            "往復の失敗が増える",
            |o| o.roundtrip.push(miss(1)),
            &[exact, loose, chars],
        ),
        (
            "往復の失敗の場所",
            |o| o.roundtrip = vec![miss(2)],
            &[exact],
        ),
        ("何も変えない", |_| {}, &[]),
    ];
    for (what, change, found_by) in table {
        let mut a = base.clone();
        if what == "往復の失敗の場所" {
            a.roundtrip = vec![miss(1)];
        }
        let mut b = a.clone();
        change(&mut b);
        for compare in [exact, loose, chars] {
            let found = !difference(&a, &b, compare).is_empty();
            assert_eq!(found, found_by.contains(&compare), "{what} {compare:?}");
        }
    }
}

fn miss(offset: usize) -> Miss {
    Miss {
        chapter: 0,
        offset,
        got: Some(0),
        text: Arc::new(vec!['字'; 4]),
    }
}

/// 式のある合成の本。
const FORMULA_BOOKS: &[&str] = &["h-math-1", "v-math-1"];

/// 式は 1 つのまとまりなので、中を指す CFI は式の後ろへ寄る。式の字形の位置も、分数などの並びでは
/// 本文の字とずれる。[`Known`] の行は乱数の章にも掛かるので、[`FORMULA_BOOKS`] だけをこの表に照らす。
const FORMULAS: &[Known] = &[
    Known {
        transform: "cfi-roundtrip",
        books: FORMULA_BOOKS,
        matches: |d| d.kind == Kind::Roundtrip,
        reason: "式の中の位置は、式の後ろへ寄る",
    },
    Known {
        transform: "misplaced",
        books: FORMULA_BOOKS,
        matches: |d| d.kind == Kind::Misplaced,
        reason: "式の字形の位置が、並びの違う本文の字を指す",
    },
];

#[test]
fn every_book_lays_out_roundtrips_its_cfis_and_places_its_own_text() {
    if !runs_on_this_os() {
        return;
    }
    let mut report = String::new();
    let mut ledger = Ledger::new(FORMULAS);
    let mut unknown = |what: &str, book: &str, found: Vec<Difference>| {
        if FORMULA_BOOKS.contains(&book) {
            ledger.unknown(what, book, found)
        } else {
            found
        }
    };
    for i in 0..BASE.len() {
        let (source, seen) = base(i);
        let seen = seen
            .as_ref()
            .as_ref()
            .unwrap_or_else(|e| panic!("{}: {e}", source.name));
        // 前と後が同じ本なので、往復の失敗と字の対応の失敗だけを取り出す。
        let found: Vec<Difference> = seen.roundtrip.iter().map(Difference::miss).collect();
        let found = unknown("cfi-roundtrip", &source.name, found);
        if let Some(first) = found.first() {
            let _ = writeln!(
                report,
                "{}: {}（{} 件）",
                source.name,
                first.detail,
                found.len()
            );
        }
        let found = seen
            .misplaced
            .iter()
            .map(|m| Difference::new(Kind::Misplaced, m.clone()))
            .collect();
        let found = unknown("misplaced", &source.name, found);
        if let Some(first) = found.first() {
            let _ = writeln!(
                report,
                "{}: {}（{} 件）",
                source.name,
                first.detail,
                found.len()
            );
        }
    }
    report.push_str(&ledger.stale("cfi-roundtrip"));
    report.push_str(&ledger.stale("misplaced"));
    assert!(report.is_empty(), "\n{report}");
}

/// 根の要素の後ろに改行を足す（XML 1.0 §2.1 の Misc）。全部の本に掛けて、入り口が動くことを見る。
struct AddsAFinalNewline;

impl Transform for AddsAFinalNewline {
    fn name(&self) -> &'static str {
        "final-newline"
    }
    fn compare(&self) -> Compare {
        Compare::Exact
    }
    fn edits(&self, source: &Source, _: &mut Rng) -> Vec<Edit> {
        chapters_of(source)
            .map(|(file, text)| Edit {
                file,
                range: text.len()..text.len(),
                new: "\n".to_string(),
            })
            .collect()
    }
}

#[test]
fn a_newline_after_the_document_changes_nothing() {
    check(&AddsAFinalNewline, &[]);
}

#[test]
fn two_ways_of_writing_one_book_can_be_compared_directly() {
    let a = book(TWO);
    assert!(compare_books(&a, &a.clone(), Compare::Exact).is_empty());
    let found = compare_books(&a, &book("<p>別の本。</p>"), Compare::Exact);
    assert!(found.iter().any(|d| d.kind == Kind::Pages), "{found:?}");
}
