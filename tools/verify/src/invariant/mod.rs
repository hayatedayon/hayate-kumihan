//! 「書き方を変えても結果が同じはず」の検査。
//!
//! 合成の本（基準の全部）と乱数の章に、意味を変えない書き換えを掛け、組んだ結果が完全に同じことを
//! 見る。CI では固定の種で、全部の本に 1 回ずつ掛ける。環境変数で件数を増やせる。
//! 本に掛ける検査は Linux だけで動かす（結果は OS に依らない）。検査そのものの検査はどの OS でも動く。
//!
//! | 環境変数 | 既定 | 中身 |
//! |---|---|---|
//! | `VERIFY_INVARIANT_SEED` | 1 | 乱数の種 |
//! | `VERIFY_INVARIANT_ROUNDS` | 1 | 1 冊に違う書き換えを掛ける回数 |
//! | `VERIFY_INVARIANT_CHAPTERS` | 30 | 乱数の章の数 |
//! | `VERIFY_INVARIANT_OUT` | 一時フォルダの `kumihan-invariant` | 落ちた例の書き出し先 |
//!
//! 落ちたら、掛ける所を減らして落ちる所を探し、要らない要素を削って、書き出し先に前後の本を置く。
//!
//! 足し方: 変換は [`Transform`]（どこをどう変えるかの一覧を返す）を作り、`check(&T, KNOWN)` を呼ぶ
//! テストを置く。2 通りに書いた本を直に比べるときは [`compare_books`] を使う。
//! 分かっている違いは [`Known`] の表に理由と一緒に置く。表に当たる違いだけが通り、表の本で
//! その違いが起きなくなったら検査は落ちる（直したら行を消す）。

mod css;
pub(crate) mod observe;
mod space;
mod span;
mod text;
pub(crate) mod xml;

#[path = "../../../../crates/kumihan/src/test_chapters.rs"]
pub(crate) mod chapters;

use std::fmt::Write as _;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex};

use hayate_kumihan::WritingMode;

use crate::synth::{cases, epub, PageSize, BOX_PAGE};
use crate::{fnv1a_64, LayoutKind};
use chapters::{Rng, Spec};
use observe::{difference, observe, Compare, Difference, Kind, Observation};

/// 比べる本 1 冊。
#[derive(Clone)]
pub(crate) struct Source {
    pub name: String,
    pub files: Vec<(String, Vec<u8>)>,
    pub page: Option<PageSize>,
    pub kind: LayoutKind,
    pub mode: Option<WritingMode>,
    /// `true` なら EPUB でなく、ただ 1 つの `.html` を `Book::from_html` で読む。
    pub html: bool,
}

/// 書き換え 1 か所。
#[derive(Clone, Debug)]
pub(crate) struct Edit {
    /// `Source::files` の番号。
    pub file: usize,
    pub range: Range<usize>,
    pub new: String,
}

pub(crate) trait Transform: Sync {
    fn name(&self) -> &'static str;
    fn compare(&self) -> Compare;
    /// 掛ける所の一覧。どの一部を選んで掛けても、意味を変えないこと。
    fn edits(&self, source: &Source, rng: &mut Rng) -> Vec<Edit>;
}

/// 分かっている違い。
pub(crate) struct Known {
    pub transform: &'static str,
    /// この違いが起きる決まった本の名前。全部で起きなくなったら、行を消すよう落とす。
    /// 乱数の章は、ここに書かなくても、`matches` に合う違いを通す。
    pub books: &'static [&'static str],
    /// 違いの形。合わない違いは、同じ本でも落とす。行は乱数の章の全部にも掛かるので、
    /// 種類（[`Difference::kind`]）だけでなく、違いの中身（`miss` か `detail`）まで見る。
    pub matches: fn(&Difference) -> bool,
    pub reason: &'static str,
}

impl Known {
    fn covers(&self, transform: &str, book: &str, difference: &Difference) -> bool {
        self.transform == transform
            && (self.books.contains(&book) || book.starts_with("random-"))
            && (self.matches)(difference)
    }
}

