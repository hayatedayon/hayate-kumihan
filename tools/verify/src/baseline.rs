//! リポジトリの中の基準。
//!
//! 合成の本（`synth.rs`）をテスト用の字体だけで組み、ページごとの表示リストの要約を
//! `tools/verify/baseline/<名前>.tsv` に置く。画素は使わない。値は全部テキストで、組版を意図して
//! 変える PR が値を更新し、Git の差でどのページのどの項目が変わったかを読める。
//!
//! ```text
//! verify baseline check     今の組版を基準と比べる（違えば、ページと項目で差を書いて終了コード 1）
//! verify baseline update    基準を書き直す（意図して変えたときだけ）
//! verify baseline list      合成の本の名前を書く
//! ```

use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use hayate_kumihan::display::{DisplayItem, GlyphOrientation, GlyphRole, Page};
use hayate_kumihan::{BookSession, Engine, LayoutSettings, OpenOptions};

use crate::synth::{cases, Case, TEST_FONT};
use crate::{
    base_settings, encode_item, encode_page, fnv1a_64, layout_pages, FONT_NAMES, FORCE_FONT_NAMES,
};

/// 基準のフォルダ（このクレートの `baseline/`）。
pub(crate) fn baseline_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("baseline")
}

/// 項目 1 つの hash を 8 桁で。
fn short_hash(bytes: &[u8]) -> String {
    let h = fnv1a_64(bytes);
    format!("{:08x}", (h as u32) ^ ((h >> 32) as u32))
}

/// 1 ページの要約。先頭は `P` の行（ページの範囲・項目数・全体の hash）、続いて `I` の行（項目ごと）。
/// 数は 2 桁までを読める形で書き、末尾の hash が正確さを持つ。
pub(crate) fn describe_page(index: usize, page: &Page) -> Vec<String> {
    let mut lines = Vec::with_capacity(page.items().len() + 1);
    lines.push(format!(
        "P\t{index}\tch{}\t{}..{}\titems={}\tlinks={}\t{:016x}",
        page.range().chapter_index(),
        page.range().range().start(),
        page.range().range().end(),
        page.items().len(),
        page.links().len(),
        fnv1a_64(&encode_page(page)),
    ));
    for (k, item) in page.items().iter().enumerate() {
        let hash = short_hash(&encode_item(item));
        let line = match item {
            DisplayItem::Glyph(g) => {
                let cell = g.cell();
                let mut flags = String::new();
                match g.orientation() {
                    GlyphOrientation::Upright => {}
                    GlyphOrientation::Sideways => flags.push('s'),
                    GlyphOrientation::TurnedRight => flags.push('r'),
                    GlyphOrientation::TurnedLeft => flags.push('l'),
                    _ => flags.push('?'),
                }
                if g.role() == GlyphRole::Annotation {
                    flags.push('a');
                }
                format!(
                    "I\t{index}.{k}\tG\t{:?}\t@{}\t{:.2} {:.2} {:.2} {:.2}\tfs{:.2}\tw{}{}\t#{hash}",
                    g.source_char(),
                    g.text_range().start(),
                    cell.x,
                    cell.y,
                    cell.width,
                    cell.height,
                    g.font_size(),
                    g.weight().0,
                    if flags.is_empty() {
                        String::new()
                    } else {
                        format!(" {flags}")
                    },
                )
            }
            DisplayItem::Rect(r) => {
                format!(
                "I\t{index}.{k}\tR\t{:.2} {:.2} {:.2} {:.2}\t#{:02x}{:02x}{:02x}{:02x}\t#{hash}",
                r.rect().x, r.rect().y, r.rect().width, r.rect().height, r.color().r, r.color().g, r.color().b,
                r.color().a,
            )
            }
            DisplayItem::Image(img) => format!(
                "I\t{index}.{k}\tM\t{:.2} {:.2} {:.2} {:.2}\t{}x{}\t#{hash}",
                img.rect().x,
                img.rect().y,
                img.rect().width,
                img.rect().height,
                img.image().width(),
                img.image().height(),
            ),
            _ => format!("I\t{index}.{k}\t?\t#{hash}"),
        };
        lines.push(line);
    }
    lines
}

/// 合成の本 1 冊を開き、基準を組むときの設定を作る。
fn open_case(case: &Case) -> Result<(BookSession, LayoutSettings), String> {
    let mut engine = Engine::builder().system_fonts(false).build();
    let font = engine
        .load_user_font_bytes(TEST_FONT)
        .map_err(|e| format!("字体を読めない: {e:?}"))?;
    let book = OpenOptions::default()
        .open_bytes(&case.epub, case.format)
        .map_err(|e| format!("本を開けない: {e:?}"))?;
    crate::LINK_BOOK.with(|links| *links.borrow_mut() = Some(book.clone()));
    let session = engine
        .session(book)
        .map_err(|e| format!("本を開けない: {e:?}"))?;
    let mut settings = base_settings(case.mode);
    if let Some(page) = case.page {
        settings.page_width = page.width;
        settings.page_height = page.height;
        settings.margin = Some(page.margin);
    }
    settings.font_family = font.families[0].clone();
    case.pitch.apply(&mut settings);
    Ok((session, settings))
}

