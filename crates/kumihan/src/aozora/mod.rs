//! Aozora Bunko plain text, read as if it were a book.
//!
//! The archive publishes its works as one .txt file per work, written in a
//! notation of its own. Nothing about it resembles an EPUB - there is no
//! package document, no spine and no chapters - so this module invents the
//! parts a reader needs and hands back the same [`Book`] an EPUB produces,
//! which is what lets layout, search and positions stay unaware of the format.
//!
//! The conversion is the one Hayate Reader uses. A reading position saved
//! by Hayate Reader counts the characters of the chapter HTML this module
//! writes, so the HTML (and the way the work is cut into chapters) must
//! stay exactly what Hayate Reader writes: `tests/aozora_reader.rs` compares
//! the two byte by byte.
//!
//! | Module      | Layer                                                    |
//! | ----------- | -------------------------------------------------------- |
//! | [`text`]    | The file: its encoding, and where the work begins and ends |
//! | [`markup`]  | The notation (ruby, 注記, page breaks) → XHTML            |
//! | here        | Cutting the work into chapters, and the book info         |
//!
//! The work is converted once, when the file is opened: it is a few megabytes
//! at most, and doing it up front is what makes a chapter cost nothing to
//! reach.

mod images;
mod jisx0213;
mod markup;
mod text;

use crate::book::BookParts;
use std::io::{Read, Seek};
use std::path::Path;

use crate::book::{ChapterPart as BookChapter, Creator, Error, Metadata, Result};
use markup::Piece;
pub(crate) use text::{looks_like_aozora, MAX_TEXT_BYTES};

/// 章は、ページを数える前にまるごと組むので、改ページの無い作品も、
/// 章がこの大きさになったら切る。文庫でおよそ 20 ページ。
const MAX_CHAPTER_BYTES: usize = 48 * 1024;

/// 章の数の上限 (EPUB の `MAX_CHAPTERS` と同じ)。章はそれぞれスタイルの入った文書の枠を持つので、
/// 改ページだけの行が続く細工したテキストに、章を際限なく作らせない。超えた分は最後の章に
/// つなげる。上限に届く作品は無く、Hayate Reader の変換と食い違うのはそのときだけ。
const MAX_CHAPTERS: usize = 5_000;

/// 目次が持てる項目の数。すべての行が見出しの作品でも、サイドバーを埋め尽くさないように
const MAX_TOC_ENTRIES: usize = 2000;

/// 組んでいる途中の章 1 つ。
#[derive(Default)]
struct Section {
    html: String,
    horizontal: bool,
    /// 拡張した注記を適用する前の HTML の大きさ。章を切る基準は変えない。
    original_bytes: usize,
    /// この章で見つけた見出し。出てきた順
    headings: Vec<Heading>,
}

struct ChapterLine {
    html: String,
    horizontal: bool,
    newline: bool,
}

impl Section {
    /// 横組みの段落をひとまとめにする。タグの間に新しい空白を足さない。
    fn push_line(&mut self, line: ChapterLine) {
        if self.horizontal != line.horizontal {
            self.end_horizontal();
            if line.horizontal {
                self.html
                    .push_str("<div class=\"aozora-horizontal aozora-horizontal-block\">");
                self.horizontal = true;
            }
        }
        self.html.push_str(&line.html);
        if line.newline {
            self.html.push('\n');
        }
    }

    fn extend_lines(&mut self, lines: impl IntoIterator<Item = ChapterLine>) {
        for line in lines {
            self.push_line(line);
        }
    }

    fn end_horizontal(&mut self) {
        if std::mem::take(&mut self.horizontal) {
            self.html.push_str("</div>");
        }
    }
}

/// A heading, and the id its element carries so that the table of contents
/// can point at it rather than at the chapter it happens to be in: a chapter
/// is cut at page breaks, and holds as many headings as fall between two of
/// them - 『こころ』 has 一 to 九 in its first.
struct Heading {
    level: u8,
    label: String,
    anchor: String,
}

/// Open an Aozora-format text file as a book.
pub(crate) fn open_aozora(path: &Path) -> Result<BookParts> {
    crate::book::guard(|| open_aozora_unguarded(path))
}

fn open_aozora_unguarded(path: &Path) -> Result<BookParts> {
    let metadata = std::fs::metadata(path)?;
    if metadata.len() > MAX_TEXT_BYTES {
        return Err(Error::limit_exceeded("text file size"));
    }
    let bytes = crate::cancel::read_file(path)?;
    if bytes.len() as u64 > MAX_TEXT_BYTES {
        return Err(Error::limit_exceeded("text file size"));
    }
    let hint = path.file_stem().map(|stem| stem.to_string_lossy());
    Ok(build(
        text::parse(&text::decode(&bytes)),
        hint.as_deref(),
        &mut |_| None,
    ))
}

/// Parse Aozora-format text into a book. `title_hint` (usually
/// the file name) is used when the text carries no header.
pub(crate) fn parse_aozora_text(text: &str, title_hint: Option<&str>) -> Result<BookParts> {
    crate::book::guard(|| {
        // テキストだけでは挿絵を持てないので、注記が指す挿絵は本に無い。
        let mut missing = crate::book::Warnings::default();
        let mut book = build(text::parse(text), title_hint, &mut |name| {
            missing.push(crate::BookWarningKind::ResourceMissing, Some(name));
            None
        });
        for warning in missing.0 {
            book.warn(warning.kind, warning.href.as_deref());
        }
        Ok(book)
    })
}