/// 表の本で起きた違いを覚え、起きなかった行を言う。
pub(crate) struct Ledger<'a> {
    known: &'a [Known],
    seen: Vec<Vec<bool>>,
}

impl<'a> Ledger<'a> {
    pub(crate) fn new(known: &'a [Known]) -> Self {
        // 決まった本の無い行は、起きなくなっても気づけない。
        assert!(
            known.iter().all(|k| !k.books.is_empty()),
            "分かっている違いには、起きる決まった本を書く"
        );
        Ledger {
            known,
            seen: known.iter().map(|k| vec![false; k.books.len()]).collect(),
        }
    }

    /// 表に無い違い。表にある違いは覚える。
    pub(crate) fn unknown(
        &mut self,
        transform: &str,
        book: &str,
        differences: Vec<Difference>,
    ) -> Vec<Difference> {
        differences
            .into_iter()
            .filter(|d| {
                let mut covered = false;
                for (row, seen) in self.known.iter().zip(&mut self.seen) {
                    if row.covers(transform, book, d) {
                        covered = true;
                        if let Some(at) = row.books.iter().position(|b| *b == book) {
                            seen[at] = true;
                        }
                    }
                }
                !covered
            })
            .collect()
    }

    pub(crate) fn stale(&self, transform: &str) -> String {
        let mut out = String::new();
        for (row, seen) in self.known.iter().zip(&self.seen) {
            for (book, seen) in row.books.iter().zip(seen) {
                if row.transform == transform && !seen {
                    let _ = writeln!(
                        out,
                        "分かっている違い「{} / {book}: {}」が起きない。表から消す",
                        row.transform, row.reason
                    );
                }
            }
        }
        out
    }
}

fn env_number(name: &str, default: u64) -> u64 {
    match std::env::var(name) {
        Ok(v) => v.parse().unwrap_or_else(|_| panic!("{name} は数: {v}")),
        Err(_) => default,
    }
}

/// 縮めない ZIP（`stored_zip` が作る形）を、ファイルの列に戻す。
fn unzip(zip: &[u8]) -> Vec<(String, Vec<u8>)> {
    let le = |at: usize, n: usize| {
        zip[at..at + n]
            .iter()
            .rev()
            .fold(0usize, |v, b| (v << 8) | usize::from(*b))
    };
    let mut files = Vec::new();
    let mut at = 0;
    while le(at, 4) == 0x0403_4b50 {
        let (size, name_len, extra) = (le(at + 18, 4), le(at + 26, 2), le(at + 28, 2));
        let name = at + 30;
        let data = name + name_len + extra;
        files.push((
            String::from_utf8(zip[name..name + name_len].to_vec()).expect("名前"),
            zip[data..data + size].to_vec(),
        ));
        at = data + size;
    }
    files
}

/// 乱数の章の見た目。構造を見るセレクタは使わない（要素を足す変換が使えるように）。
pub(crate) const RANDOM_CSS: &str = "p { margin: 0 0 0.5em; } .i { text-indent: 1em; } \
     .b { border: 1px solid #333; padding: 2px; margin: 4px; } .c { color: #933; } \
     .big { font-size: 1.4em; } .e { text-emphasis: filled sesame; } td { border: 1px solid #333; }";

