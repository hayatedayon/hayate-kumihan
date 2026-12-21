//! 2 つの実行ファイル（前と後）で同じ本を組み、表示リストが最初に違う所を示す道具。
//!
//! 組版を「変えない」はずの変更（動かすだけの PR、字体の選び方や整形の置き換えなど）の前後で、
//! 手元に用意した本を突き合わせるために使う。`verify snapshot`・`compare` は全体が同じかを
//! 確かめるが、違ったときにどの項目かを言わない。この道具は項目ごとの行（`baseline.rs` の
//! `describe_page` と同じ形）にして、最初に違う行と、その前の 2 行を書く。
//!
//! ```text
//! verify itemdump <本> [out]                                    1 冊の表示リストを、項目ごとの行にして書く
//! verify firstdiff <前の実行ファイル> <後の実行ファイル> [本...]   同じ本を 2 つで組み、最初に違う項目を示す
//! ```

use std::fmt::Write as _;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Stdio};

use crate::baseline::{describe_page, without_hash};
use crate::{file_name, layout_book, list_books};

/// `verify itemdump <本> [out]`: 本のファイル名（`VERIFY_BOOKS` の中）か、パスで渡した 1 冊を、
/// ページごとの行にして書く。`out` が無ければ標準出力。
pub(crate) fn itemdump(book: &str, out: Option<&Path>) {
    let direct = Path::new(book);
    let path = if direct.is_file() {
        direct.to_path_buf()
    } else {
        Path::new(&std::env::var("VERIFY_BOOKS").unwrap_or_default()).join(book)
    };
    let name = file_name(&path);
    let (_engine, pages) = layout_book(&path).unwrap_or_else(|e| panic!("{name}: {e}"));
    let mut sink: Box<dyn Write> = match out {
        Some(p) => Box::new(std::io::BufWriter::new(
            fs::File::create(p).expect("書き出し先を作る"),
        )),
        None => Box::new(std::io::BufWriter::new(std::io::stdout().lock())),
    };
    for (i, page) in pages.iter().enumerate() {
        for line in describe_page(i, page) {
            if writeln!(sink, "{line}").is_err() {
                return; // 読む側が先に止まった。
            }
        }
    }
}

/// `verify firstdiff <前> <後> [本...]`: 同じ本を 2 つの実行ファイルで組み、最初に違う行を示す。
/// 本を渡さなければ `VERIFY_BOOKS` の全部。設定の環境変数（`VERIFY_*`）は両方に同じものが渡る。
pub(crate) fn firstdiff(before: &str, after: &str, books: &[String]) -> bool {
    let names: Vec<String> = if books.is_empty() {
        list_books().iter().map(|p| file_name(p)).collect()
    } else {
        books.to_vec()
    };
    let mut all_same = true;
    for book in &names {
        match first_difference(before, after, book) {
            None => println!("OK   {book}"),
            Some(report) => {
                all_same = false;
                println!("DIFF {book}\n{report}");
            }
        }
    }
    all_same
}

fn spawn(exe: &str, book: &str) -> std::process::Child {
    Command::new(exe)
        .args(["itemdump", book])
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .unwrap_or_else(|e| panic!("{exe} を動かせない: {e}"))
}

/// ページの行（`P`）の、最後の hash を除いた部分。範囲・項目数・リンク数が同じかを見る。
fn page_shape(line: &str) -> &str {
    line.rsplit_once('\t').map_or(line, |(head, _)| head)
}

fn first_difference(before: &str, after: &str, book: &str) -> Option<String> {
    let (mut a, mut b) = (spawn(before, book), spawn(after, book));
    let mut ra = BufReader::new(a.stdout.take().expect("出力"));
    let mut rb = BufReader::new(b.stdout.take().expect("出力"));
    let mut context: Vec<String> = Vec::new();
    let mut found = None;
    let mut line_no = 0usize;
    // ページの行の hash だけが違うとき、その組を覚えておく。項目に違いが見つからなければ、
    // 項目の外（リンク・背景）の違いとして、そのページの終わりに書く。
    let mut pending: Option<(String, String)> = None;
    loop {
        let (mut la, mut lb) = (String::new(), String::new());
        let na = ra.read_line(&mut la).unwrap_or(0);
        let nb = rb.read_line(&mut lb).unwrap_or(0);
        line_no += 1;
        let (la, lb) = (la.trim_end().to_string(), lb.trim_end().to_string());
        let at_page_start = (na == 0 && nb == 0) || la.starts_with("P\t") || lb.starts_with("P\t");
        if at_page_start {
            if let Some((pa, pb)) = pending.take() {
                let mut r = String::new();
                let _ = writeln!(r, "  前 {pa}");
                let _ = writeln!(r, "  後 {pb}");
                let _ = write!(
                    r,
                    "  注: 項目は全部同じで、ページの hash だけが違う（リンクか背景など、項目の外）"
                );
                found = Some(r);
                break;
            }
        }
        if na == 0 && nb == 0 {
            break;
        }
        if na != 0 && nb != 0 && la.starts_with("P\t") && lb.starts_with("P\t") {
            if la == lb {
                context.clear();
                context.push(la);
                continue;
            }
            if page_shape(&la) == page_shape(&lb) {
                pending = Some((la.clone(), lb));
                context.clear();
                context.push(la);
                continue;
            }
        }
        if na == 0 || nb == 0 || la != lb {
            let show = |l: &str, n: usize| {
                if n == 0 {
                    "(終わり)".to_string()
                } else {
                    l.to_string()
                }
            };
            let mut r = String::new();
            for c in &context {
                let _ = writeln!(r, "     {c}");
            }
            let _ = writeln!(r, "  前 {}", show(&la, na));
            let _ = writeln!(r, "  後 {}", show(&lb, nb));
            if na != 0 && nb != 0 && without_hash(&la) == without_hash(&lb) {
                let _ = writeln!(
                    r,
                    "  注: 2 桁までの値は同じで、hash だけが違う（浮動小数の最後の桁の差）"
                );
            }
            let _ = write!(r, "  （{line_no} 行目）");
            found = Some(r);
            break;
        }
        context.push(la);
        if context.len() > 3 {
            context.remove(0);
        }
    }
    let _ = a.kill();
    let _ = b.kill();
    let _ = a.wait();
    let _ = b.wait();
    found
}