/// 合成の本 1 冊を組み、基準のファイルの中身（行ごとに `\n`）を返す。
pub(crate) fn render_case(case: &Case) -> Result<String, String> {
    let (mut session, settings) = open_case(case)?;
    let pages = layout_pages(&mut session, &settings, case.kind)?;
    FORCE_FONT_NAMES.with(|f| f.set(true));
    FONT_NAMES.with(|f| *f.borrow_mut() = Some((session.fonts().clone(), HashMap::new())));
    let mut out = String::new();
    for (i, page) in pages.iter().enumerate() {
        for line in describe_page(i, page) {
            out.push_str(&line);
            out.push('\n');
        }
    }
    FORCE_FONT_NAMES.with(|f| f.set(false));
    Ok(out)
}

/// 字形の画像と絵の基準のファイル名（拡張子を除く）。
const GLYPH_IMAGES: &str = "glyph-images";

/// 基準のファイルの場所（`baseline/` から見た相対の道）。組の本は組の名前のフォルダに置く。
fn case_file(set: &str, name: &str) -> String {
    if set.is_empty() {
        format!("{name}.tsv")
    } else {
        format!("{set}/{name}.tsv")
    }
}

fn case_path(set: &str, name: &str) -> PathBuf {
    baseline_dir().join(case_file(set, name))
}

/// 基準のフォルダにある `.tsv`（組のフォルダの中も。`baseline/` から見た相対の道）。
fn baseline_files() -> Vec<String> {
    let mut files = Vec::new();
    let Ok(entries) = fs::read_dir(baseline_dir()) else {
        return files;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if entry.path().is_dir() {
            if let Ok(inner) = fs::read_dir(entry.path()) {
                for f in inner.flatten() {
                    let f = f.file_name().to_string_lossy().into_owned();
                    if f.ends_with(".tsv") {
                        files.push(format!("{name}/{f}"));
                    }
                }
            }
        } else if name.ends_with(".tsv") {
            files.push(name);
        }
    }
    files.sort();
    files
}

/// 行末の `\r` を落とす（Windows で改行が変わって取り出されても同じに読む）。
fn normalize(text: &str) -> String {
    text.replace("\r\n", "\n")
}

/// 基準を書き直す。
pub(crate) fn update() -> Result<(), String> {
    let dir = baseline_dir();
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let mut names = Vec::new();
    for case in cases() {
        let text = render_case(&case).map_err(|e| format!("{}: {e}", case.name))?;
        let path = case_path(case.set, &case.name);
        fs::create_dir_all(path.parent().expect("親がある")).map_err(|e| e.to_string())?;
        let old = fs::read_to_string(&path).ok().map(|t| normalize(&t));
        if old.as_deref() != Some(text.as_str()) {
            fs::write(&path, &text).map_err(|e| e.to_string())?;
            println!("更新 {}（{} 行）", case.name, text.lines().count());
        } else {
            println!("同じ {}", case.name);
        }
        names.push(case_file(case.set, &case.name));
    }
    // 字形の画像と絵の基準（本ではないので、別に書く）。
    let text = crate::glyphs::render_glyph_images().map_err(|e| format!("{GLYPH_IMAGES}: {e}"))?;
    let path = case_path("", GLYPH_IMAGES);
    let old = fs::read_to_string(&path).ok().map(|t| normalize(&t));
    if old.as_deref() != Some(text.as_str()) {
        fs::write(&path, &text).map_err(|e| e.to_string())?;
        println!("更新 {GLYPH_IMAGES}（{} 行）", text.lines().count());
    } else {
        println!("同じ {GLYPH_IMAGES}");
    }
    names.push(format!("{GLYPH_IMAGES}.tsv"));
    // 今は使わない本の基準を除く（自分で作った拡張子 .tsv のものだけ）。
    for file in baseline_files() {
        if !names.contains(&file) {
            fs::remove_file(dir.join(&file)).map_err(|e| e.to_string())?;
            println!("削除 {file}（合成の本の一覧に無い）");
        }
    }
    Ok(())
}