/// 乱数の章。空白は、XML の版面でよくある半角の空白を字の並びに混ぜる。
pub(crate) const RANDOM_CHAPTERS: Spec = Spec {
    pieces: &[
        "吾輩",
        "猫",
        "である",
        "。",
        "、",
        "「",
        "」",
        "…",
        "——",
        "名前",
        "まだ",
        "abc",
        "word",
        " ",
        " ",
        "1",
        "23",
        "！？",
        "（",
        "）",
        "っ",
        "ー",
        "海と船",
        "office",
        "AV",
        "door…と",
    ],
    pieces_max: 10,
    inlines: &[
        "{text}",
        "{text}",
        "{text}",
        "<ruby>{pick:漢字|名前|猫}<rt>{pick:かんじ|なまえ|ねこ}</rt></ruby>",
        "<em>{text}</em>",
        "<span class=\"c\">{text}</span>",
        "<span class=\"big\">{text}</span>",
        "<span class=\"e\">{text}</span>",
        "<a href=\"#x\">{text}</a>",
        "<br/>",
    ],
    inlines_max: 6,
    blocks: &[
        "<p class=\"{class}\">{body}</p>",
        "<p class=\"{class}\">{body}</p>",
        "<p class=\"{class}\">{body}</p>",
        "<h2 class=\"{class}\">{body}</h2>",
        "<div class=\"{class}\"><p>{body}</p></div>",
        "<blockquote><p class=\"{class}\">{body}</p></blockquote>",
        "<ul><li class=\"{class}\">{body}</li></ul>",
        "<table><tr><td class=\"{class}\">{body}</td><td>{body}</td></tr></table>",
    ],
    blocks_max: 6,
    classes: &["", "i", "b"],
};

fn random_sources(count: u64, seed: u64) -> Vec<Source> {
    let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    (0..count)
        .map(|i| {
            let body = RANDOM_CHAPTERS.body(&mut rng);
            let book = epub("乱数の章", RANDOM_CSS, &[body], &[], false);
            let mode = if i % 2 == 0 {
                WritingMode::Vertical
            } else {
                WritingMode::Horizontal
            };
            Source {
                name: format!("random-{i}"),
                files: unzip(&book.epub),
                page: Some(BOX_PAGE),
                kind: LayoutKind::Pages,
                mode: Some(mode),
                html: false,
            }
        })
        .collect()
}

/// EPUB にしない、HTML として読む乱数の章。
fn random_html_sources(count: u64, seed: u64) -> Vec<Source> {
    let mut rng = Rng(seed.wrapping_mul(0xbf58_476d_1ce4_e5b9) | 1);
    (0..count)
        .map(|i| {
            let body = RANDOM_CHAPTERS.body(&mut rng);
            let html = format!(
                "<!DOCTYPE html><html lang=\"ja\"><head><title>t</title><style>{RANDOM_CSS}</style></head><body>{body}</body></html>"
            );
            let mode = if i % 2 == 0 {
                WritingMode::Vertical
            } else {
                WritingMode::Horizontal
            };
            Source {
                name: format!("random-html-{i}"),
                files: vec![("index.html".to_string(), html.into_bytes())],
                page: Some(BOX_PAGE),
                kind: LayoutKind::Pages,
                mode: Some(mode),
                html: true,
            }
        })
        .collect()
}

fn sources() -> Vec<Source> {
    let mut out: Vec<Source> = cases()
        .into_iter()
        // 書き換えは EPUB の中身に掛けるので、ほかの形式の本は入れない。
        .filter(|c| c.format == hayate_kumihan::Format::Epub)
        .map(|c| Source {
            name: c.name,
            files: unzip(&c.epub),
            page: c.page,
            kind: c.kind,
            mode: c.mode,
            html: false,
        })
        .collect();
    let chapters = env_number("VERIFY_INVARIANT_CHAPTERS", 30);
    let seed = env_number("VERIFY_INVARIANT_SEED", 1);
    out.extend(random_sources(chapters, seed));
    out.extend(random_html_sources(chapters / 2, seed));
    out
}

type Observed = Arc<Result<Observation, String>>;

/// 書き換える前の本の結果。どの変換も同じ物を使うので、本ごとに 1 回だけ作る。
static BASE: LazyLock<Vec<(Source, Mutex<Option<Observed>>)>> = LazyLock::new(|| {
    sources()
        .into_iter()
        .map(|s| (s, Mutex::new(None)))
        .collect()
});

fn base(index: usize) -> (&'static Source, Observed) {
    let (source, cell) = &BASE[index];
    let mut cell = cell
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let seen = cell
        .get_or_insert_with(|| Arc::new(observe(source, &[])))
        .clone();
    (source, seen)
}