/// 青空文庫のテキストを入れた zip の中の単独のテキストを、青空文庫の印が無くても直接の
/// `.txt` と同じ変換で開く。題名が無いときの名前は zip の名前から付ける。挿絵は注記が指した
/// ものだけを、テキストと同じフォルダの中から読む (`images.rs`)。
pub(crate) fn open_zip_text<R: Read + Seek>(
    zip_path: &Path,
    bytes: &[u8],
    text_name: &str,
    archive: zip::ZipArchive<R>,
) -> BookParts {
    let hint = zip_path.file_stem().map(|stem| stem.to_string_lossy());
    let mut zip_images = images::ZipImages::new(archive, text_name);
    let mut book = build(
        text::document_of(bytes),
        hint.as_deref(),
        // 本の中の画像の URL は、章の相対の参照 (章は zip の最上位にある) なので、項目の名前
        // そのもの。Hayate Reader は、この前に挿絵を配る場所の URL を付ける
        &mut |name| {
            zip_images
                .check(name)
                .map(|entry| images::source_of(&entry))
        },
    );
    for warning in std::mem::take(&mut zip_images.warnings).0 {
        book.warn(warning.kind, warning.href.as_deref());
    }
    book.images = crate::book::shared_images(zip_images.into_images());
    book
}

/// 青空文庫のテキストの識別子。題名の前後の空白を除いて、空なら空の文字列、そうでなければ
/// `aozora:<題名>:<著者>`（著者の前後の空白も除く）にする。Hayate Reader・Hayate Library が
/// 保存する識別子と同じなので、変えると保存した記録が本に結び付かなくなる。
pub(crate) fn shared_aozora_identifier(title: &str, author: &str) -> String {
    let title = title.trim();
    if title.is_empty() {
        String::new()
    } else {
        format!("aozora:{title}:{}", author.trim())
    }
}

fn build(
    document: text::Document,
    title_hint: Option<&str>,
    images: &mut dyn FnMut(&str) -> Option<String>,
) -> BookParts {
    let (pieces, ignored) = markup::convert_reporting(&document.lines, images);
    let mut sections = split(pieces);
    limit_chapters(&mut sections);
    let title = if document.title.trim().is_empty() {
        title_hint.unwrap_or("無題").to_string()
    } else {
        document.title.clone()
    };
    let identifier = shared_aozora_identifier(&document.title, &document.author);

    let chapters: Vec<BookChapter> = sections
        .iter()
        .enumerate()
        .map(|(index, section)| BookChapter {
            href: href(index),
            xhtml: self::document(&section.html).into(),
            linear: true,
            spine_index: index,
            idref: Some(format!("aozora-{index}")),
            continued: index > 0,
            ..Default::default()
        })
        .collect();
    let headings: usize = sections.iter().map(|section| section.headings.len()).sum();
    let toc = crate::book::resolve_toc_entries(toc(&sections), &chapters);

    let mut warnings = crate::book::Warnings::default();
    for note in ignored.notes() {
        warnings.push(crate::BookWarningKind::AnnotationIgnored, Some(note));
    }

    if headings > MAX_TOC_ENTRIES {
        warnings.push(
            crate::BookWarningKind::LimitReached(crate::Limit::TocEntries),
            None,
        );
    }
    BookParts {
        warnings: warnings.0,
        title,
        chapters,
        vertical: true,
        page_progression: crate::book::PageProgressionDirection::Rtl,
        css: default_css(),
        css_files: vec![("aozora/style.css".to_string(), default_css())],
        toc,
        metadata: Metadata {
            creators: document.authors.clone(),
            creator_details: document
                .authors
                .iter()
                .map(|name| Creator {
                    name: name.clone(),
                    ..Default::default()
                })
                .collect(),
            language: Some("ja".to_string()),
            identifier: (!identifier.is_empty()).then(|| identifier.clone()),
            identifiers: (!identifier.is_empty())
                .then_some(identifier)
                .into_iter()
                .collect(),
            ..Default::default()
        },
        spine_cfi_step: 6,
        ..Default::default()
    }
}

/// [`MAX_CHAPTERS`] を超えた章を、最後の章につなげる。
fn limit_chapters(sections: &mut Vec<Section>) {
    if sections.len() <= MAX_CHAPTERS {
        return;
    }
    // 後ろの章から順につなげると、つなげた章を何度も写すので、前から順につなげる。
    let rest = sections.split_off(MAX_CHAPTERS);
    if let Some(last) = sections.last_mut() {
        last.html
            .reserve(rest.iter().map(|section| section.html.len()).sum());
        for section in rest {
            last.html.push_str(&section.html);
            last.headings.extend(section.headings);
        }
    }
}

fn href(index: usize) -> String {
    format!("aozora-{:04}.xhtml", index)
}