/// 基準と比べる。違いがあれば、読める形の報告を返す。
pub(crate) fn check() -> Result<(), String> {
    let mut report = String::new();
    let mut expected_files = Vec::new();
    for case in cases() {
        expected_files.push(case_file(case.set, &case.name));
        let got = match render_case(&case) {
            Ok(t) => t,
            Err(e) => {
                let _ = writeln!(report, "ERR  {}: {e}", case.name);
                continue;
            }
        };
        let path = case_path(case.set, &case.name);
        let Ok(want) = fs::read_to_string(&path) else {
            let _ = writeln!(
                report,
                "NEW  {}: 基準のファイルが無い（{}）",
                case.name,
                path.display()
            );
            continue;
        };
        if let Some(diff) = diff_text(&case.name, &normalize(&want), &got) {
            report.push_str(&diff);
        }
    }
    expected_files.push(format!("{GLYPH_IMAGES}.tsv"));
    match crate::glyphs::render_glyph_images() {
        Err(e) => {
            let _ = writeln!(report, "ERR  {GLYPH_IMAGES}: {e}");
        }
        Ok(got) => match fs::read_to_string(case_path("", GLYPH_IMAGES)) {
            Err(_) => {
                let _ = writeln!(report, "NEW  {GLYPH_IMAGES}: 基準のファイルが無い");
            }
            Ok(want) => {
                let want = normalize(&want);
                if want != got {
                    let _ = writeln!(report, "DIFF {GLYPH_IMAGES}: 字形の画像か絵が変わった");
                    for (w, g) in want
                        .lines()
                        .zip(got.lines())
                        .filter(|(w, g)| w != g)
                        .take(8)
                    {
                        let _ = writeln!(report, "    基準 {w}\n    今   {g}");
                    }
                    if want.lines().count() != got.lines().count() {
                        let _ = writeln!(
                            report,
                            "    行数 基準={} 今={}",
                            want.lines().count(),
                            got.lines().count()
                        );
                    }
                }
            }
        },
    }
    for file in baseline_files() {
        if !expected_files.contains(&file) {
            let _ = writeln!(report, "OLD  {file}: 合成の本の一覧に無い基準のファイル");
        }
    }
    if report.is_empty() {
        return Ok(());
    }
    report.push_str(
        "\n意図した変更なら、基準を書き直して差をレビューに出す:\n  cargo run -p hayate-kumihan-verify -- baseline update\n",
    );
    Err(report)
}

/// ページごとの行の塊。
fn split_pages(text: &str) -> Vec<Vec<&str>> {
    let mut pages: Vec<Vec<&str>> = Vec::new();
    for line in text.lines() {
        if line.starts_with("P\t") || pages.is_empty() {
            pages.push(Vec::new());
        }
        pages.last_mut().unwrap().push(line);
    }
    pages
}

/// 行の最後の `#hash` を除いた部分（hash だけが違うなら、2 桁で見えない差）。
pub(crate) fn without_hash(line: &str) -> &str {
    line.rsplit_once("\t#").map_or(line, |(head, _)| head)
}

/// ページと項目の違いを読める形で書く。同じなら `None`。
fn diff_text(name: &str, want: &str, got: &str) -> Option<String> {
    if want == got {
        return None;
    }
    const MAX_ITEMS: usize = 6;
    let (wp, gp) = (split_pages(want), split_pages(got));
    let mut out = String::new();
    let _ = writeln!(
        out,
        "DIFF {name}: ページ数 基準={} 今={}",
        wp.len(),
        gp.len()
    );
    let mut differing = 0;
    for i in 0..wp.len().max(gp.len()) {
        let (w, g) = (wp.get(i), gp.get(i));
        if w == g {
            continue;
        }
        differing += 1;
        if differing > 8 {
            continue;
        }
        fn head<'a>(p: Option<&Vec<&'a str>>) -> &'a str {
            p.and_then(|p| p.first().copied()).unwrap_or("(無い)")
        }
        let _ = writeln!(out, "  ページ {i}");
        let _ = writeln!(out, "    基準 {}", head(w));
        let _ = writeln!(out, "    今   {}", head(g));
        let (wi, gi) = (
            w.map_or(&[][..], |p| &p[1.min(p.len())..]),
            g.map_or(&[][..], |p| &p[1.min(p.len())..]),
        );
        let mut shown = 0;
        let mut bits_only = 0;
        for k in 0..wi.len().max(gi.len()) {
            let (a, b) = (wi.get(k).copied(), gi.get(k).copied());
            if a == b {
                continue;
            }
            if let (Some(a), Some(b)) = (a, b) {
                if without_hash(a) == without_hash(b) {
                    bits_only += 1;
                }
            }
            shown += 1;
            if shown <= MAX_ITEMS {
                let _ = writeln!(out, "    項目 {k}");
                let _ = writeln!(out, "      基準 {}", a.unwrap_or("(無い)"));
                let _ = writeln!(out, "      今   {}", b.unwrap_or("(無い)"));
            }
        }
        if shown > MAX_ITEMS {
            let _ = writeln!(out, "    …ほか {} 項目", shown - MAX_ITEMS);
        }
        if shown > 0 && bits_only == shown {
            let _ = writeln!(
                out,
                "    注: 違う項目は全部、2 桁までの値が同じで hash だけが違う（浮動小数の最後の桁の差）"
            );
        }
    }
    if differing > 8 {
        let _ = writeln!(out, "  …ほか {} ページ", differing - 8);
    }
    Some(out)
}