/// 書き換えを掛けた本。
pub(crate) fn apply(source: &Source, edits: &[Edit]) -> Source {
    let mut out = source.clone();
    for (file, (_, data)) in out.files.iter_mut().enumerate() {
        let mut here: Vec<&Edit> = edits.iter().filter(|e| e.file == file).collect();
        here.sort_by_key(|e| std::cmp::Reverse((e.range.start, e.range.end)));
        let mut end = data.len();
        for e in here {
            assert!(e.range.end <= end, "書き換えが重なる: {e:?}");
            end = e.range.start;
            data.splice(e.range.clone(), e.new.bytes());
        }
    }
    out
}

/// 掛けたときの違い。組めなくなるのも違い。
fn differences(
    source: &Source,
    before: &Observed,
    edits: &[Edit],
    compare: Compare,
) -> Vec<Difference> {
    let before = match before.as_ref() {
        Ok(o) => o,
        Err(e) => {
            return vec![Difference::new(
                Kind::Build,
                format!("書き換える前の本が組めない: {e}"),
            )]
        }
    };
    match observe(&apply(source, edits), &before.queries) {
        Ok(after) => difference(before, &after, compare),
        Err(e) => vec![Difference::new(
            Kind::Build,
            format!("書き換えた本が組めない: {e}"),
        )],
    }
}

/// 2 通りに書いた本を直に比べて、違いの全部を返す。表に照らすときは [`check_pairs`] を使う。
pub(crate) fn compare_books(a: &Source, b: &Source, compare: Compare) -> Vec<Difference> {
    // 検索の語は、前の本から選んだ物を両方で使う。
    let x = observe(a, &[]);
    let queries = x.as_ref().map_or(&[][..], |x| &x.queries[..]);
    match (&x, observe(b, queries)) {
        (Ok(x), Ok(y)) => difference(x, &y, compare),
        (x, y) => vec![Difference::new(
            Kind::Build,
            format!("組めない: {:?} / {:?}", x.as_ref().err(), y.err()),
        )],
    }
}

/// 2 通りに書いた本の組を比べて、表に無い違いがあるか、表の行が起きなくなったら落ちる。
/// `name` は表の `transform`。組の名前は、前の本の名前。
pub(crate) fn check_pairs(
    name: &str,
    pairs: &[(Source, Source)],
    compare: Compare,
    known: &[Known],
) -> Result<(), String> {
    let mut ledger = Ledger::new(known);
    let mut report = String::new();
    if pairs.is_empty() {
        let _ = writeln!(report, "{name}: 比べる組が無い");
    }
    for (a, b) in pairs {
        let found = ledger.unknown(name, &a.name, compare_books(a, b, compare));
        if let Some(first) = found.first() {
            let _ = writeln!(report, "{name} / {}: {}", a.name, first.detail);
        }
    }
    report.push_str(&ledger.stale(name));
    if report.is_empty() {
        Ok(())
    } else {
        Err(report)
    }
}

/// 同じ種類の違いが残る、できるだけ少ない所にする。
fn narrow(edits: &[Edit], fails: &dyn Fn(&[Edit]) -> bool) -> Vec<Edit> {
    let mut left = edits.to_vec();
    let mut size = left.len().div_ceil(2);
    while size > 0 && left.len() > 1 {
        let mut at = 0;
        while at < left.len() {
            let mut rest = left.clone();
            rest.drain(at..(at + size).min(rest.len()));
            if !rest.is_empty() && fails(&rest) {
                left = rest;
            } else {
                at += size;
            }
        }
        size /= 2;
    }
    left
}

/// `source` のファイル `file` から `gone` を除き、書き換えの位置をずらす。
fn cut(source: &Source, edits: &[Edit], file: usize, gone: &Range<usize>) -> (Source, Vec<Edit>) {
    let mut out = source.clone();
    out.files[file].1.drain(gone.clone());
    let edits = edits
        .iter()
        .map(|e| {
            let mut e = e.clone();
            if e.file == file && e.range.start >= gone.end {
                e.range = e.range.start - gone.len()..e.range.end - gone.len();
            }
            e
        })
        .collect();
    (out, edits)
}

