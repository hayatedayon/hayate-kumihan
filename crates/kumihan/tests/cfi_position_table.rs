//! 合成の章について、全部の文字位置 → CFI と、CFI → 文字位置の表を作り、
//! リポジトリの中の基準のファイル（`tests/cfi-table/table.txt`）と 1 行ずつ比べる。
//! HTML の読み方を直しても、この表が 1 行も変わらないことを確かめるためのもの。
//!
//! 表を意図して変えたときは、`UPDATE_CFI_TABLE=1 cargo test -p hayate-kumihan --test
//! cfi_position_table` で書き直し、差が変えた所だけかを確かめる。
//!
//! 往復（位置 → CFI → 位置）は、本文だけが足す字（ブロックの間の `\n`・`<br>`・表のセルの終わり・
//! 数式の中）を CFI で指せないので、元に戻らない位置がある。そこで往復の検査は「戻る」でなく、
//! 「指せる位置へ寄り、単調で、寄る幅が 1 字以内（セルの中にブロックがある表と数式は除く）」を調べる。
use std::path::PathBuf;

use hayate_kumihan::{Book, BookBuilder, CharOffset};

include!("html-cases/cases.rs");

fn chapter_html(body: &str) -> String {
    format!("<html><head><title>t</title></head><body>{body}</body></html>")
}

fn escaped(s: &str) -> String {
    s.chars().flat_map(char::escape_debug).collect()
}

struct Row {
    position: usize,
    cfi: Option<String>,
    resolved: Option<usize>,
}

fn rows_for(book: &Book, len: usize) -> Vec<Row> {
    let chapter = book
        .chapter(0)
        .unwrap()
        .cfi()
        .expect("the chapter is there");
    (0..=len)
        .map(|position| {
            // The numeric path alone, which is what the table holds to.
            let cfi = chapter.cfi_for(CharOffset::new(position)).unwrap();
            let resolved = cfi
                .as_deref()
                .and_then(|c| book.resolve_cfi(c).ok())
                .map(|p| p.char_offset.get());
            Row {
                position,
                cfi,
                resolved,
            }
        })
        .collect()
}

/// `html` と `body` を含む文書全体の XHTML を、そのまま章に入れた本。`Book::from_html` は本文だけを取り出して `html` と `body` を付け直すので、
/// 文書全体の読み（XML 宣言・DOCTYPE・`html` と `body` の属性・`</body>` の後ろ）は、この作り方で試す。
fn raw_book(xhtml: &str) -> Book {
    BookBuilder::new()
        .chapter_html("c.xhtml", xhtml)
        .build()
        .expect("the chapter builds")
}

/// 章ごとの入力。名前・今の値の注記・章の XHTML 全体・本。
struct Item {
    name: String,
    note: &'static str,
    html: String,
    book: Book,
}

fn items() -> Vec<Item> {
    cases()
        .into_iter()
        .map(|c| {
            let html = chapter_html(&c.body);
            let book = Book::from_html(&html, "c.xhtml").expect("the chapter opens");
            Item {
                name: c.name.to_string(),
                note: c.note,
                html,
                book,
            }
        })
        .collect()
}

fn raw_items() -> Vec<Item> {
    raw_cases()
        .into_iter()
        .map(|c| {
            let book = raw_book(&c.xhtml);
            Item {
                name: c.name.to_string(),
                note: c.note,
                html: c.xhtml,
                book,
            }
        })
        .collect()
}