/// `verify baseline ...`
pub(crate) fn run(args: &[String]) {
    match args.first().map(String::as_str) {
        Some("check") => match check() {
            Ok(()) => println!("基準と同じ（{} 冊と字形の画像）", cases().len()),
            Err(report) => {
                print!("{report}");
                std::process::exit(1);
            }
        },
        Some("update") => {
            if let Err(e) = update() {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
        Some("list") => {
            for case in cases() {
                println!("{}", case.name);
            }
        }
        _ => {
            eprintln!("使い方: verify baseline <check | update | list>");
            std::process::exit(2);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hayate_kumihan::LayoutControl;

    /// 合成の本を組んだ結果が、リポジトリの基準と同じであること。違えば、どのページのどの項目かが出る。
    #[test]
    fn the_synthetic_books_match_the_baseline() {
        if let Err(report) = check() {
            panic!("\n{report}");
        }
    }

    #[test]
    fn a_layout_is_the_same_every_time() {
        for case in cases() {
            assert_eq!(render_case(&case), render_case(&case), "{}", case.name);
        }
    }

    /// 基準の本の全部で、`paginate` の境と警告が `layout` と同じ。
    #[test]
    fn paginate_gives_the_page_ranges_of_a_layout() {
        for case in cases() {
            let (mut session, settings) = open_case(&case).expect(&case.name);
            let layout = session.layout(&settings).expect(&case.name);
            let paginated = session
                .paginate(&settings, LayoutControl::new())
                .expect(&case.name);
            let pagination = &paginated.pagination;
            let counted: Vec<_> = (0..pagination.page_count())
                .map(|i| pagination.page_range(i).expect("範囲内"))
                .collect();
            let laid_out: Vec<_> = layout.pages.iter().map(|p| p.range()).collect();
            assert_eq!(counted, laid_out, "{}", case.name);
            assert_eq!(paginated.warnings, layout.warnings, "{}", case.name);
        }
    }

    /// 基準の本の全部の章で、`chapter_pages` を最後まで回したページと警告が `layout_chapter` と同じ。
    #[test]
    fn chapter_pages_gives_the_pages_of_a_chapter_layout() {
        for case in cases() {
            let (mut session, settings) = open_case(&case).expect(&case.name);
            let chapters = session.book().chapters().len();
            for chapter in 0..chapters {
                let layout = session
                    .layout_chapter(chapter, &settings)
                    .expect(&case.name);
                let mut job = session.chapter_pages(chapter, &settings).expect(&case.name);
                let mut pages = Vec::new();
                while let Some(page) = job
                    .next_page(&mut session, LayoutControl::new())
                    .expect(&case.name)
                {
                    pages.push(format!("{page:?}"));
                }
                let laid_out: Vec<_> = layout.pages.iter().map(|p| format!("{p:?}")).collect();
                assert_eq!(pages, laid_out, "{} {chapter}", case.name);
                assert_eq!(job.warnings(), layout.warnings, "{} {chapter}", case.name);
            }
        }
    }

    #[test]
    fn a_difference_names_the_page_and_the_item() {
        let want = "P\t0\tch0\t0..3\titems=2\tlinks=0\t00aa\nI\t0.0\tG\t'あ'\t@0\t1.00 2.00 3.00 4.00\tfs18.00\tw400\t#11111111\nI\t0.1\tG\t'い'\t@1\t1.00 2.00 3.00 4.00\tfs18.00\tw400\t#22222222\n";
        let got = want
            .replace("#22222222", "#33333333")
            .replace("00aa", "00bb");
        let report = diff_text("t", want, &got).expect("違いがある");
        assert!(
            report.contains("ページ 0") && report.contains("項目 1"),
            "{report}"
        );
        assert!(report.contains("浮動小数"), "{report}");
        assert!(diff_text("t", want, want).is_none());
    }

    #[test]
    fn the_baseline_has_a_file_for_each_synthetic_book() {
        for case in cases() {
            assert!(case_path(case.set, &case.name).is_file(), "{}", case.name);
        }
    }
}