/// 違いが残る範囲で、書き換えの掛からない要素と字を本から削る。
fn shrink(
    source: &Source,
    edits: &[Edit],
    fails: &dyn Fn(&Source, &[Edit]) -> bool,
) -> (Source, Vec<Edit>) {
    let (mut source, mut edits) = (source.clone(), edits.to_vec());
    let mut tries = 400;
    loop {
        let mut cut_one = false;
        for file in 0..source.files.len() {
            if !source.files[file].0.ends_with("html") {
                continue;
            }
            let text = String::from_utf8(source.files[file].1.clone()).expect("UTF-8");
            let all = xml::tokens(&text);
            let mut spans: Vec<Range<usize>> = all
                .iter()
                .filter(|t| {
                    // 本文の中だけを削る。
                    xml::path(&all, t).contains(&"body")
                        && matches!(t.kind, xml::Kind::Start { .. } | xml::Kind::Text)
                })
                .map(|t| t.range.start..t.end)
                .filter(|r| {
                    !edits
                        .iter()
                        .any(|e| e.file == file && e.range.start < r.end && r.start <= e.range.end)
                })
                .collect();
            spans.sort_by_key(|r| std::cmp::Reverse(r.len()));
            for span in spans {
                if tries == 0 {
                    return (source, edits);
                }
                tries -= 1;
                let (small, moved) = cut(&source, &edits, file, &span);
                if fails(&small, &moved) {
                    (source, edits) = (small, moved);
                    cut_one = true;
                    break;
                }
            }
            if cut_one {
                break;
            }
        }
        if !cut_one {
            return (source, edits);
        }
    }
}

/// 同じ書き換えを再び動かすのに要る値。
struct Rerun {
    seed: u64,
    round: u64,
}

/// 落ちた本を小さくして書き出し、読める報告を返す。小さくするときは、表に無い同じ種類の違いが
/// 残ることを保つ。
fn write_example(
    t: &dyn Transform,
    known: &[Known],
    source: &Source,
    edits: &[Edit],
    first: &Difference,
    rerun: &Rerun,
) -> String {
    let fails = |source: &Source, edits: &[Edit]| {
        let before = Arc::new(observe(source, &[]));
        before.is_ok()
            && differences(source, &before, edits, t.compare())
                .iter()
                .any(|d| {
                    d.kind == first.kind
                        && !known.iter().any(|k| k.covers(t.name(), &source.name, d))
                })
    };
    let edits = narrow(edits, &|e| fails(source, e));
    let (small, edits) = shrink(source, &edits, &fails);
    let dir = std::env::var_os("VERIFY_INVARIANT_OUT")
        .map_or_else(
            || std::env::temp_dir().join("kumihan-invariant"),
            PathBuf::from,
        )
        .join(t.name())
        .join(&source.name);
    let after = apply(&small, &edits);
    let mut report = format!("{} / {}: {}\n", t.name(), source.name, first.detail);
    for file in 0..small.files.len() {
        let (name, data) = &small.files[file];
        if !(name.ends_with("html") || name.ends_with(".css")) {
            continue;
        }
        let new = &after.files[file].1;
        for (side, data) in [("before", data), ("after", new)] {
            let path = dir.join(side).join(name);
            std::fs::create_dir_all(path.parent().expect("親")).expect("書き出し先");
            std::fs::write(&path, data).expect("書き出し");
        }
        if data != new {
            let body = |d: &[u8]| {
                let s = String::from_utf8_lossy(d).into_owned();
                let s = s.split_once("<body>").map_or(s.clone(), |(_, b)| {
                    b.split("</body>").next().unwrap_or(b).to_string()
                });
                format!("{:?}", s.chars().take(600).collect::<String>())
            };
            let _ = writeln!(
                report,
                "  {name}\n    前 {}\n    後 {}",
                body(data),
                body(new)
            );
        }
    }
    let _ = writeln!(
        report,
        "  掛けた所 {} 個。本は {}\n  もう一度: VERIFY_INVARIANT_SEED={} VERIFY_INVARIANT_ROUNDS={} VERIFY_INVARIANT_CHAPTERS={} cargo test -p hayate-kumihan-verify invariant（{} 回目の書き換え）",
        edits.len(),
        dir.display(),
        rerun.seed,
        rerun.round + 1,
        env_number("VERIFY_INVARIANT_CHAPTERS", 30),
        rerun.round + 1,
    );
    std::fs::create_dir_all(&dir).expect("書き出し先");
    std::fs::write(dir.join("report.txt"), &report).expect("書き出し");
    report
}