/// 全部の位置の CFI と、その CFI を読み戻した位置。
fn table_text(items: &[Item]) -> String {
    let mut out = String::new();
    out.push_str("# 位置 → CFI → 位置。章ごとに、本文と、全部の位置の行と、決まった CFI の読み戻しを置く。\n");
    out.push_str("# `note` の行は、今の動きが不具合だと分かっている章の、今の値の説明。直したときは、その章の行が変わる。\n");
    for item in items {
        let (c_name, html, book) = (&item.name, &item.html, &item.book);
        let plain = book.chapter(0).unwrap().plain_text().unwrap();
        let len = plain.chars().count();
        writeln!(out, "\n## {c_name}").unwrap();
        if !item.note.is_empty() {
            writeln!(out, "note\t{}", item.note).unwrap();
        }
        writeln!(out, "html\t{}", escaped(html)).unwrap();
        writeln!(out, "plain\t{len}\t{}", escaped(&plain)).unwrap();
        let rows = rows_for(book, len);
        for r in &rows {
            writeln!(
                out,
                "{}\t{}\t{}",
                r.position,
                r.cfi.as_deref().unwrap_or("-"),
                r.resolved.map_or("-".to_string(), |p| p.to_string()),
            )
            .unwrap();
        }
        // CFI → 位置: 位置から作った CFI の章の部分（`!` の前）を使い、中の道を決まった形で読み戻す。
        if let Some(prefix) = rows
            .iter()
            .find_map(|r| r.cfi.as_deref())
            .and_then(|c| c.strip_prefix("epubcfi("))
            .and_then(|c| c.split_once('!'))
            .map(|(p, _)| p.to_string())
        {
            for path in [
                "/4",
                "/4/2",
                "/4/4",
                "/4/2/1:0",
                "/4/2/1:1",
                "/4/2/2",
                "/4/2/2/1:0",
                "/4/2/3:0",
                "/4/2/4/1:0",
                "/4/4/2",
                "/4/6/1:0",
                "/4/8",
                "/4/100",
                "/2",
                "/4/2/2/2/1:0",
            ] {
                let cfi = format!("epubcfi({prefix}!{path})");
                let resolved = book.resolve_cfi(&cfi).ok().map(|p| p.char_offset.get());
                writeln!(
                    out,
                    "resolve\t{cfi}\t{}",
                    resolved.map_or("-".to_string(), |p| p.to_string())
                )
                .unwrap();
            }
        }
    }
    out
}

fn table_path(file: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/cfi-table")
        .join(file)
}

fn compare_with_baseline(actual: String, file: &str) {
    let path = table_path(file);
    if std::env::var_os("UPDATE_CFI_TABLE").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &actual).unwrap();
        return;
    }
    let expected = std::fs::read_to_string(&path).expect("the baseline table exists");
    if actual != expected {
        let mut shown = 0;
        for (n, (a, e)) in actual.lines().zip(expected.lines()).enumerate() {
            if a != e {
                eprintln!("line {}:\n  expected {e}\n  actual   {a}", n + 1);
                shown += 1;
                if shown >= 10 {
                    break;
                }
            }
        }
        if shown == 0 {
            // `lines()` は CRLF と LF を同じに数えるので、差が改行だけのときは行の比べに出ない。
            eprintln!(
                "no line differs; the line endings differ (expected has CR: {})",
                expected.contains('\r')
            );
        }
        panic!(
            "the CFI table differs from the baseline ({} lines vs {})",
            actual.lines().count(),
            expected.lines().count()
        );
    }
}

#[test]
fn the_position_to_cfi_table_does_not_change() {
    compare_with_baseline(table_text(&items()), "table.txt");
}

/// `html` と `body` を含む文書全体の XHTML（`Book::from_html` を通さない章）の表。
#[test]
fn the_position_to_cfi_table_of_whole_documents_does_not_change() {
    compare_with_baseline(table_text(&raw_items()), "raw.txt");
}

#[test]
fn a_position_moves_to_a_pointable_one_and_never_backwards_past_a_character() {
    // 食い違う章は、見つけた分を全部まとめて出す（1 章目で止めない）。
    let mut failures: Vec<String> = Vec::new();
    for c in cases().iter() {
        let html = chapter_html(&c.body);
        let book = Book::from_html(&html, "c.xhtml").unwrap();
        let len = book
            .chapter(0)
            .unwrap()
            .plain_text()
            .unwrap()
            .chars()
            .count();
        let rows = rows_for(&book, len);
        let Some(resolved) = rows
            .iter()
            .map(|r| r.resolved)
            .collect::<Option<Vec<usize>>>()
        else {
            failures.push(format!("{}: some position has no CFI", c.name));
            continue;
        };
        for (i, &r) in resolved.iter().enumerate() {
            // 寄った先は指せる位置なので、そこからはもう動かない。
            if resolved[r.min(len)] != r {
                failures.push(format!("{}: {i} lands on {r}, which moves again", c.name));
            }
            if !c.wide_shift && r.abs_diff(i) > 1 {
                failures.push(format!("{}: position {i} moved to {r}", c.name));
            }
        }
        if !c.wide_shift && !resolved.windows(2).all(|w| w[0] <= w[1]) {
            failures.push(format!(
                "{}: the resolved positions are not monotone",
                c.name
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