/// 作品を章に切る。
///
/// 自分で改ページを示す作品は、そこでだけ切る。示さない作品は代わりに見出しで切る。
/// どちらでも、[`MAX_CHAPTER_BYTES`] を超えた章は次の行で切る。長編 1 冊をまるごと持つ章は、
/// 最初のページを出す前に全体を組まなければならなくなる。
///
/// 章の最初と最後に続く空行は、章に入れない (途中の空行はそのまま)。最後の空行は、最後の
/// ページが行でちょうど埋まったとき、それだけを次のページに送り、本文の無い空白のページを
/// 作る。最初の空行は、ページの頭に余白を作るだけで、改ページの後の空きは利用者が書いたもの
/// ではない。章を切る場所は変えず、切った章の両端から取り除く。
fn split(pieces: Vec<Piece>) -> Vec<Section> {
    let has_page_breaks = pieces.iter().any(|piece| matches!(piece, Piece::PageBreak));
    let mut chapters: Vec<Section> = Vec::new();
    let mut current = Section::default();
    // 章の中にある、まだ章に入れていない空行。後ろに本文が続けば入れ、章が終われば捨てる
    let mut blanks = Vec::new();
    let mut blank_bytes = 0;
    // 章の端の空行は改行ごと取り除くが、その行に挿絵があれば文字を持たない要素だけ残す。
    let mut edge_images = Vec::new();
    let mut headings = 0;

    for piece in pieces {
        if crate::cancel::is_cancelled() {
            break;
        }
        match piece {
            Piece::PageBreak => {
                current.extend_lines(edge_images.drain(..));
                current.end_horizontal();
                if current.original_bytes > 0 {
                    chapters.push(std::mem::take(&mut current));
                }
                blanks.clear();
                blank_bytes = 0;
            }
            Piece::Paragraph(paragraph) => {
                let original = paragraph.original();
                let starts_section = !has_page_breaks
                    && original.heading.is_some_and(|level| level <= 2)
                    && current.original_bytes > 0;
                if starts_section || current.original_bytes >= MAX_CHAPTER_BYTES {
                    current.extend_lines(edge_images.drain(..));
                    current.end_horizontal();
                    chapters.push(std::mem::take(&mut current));
                    blanks.clear();
                    blank_bytes = 0;
                }
                if original.is_blank() {
                    if original.omitted() && paragraph.is_blank() {
                        continue;
                    }
                    if !paragraph.is_blank() {
                        edge_images.push(ChapterLine {
                            html: paragraph.html(None),
                            horizontal: paragraph.horizontal,
                            newline: false,
                        });
                    }
                    if current.original_bytes > 0 {
                        blanks.push(ChapterLine {
                            html: paragraph.html(None),
                            horizontal: paragraph.horizontal,
                            newline: !original.omitted(),
                        });
                        if !original.omitted() {
                            blank_bytes += original.html(None).len() + 1;
                        }
                    }
                    continue;
                }
                if current.original_bytes == 0 {
                    current.extend_lines(edge_images.drain(..));
                }
                edge_images.clear();
                current.extend_lines(blanks.drain(..));
                current.original_bytes += std::mem::take(&mut blank_bytes);
                let mut anchor = None;
                if let Some(level) = paragraph.heading {
                    let label = paragraph
                        .heading_label
                        .as_deref()
                        .unwrap_or(&paragraph.text)
                        .trim()
                        .to_string();
                    if !label.is_empty() {
                        let heading = Heading {
                            level,
                            label,
                            anchor: format!("heading-{}", headings),
                        };
                        headings += 1;
                        anchor = Some(heading.anchor.clone());
                        current.headings.push(heading);
                    }
                }
                current.push_line(ChapterLine {
                    html: paragraph.html(anchor.as_deref()),
                    horizontal: paragraph.horizontal,
                    newline: true,
                });
                current.original_bytes += original.html(anchor.as_deref()).len() + 1;
            }
        }
    }
    current.extend_lines(edge_images);
    current.end_horizontal();
    if current.original_bytes > 0 {
        chapters.push(current);
    } else if let Some(last) = chapters.last_mut() {
        last.html.push_str(&current.html);
    } else if !current.html.is_empty() {
        chapters.push(current);
    }
    if chapters.is_empty() {
        chapters.push(Section::default());
    }
    chapters
}

/// The headings of every chapter, with their nesting depth.
///
/// The levels a work uses are its own business - one may go straight to a
/// 中見出し and never write a 大見出し - so nesting follows the headings
/// seen so far rather than the level numbers: `open` holds the level of each
/// heading on the path to the last one, and a heading goes under those that
/// are still above it.
fn toc(chapters: &[Section]) -> Vec<(String, String, usize, Option<String>)> {
    let mut entries = Vec::new();
    let mut open: Vec<u8> = Vec::new();
    for (index, chapter) in chapters.iter().enumerate() {
        for heading in &chapter.headings {
            if entries.len() >= MAX_TOC_ENTRIES {
                return entries;
            }
            while open.last().is_some_and(|last| *last >= heading.level) {
                open.pop();
            }
            entries.push((
                heading.label.clone(),
                format!("{}#{}", href(index), heading.anchor),
                open.len(),
                None,
            ));
            open.push(heading.level);
        }
    }
    entries
}