/// 本の列に変換を掛けて、違いを調べる。`known` は分かっている違い。
pub(crate) fn run(
    t: &dyn Transform,
    books: &mut dyn Iterator<Item = (&Source, Observed)>,
    known: &[Known],
    rounds: u64,
    seed: u64,
) -> Result<(), String> {
    let mut report = String::new();
    let mut failed = 0;
    let (mut applied, mut places) = (0, 0);
    let mut ledger = Ledger::new(known);
    for (source, before) in books {
        for round in 0..rounds {
            let mut key = t.name().as_bytes().to_vec();
            key.extend_from_slice(source.name.as_bytes());
            key.extend_from_slice(&seed.to_le_bytes());
            key.extend_from_slice(&round.to_le_bytes());
            let mut rng = Rng(fnv1a_64(&key) | 1);
            let edits = t.edits(source, &mut rng);
            if edits.is_empty() {
                continue;
            }
            applied += 1;
            places += edits.len();
            let changed = apply(source, &edits);
            if changed.files == source.files {
                let _ = writeln!(
                    report,
                    "{} / {}: 書き換えが何も変えていない",
                    t.name(),
                    source.name
                );
                break;
            }
            let found = differences(source, &before, &edits, t.compare());
            let found = ledger.unknown(t.name(), &source.name, found);
            let Some(first) = found.first() else {
                continue;
            };
            failed += 1;
            // 小さくするのは時間が掛かるので、最初の 3 冊だけ。
            if failed <= 3 {
                let rerun = Rerun { seed, round };
                report.push_str(&write_example(t, known, source, &edits, first, &rerun));
            } else {
                let _ = writeln!(report, "{} / {}: {}", t.name(), source.name, first.detail);
            }
            break;
        }
    }
    if applied == 0 {
        let _ = writeln!(report, "{}: どの本にも 1 か所も掛からなかった", t.name());
    }
    report.push_str(&ledger.stale(t.name()));
    if report.is_empty() {
        println!("{}: {applied} 回、{places} か所に掛けた", t.name());
        Ok(())
    } else {
        Err(report)
    }
}

/// 本に掛ける検査を動かす OS か。
pub(crate) fn runs_on_this_os() -> bool {
    cfg!(target_os = "linux")
}

/// 全部の本に変換を掛けて、違えば落ちる。変換を足すテストは、これを 1 行で呼ぶ。
pub(crate) fn check(t: &dyn Transform, known: &[Known]) {
    if !runs_on_this_os() {
        return;
    }
    let mut books = (0..BASE.len()).map(base);
    if let Err(report) = run(
        t,
        &mut books,
        known,
        env_number("VERIFY_INVARIANT_ROUNDS", 1),
        env_number("VERIFY_INVARIANT_SEED", 1),
    ) {
        panic!("\n{report}");
    }
}

/// 本文の中の字の字句（`body` の中で、`skip` の要素の中でない所）。
pub(crate) fn body_text<'a>(
    all: &'a [xml::Token],
    skip: &'a [&str],
) -> impl Iterator<Item = &'a xml::Token> {
    all.iter().filter(move |t| {
        let path = xml::path(all, t);
        t.kind == xml::Kind::Text
            && path.contains(&"body")
            && !path.iter().any(|n| skip.contains(n))
    })
}

/// 本の XHTML の章（番号と中身）。
pub(crate) fn chapters_of(source: &Source) -> impl Iterator<Item = (usize, &str)> {
    source
        .files
        .iter()
        .enumerate()
        .filter(|(_, (name, _))| name.ends_with("html"))
        .map(|(i, (_, data))| (i, std::str::from_utf8(data).expect("UTF-8")))
}

#[cfg(test)]
mod tests;