/// 変換した章が持つスタイル。わざと少なくしてある。リーダーはこの後に自分の
/// テーマ・フォント・ページ分けの CSS を差し込む (`src/reader/chapterHtml.ts` を参照)。
/// ここにあるのは、そちらが言わないこと (見出しや傍点の見え方) か、書字方向なら、縦書きの
/// 本だとそちらに伝えるものだけ。見出しの余白と行の高さは書かない（クラスの規則はリーダーの
/// 規則に勝ってしまい、見出しが行の格子から外れる。リーダーが行送りの整数倍で決める）。
const STYLES: &str = "\
html { writing-mode: vertical-rl; }
body { writing-mode: vertical-rl; -webkit-writing-mode: vertical-rl; text-orientation: mixed; }
body p.line { margin: 0; }
body .heading { margin-inline: 0; font-weight: bold; }
body h1.heading { font-size: 1.6em; }
body h2.heading { font-size: 1.3em; }
body h3.heading { font-size: 1.1em; }
body .sesame { font-style: normal; -webkit-text-emphasis: filled sesame; text-emphasis: filled sesame; }
body .underline { text-decoration: underline; }
body .aozora-dots { font-style: normal; }
body .aozora-dots-left { text-emphasis-position: under left; }
body .aozora-line:not(.aozora-line-chain) { text-decoration-line: underline; text-underline-position: under right; text-underline-offset: 0.14em; }
body .aozora-line-double { text-decoration-style: double; }
body .aozora-line-dashed { text-decoration-style: dashed; }
body .aozora-line-wavy { text-decoration-style: wavy; }
body .aozora-line-left:not(.aozora-line-chain) { text-underline-position: under left; }
body .italic { font-style: italic; }
body .aozora-tcy { text-combine-upright: all; }
/* 字を動かすのは配置だけ。vertical-align の sub/super で行の厚みを変えない。 */
body .aozora-script, body .aozora-small-kana { font-size: 0.7em; line-height: 0; vertical-align: baseline; position: relative; }
body sup.aozora-script { inset-block-start: -0.45em; }
body sub.aozora-script { inset-block-start: 0.3em; }
body .aozora-caption { font-size: 0.85em; line-height: 0; }
body .aozora-inline-frame { border: 1px solid currentColor; padding-inline: 0.12em; -webkit-box-decoration-break: clone; box-decoration-break: clone; }
body .gaiji { font-size: 0.85em; }
/* 罫囲み。行 (p) ごとに、行の向きの両端 (縦書きは上と下) に罫を引き、最初の行は前の側、最後の行は後ろの側にも引く。\
   罫は行の厚みを増やすので、最初と最後の行は同じ太さの負の余白で打ち消し、行の格子をずらさない。\
   字詰めと重ねると、囲みも同じ字数になる。 */
body .aozora-frame { border-inline: 1px solid currentColor; padding-inline: 0.5em; }
body p.line.aozora-frame-first { border-block-start: 1px solid currentColor; margin-block-start: -1px; }
body p.line.aozora-frame-last { border-block-end: 1px solid currentColor; margin-block-end: -1px; }
/* 同行見出しは本文と同じ行に続く太字。窓見出しは段落の頭に置いて、本文を回り込ませる。行の高さを変えないよう、\
   字の大きさは変えない。 */
body .aozora-inline-heading { font-weight: bold; }
body .aozora-window-heading { float: inline-start; font-weight: bold; margin-inline-end: 0.5em; margin-block-end: 0.5em; }
";

/// Hayate Reader が、変換した章に当てている青空文庫のクラスのスタイル (リーダーの
/// `chapterHtml.ts`)。章の `<style>` ([`STYLES`]) に加えて、Reader が自分のページ分けの CSS として
/// 差し込むうち、青空文庫のクラスだけに当たるものを、縦書きの本の値で持つ。テーマ・フォント・
/// 字間・ページの余白に依るものは、組み方の設定で決まるのでここには書かない。
const CLASS_STYLES: &str = "\
/* 縦書きの本の中の横組みの箇所。段落ごとに横向きの箱にして、外の縦組みで上から下に並べる。 */
body span.aozora-horizontal, body .aozora-horizontal-block > * { display: inline-block; writing-mode: horizontal-tb; inline-size: fit-content; max-inline-size: 24em; vertical-align: text-top; }
body span.aozora-horizontal { text-indent: 0; }
body .aozora-horizontal-block > * { vertical-align: bottom; }
/* 大きな字は、本文の行送りに収まる範囲。line-height: 0 で行ボックスは親の値を使う。 */
body .aozora-size { font-size: var(--aozora-size); line-height: 0; }
body .aozora-small-kana { inset-block-start: -0.2em; }
body .aozora-horizontal .aozora-small-kana { inset-block-start: auto; }
/* 鎖線はダッシュと点が交互になる。text-decoration-style に鎖線は無いので背景で組む。 */
.aozora-line-chain { --aozora-chain: currentColor 0 0.28em, transparent 0.28em 0.43em, currentColor 0.43em 0.5em, transparent 0.5em 0.65em; background-image: repeating-linear-gradient(to bottom, var(--aozora-chain)); background-size: 1px 100%; background-position: right center; background-repeat: no-repeat; padding-block-start: 0.14em; box-decoration-break: clone; }
.aozora-line-chain.aozora-line-left { background-position: left center; padding-block-start: 0; padding-block-end: 0.14em; }
.aozora-horizontal .aozora-line-chain { background-image: repeating-linear-gradient(to right, var(--aozora-chain)); background-size: 100% 1px; background-position: center bottom; padding-block-start: 0; padding-block-end: 0.14em; }
/* 画像の注記は、本文の文字の位置を動かさずに表示する。 */
img.aozora-illustration { max-width: 100%; }
.aozora-image-label::after { content: attr(data-label); overflow-wrap: anywhere; }
img.aozora-illustration + .aozora-image-label { display: block; }
/* 訓点 (漢文の返り点と送り仮名)。字の間に置く、文字のノードを持たない空の要素で、字の横に ::after で小さく描く。 */
.aozora-kaeri::before, .aozora-okuri::before { content: \"\\2060\"; }
.aozora-kaeri::after, .aozora-okuri::after { content: attr(data-kunten); display: inline-block; inline-size: 0; white-space: nowrap; font-size: 0.5em; line-height: 1; font-weight: normal; font-style: normal; position: relative; }
.aozora-kaeri::after { direction: rtl; left: -1.5em; top: -0.5em; }
.aozora-okuri::after { direction: ltr; left: 1.5em; top: -1em; }
/* 割り注。行の中に、半分の大きさの字を 2 行に積む。 */
.aozora-warichu { display: inline-block; max-inline-size: 100%; font-size: 0.5em; line-height: 1.2; white-space: normal; text-indent: 0; text-align: start; vertical-align: text-top; }
/* 左ルビ。縦書きは字の左、横書きは字の下。 */
ruby.aozora-ruby-left { ruby-position: under; }
";

/// 青空文庫の章に付ける既定のスタイル
fn default_css() -> String {
    format!("{STYLES}{CLASS_STYLES}")
}

fn document(body: &str) -> String {
    format!(
        "<!DOCTYPE html>\n<html lang=\"ja\">\n<head>\n<meta charset=\"utf-8\" />\n<style>\n{}</style>\n</head>\n<body>\n{}</body>\n</html>",
        STYLES, body
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::Book;

    #[test]
    fn chapters_over_the_limit_are_joined_in_linear_time() {
        crate::test_scaling::assert_not_quadratic(
            "上限を超えた章をつなげる",
            2_000,
            |excess| {
                crate::test_scaling::repeat_timed(8, || {
                    let mut sections: Vec<Section> = (0..MAX_CHAPTERS + excess)
                        .map(|_| Section {
                            html: "<p class=\"line\">あ</p>\n".repeat(4),
                            ..Default::default()
                        })
                        .collect();
                    let start = crate::test_scaling::Stopwatch::start();
                    limit_chapters(&mut sections);
                    let took = start.elapsed();
                    assert_eq!(sections.len(), MAX_CHAPTERS);
                    took
                })
            },
        );
    }

    #[test]
    fn images_and_labels_preserve_chapter_boundaries_and_every_text_node() {
        fn text(html: &str) -> String {
            let mut reader = quick_xml::Reader::from_str(html);
            let mut out = String::new();
            loop {
                match reader.read_event().unwrap() {
                    quick_xml::events::Event::Text(text) => out.push_str(&text),
                    quick_xml::events::Event::Eof => return out,
                    _ => {}
                }
            }
        }
        let image = "［＃挿絵（fig.png）入る］";
        let caption = "［＃「山と川」のキャプション付きの図（fig.png、横321×縦456）入る］";
        for lines in [
            vec![
                image.into(),
                "前𠮷".into(),
                image.into(),
                "後".into(),
                caption.into(),
            ],
            vec![format!("前{image}後{caption}末尾")],
            vec![
                "写真の前".into(),
                "［＃写真（a.jpg）入る］".into(),
                "写真の後".into(),
            ],
            vec![
                "前".into(),
                "［＃挿絵（中見出し.png）入る］".into(),
                "後".into(),
            ],
            vec![
                "山と川".into(),
                "［＃「山と川」のキャプション付きの図（中見出し.png）入る］".into(),
                "後".into(),
            ],
            vec![image.into(), "［＃改ページ］".into(), image.into()],
            vec!["前".into(), "［＃改ページ］".into(), image.into()],
            (0..2000).map(|i| format!("{i}本文{image}続き")).collect(),
        ] {
            let original = split(markup::convert(&lines));
            for found in [false, true] {
                let actual = split(markup::convert_with_images(&lines, &mut |_| {
                    found.then(|| "book-resource://localhost/token/fig.png".into())
                }));
                assert_eq!(actual.len(), original.len());
                for (actual, original) in actual.iter().zip(&original) {
                    assert_eq!(text(&actual.html), text(&original.html));
                }
                assert!(actual
                    .iter()
                    .any(|chapter| chapter.html.contains("aozora-")));
            }
        }
    }

    #[test]
    fn additional_notation_does_not_move_chapter_boundaries_or_newline_offsets() {
        let mut lines = vec![
            "前𠮷".to_string(),
            "［＃縦中横］".into(),
            "20".into(),
            "［＃縦中横終わり］".into(),
            "後".into(),
        ];
        lines.extend(
            (0..2000)
                .map(|i| format!("{i}［＃「{i}」は縦中横］春［＃「春」は２段階大きな文字］の文")),
        );
        let after = split(markup::convert_with_images(&lines, &mut |_| None));
        assert!(after[0].html.contains("</p>\n\n<p"));
        assert!(after[0].html.contains("aozora-size"));
        let plain = split(markup::convert(
            &lines
                .iter()
                .enumerate()
                .map(|(i, line)| match i {
                    1 => String::new(),
                    3 => "［＃縦中横終わり］".into(),
                    5.. => format!("{}春の文", i - 5),
                    _ => line.to_owned(),
                })
                .collect::<Vec<_>>(),
        ));
        assert_eq!(after.len(), plain.len());
        for (annotated, undecorated) in after.iter().zip(&plain) {
            assert_eq!(annotated.original_bytes, undecorated.original_bytes);
            let text = |html: &str| {
                let mut reader = quick_xml::Reader::from_str(html);
                let mut value = String::new();
                while let Ok(event) = reader.read_event() {
                    match event {
                        quick_xml::events::Event::Text(text) => value.push_str(&text),
                        quick_xml::events::Event::Eof => break,
                        _ => {}
                    }
                }
                value
            };
            assert_eq!(text(&annotated.html), text(&undecorated.html));
        }
    }

    #[test]
    fn horizontal_paragraphs_share_a_block_that_closes_at_chapter_boundaries() {
        let lines = [
            "前",
            "［＃横組み］",
            "一行目",
            "",
            "二行目",
            "［＃改ページ］",
            "三行目",
            "［＃ここで横組み終わり］",
            "後",
        ];
        let chapters = split(markup::convert_with_images(
            &lines.map(str::to_string),
            &mut |_| None,
        ));
        let open = "<div class=\"aozora-horizontal aozora-horizontal-block\">";
        assert!(chapters[0]
            .html
            .contains(&format!("\n\n{open}<p class=\"line\">一行目")));
        assert!(chapters[0].html.ends_with("二行目</p>\n</div>"));
        assert!(chapters[1].html.starts_with(open));
        assert!(chapters[1]
            .html
            .contains("三行目</p>\n</div><p class=\"line\">後"));
    }

    fn open_text(text: &str) -> Book {
        parse_aozora_text(text, Some("sample")).unwrap().into_book()
    }

    /// 章の本文。周りの文書 (スタイル) は含まない
    fn markup_of(book: &Book, index: usize) -> &str {
        let probe = document("\u{1}");
        let (head, tail) = probe.split_once('\u{1}').unwrap();
        book.chapters[index]
            .xhtml
            .strip_prefix(head)
            .and_then(|rest| rest.strip_suffix(tail))
            .expect("the chapter is the style wrapper around the body")
    }

    const WORK: &str = concat!(
        "銀河鉄道の夜\n",
        "宮沢賢治\n",
        "\n",
        "-------------------------------------------------------\n",
        "【テキスト中に現れる記号について】\n",
        "-------------------------------------------------------\n",
        "\n",
        "一、午后《ごご》の授業［＃「一、午后の授業」は中見出し］\n",
        "\n",
        "　ではみなさんは。\n",
        "［＃改ページ］\n",
        "二、活版所［＃「二、活版所」は中見出し］\n",
        "\n",
        "　ジョバンニが。\n",
        "\n",
        "底本：「銀河鉄道の夜」\n",
    );

    #[test]
    fn a_work_becomes_a_book_with_one_chapter_per_page_break() {
        let book = open_text(WORK);

        assert_eq!(book.title, "銀河鉄道の夜");
        assert_eq!(book.metadata.creators, ["宮沢賢治"]);
        assert!(book.vertical);
        assert_eq!(book.chapters.len(), 2);
        assert_eq!(book.toc.len(), 2);
        assert_eq!(book.toc[0].label, "一、午后の授業");
        assert_eq!(book.toc[1].href, book.chapters[1].href);
        assert_eq!(book.toc[1].fragment.as_deref(), Some("heading-1"));
        assert_eq!(book.toc[1].chapter_index, Some(1));
        assert_eq!(book.chapters[1].idref.as_deref(), Some("aozora-1"));

        let chapter = &book.chapters[0].xhtml;
        assert!(chapter.contains("writing-mode: vertical-rl"));
        assert!(chapter.contains("<ruby>午后<rt>ごご</rt></ruby>"));
        assert!(chapter.contains("ではみなさんは。"));
        assert!(!chapter.contains("ジョバンニ"));
    }

    #[test]
    fn a_translated_work_lists_both_names_but_keeps_its_identifier() {
        let book = open_text(concat!(
            "貧しき人々\nBEDNYE LYUDI\nフョードル・ドストエフスキー\n神西清訳\n\n",
            "　本文。\n",
        ));
        let m = &book.metadata;
        // 表示用の一覧は、原著者と翻訳者
        let names: Vec<&str> = m.creator_details.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["フョードル・ドストエフスキー", "神西清訳"]);
        assert_eq!(m.creators, names);
        // 識別子に使う著者は、これまでどおり原著者 1 人だけ。識別子の形も変わらない
        assert_eq!(
            m.identifier.as_deref(),
            Some("aozora:貧しき人々:フョードル・ドストエフスキー")
        );
        assert_eq!(m.identifiers, [m.identifier.clone().unwrap()]);
    }

    #[test]
    fn every_heading_in_a_chapter_can_be_pointed_at() {
        let text = concat!(
            "題名\n著者\n\n",
            "一［＃「一」は小見出し］\n",
            "　本文。\n",
            "二［＃「二」は小見出し］\n",
            "　本文。\n",
        );
        let book = open_text(text);
        assert_eq!(book.chapters.len(), 1);

        let fragments: Vec<_> = book
            .toc
            .iter()
            .map(|item| item.fragment.as_deref())
            .collect();
        assert_eq!(fragments, [Some("heading-0"), Some("heading-1")]);
        assert!(book.toc.iter().all(|item| item.href == "aozora-0000.xhtml"));
        // 目次は、見出しのある場所の文字の位置まで指す
        assert!(book.toc[0].fragment.is_some());
        let offset = |i: usize| {
            book.toc_position(&book.toc[i])
                .unwrap()
                .unwrap()
                .position
                .char_offset
        };
        assert!(offset(1) > offset(0));
        assert!(book.chapters[0]
            .xhtml
            .contains("<h3 id=\"heading-1\" class=\"heading\""));
    }

    const BLANK: &str = "<p class=\"line blank\"><br /></p>\n";

    /// 本文と空行からできた作品を開いて、章ごとの本文を返す
    fn chapters_of(lines: &[&str]) -> Vec<String> {
        let text = format!("題名\n著者\n\n{}\n", lines.join("\n"));
        let book = open_text(&text);
        (0..book.chapters.len())
            .map(|index| markup_of(&book, index).to_string())
            .collect()
    }

    #[test]
    fn blank_lines_at_the_ends_of_a_chapter_are_left_out_and_those_inside_are_kept() {
        let chapters = chapters_of(&[
            "　一章の始め。",
            "",
            "　一章の中。",
            "",
            "",
            "［＃改ページ］",
            "",
            "",
            "　二章の始め。",
            "",
        ]);
        assert_eq!(chapters.len(), 2);
        assert_eq!(
            chapters[0],
            format!(
                "<p class=\"line\">\u{3000}一章の始め。</p>\n{BLANK}<p class=\"line\">\u{3000}一章の中。</p>\n"
            )
        );
        // 改ページの後の空行も、最後の空行も無い
        assert_eq!(chapters[1], "<p class=\"line\">\u{3000}二章の始め。</p>\n");
    }

    #[test]
    fn blank_lines_before_the_first_line_of_the_work_are_left_out() {
        let chapters = chapters_of(&["", "", "　本文。", "", "　つづき。"]);
        assert_eq!(chapters.len(), 1);
        assert!(chapters[0].starts_with("<p class=\"line\">"));
        assert_eq!(chapters[0].matches(BLANK).count(), 1);
    }

    #[test]
    fn a_chapter_of_only_a_heading_has_no_blank_lines_around_it() {
        let chapters = chapters_of(&[
            "一［＃「一」は大見出し］",
            "",
            "",
            "二［＃「二」は大見出し］",
            "",
            "　本文。",
        ]);
        assert_eq!(chapters.len(), 2);
        assert_eq!(
            chapters[0],
            "<h1 id=\"heading-0\" class=\"heading\">一</h1>\n"
        );
        assert!(chapters[1].starts_with("<h1 id=\"heading-1\""));
        // 見出しと本文の間の空行は、章の途中なので残る
        assert_eq!(chapters[1].matches(BLANK).count(), 1);
    }

    #[test]
    fn a_work_that_ends_in_a_page_break_has_no_empty_last_chapter() {
        for tail in [&["［＃改ページ］"][..], &["［＃改ページ］", "", ""][..]] {
            let mut lines = vec!["　本文。", "", "［＃改ページ］", "　つづき。"];
            lines.extend_from_slice(tail);
            let chapters = chapters_of(&lines);
            assert_eq!(chapters.len(), 2, "tail {tail:?}");
            assert!(!chapters[1].contains("blank"));
        }
    }

    #[test]
    fn a_chapter_of_only_blank_lines_is_not_a_chapter() {
        let chapters = chapters_of(&[
            "　一。",
            "［＃改ページ］",
            "",
            "",
            "［＃改ページ］",
            "　三。",
        ]);
        assert_eq!(chapters.len(), 2);
        assert!(chapters.iter().all(|chapter| !chapter.contains("blank")));
    }

    #[test]
    fn a_work_of_only_blank_lines_still_opens_as_one_empty_chapter() {
        let book = open_text("題名\n著者\n\n\n\n\n");
        assert_eq!(book.chapters.len(), 1);
        assert_eq!(markup_of(&book, 0), "");
    }

    #[test]
    fn end_blank_lines_add_no_text_to_a_chapter_so_the_positions_of_its_characters_stay() {
        // 位置は本文の文字の数で持つ (src/reader/textPosition.ts)。空行は文字を持たないので、
        // 章の終わりの空行を取り除いても、本文の文字の位置は動かない
        fn text(html: &str) -> String {
            let mut out = String::new();
            let mut in_tag = false;
            for ch in html.chars() {
                match ch {
                    '<' => in_tag = true,
                    '>' => in_tag = false,
                    _ if !in_tag => out.push(ch),
                    _ => {}
                }
            }
            out
        }
        let with = chapters_of(&["　一。", "", "　二。", "", ""]);
        let without = chapters_of(&["　一。", "", "　二。"]);
        assert_eq!(text(&with[0]), text(&without[0]));
        assert_eq!(text(&with[0]), "\u{3000}一。\n\n\u{3000}二。\n");
    }

    #[test]
    fn a_work_without_page_breaks_is_cut_at_its_headings() {
        let text = concat!(
            "題名\n著者\n\n",
            "第一章［＃「第一章」は大見出し］\n",
            "　本文。\n",
            "第二章［＃「第二章」は大見出し］\n",
            "　本文。\n",
        );
        assert_eq!(open_text(text).chapters.len(), 2);
    }

    #[test]
    fn a_work_made_of_page_breaks_stops_at_the_chapter_limit_and_loses_no_text() {
        let mut text = String::from("題名\n著者\n\n");
        for index in 0..MAX_CHAPTERS + 100 {
            text.push_str(&format!("{index}行目。\n［＃改ページ］\n"));
        }
        let book = open_text(&text);
        assert_eq!(book.chapters.len(), MAX_CHAPTERS);
        let last = markup_of(&book, MAX_CHAPTERS - 1);
        assert!(last.contains(&format!("{}行目。", MAX_CHAPTERS + 99)));
        assert!(last.contains(&format!("{}行目。", MAX_CHAPTERS - 1)));
    }

    #[test]
    fn a_long_work_is_cut_even_without_any_marks() {
        let mut text = String::from("題名\n著者\n\n");
        for _ in 0..4000 {
            text.push_str("　吾輩は猫である。名前はまだ無い。\n");
        }
        assert!(
            open_text(&text).chapters.len() > 1,
            "a long work should be split"
        );
    }

    #[test]
    fn the_frame_styles_cancel_the_borders_thickness_so_the_line_grid_stays() {
        assert!(STYLES
            .contains("border-block-start: 1px solid currentColor; margin-block-start: -1px;"));
        assert!(
            STYLES.contains("border-block-end: 1px solid currentColor; margin-block-end: -1px;")
        );
        assert!(STYLES.contains("border-inline: 1px solid currentColor;"));
    }

    #[test]
    fn a_same_line_or_window_heading_goes_into_the_contents_by_its_own_text() {
        let text = concat!(
            "題\n著者\n\n",
            "一　本文が続く［＃「一」は同行中見出し］\n",
            "二　別の本文［＃「二」は窓大見出し］\n",
        );
        let book = open_text(text);
        let labels: Vec<&str> = book.toc.iter().map(|item| item.label.as_str()).collect();
        // 「二」は大見出しなので、「一」の上の階層になる。名前は行全体ではなく見出しの字
        assert_eq!(labels, vec!["一", "二"]);
        let html = markup_of(&book, 0);
        assert!(
            html.contains("<p id=\"heading-0\" class=\"line\">"),
            "{html}"
        );
    }

    #[test]
    fn headings_of_the_same_level_are_siblings_and_deeper_ones_are_children() {
        let chapters = vec![Section {
            horizontal: false,
            html: String::new(),
            original_bytes: 0,
            headings: [(1, "第一部"), (2, "一章"), (2, "二章"), (1, "第二部")]
                .into_iter()
                .enumerate()
                .map(|(index, (level, label))| Heading {
                    level,
                    label: label.to_string(),
                    anchor: format!("heading-{}", index),
                })
                .collect(),
        }];
        let toc: Vec<_> = toc(&chapters)
            .into_iter()
            .map(|(label, _, depth, _)| (label, depth))
            .collect();
        assert_eq!(
            toc,
            [
                ("第一部".to_string(), 0),
                ("一章".to_string(), 1),
                ("二章".to_string(), 1),
                ("第二部".to_string(), 0),
            ]
        );
    }

    /// 識別子は、題名と著者の読み方 (見本 aozora-header.json) から決まる。読み方を変えると、
    /// 保存した記録が結び付かなくなるので、見本の `identifier` で固める
    #[test]
    fn the_identifier_of_a_text_is_the_shared_one() {
        use crate::test_vectors::{array, from_hex, string, vectors};
        let file = vectors("aozora-header");
        for case in array(&file["cases"], "cases") {
            let name = string(&case["name"], "name");
            let doc = text::parse(&text::decode(&from_hex(string(&case["hex"], "hex"))));
            assert_eq!(
                super::shared_aozora_identifier(&doc.title, &doc.author),
                string(&case["identifier"], "identifier"),
                "aozora-header.json: {name}: identifier"
            );
        }
    }
}
