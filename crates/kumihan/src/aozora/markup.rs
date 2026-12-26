//! Aozora Bunko notation → XHTML.
//!
//! The notation is plain text with three kinds of mark-up in it:
//!
//! | Written            | Means                                             |
//! | ------------------ | ------------------------------------------------- |
//! | `漢字《かんじ》`   | ruby; the base is the run of like characters before it, or the run after a `｜` |
//! | `［＃…］`         | an instruction: a heading, an indent, emphasis dots, a page break |
//! | `※［＃…］`        | a character the encoding could not hold            |
//!
//! Two properties shape the code below. An instruction may refer to text that
//! has already been written (`［＃「一」は中見出し］` names the `一` before
//! it), so a line is built with its plain text and the offsets of every
//! character kept alongside the markup - that is [`Builder`], and it is what
//! lets a span be wrapped after the fact. And an instruction may open a block
//! that later lines are inside of (`［＃ここから２字下げ］`), so the state of
//! those blocks lives across lines in [`Blocks`].
//!
//! Anything not understood is dropped rather than shown: the notation has a
//! long tail of instructions about the printed page ("here a page of the
//! original is missing") which mean nothing on screen.

use std::borrow::Cow;

mod spans;
use spans::{Builder, OpenRanges, Substrings};

/// これを超えると、字下げはレイアウトではなく穴になる。
const MAX_INDENT: usize = 20;

/// `［＃ここから２０字詰め］` の字数の上限。これを超えるものは、ページの幅より広くなる。
const MAX_MEASURE: usize = 80;

/// 割り注の 1 行の長さの上限 (割り注の字の大きさでの字数)。これを超える分は、CSS の
/// `max-inline-size: 100%` が行の幅に収めて、3 行以上に折る。
const MAX_WARICHU_LINE: usize = 60;

/// 送り仮名の注記の長さの上限。漢文の 1 字に付く送り仮名は数字。かなだけの長い注記は、
/// ほかの何かの括弧書き。
const MAX_OKURIGANA: usize = 8;

/// 前の行を見出しにする指示が効く、前の行の本文の上限 (UTF-8 のバイト数)。指示は行の全体を見出しにするので、
/// これより長い見出しは無いとみなす。上限が無いと、長い行を指す指示が多い本で、指示ごとの探しが行の長さに比例して延びる。
const MAX_RETITLED_LINE: usize = 64 * 1024;

type ImageSource<'a> = dyn FnMut(&str) -> Option<String> + 'a;

/// 作品の 1 行。ブロック要素を与えるばかりになったもの。
#[derive(Default)]
pub struct Paragraph {
    source_line: usize,
    /// 従来は見出しの指示などとして行そのものが取り除かれていた。
    omitted: bool,
    /// 以前は空行だった注記だけの行。既存の位置のため改行だけを残す。
    keep_newline_only: bool,
    pub horizontal: bool,
    /// 挿絵を表示しなかったときの行。章の区切りと、空行の改行の数を保つために使う。
    original: Option<Box<Paragraph>>,
    /// 行の XHTML。周りの要素は含まない
    inner: String,
    /// 行のただの文字。見出しの名前になり、次の行の見出しの指示はこれと突き合わせる
    pub text: String,
    /// 見出しの行なら 1・2・3
    pub heading: Option<u8>,
    /// Indent of this line alone, in characters (`［＃３字下げ］`)
    indent: isize,
    /// Indent of the block this line is in (`［＃ここから３字下げ］`)
    block_indent: usize,
    /// `［＃地付き］` または `［＃地から３字上げ］` の行末からの字数。
    align_end: Option<usize>,
    /// この行には何も書かれていない。2 つの場面の間の空き
    blank: bool,
    /// 同行見出し・窓見出しの行 (行は見出しの要素にせず、見出しの字だけを包む)
    inline_heading: bool,
    /// 目次に出す見出しの名前。同行見出し・窓見出しは行全体ではなく、見出しの字だけ
    pub heading_label: Option<String>,
    /// `［＃ここから罫囲み］` の中の行。囲みの最初と最後の行は、囲みの上と下の罫も持つ
    frame: bool,
    frame_first: bool,
    frame_last: bool,
    /// `［＃ここから２０字詰め］` の中の行の、字数 (0 なら指定なし)
    measure: usize,
}

pub enum Piece {
    Paragraph(Paragraph),
    /// `［＃改ページ］` and its relatives, which start a new chapter
    PageBreak,
}

impl Paragraph {
    pub fn omitted(&self) -> bool {
        self.omitted
    }

    pub fn original(&self) -> &Self {
        self.original.as_deref().unwrap_or(self)
    }

    /// 行が何も見せないか。文字が無いのとは違う。符号化で表せない文字だけの行は、ただの
    /// 文字は空でも、行ではある。
    pub fn is_blank(&self) -> bool {
        self.blank
    }

    /// 行を 1 つのブロック要素にしたもの。目次が指す必要があれば `id` を付ける。
    pub fn html(&self, id: Option<&str>) -> String {
        if self.keep_newline_only {
            return String::new();
        }
        let (tag, class) = match self.heading {
            _ if self.inline_heading => ("p", "line"),
            Some(1) => ("h1", "heading"),
            Some(2) => ("h2", "heading"),
            Some(3) => ("h3", "heading"),
            _ if self.is_blank() => ("p", "line blank"),
            _ => ("p", "line"),
        };
        let mut class = class.to_string();
        if self.frame {
            class.push_str(" aozora-frame");
            if self.frame_first {
                class.push_str(" aozora-frame-first");
            }
            if self.frame_last {
                class.push_str(" aozora-frame-last");
            }
        }
        let mut style = String::new();
        if self.measure > 0 {
            style.push_str(&format!("max-inline-size:{}em;", self.measure));
        }
        if self.block_indent > 0 {
            style.push_str(&format!("margin-inline-start:{}em;", self.block_indent));
        }
        if self.indent != 0 {
            style.push_str(&format!("text-indent:{}em;", self.indent));
        }
        if let Some(up) = self.align_end {
            style.push_str("text-align:end;");
            if up > 0 {
                style.push_str(&format!("margin-inline-end:{up}em;"));
            }
        }
        let style = if style.is_empty() {
            String::new()
        } else {
            format!(" style=\"{}\"", style)
        };
        let id = id.map(|id| format!(" id=\"{}\"", id)).unwrap_or_default();
        let inner = if self.blank && self.inner.is_empty() {
            "<br />"
        } else {
            &self.inner
        };
        format!("<{tag}{id} class=\"{class}\"{style}>{inner}</{tag}>")
    }
}

/// ほかと区別して組む文字の連なり。
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Style {
    /// 傍点: the dots Japanese sets beside emphasised text
    Dots {
        mark: &'static str,
        left: bool,
    },
    Line {
        kind: &'static str,
        left: bool,
    },
    Bold,
    Italic,
    TateChuYoko,
    Superscript,
    Subscript,
    SmallKana,
    Size(i8),
    Horizontal,
    Caption,
    InlineFrame,
}

impl Style {
    fn closes(self, opened: Self) -> bool {
        self.kind() == opened.kind()
    }

    /// [`closes`](Self::closes) が同じになるもの同士で等しい値。
    fn kind(self) -> Self {
        match self {
            Self::Size(steps) => Self::Size(steps.signum()),
            other => other,
        }
    }

    fn paired(self) -> bool {
        matches!(
            self,
            Self::TateChuYoko
                | Self::Size(_)
                | Self::Horizontal
                | Self::Caption
                | Self::InlineFrame
        )
    }

    fn tags(self) -> (Cow<'static, str>, &'static str) {
        let (open, close) = match self {
            Self::Dots {
                mark: "filled sesame",
                left: false,
            } => ("<em class=\"sesame\">", "</em>"),
            Self::Line {
                kind: "solid",
                left: false,
            } => ("<span class=\"underline\">", "</span>"),
            Self::Dots { mark, left } => {
                let side = if left { " aozora-dots-left" } else { "" };
                return (
                    format!("<em class='aozora-dots{side}' style='text-emphasis-style:{mark};'>")
                        .into(),
                    "</em>",
                );
            }
            Self::Line { kind, left } => {
                let side = if left { " aozora-line-left" } else { "" };
                return (
                    format!("<span class=\"aozora-line aozora-line-{kind}{side}\">").into(),
                    "</span>",
                );
            }
            Self::Bold => ("<strong>", "</strong>"),
            Self::Italic => ("<em class=\"italic\">", "</em>"),
            Self::TateChuYoko => ("<span class=\"aozora-tcy\">", "</span>"),
            Self::Superscript => ("<sup class=\"aozora-script\">", "</sup>"),
            Self::Subscript => ("<sub class=\"aozora-script\">", "</sub>"),
            Self::Horizontal => ("<span class=\"aozora-horizontal\">", "</span>"),
            Self::Caption => ("<span class=\"aozora-caption\">", "</span>"),
            Self::InlineFrame => ("<span class=\"aozora-inline-frame\">", "</span>"),
            Self::SmallKana => ("<span class=\"aozora-small-kana\">", "</span>"),
            Self::Size(steps) => {
                let percent = 100 + 14 * i16::from(steps);
                return (
                    format!("<span class=\"aozora-size\" style=\"--aozora-size:{percent}%;\">")
                        .into(),
                    "</span>",
                );
            }
        };
        (open.into(), close)
    }
}

/// 複数の行にまたがる指示が、ここまでに開いたもの。
#[derive(Default)]
struct Blocks {
    legacy: bool,
    /// 分からない注記を捨てた
    ignored: Unread,
    horizontal: bool,
    indent: usize,
    /// 折り返しの指定があれば、最初の行とは別に 2 行目からの字下げを持つ。
    wrap_indent: Option<usize>,
    heading: Option<u8>,
    align_end: Option<usize>,
    styles: Carried,
    /// `［＃ここから罫囲み］` の中。次の行が囲みの最初
    frame: bool,
    frame_first: bool,
    /// いま囲みを閉じた。呼び出し側が、その前の行に最後の印を付ける
    frame_closed: bool,
    /// `［＃ここから２０字詰め］` の字数
    measure: usize,
}

/// 次の行へ引き継ぐ、開いたままの装飾の数の上限。引き継いだ装飾は行ごとに開き直すので、
/// 上限がないと、開くだけの行が並ぶ細工した本で出力が行の数の 2 乗になる。
const MAX_CARRIED_STYLES: usize = 32;

/// 上限を超えて引き継がなかった装飾の、種類ごとの数。閉じる指示との対応を保つために数える。
/// 装飾の種類は数十しかないので、表にせず並べて持つ (行ごとに作るので、作る手間も要らないようにする)。
type Dropped = Vec<(Style, usize)>;

/// 引き継がなかった、`style` と同じ種類の装飾があれば、1 つ閉じたことにする。
fn close_dropped(dropped: &mut Dropped, style: Style) -> bool {
    let Some(at) = dropped.iter().position(|&(kind, _)| kind == style.kind()) else {
        return false;
    };
    dropped[at].1 -= 1;
    if dropped[at].1 == 0 {
        dropped.swap_remove(at);
    }
    true
}

/// 次の行へ引き継ぐ装飾。開いた順に並ぶ。
#[derive(Default)]
struct Carried {
    styles: Vec<Style>,
    /// 同じ種類の中では、`styles` にあるものより後に開いたもの。
    dropped: Dropped,
}

impl Carried {
    fn push(&mut self, style: Style) {
        // 同じ種類を引き継がなかったあとは、空きができても数えるだけにする。閉じる指示は
        // 後に開いたものから当てるので、順番が入れ替わらないようにする。
        let dropped = self
            .dropped
            .iter_mut()
            .find(|(kind, _)| *kind == style.kind());
        match dropped {
            Some((_, count)) => *count += 1,
            None if self.styles.len() < MAX_CARRIED_STYLES => self.styles.push(style),
            None => self.dropped.push((style.kind(), 1)),
        }
    }

    fn contains(&self, style: Style) -> bool {
        self.dropped.iter().any(|&(kind, _)| kind == style.kind())
            || self.styles.iter().any(|&s| style.closes(s))
    }

    /// `style` と同じ種類のうち、最後に開いたものを閉じる。
    fn close(&mut self, style: Style) {
        if close_dropped(&mut self.dropped, style) {
            return;
        }
        if let Some(at) = self.styles.iter().rposition(|&s| style.closes(s)) {
            self.styles.remove(at);
        }
    }
}

/// ここまでの部品のうち、あとの行の指示が指すもの。指示のたびに部品をさかのぼらないように覚える。
#[derive(Default)]
struct Previous {
    /// 空でない最後の行。
    filled: Option<usize>,
    /// 改行だけを残す行ではない、最後の行。
    visible: Option<usize>,
    /// `filled` の行の字の中を、何度も探すための索引。
    text: Substrings,
}

impl Previous {
    fn push(&mut self, pieces: &mut Vec<Piece>, paragraph: Paragraph) {
        if !paragraph.is_blank() {
            self.filled = Some(pieces.len());
            self.text = Substrings::default();
        }
        if !paragraph.keep_newline_only {
            self.visible = Some(pieces.len());
        }
        pieces.push(Piece::Paragraph(paragraph));
    }

    /// 囲みの最後の行 (いまある行のうち、最後のもの) に印を付ける。
    fn mark_frame_last(&self, pieces: &mut [Piece]) {
        if let Some(Piece::Paragraph(paragraph)) = self.visible.map(|at| &mut pieces[at]) {
            if paragraph.frame {
                paragraph.frame_last = true;
            }
        }
    }
}

/// 作品の行を、章を作る部品に変える。
#[cfg(test)]
pub fn convert(lines: &[String]) -> Vec<Piece> {
    convert_inner(lines, None, false).0
}

/// 挿絵や注記の対応を増やしても章の切り方と本文の位置を保つ。章の境界に使う従来の行も持つ。
#[cfg(test)]
pub fn convert_with_images(lines: &[String], images: &mut ImageSource<'_>) -> Vec<Piece> {
    convert_reporting(lines, images).0
}

/// [`convert_with_images`] と、意味の分からない注記を捨てたかどうか。
pub fn convert_reporting(lines: &[String], images: &mut ImageSource<'_>) -> (Vec<Piece>, Unread) {
    // どちらも source_line の昇順で 1 行につき高々 1 つの段落を出すので、
    // ハッシュ表を作らず先頭から突き合わせる。
    let mut originals = convert_inner(lines, None, true)
        .0
        .into_iter()
        .filter_map(|piece| match piece {
            Piece::Paragraph(paragraph) => Some(paragraph),
            Piece::PageBreak => None,
        })
        .peekable();
    let (mut illustrated, ignored) = convert_inner(lines, Some(images), false);
    for piece in &mut illustrated {
        if let Piece::Paragraph(paragraph) = piece {
            while originals
                .peek()
                .is_some_and(|orig| orig.source_line < paragraph.source_line)
            {
                originals.next();
            }
            let original = originals
                .next_if(|orig| orig.source_line == paragraph.source_line)
                .unwrap_or_else(|| Paragraph {
                    blank: true,
                    omitted: true,
                    ..Default::default()
                });
            paragraph.heading = original.heading;
            paragraph.heading_label = original.heading_label.clone();
            paragraph.original = Some(Box::new(original));
        }
    }
    (illustrated, ignored)
}

fn convert_inner(
    lines: &[String],
    mut images: Option<&mut ImageSource<'_>>,
    legacy: bool,
) -> (Vec<Piece>, Unread) {
    let mut blocks = Blocks {
        legacy,
        ..Default::default()
    };
    let mut pieces: Vec<Piece> = Vec::new();
    let mut previous = Previous::default();

    for (source_line, line) in lines.iter().enumerate() {
        if crate::cancel::is_cancelled() {
            break;
        }
        // 行に 1 つだけある指示は、その周りの行についてのもの
        if let Some(note) =
            whole_line_note(line).filter(|note| images.is_none() || illustration(note).is_none())
        {
            match block_command(&note, &mut blocks) {
                Command::PageBreak => {
                    pieces.push(Piece::PageBreak);
                    continue;
                }
                Command::Handled => {
                    // 囲みを閉じる指示は、その前の行が囲みの最後
                    if blocks.frame_closed {
                        blocks.frame_closed = false;
                        previous.mark_frame_last(&mut pieces);
                    }
                    continue;
                }
                Command::FormerBlank => {
                    if images.is_some() {
                        previous.push(
                            &mut pieces,
                            Paragraph {
                                source_line,
                                blank: true,
                                keep_newline_only: true,
                                ..Default::default()
                            },
                        );
                    }
                    continue;
                }
                Command::Text => {
                    if retitle_previous(&mut pieces, &mut previous, &note, legacy) {
                        continue;
                    }
                }
            }
        }

        let mut paragraph = inline(line, &mut blocks, &mut images);
        paragraph.source_line = source_line;
        // 自分の行の何にも合わなかった見出しの指示は、放っておくと空の見出しを残す
        if paragraph.is_blank() && paragraph.heading.is_some() {
            continue;
        }
        if blocks.frame {
            paragraph.frame = true;
            paragraph.frame_first = std::mem::take(&mut blocks.frame_first);
        }
        paragraph.measure = blocks.measure;
        previous.push(&mut pieces, paragraph);
    }

    (pieces, blocks.ignored)
}

/// `［＃「一」は中見出し］` on a line of its own names the line before it.
/// Returns whether the instruction was used up.
fn retitle_previous(
    pieces: &mut [Piece],
    previous: &mut Previous,
    note: &str,
    legacy: bool,
) -> bool {
    let Some((target, tail)) = named_target(note) else {
        return false;
    };
    if !legacy && explicit_ruby(tail.trim_start_matches(['は', 'に', 'の']), false).is_some() {
        return false;
    }
    let Some(level) = heading_level(tail) else {
        return false;
    };
    // 同行・窓の見出しは、行の中で名指した字を包むもので、前の行を見出しにはしない
    if heading_form(tail) != HeadingForm::Block {
        return false;
    }
    let Some(Piece::Paragraph(paragraph)) = previous.filled.map(|at| &mut pieces[at]) else {
        return false;
    };
    // 長すぎる行は、探さず (索引も作らず) に、字が見つからなかったときと同じにする
    if paragraph.text.len() > MAX_RETITLED_LINE || !previous.text.contains(&paragraph.text, target)
    {
        return false;
    }
    paragraph.heading = Some(level);
    true
}

// --------------------------------------------------
// 指示
// --------------------------------------------------

/// 行が指示だけでできていれば、その指示。
fn whole_line_note(line: &str) -> Option<String> {
    let trimmed = line.trim_matches(|c: char| c.is_whitespace() || c == '\u{3000}');
    let body = trimmed.strip_prefix("［＃")?.strip_suffix('］')?;
    if body.contains('］') {
        return None;
    }
    Some(body.to_string())
}

enum Command {
    PageBreak,
    /// 分かった。行には見せるものが残っていない
    Handled,
    /// 以前は空行になっていた、表示に使わない指示。
    FormerBlank,
    /// ブロックの指示ではない。行を文字として読ませる
    Text,
}

fn block_command(note: &str, blocks: &mut Blocks) -> Command {
    if matches!(note, "改ページ" | "改丁" | "改段" | "改見開き" | "改頁") {
        return Command::PageBreak;
    }

    if let Some(rest) = note.strip_prefix("ここから") {
        if !blocks.legacy && rest == "横組み" {
            blocks.horizontal = true;
        } else if rest.contains("字下げ") {
            set_block_indent(blocks, rest);
        } else if rest == "罫囲み" {
            blocks.frame = true;
            blocks.frame_first = true;
        } else if rest.ends_with("字詰め") {
            blocks.measure = number(rest).min(MAX_MEASURE);
        } else if let Some(level) = heading_level(rest) {
            blocks.heading = Some(level);
        } else if rest.contains("字上げ") || rest.starts_with("地付き") {
            blocks.align_end = Some(end_indent(rest, blocks.legacy));
        } else if let Some(style) = style_of(rest, blocks.legacy) {
            blocks.styles.push(style);
        } else {
            blocks.ignored.add_block(note);
        }
        return Command::Handled;
    }

    if note.ends_with("終わり") || note.ends_with("終り") {
        let rest = note.trim_start_matches("ここで");
        if !blocks.legacy && matches!(rest, "横組み終わり" | "横組み終り") {
            blocks.horizontal = false;
        } else if rest.contains("字下げ") || (!blocks.legacy && rest.starts_with("改行天付き"))
        {
            blocks.indent = 0;
            blocks.wrap_indent = None;
        } else if rest.starts_with("罫囲み") {
            let inline = blocks.styles.contains(Style::InlineFrame);
            if inline && (!note.starts_with("ここで") || !blocks.frame) {
                blocks.styles.close(Style::InlineFrame);
            } else if blocks.frame {
                blocks.frame = false;
                blocks.frame_closed = true;
            }
        } else if rest.starts_with("字詰め") {
            blocks.measure = 0;
        } else if rest.contains("見出し") {
            blocks.heading = None;
        } else if rest.contains("字上げ") || rest.contains("地付き") {
            blocks.align_end = None;
        } else if let Some(style) = closing_style(rest, blocks.legacy) {
            blocks.styles.close(style);
        } else {
            blocks.ignored.add_block(note);
        }
        return Command::Handled;
    }

    // The opening half of ［＃大見出し］…［＃大見出し終わり］ spread over
    // several lines. The one-line form is handled by the inline pass.
    if !note.starts_with('「') {
        if let Some(level) = heading_level(note) {
            blocks.heading = Some(level);
            return Command::Handled;
        }
        if note.ends_with("字下げ") {
            set_block_indent(blocks, note);
            return Command::Handled;
        }
        if note == "ページの左右中央" || note == "改行" {
            return Command::Handled;
        }
    }

    if !blocks.legacy {
        if note == "横組み" {
            blocks.horizontal = true;
            return Command::FormerBlank;
        }
        if let Some(style) = paired_style(note) {
            blocks.styles.push(style);
            return Command::FormerBlank;
        }
    }

    Command::Text
}

/// 見出しの置き方。`同行`・`窓` が付かなければ、行が見出しになる。
#[derive(Clone, Copy, PartialEq, Eq)]
enum HeadingForm {
    /// 行全体が見出し
    Block,
    /// `［＃「…」は同行大見出し］`: 見出しが本文と同じ行に続く
    SameLine,
    /// `［＃「…」は窓中見出し］`: 見出しが段落の頭の隅に、本文が回り込む
    Window,
}

fn heading_form(note: &str) -> HeadingForm {
    if note.contains("同行") {
        HeadingForm::SameLine
    } else if note.contains('窓') {
        HeadingForm::Window
    } else {
        HeadingForm::Block
    }
}

fn heading_level(note: &str) -> Option<u8> {
    if note.contains("終わり") || note.contains("終り") {
        return None;
    }
    if note.contains("大見出し") {
        Some(1)
    } else if note.contains("中見出し") {
        Some(2)
    } else if note.contains("小見出し") {
        Some(3)
    } else {
        None
    }
}

/// 前置きなしで範囲を開く行内注記。
fn paired_style(note: &str) -> Option<Style> {
    match note {
        "縦中横" => Some(Style::TateChuYoko),
        "横組み" => Some(Style::Horizontal),
        "キャプション" => Some(Style::Caption),
        "罫囲み" => Some(Style::InlineFrame),
        _ => size_style(note),
    }
}

/// 指定がなければ 1 段階。大きさの差は 3 段階までを画面に反映する。
fn size_style(note: &str) -> Option<Style> {
    let (prefix, sign) = if let Some(prefix) = note.strip_suffix("大きな文字") {
        (prefix, 1)
    } else {
        (note.strip_suffix("小さな文字")?, -1)
    };
    let steps = if prefix.is_empty() {
        1
    } else {
        let digits = prefix.strip_suffix("段階")?;
        if !digits.chars().all(|ch| {
            ch.is_ascii_digit()
                || matches!(ch, '０'..='９')
                || "〇一二三四五六七八九十".contains(ch)
        }) {
            return None;
        }
        number(digits).min(3)
    };
    (steps > 0).then_some(Style::Size(sign * steps as i8))
}

fn closing_style(note: &str, legacy: bool) -> Option<Style> {
    if legacy {
        return if note.contains("傍点") {
            Some(Style::Dots {
                mark: "filled sesame",
                left: false,
            })
        } else if note.contains("傍線") || note.contains("下線") {
            Some(Style::Line {
                kind: "solid",
                left: false,
            })
        } else if note.contains("太字") {
            Some(Style::Bold)
        } else if note.contains("斜体") {
            Some(Style::Italic)
        } else {
            None
        };
    }

    let note = note.strip_prefix("ここで").unwrap_or(note);
    let name = note
        .strip_suffix("終わり")
        .or_else(|| note.strip_suffix("終り"))
        .unwrap_or(note);
    if let Some(style) = paired_style(name) {
        return Some(style);
    }
    let kind = name.strip_prefix("左に").unwrap_or(name);
    let left = kind != name;
    if let Some(shape) = kind.strip_suffix("傍点") {
        let mark = match shape {
            "" | "黒ゴマ" => "filled sesame",
            "白ゴマ" => "open sesame",
            "丸" | "黒丸" => "filled circle",
            "白丸" => "open circle",
            "黒三角" => "filled triangle",
            "白三角" => "open triangle",
            "二重丸" => "\"◎\"",
            "蛇の目" => "\"◉\"",
            "ばつ" => "\"×\"",
            _ => return None,
        };
        return Some(Style::Dots { mark, left });
    }
    let line = match kind {
        "傍線" | "下線" => "solid",
        "二重傍線" | "二重下線" => "double",
        "鎖線" | "鎖傍線" => "chain",
        "破線" | "破傍線" => "dashed",
        "波線" | "波傍線" => "wavy",
        _ if name.contains("太字") => return Some(Style::Bold),
        _ if name.contains("斜体") => return Some(Style::Italic),
        _ => return None,
    };
    Some(Style::Line { kind: line, left })
}

fn style_of(note: &str, legacy: bool) -> Option<Style> {
    if note.contains("終わり") || note.contains("終り") {
        return None;
    }
    if legacy {
        return closing_style(note, legacy);
    }
    match note {
        "上付き小文字" => Some(Style::Superscript),
        "下付き小文字" => Some(Style::Subscript),
        "小書き" => Some(Style::SmallKana),
        _ => closing_style(note, legacy),
    }
}

/// 行の先頭の字下げと、指定があれば折り返しの字下げを別に読む。
fn set_block_indent(blocks: &mut Blocks, note: &str) {
    let wrap = (!blocks.legacy)
        .then(|| note.split_once("折り返して"))
        .flatten();
    if let Some((first, following)) = wrap {
        blocks.indent = count(first);
        blocks.wrap_indent = Some(count(following));
    } else {
        blocks.indent = count(note);
        blocks.wrap_indent = None;
    }
}

fn end_indent(note: &str, legacy: bool) -> usize {
    if legacy || !note.contains("字上げ") {
        0
    } else {
        count(note)
    }
}

/// 指示に書かれた字下げの字数。上限は [`MAX_INDENT`]。
fn count(note: &str) -> usize {
    number(note).min(MAX_INDENT)
}

/// 指示に書かれた数。アラビア数字か漢数字。
fn number(note: &str) -> usize {
    const KANJI: [char; 10] = ['〇', '一', '二', '三', '四', '五', '六', '七', '八', '九'];
    let mut tens = 0usize;
    let mut ones = 0usize;
    let mut seen = false;
    for ch in note.chars() {
        let digit = match ch {
            '0'..='9' => Some(ch as usize - '0' as usize),
            '０'..='９' => Some(ch as usize - '０' as usize),
            _ => KANJI.iter().position(|&k| k == ch),
        };
        if let Some(digit) = digit {
            ones = ones.saturating_mul(10).saturating_add(digit);
            seen = true;
            continue;
        }
        if ch == '十' {
            tens = if ones == 0 { 1 } else { ones };
            ones = 0;
            seen = true;
            continue;
        }
        if seen {
            break;
        }
    }
    tens.saturating_mul(10).saturating_add(ones)
}

// --------------------------------------------------
// 1 行
// --------------------------------------------------

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

pub(super) fn attribute(text: &str) -> String {
    escape(text).replace('"', "&quot;").replace('\'', "&#39;")
}

/// 画像の注記だけを読む。外字 (`※［＃…］`) は別の経路を通る。
/// 大きさの指定は表示の制約には使わず、リーダーのページの枠に合わせる。
pub(super) fn illustration(note: &str) -> Option<(&str, Option<&str>)> {
    let body = note.strip_suffix("）入る")?;
    let (caption, details) = match body
        .strip_prefix("挿絵（")
        .or_else(|| body.strip_prefix("図（"))
        .or_else(|| body.strip_prefix("写真（"))
    {
        Some(details) => (None, details),
        None => {
            let (caption, details) = body
                .strip_prefix('「')?
                .rsplit_once("」のキャプション付きの図（")?;
            (Some(caption), details)
        }
    };
    let name = details.split_once('、').map_or(details, |(name, _)| name);
    Some((name, caption))
}

fn image_markup(note: &str, images: &mut ImageSource<'_>) -> Option<String> {
    let (name, caption) = illustration(note)?;
    let kind = if note.starts_with("写真（") {
        "写真"
    } else {
        "挿絵"
    };
    let label = caption
        .map(str::to_string)
        .unwrap_or_else(|| format!("［{kind}：{name}］"));
    // キャプションと代わりの文字は CSS の content で出す。本文に文字ノードを足すと、
    // この注記より後ろの読書位置・しおり・マーカーが、以前と別の文字を指してしまう。
    let image = images(name).map(|src| {
        format!(
            "<img class=\"aozora-illustration\" src=\"{}\" alt=\"{}\" />",
            attribute(&src),
            attribute(&label)
        )
    });
    Some(match image {
        Some(image) => match caption {
            Some(caption) => format!("{image}<span class=\"aozora-image-label\" role=\"img\" aria-label=\"{0}\" data-label=\"{0}\"></span>", attribute(caption)),
            None => image,
        },
        None => format!("<span class=\"aozora-image-label\" role=\"img\" aria-label=\"{0}\" data-label=\"{0}\"></span>", attribute(&label)),
    })
}

/// 行を読みながら決まる、行についてのすべて。
#[derive(Default)]
struct Flags {
    legacy: bool,
    heading: Option<u8>,
    /// 同行見出し・窓見出し: 見出しの字だけを包み、行は本文のまま
    inline_heading: bool,
    heading_label: Option<String>,
    indent: usize,
    align_end: Option<usize>,
    /// Emphasis opened part-way through this line by `［＃ここから…］`,
    /// with the character it started at
    opened: OpenRanges,
    /// 前の行までに開いて、引き継がなかった装飾
    dropped: Dropped,
    /// この行で捨てた、組版の指示の注記
    ignored: Unread,
    /// `［＃割り注］` を開いて、まだ閉じていないもの
    warichu: Option<Warichu>,
}

/// 開いている割り注。始まりの文字と、その中の `［＃改行］` の位置。
struct Warichu {
    from: usize,
    breaks: Vec<usize>,
}

impl Warichu {
    /// 割り注の 1 行の長さ (字数)。`［＃改行］` があれば、いちばん長い行。無ければ、全体を 2 行に分ける。
    fn line_length(&self, to: usize) -> usize {
        if self.breaks.is_empty() {
            return (to - self.from).div_ceil(2);
        }
        let mut edges = vec![self.from];
        edges.extend(self.breaks.iter().copied());
        edges.push(to);
        edges
            .windows(2)
            .map(|pair| pair[1] - pair[0])
            .max()
            .unwrap_or(1)
    }
}

/// 割り注を閉じる。中の文字が無ければ、何も包まない。
fn close_warichu(builder: &mut Builder<'_>, warichu: Warichu) {
    let to = builder.len();
    if warichu.from >= to {
        return;
    }
    builder.wrap(
        warichu.from,
        to,
        &format!(
            "<span class=\"aozora-warichu\" style=\"inline-size:{}em;\">",
            warichu.line_length(to).clamp(1, MAX_WARICHU_LINE)
        ),
        "</span>",
    );
}

/// 行を左から読んだ 1 かたまり。
enum Token {
    /// ルビの親文字の始まり (`｜`)
    Bar,
    /// `《…》` の読み
    Ruby(String),
    /// ただの文字
    Char(char),
    /// `※［＃…］` の中
    Gaiji(String),
    /// `［＃…］` の中
    Note(String),
}

struct Tokens<'a> {
    chars: &'a [char],
    index: usize,
    // 閉じる記号（`》`・`］`）が見つからなかった位置。これ以降から探しても見つからないので、
    // 閉じない記号が並ぶ行でも、記号ごとに行の終わりまで走査し直さない。
    no_ruby_close: Missing,
    no_note_close: Missing,
}

impl<'a> Tokens<'a> {
    fn new(chars: &'a [char]) -> Self {
        Tokens {
            chars,
            index: 0,
            no_ruby_close: Missing::default(),
            no_note_close: Missing::default(),
        }
    }
}

impl<'a> Tokens<'a> {
    /// 次の記号の手前まで進めて、そこまでのただの字を返す。ほとんどの字はここで読めるので、
    /// 1 字ずつ [`Token`] にする手間が無い。
    #[inline]
    fn plain_run(&mut self) -> &'a [char] {
        let rest = &self.chars[self.index..];
        let length = rest
            .iter()
            .position(|&ch| matches!(ch, '｜' | '|' | '《' | '※' | '［'))
            .unwrap_or(rest.len());
        self.index += length;
        &rest[..length]
    }
}

impl Iterator for Tokens<'_> {
    type Item = Token;

    #[inline]
    fn next(&mut self) -> Option<Token> {
        let chars = self.chars;
        let index = self.index;
        let ch = *chars.get(index)?;
        let (token, next) = match ch {
            '｜' | '|' => (Token::Bar, index + 1),
            '《' => match self.no_ruby_close.find(chars, index + 1, '》') {
                Some(end) => (Token::Ruby(chars[index + 1..end].iter().collect()), end + 1),
                None => (Token::Char(ch), index + 1),
            },
            // ※ は符号化で表せない文字の印で、記法が自分の記号をそのまま書くのにも使う。
            '※' => {
                if let Some((note, next)) = note_at(chars, index + 1, &mut self.no_note_close) {
                    (Token::Gaiji(note), next)
                } else {
                    match chars.get(index + 1) {
                        Some(&mark @ ('《' | '》' | '［' | '］' | '｜')) => {
                            (Token::Char(mark), index + 2)
                        }
                        _ => (Token::Char(ch), index + 1),
                    }
                }
            }
            '［' => match note_at(chars, index, &mut self.no_note_close) {
                Some((note, next)) => (Token::Note(note), next),
                None => (Token::Char(ch), index + 1),
            },
            _ => (Token::Char(ch), index + 1),
        };
        self.index = next;
        Some(token)
    }
}

/// 字を名指しする指示 (`「…」は…`) を、名指しする字と残りに分ける。
fn named_target(note: &str) -> Option<(&str, &str)> {
    note.strip_prefix('「')?.split_once('」')
}

/// 行の指示が名指しする字のすべて。
fn named_targets(chars: &[char]) -> impl Iterator<Item = String> + '_ {
    Tokens::new(chars).filter_map(|token| match token {
        Token::Note(note) => named_target(&note).map(|(target, _)| target.to_string()),
        _ => None,
    })
}

/// Convert one line. `blocks` is taken by value and given back because a
/// `［＃ここから傍点］` written in the middle of a line, rather than on a
/// line of its own, goes on applying to the lines that follow it.
fn inline(line: &str, blocks: &mut Blocks, images: &mut Option<&mut ImageSource<'_>>) -> Paragraph {
    let chars: Vec<char> = line.chars().collect();
    let mut builder = Builder::new(&chars);
    let mut flags = Flags {
        legacy: blocks.legacy,
        ..Default::default()
    };
    flags.dropped = std::mem::take(&mut blocks.styles.dropped);
    // ブロックの傍点は行ごとに開き直す。マークアップは、行に与える要素の内側に
    // 入れ子にしなければならないため。
    blocks.styles.styles.retain(|&style| {
        if style.paired() {
            flags.opened.push(style, 0);
            false
        } else {
            builder.raw(&style.tags().0);
            true
        }
    });

    flags.opened.end_carried();

    let mut ruby_base: Option<usize> = None;
    let mut tokens = Tokens::new(&chars);
    loop {
        for &ch in tokens.plain_run() {
            builder.text(ch);
        }
        let Some(token) = tokens.next() else { break };
        match token {
            Token::Bar => ruby_base = Some(builder.len()),
            Token::Ruby(reading) => {
                let from = ruby_base
                    .take()
                    .unwrap_or_else(|| builder.ruby_base_start());
                builder.wrap_ruby(
                    from,
                    builder.len(),
                    "<ruby>",
                    &format!("<rt>{}</rt></ruby>", escape(&reading)),
                );
            }
            Token::Char(ch) => builder.text(ch),
            Token::Gaiji(note) => match gaiji(&note) {
                Gaiji::Text(text) => text.chars().for_each(|ch| builder.text(ch)),
                Gaiji::Described(html) => builder.content(&html),
            },
            Token::Note(note) => {
                if let Some(html) = images
                    .as_mut()
                    .and_then(|images| image_markup(&note, *images))
                {
                    builder.content(&html);
                } else {
                    apply_note(&mut builder, &note, &mut flags);
                }
            }
        }
    }

    // この行で開いて閉じていない傍点は、行の終わりで閉じ、次の行で開き直す。自分の
    // 行にあるブロックの指示なら、そうしたはずのこと。
    let (still_open, carried) = flags.opened.into_vec();
    for &(style, from) in still_open.iter().rev() {
        let (open, close) = style.tags();
        builder.wrap(from, builder.len(), &open, close);
    }

    if let Some(warichu) = flags.warichu.take() {
        close_warichu(&mut builder, warichu);
    }

    for style in blocks.styles.styles.iter().rev() {
        builder.raw(style.tags().1);
    }
    blocks.ignored.append(flags.ignored);
    // 前の行から引き継いだものはそのまま残し、この行で開いたものは上限まで足す。
    blocks.styles.dropped = flags.dropped;
    let (kept, opened) = still_open.split_at(carried);
    blocks
        .styles
        .styles
        .extend(kept.iter().map(|&(style, _)| style));
    for &(style, _) in opened {
        blocks.styles.push(style);
    }

    let text = builder.plain_text();
    let block_indent = blocks.wrap_indent.unwrap_or(blocks.indent);
    // 余白ですべての行を下げ、最初の行だけ text-indent で指定の位置に戻す。
    let indent = flags.indent as isize + blocks.indent as isize - block_indent as isize;
    let filled = builder.filled();
    Paragraph {
        source_line: 0,
        omitted: false,
        keep_newline_only: false,
        horizontal: blocks.horizontal,
        original: None,
        inner: if filled {
            builder.into_html()
        } else {
            String::new()
        },
        text,
        heading: flags.heading.or(blocks.heading),
        indent,
        block_indent,
        align_end: flags.align_end.or(blocks.align_end),
        blank: !filled,
        inline_heading: flags.inline_heading,
        heading_label: flags.heading_label,
        frame: false,
        frame_first: false,
        frame_last: false,
        measure: 0,
    }
}

/// `index` から始まる指示と、その終わり。
fn note_at(chars: &[char], index: usize, missing: &mut Missing) -> Option<(String, usize)> {
    if chars.get(index) != Some(&'［') || chars.get(index + 1) != Some(&'＃') {
        return None;
    }
    let end = missing.find(chars, index + 2, '］')?;
    Some((chars[index + 2..end].iter().collect(), end + 1))
}

/// 1 行の中で、ある記号が見つからなかった最初の位置。記号がその位置より後ろになければ、
/// それより後ろから探しても見つからないので、走査をやめて「ない」を返す。
struct Missing(usize);

impl Default for Missing {
    fn default() -> Self {
        Missing(usize::MAX)
    }
}

impl Missing {
    fn find(&mut self, chars: &[char], from: usize, needle: char) -> Option<usize> {
        if from >= self.0 {
            return None;
        }
        let found = find(chars, from, needle);
        if found.is_none() {
            self.0 = from;
        }
        found
    }
}

fn find(chars: &[char], from: usize, needle: char) -> Option<usize> {
    chars
        .iter()
        .skip(from)
        .position(|&c| c == needle)
        .map(|at| at + from)
}

/// 漢文の訓点。字の前に置いた (書いた) ものではなく、直前の字についての印。
enum Kunten<'a> {
    /// 返り点。`レ`・`一`・`二レ` など
    Kaeri(&'a str),
    /// 送り仮名。`（ム）` の括弧の中
    Okurigana(&'a str),
}

/// 返り点の注記 (`［＃レ］`・`［＃一レ］`・`［＃上］`) と、送り仮名の注記 (`［＃（ム）］`)。
/// 返り点は、順序の印 (一二三四・上中下・甲乙丙丁・天地人) が 1 つと、あれば `レ`、または `レ`
/// だけ。送り仮名は、かなだけを括弧で囲んだもの (漢字の入ったものは別の注記)。
fn kunten(note: &str) -> Option<Kunten<'_>> {
    const ORDER: &str = "一二三四上中下甲乙丙丁天地人";
    let mut chars = note.chars();
    let first = chars.next()?;
    let rest = chars.as_str();
    if (ORDER.contains(first) && (rest.is_empty() || rest == "レ"))
        || (first == 'レ' && rest.is_empty())
    {
        return Some(Kunten::Kaeri(note));
    }
    let inner = note.strip_prefix('（')?.strip_suffix('）')?;
    let kana = inner.chars().all(|c| {
        matches!(c, '\u{3041}'..='\u{3096}' | '\u{30a1}'..='\u{30fa}' | 'ー' | '・' | '゛' | '゜')
    });
    ((1..=MAX_OKURIGANA).contains(&inner.chars().count()) && kana)
        .then_some(Kunten::Okurigana(inner))
}

/// 名指しのルビの向きと読み。本文と同じく、読みはマークアップに入れるときにエスケープする。
fn explicit_ruby(tail: &str, legacy: bool) -> Option<(&'static str, &str)> {
    let (open, reading) = if let Some(reading) = tail.strip_prefix("左に「") {
        ("<ruby class=\"aozora-ruby-left\">", reading)
    } else if !legacy {
        ("<ruby>", tail.strip_prefix("右に「")?)
    } else {
        return None;
    };
    let reading = reading.strip_suffix("」のルビ")?;
    (!reading.is_empty() && !reading.contains('」')).then_some((open, reading))
}

fn wrap_explicit_ruby(builder: &mut Builder<'_>, target: &str, open: &str, reading: &str) {
    if let Some((from, to)) = builder.find_last(target) {
        // WebKit はルビを入れ子にすると片側しか描かない。すでにある読みを保つ。
        if !builder.is_in_ruby(from, to) {
            builder.wrap_ruby(
                from,
                to,
                open,
                &format!("<rt>{}</rt></ruby>", escape(reading)),
            );
        }
    }
}

fn apply_note(builder: &mut Builder<'_>, note: &str, flags: &mut Flags) {
    // 割り注。2 行に分けた小さな字を行の中に入れる。閉じ忘れは行の終わりで閉じる
    if note == "割り注" {
        flags.warichu.get_or_insert(Warichu {
            from: builder.len(),
            breaks: Vec::new(),
        });
        return;
    }
    if note == "割り注終わり" || note == "割り注終り" {
        if let Some(warichu) = flags.warichu.take() {
            close_warichu(builder, warichu);
        }
        return;
    }
    // 訓点は、字の間に置く、文字を持たない印。CSS の `::after` で字の横に描く (文字のノードを
    // 足すと、読書位置・検索・コピーに混ざる)
    if let Some(kunten) = kunten(note) {
        let (class, text) = match kunten {
            Kunten::Kaeri(text) => ("aozora-kaeri", text),
            Kunten::Okurigana(text) => ("aozora-okuri", text),
        };
        builder.raw(&format!(
            "<span class=\"{class}\" data-kunten=\"{}\"></span>",
            attribute(text)
        ));
        return;
    }
    if !flags.legacy {
        if let Some(style) = paired_style(note) {
            flags.opened.push(style, builder.len());
            return;
        }
    }
    // 自分の行にあればブロックを開いて閉じる指示を、行の途中に書いたもの
    if let Some(rest) = note.strip_prefix("ここから") {
        if let Some(style) = style_of(rest, flags.legacy) {
            flags.opened.push(style, builder.len());
        } else {
            flags.ignored.add_block(note);
        }
        return;
    }
    if note.ends_with("終わり") || note.ends_with("終り") {
        if let Some(style) = closing_style(note, flags.legacy) {
            // この行で開いたもの、引き継がなかったもの、引き継いだものの順に閉じる。
            // 行の中で閉じられるのは、対で書く指示だけが引き継ぎの分まで。
            let dropped = !flags.opened.opened_in_line(style)
                && style.paired()
                && close_dropped(&mut flags.dropped, style);
            if !dropped {
                if let Some(from) = flags.opened.close(style) {
                    let (open, close) = style.tags();
                    builder.wrap(from, builder.len(), &open, close);
                }
            }
        } else {
            flags.ignored.add_block(note);
        }
        return;
    }

    // ［＃「…」は…］ and ［＃「…」に…］ name text already written
    if let Some((target, tail)) = named_target(note) {
        let tail = tail.trim_start_matches(['は', 'に', 'の']);
        // 名指しの読みの中に「見出し」などが書かれていても、読みとして扱う。
        if !flags.legacy {
            if let Some((open, reading)) = explicit_ruby(tail, false) {
                wrap_explicit_ruby(builder, target, open, reading);
                return;
            }
        }
        // 大・中・小の無い `窓見出し`・`同行見出し` は中見出しとして扱う
        let level = heading_level(tail).or_else(|| {
            (heading_form(tail) != HeadingForm::Block
                && tail.contains("見出し")
                && !tail.contains("終わり"))
            .then_some(2)
        });
        if let Some(level) = level {
            match heading_form(tail) {
                HeadingForm::Block => flags.heading = Some(level),
                form => {
                    // 見出しの字だけを包む。行は本文のまま、目次には見出しの字を出す
                    if let Some((from, to)) = builder.find_last(target) {
                        let class = if form == HeadingForm::Window {
                            "aozora-window-heading"
                        } else {
                            "aozora-inline-heading"
                        };
                        builder.wrap(
                            from,
                            to,
                            &format!("<span class=\"{class}\" data-level=\"{level}\">"),
                            "</span>",
                        );
                        flags.heading = Some(level);
                        flags.inline_heading = true;
                        flags.heading_label = Some(target.to_string());
                    }
                }
            }
        } else if let Some((open, reading)) = explicit_ruby(tail, flags.legacy) {
            wrap_explicit_ruby(builder, target, open, reading);
        } else if let Some(style) = style_of(tail, flags.legacy) {
            let (open, close) = style.tags();
            builder.wrap_last(target, &open, close);
        } else {
            flags.ignored.add(note);
        }
        return;
    }
    if let Some(level) = heading_level(note) {
        flags.heading = Some(level);
        return;
    }
    if note.ends_with("字下げ") {
        flags.indent = count(note);
        return;
    }
    if note.starts_with("地付き") || note.contains("字上げ") {
        flags.align_end = Some(end_indent(note, flags.legacy));
        return;
    }
    if note == "改行" {
        if let Some(warichu) = flags.warichu.as_mut() {
            warichu.breaks.push(builder.len());
        }
        builder.content("<br />");
    } else {
        // ほかは、分からない注記。
        flags.ignored.add(note);
    }
}

/// 読めずに捨てた、組版の指示の注記。同じ文は 1 回だけ、出た順に持つ。
#[derive(Default)]
pub struct Unread(Vec<String>);

/// [`Unread`] が持つ数の上限。警告の一覧の上限より 1 つ多く、超えたことが分かる。
const MAX_UNREAD_NOTES: usize = 257;

/// [`Unread`] が持つ 1 つの注記の字数の上限。
const MAX_UNREAD_CHARS: usize = 1_024;

/// 組版の指示に出る語。これを含まない分からない注記は、印刷したページについてのもので、
/// 見せるものは無い。
const LAYOUT_WORDS: &[&str] = &[
    "字下げ",
    "字詰め",
    "字上げ",
    "字間",
    "行間",
    "地付き",
    "地から",
    "天から",
    "天付き",
    "折り返",
    "中央",
    "段組",
    "横組",
    "横書",
    "縦中横",
    "割り注",
    "罫",
    "囲み",
    "窓",
    "見出し",
    "傍点",
    "傍線",
    "波線",
    "二重線",
    "太字",
    "斜体",
    "ゴシック",
    "イタリック",
    "大きな文字",
    "小さな文字",
    "大きい文字",
    "小さい文字",
    "文字サイズ",
    "小書き",
    "上付き",
    "下付き",
    "キャプション",
];

impl Unread {
    /// 1 つの指示。組版の語が無ければ、何もしない。
    fn add(&mut self, note: &str) {
        if LAYOUT_WORDS.iter().any(|word| note.contains(word)) {
            self.add_block(note);
        }
    }

    /// `ここから…`・`…終わり` の指示。形から組版の指示と分かる。
    fn add_block(&mut self, note: &str) {
        if self.0.len() >= MAX_UNREAD_NOTES || is_remark(note) {
            return;
        }
        let end = note
            .char_indices()
            .nth(MAX_UNREAD_CHARS)
            .map_or(note.len(), |(at, _)| at);
        let note = &note[..end];
        if !self.0.iter().any(|held| held == note) {
            self.0.push(note.to_string());
        }
    }

    fn append(&mut self, other: Unread) {
        for note in other.0 {
            self.add_block(&note);
        }
    }

    pub fn notes(&self) -> &[String] {
        &self.0
    }
}

/// 底本の字についての断り書きで、表示に使う指示ではないもの。
fn is_remark(note: &str) -> bool {
    ["ママ", "底本", "注記", "入力者"]
        .iter()
        .any(|word| note.contains(word))
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Kind {
    Kanji,
    Hiragana,
    Katakana,
    Latin,
    Other,
}

fn kind_of(ch: char) -> Kind {
    match ch {
        '\u{3005}' | '\u{3006}' | '\u{303b}' => Kind::Kanji, // 々〆〻
        '\u{3400}'..='\u{4dbf}'
        | '\u{4e00}'..='\u{9fff}'
        | '\u{f900}'..='\u{faff}'
        | '\u{20000}'..='\u{2ffff}' => Kind::Kanji,
        '\u{3041}'..='\u{309f}' => Kind::Hiragana,
        '\u{30a0}'..='\u{30ff}' | '\u{ff66}'..='\u{ff9f}' => Kind::Katakana,
        'a'..='z' | 'A'..='Z' | '0'..='9' => Kind::Latin,
        '\u{ff21}'..='\u{ff3a}' | '\u{ff41}'..='\u{ff5a}' | '\u{ff10}'..='\u{ff19}' => Kind::Latin,
        _ => Kind::Other,
    }
}

/// 符号化の外の文字。指示は、コードポイントや JIS X 0213 の面区点を持つこともあれば、
/// 文字の組み立て方の説明だけのこともある。
///
/// 字に直せたときは、ただの文字として返す (ルビや傍点の対象にでき、見出しの名前にも入る)。
/// 直せなければ説明をそのまま見せる。
enum Gaiji {
    Text(String),
    Described(String),
}

fn gaiji(note: &str) -> Gaiji {
    if let Some(ch) = code_point(note) {
        return Gaiji::Text(ch.to_string());
    }
    if let Some(text) = jis_code(note) {
        return Gaiji::Text(text);
    }
    if let Some(rest) = note.strip_prefix('「') {
        if let Some((description, _)) = rest.split_once('」') {
            return Gaiji::Described(format!(
                "<span class=\"gaiji\">{}</span>",
                escape(description)
            ));
        }
    }
    Gaiji::Described("〓".to_string())
}

fn code_point(note: &str) -> Option<char> {
    let at = note.find("U+")?;
    let hex: String = note[at + 2..]
        .chars()
        .take_while(|c| c.is_ascii_hexdigit())
        .collect();
    char::from_u32(u32::from_str_radix(&hex, 16).ok()?)
}

/// `第3水準1-94-42`・`第4水準2-14-6`・`1-2-22` の面区点 (JIS X 0213) を字にする。
/// 説明 (`「魚＋完」、`) の後ろだけを読む。説明に数が入っていても、ページと行 (`49-5`) が
/// 後ろに付いても、3 つの数の並びだけを面区点とする。
fn jis_code(note: &str) -> Option<String> {
    let after = match note.strip_prefix('「') {
        Some(rest) => rest.split_once('」')?.1,
        None => note.split_once('、')?.1,
    };
    let chars: Vec<char> = after.chars().collect();
    let mut at = 0;
    while at < chars.len() {
        if chars[at].is_ascii_digit() && (at == 0 || !matches!(chars[at - 1], '0'..='9' | '-')) {
            let mut numbers = Vec::new();
            let mut end = at;
            loop {
                let start = end;
                while end < chars.len() && chars[end].is_ascii_digit() {
                    end += 1;
                }
                numbers.push(chars[start..end].iter().collect::<String>());
                if numbers.len() < 3
                    && chars.get(end) == Some(&'-')
                    && chars.get(end + 1).is_some_and(char::is_ascii_digit)
                {
                    end += 1;
                } else {
                    break;
                }
            }
            if numbers.len() == 3 {
                let [plane, row, cell] = [&numbers[0], &numbers[1], &numbers[2]];
                return lookup_jis(plane.parse().ok()?, row.parse().ok()?, cell.parse().ok()?);
            }
            at = end;
        } else {
            at += 1;
        }
    }
    None
}

/// 面・区・点から字 (1 つか、結合文字との 2 つ) を引く。表に無ければ None。
fn lookup_jis(plane: usize, row: usize, cell: usize) -> Option<String> {
    use super::jisx0213::{PAIRS, PAIR_FLAG, PLANE1, PLANE2};
    if !(1..=94).contains(&row) || !(1..=94).contains(&cell) {
        return None;
    }
    let table = match plane {
        1 => &PLANE1,
        2 => &PLANE2,
        _ => return None,
    };
    let value = table[(row - 1) * 94 + (cell - 1)];
    if value == 0 {
        None
    } else if value & PAIR_FLAG != 0 {
        PAIRS[(value & !PAIR_FLAG) as usize]
            .iter()
            .map(|&code| char::from_u32(code))
            .collect()
    } else {
        char::from_u32(value).map(String::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn illustrated(line: &str, found: bool) -> String {
        let pieces = convert_with_images(&[line.to_string()], &mut |_| {
            found.then(|| "book-resource://localhost/token/fig.png".to_string())
        });
        match &pieces[0] {
            Piece::Paragraph(paragraph) => paragraph.html(None),
            _ => panic!("paragraph"),
        }
    }

    #[test]
    fn illustrations_and_figures_become_images_and_captions_have_no_text_nodes() {
        for note in [
            "挿絵（fig01.png）入る",
            "図（fig01.png）入る",
            "図（fig01.png、横321×縦456）入る",
        ] {
            assert_eq!(illustrated(&format!("前［＃{note}］後"), true),
                "<p class=\"line\">前<img class=\"aozora-illustration\" src=\"book-resource://localhost/token/fig.png\" alt=\"［挿絵：fig01.png］\" />後</p>");
        }
        let html = illustrated(
            "［＃「山と川」のキャプション付きの図（fig02.png、横321×縦456）入る］",
            true,
        );
        assert!(html.contains("alt=\"山と川\""));
        assert!(html.contains("data-label=\"山と川\"></span>"));
        assert!(!html.contains(">山と川<"));
        let html = illustrated(
            "［＃「山（春）と「川」」のキャプション付きの図（fig（01）.png）入る］",
            true,
        );
        assert!(html.contains("data-label=\"山（春）と「川」\""));
        assert!(illustrated("［＃挿絵（中見出し.png）入る］", true).contains("<img "));
    }

    #[test]
    fn unavailable_illustrations_use_an_escaped_label_and_gaiji_keep_their_own_path() {
        let html = illustrated("前［＃挿絵（bad\"<&'.png）入る］後", false);
        assert!(!html.contains("<img"));
        assert!(html.contains("data-label=\"［挿絵：bad&quot;&lt;&amp;&#39;.png］\""));
        let html = illustrated(
            "［＃「説明\"<&'」のキャプション付きの図（none.png）入る］",
            false,
        );
        assert!(html.contains("data-label=\"説明&quot;&lt;&amp;&#39;\""));
        assert_eq!(
            illustrated("※［＃「魚＋完」、fig01.png］", true),
            "<p class=\"line\"><span class=\"gaiji\">魚＋完</span></p>"
        );
        let pieces = convert_with_images(&["［＃図（x.png）入る］".into()], &mut |_| {
            Some("x\"<&'".into())
        });
        let Piece::Paragraph(p) = &pieces[0] else {
            panic!("paragraph")
        };
        assert!(p.html(None).contains("src=\"x&quot;&lt;&amp;&#39;\""));
    }

    #[test]
    fn photographs_use_the_illustration_lookup_and_standalone_captions_keep_their_text() {
        let photo = "前［＃写真（a.jpg）入る］後";
        let html = illustrated(photo, true);
        assert!(html.contains("<img class=\"aozora-illustration\""));
        assert!(html.contains("alt=\"［写真：a.jpg］\""));
        assert_eq!(readable_text(&html), "前後");
        let html = illustrated("前［＃写真（../a.jpg）入る］後", false);
        assert!(html.contains("data-label=\"［写真：../a.jpg］\""));
        assert_eq!(readable_text(&html), "前後");

        let html = one("前［＃キャプション］写真の説明［＃キャプション終わり］後");
        assert!(html.contains("<span class=\"aozora-caption\">写真の説明</span>"));
        assert_eq!(readable_text(&html), "前写真の説明後");
        let lines = lines_html(&[
            "［＃キャプション］",
            "写真の説明",
            "［＃キャプション終わり］",
            "その後",
        ]);
        assert!(lines[0].contains("<span class=\"aozora-caption\">写真の説明</span>"));
        assert_eq!(lines[1], one("その後"));
    }

    fn one(line: &str) -> String {
        let pieces = convert(&[line.to_string()]);
        match pieces.into_iter().next() {
            Some(Piece::Paragraph(paragraph)) => paragraph.html(None),
            _ => String::new(),
        }
    }

    #[test]
    fn a_line_of_unclosed_marks_is_converted_in_linear_time() {
        for (mark, closed, count) in [
            ("※［＃", "※［＃］", 50_000),
            ("［＃", "［＃］", 15_000),
            ("《", "《》", 200_000),
        ] {
            assert_costs_like_closed_marks(mark, closed, count, one);
        }
        // 親文字から始まるルビは閉じているので、大きさを変えて確かめる。
        // 小さい方の測定（3 回の変換の合計）は、手元のデバッグビルドで 100 ミリ秒ほどになる。
        crate::test_scaling::assert_not_quadratic("親文字の始まるルビ", 40_000, |n| {
            let line = "｜漢《かん》".repeat(n);
            crate::test_scaling::repeat_timed(3, || time_of(&line, one))
        });
    }

    /// 閉じない記号を後ろに探し続けると 2 乗になることは、この確かめで落ちる。
    #[test]
    #[should_panic(expected = "平らな入力の")]
    fn searching_the_rest_of_the_line_for_each_mark_is_caught() {
        assert_costs_like_closed_marks("※［＃", "※［＃］", 10_000, |line| {
            let found = line
                .match_indices('［')
                .filter(|(at, _)| line[*at..].contains('］'))
                .count();
            found.to_string()
        });
    }

    /// `mark` を `count` 回並べた行の変換が、同じ数の閉じた記号 `closed` の行の変換の 4 倍未満で済むことを確かめる。
    ///
    /// 大きさの違う行の時間を比べると、混んだマシンでは大きい行だけがキャッシュに入らず、比が上限を超える。
    /// 同じくらいの大きさの行どうしなら、キャッシュや確保の影響は両方に掛かる。
    /// 閉じない記号のたびに行の終わりまで探すような 2 乗の処理は、閉じた記号の行では起きないので、比に出る。
    fn assert_costs_like_closed_marks(
        mark: &str,
        closed: &str,
        count: usize,
        convert_line: impl Fn(&str) -> String,
    ) {
        let (line, flat) = (mark.repeat(count), closed.repeat(count));
        crate::test_scaling::assert_within_factor(
            &format!("閉じない記号 {mark}"),
            4.0,
            || time_of(&line, &convert_line),
            || time_of(&flat, &convert_line),
        );
    }

    fn time_of(line: &str, convert_line: impl Fn(&str) -> String) -> std::time::Duration {
        let start = crate::test_scaling::Stopwatch::start();
        let html = convert_line(line);
        let took = start.elapsed();
        assert!(!html.is_empty());
        took
    }

    #[test]
    fn notes_and_ruby_reach_text_far_back_in_a_long_line() {
        let gap = "あ".repeat(300);
        let bouten = |text: &str| format!("<em class=\"sesame\">{text}</em>");
        // 遠くの字を包み、その内側と外側をさらに包む。
        assert_eq!(
            one(&format!(
                "前の言葉{gap}［＃「言葉」に傍点］［＃「の言葉」に傍点］［＃「前」に傍点］"
            )),
            one("前の言葉［＃「言葉」に傍点］［＃「の言葉」に傍点］［＃「前」に傍点］")
                .replace("</p>", &format!("{gap}</p>"))
        );
        // 最後の出現を包む。
        assert!(one(&format!("甲乙{gap}甲乙{gap}［＃「甲乙」に傍点］"))
            .contains(&format!("甲乙{gap}{}{gap}", bouten("甲乙"))));
        // 長い親文字の列のルビ。
        let base = "漢".repeat(300);
        assert!(one(&format!("あ{base}《かん》"))
            .contains(&format!("あ<ruby>{base}<rt>かん</rt></ruby>")));
    }

    fn lines_of(lines: &[&str]) -> Vec<String> {
        let lines: Vec<String> = lines.iter().map(|line| line.to_string()).collect();
        convert(&lines)
            .into_iter()
            .filter_map(|piece| match piece {
                Piece::Paragraph(paragraph) => Some(paragraph.html(None)),
                Piece::PageBreak => None,
            })
            .collect()
    }

    #[test]
    fn only_a_limited_number_of_open_styles_carry_to_the_next_line() {
        let bold = |count: usize, text: &str| {
            format!(
                "<p class=\"line\">{}{text}{}</p>",
                "<strong>".repeat(count),
                "</strong>".repeat(count)
            )
        };
        let open = "［＃ここから太字］";
        let close = "［＃ここで太字終わり］";
        for (opened, carried) in [(32, 32), (33, 32)] {
            let mut lines = vec![open; opened];
            lines.push("甲");
            assert_eq!(lines_of(&lines), [bold(carried, "甲")]);
            // 閉じる指示は、引き継がなかったものから当てる。
            lines.extend(std::iter::repeat_n(close, opened - 1));
            lines.push("乙");
            lines.push(close);
            lines.push("丙");
            assert_eq!(
                lines_of(&lines),
                [bold(carried, "甲"), bold(1, "乙"), bold(0, "丙")]
            );
        }

        // 別の種類を閉じて空きができても、超えた種類の順は入れ替わらない。
        let mut lines = vec!["［＃ここから斜体］"];
        lines.extend([open; 32]);
        lines.extend(["［＃ここで斜体終わり］", open, close, close, "甲"]);
        assert_eq!(lines_of(&lines), [bold(31, "甲")]);
    }

    #[test]
    fn a_style_that_is_not_carried_still_pairs_with_its_closing_note() {
        // 行の中で開いた 33 個目は、その行では出して、次の行へは引き継がない。
        let mut lines = vec!["［＃縦中横］"; 32];
        lines.push("甲［＃縦中横］乙");
        lines.push("丙［＃縦中横終わり］丁");
        let out = lines_of(&lines);
        let count = |line: &str| line.matches("<span class=\"aozora-tcy\">").count();
        let [.., opening, closing] = &out[..] else {
            panic!("{out:?}");
        };
        assert_eq!(count(opening), 33, "{opening}");
        // 閉じる指示は引き継がなかったものに当たり、引き継いだ 32 個は行の終わりまで続く。
        assert_eq!(count(closing), 32, "{closing}");
        assert!(closing.contains("丙丁</span>"), "{closing}");
    }

    #[test]
    fn lines_that_only_open_styles_are_converted_in_linear_time() {
        for (label, line) in [
            ("行だけの傍点", "［＃ここから傍点］"),
            ("行の途中の傍点", "あ［＃ここから傍点］"),
            ("対で書く指示", "あ［＃縦中横］"),
        ] {
            let lines = |n: usize| {
                let mut lines = vec![line.to_string(); n];
                lines.extend(vec!["あ".to_string(); n]);
                lines
            };
            let size = |n: usize| {
                convert(&lines(n))
                    .iter()
                    .map(|piece| match piece {
                        Piece::Paragraph(paragraph) => paragraph.html(None).len(),
                        Piece::PageBreak => 0,
                    })
                    .sum::<usize>()
            };
            assert!(size(40_000) < 5 * size(10_000), "{label}");
            assert_converts_without_squaring(label, 10_000, lines);
        }
    }

    /// `lines` を変換する時間が、大きさ `n` を 4 倍にしても 2 乗に近い増え方をしないことを確かめる。
    fn assert_converts_without_squaring(
        label: &str,
        count: usize,
        lines: impl Fn(usize) -> Vec<String>,
    ) {
        crate::test_scaling::assert_not_quadratic(label, count, |n| {
            let lines = lines(n);
            let start = crate::test_scaling::Stopwatch::start();
            let pieces = convert(&lines);
            let took = start.elapsed();
            assert!(!pieces.is_empty());
            took
        });
    }

    /// 指す字を持つ注記が 1 行に多くても、注記ごとに行の全体を探したり、後ろの位置をずらしたりしない。
    #[test]
    fn notes_that_name_text_are_applied_in_linear_time() {
        for (label, head, unit) in [
            ("指す字が行にない傍点", "", "あ［＃「い」に傍点］"),
            ("指す字が行の頭にある傍点", "い", "あ［＃「い」に傍点］"),
            (
                "指す字が直前にある名指しのルビ",
                "",
                "あ［＃「あ」に「ア」のルビ］",
            ),
            (
                "指す字が行にない同行見出し",
                "",
                "あ［＃「い」は同行中見出し］",
            ),
        ] {
            assert_converts_without_squaring(label, 2_000, |n| {
                vec![format!("{head}{}", unit.repeat(n))]
            });
        }
    }

    /// 指す字が 1 つずつ違っても、同じ。
    #[test]
    fn notes_that_name_different_missing_text_are_applied_in_linear_time() {
        assert_converts_without_squaring("指す字がすべて違う傍点", 2_000, |n| {
            vec![(0..n)
                .map(|i| {
                    let target = char::from_u32(0x4e00 + (i % 20_000) as u32).unwrap();
                    format!("あ［＃「{target}」に傍点］")
                })
                .collect()]
        });
    }

    #[test]
    fn ruby_after_a_long_run_and_open_ranges_are_read_in_linear_time() {
        assert_converts_without_squaring("長い漢字の並びの後のルビ", 2_000, |n| {
            vec![format!("{}{}", "漢".repeat(n), "《か》".repeat(n))]
        });
        assert_converts_without_squaring("閉じない範囲の注記", 2_000, |n| {
            vec!["あ［＃縦中横］".repeat(n)]
        });
        assert_converts_without_squaring(
            "開いていない範囲を閉じる注記",
            2_000,
            |n| {
                vec![format!(
                    "{}{}",
                    "［＃縦中横］".repeat(n),
                    "［＃太字終わり］".repeat(n)
                )]
            },
        );
    }

    /// 1 行に 1 つだけの注記が何行も続いても、前の行を注記ごとに読み直さない。
    #[test]
    fn whole_line_notes_after_a_long_line_are_applied_in_linear_time() {
        assert_converts_without_squaring(
            "空行の後の、合わない見出しの注記",
            4_000,
            |n| {
                let mut lines = vec![String::new(); n];
                lines.extend(std::iter::repeat_n("［＃「い」は中見出し］".to_string(), n));
                lines
            },
        );
    }

    #[test]
    fn a_line_longer_than_the_limit_is_not_made_a_heading() {
        // 「あ」は 3 バイトなので、残りを 1 バイトの字で合わせる。
        let at_limit = format!("{}a", "あ".repeat(MAX_RETITLED_LINE / 3));
        assert_eq!(at_limit.len(), MAX_RETITLED_LINE);
        let over = format!("{at_limit}a");
        for (line, heading) in [(at_limit, true), (over, false)] {
            let pieces = convert(&[line.clone(), "［＃「あ」は中見出し］".to_string()]);
            let paragraphs: Vec<_> = pieces
                .iter()
                .filter_map(|piece| match piece {
                    Piece::Paragraph(paragraph) => Some(paragraph),
                    Piece::PageBreak => None,
                })
                .collect();
            // 指示の行は、効いても効かなくても部品を残さない。
            assert_eq!(paragraphs.len(), 1);
            assert_eq!(paragraphs[0].heading.is_some(), heading);
            assert_eq!(paragraphs[0].text, line);
        }
    }

    /// 長い行を指す注記が少しだけのとき、索引を作る手間をかけない。
    #[test]
    fn a_few_notes_after_a_long_line_cost_little_more_than_reading_it() {
        let time = |notes: usize| {
            let mut lines = vec!["あ".repeat(21_000)];
            lines.extend(std::iter::repeat_n(
                "［＃「い」は中見出し］".to_string(),
                notes,
            ));
            // 最適化したビルドでは 1 回が 1 ミリ秒を切ることがあるので、重ねて測る。
            crate::test_scaling::repeat_timed(8, || {
                let start = crate::test_scaling::Stopwatch::start();
                let pieces = convert(&lines);
                let took = start.elapsed();
                assert!(!pieces.is_empty());
                took
            })
        };
        crate::test_scaling::assert_within_factor(
            "長い行の後の、少しの注記",
            3.0,
            || time(16),
            || time(1),
        );
    }

    #[test]
    fn unclosed_marks_are_read_as_text_and_closed_ones_as_before() {
        // 閉じない記号は文字として残り、閉じるものがあれば今までどおり読まれる。
        for (line, shown) in [
            ("あ《い", "あ《い"),
            ("あ［＃い", "あ［＃い"),
            ("※［＃あ", "［＃あ"),
        ] {
            assert_eq!(one(line), format!("<p class=\"line\">{shown}</p>"));
        }
        assert!(one("漢《かん》字《じ").contains("<rt>かん</rt>"));
        assert!(one("あ［＃い［＃改行］").contains("あ"));
    }

    /// `Missing` は、探す位置を前後どちらの順に呼ばれても、ふつうの探索と同じ答えを返す。
    #[test]
    fn missing_answers_like_a_plain_search_in_any_order() {
        let alphabet = ['《', '》', '＃'];
        let mut cases: Vec<Vec<char>> = vec![Vec::new()];
        for _ in 0..7 {
            let longer: Vec<Vec<char>> = cases
                .iter()
                .flat_map(|c| {
                    alphabet.iter().map(move |&a| {
                        let mut c = c.clone();
                        c.push(a);
                        c
                    })
                })
                .collect();
            for c in longer {
                if !cases.contains(&c) {
                    cases.push(c);
                }
            }
        }
        for chars in &cases {
            for descending in [false, true] {
                let mut missing = Missing::default();
                let mut starts: Vec<usize> = (0..=chars.len() + 1).collect();
                if descending {
                    starts.reverse();
                }
                for from in starts {
                    assert_eq!(
                        missing.find(chars, from, '》'),
                        find(chars, from, '》'),
                        "{chars:?} from {from}"
                    );
                }
            }
        }
    }

    #[test]
    fn ruby_annotates_the_run_of_like_characters_before_it() {
        assert_eq!(
            one("その日本語《にほんご》を"),
            "<p class=\"line\">その<ruby>日本語<rt>にほんご</rt></ruby>を</p>"
        );
    }

    #[test]
    fn a_bar_says_where_the_ruby_base_starts() {
        assert_eq!(
            one("｜其の日《そのひ》"),
            "<p class=\"line\"><ruby>其の日<rt>そのひ</rt></ruby></p>"
        );
    }

    #[test]
    fn tate_chu_yoko_wraps_named_or_paired_text_without_changing_it() {
        for source in [
            "令和２０［＃「２０」は縦中横］年",
            "令和［＃縦中横］２０［＃縦中横終わり］年",
        ] {
            let html = one(source);
            assert!(
                html.contains("<span class=\"aozora-tcy\">２０</span>"),
                "{html}"
            );
            assert_eq!(readable_text(&html), readable_text(&one("令和２０年")));
        }
        let lines = lines_html(&["［＃縦中横］", "12", "［＃縦中横終わり］", "年"]);
        assert!(lines[0].contains("<span class=\"aozora-tcy\">12</span>"));
        assert!(!lines[1].contains("aozora-tcy"));
    }

    #[test]
    fn emphasis_dots_wrap_the_text_they_name() {
        assert_eq!(
            one("これは大事［＃「大事」に傍点］です"),
            "<p class=\"line\">これは<em class=\"sesame\">大事</em>です</p>"
        );
    }

    #[test]
    fn emphasis_marks_and_rules_keep_their_kind_and_side() {
        for (note, style) in [
            ("白ゴマ傍点", "open sesame"),
            ("丸傍点", "filled circle"),
            ("白丸傍点", "open circle"),
            ("黒三角傍点", "filled triangle"),
            ("白三角傍点", "open triangle"),
            ("二重丸傍点", "\"◎\""),
            ("蛇の目傍点", "\"◉\""),
            ("ばつ傍点", "\"×\""),
            ("左に傍点", "filled sesame"),
        ] {
            let html = one(&format!("丸［＃「丸」の{note}］と続き"));
            assert!(
                html.contains(&format!("text-emphasis-style:{style};")),
                "{html}"
            );
            assert_eq!(html.contains("aozora-dots-left"), note.starts_with("左"));
            assert_eq!(readable_text(&html), "丸と続き");
        }
        for (note, kind) in [
            ("二重傍線", "double"),
            ("鎖線", "chain"),
            ("破線", "dashed"),
            ("波線", "wavy"),
            ("左に傍線", "solid"),
        ] {
            let html = one(&format!("線［＃「線」の{note}］と続き"));
            assert!(html.contains(&format!("aozora-line-{kind}")), "{html}");
            assert_eq!(html.contains("aozora-line-left"), note.starts_with("左"));
            assert_eq!(readable_text(&html), "線と続き");
        }
        assert_eq!(
            lines_html(&[
                "［＃ここから白丸傍点］",
                "ア",
                "［＃ここで白丸傍点終わり］",
                "イ"
            ])[1],
            one("イ")
        );
    }

    #[test]
    fn small_scripts_and_kana_wrap_existing_text() {
        for (source, element, plain) in [
            (
                "H2［＃「2」は下付き小文字］O",
                "<sub class=\"aozora-script\">2</sub>",
                "H2O",
            ),
            (
                "m3［＃「3」は上付き小文字］",
                "<sup class=\"aozora-script\">3</sup>",
                "m3",
            ),
            (
                "ヶ［＃「ヶ」は小書き］月",
                "<span class=\"aozora-small-kana\">ヶ</span>",
                "ヶ月",
            ),
        ] {
            let html = one(source);
            assert!(html.contains(element), "{html}");
            assert_eq!(readable_text(&html), readable_text(&one(plain)));
        }
    }

    #[test]
    fn relative_sizes_are_bounded_and_blocks_can_end_mid_line() {
        let html = one("春［＃「春」は１段階大きな文字］の夜［＃「夜」は２段階小さな文字］");
        assert!(html.contains("--aozora-size:114%;"));
        assert!(html.contains("--aozora-size:72%;"));
        assert_eq!(readable_text(&html), "春の夜");

        let html = one("春［＃「春」は９９９９９９９９９９９９９９９９９９９９９段階大きな文字］");
        assert!(html.contains("--aozora-size:142%;"));
        assert_eq!(readable_text(&html), "春");

        let lines = lines_html(&[
            "［＃ここから２段階大きな文字］",
            "一行目",
            "二行目［＃ここで大きな文字終わり］は普通",
            "三行目",
        ]);
        assert!(lines[0].contains("--aozora-size:128%;"));
        assert!(lines[1].contains(">二行目</span>は普通"));
        assert_eq!(lines[2], one("三行目"));
    }

    #[test]
    fn horizontal_text_can_be_inline_or_contain_whole_lines() {
        let html = one("前［＃横組み］AB（横）［＃横組み終わり］後");
        assert!(html.contains("<span class=\"aozora-horizontal\">AB（横）</span>"));
        assert_eq!(readable_text(&html), "前AB（横）後");
        for open in ["［＃ここから横組み］", "［＃横組み］"] {
            let lines = [
                "前",
                open,
                "一行目",
                "二行目",
                "［＃ここで横組み終わり］",
                "後",
            ];
            let pieces = convert(&lines.map(str::to_string));
            let directions = pieces
                .into_iter()
                .filter_map(|piece| match piece {
                    Piece::Paragraph(paragraph) => Some(paragraph.horizontal),
                    Piece::PageBreak => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(directions, [false, true, true, false]);
        }
    }

    #[test]
    fn inline_frames_wrap_named_or_paired_text_and_keep_the_words() {
        for source in [
            "前［＃罫囲み］内側［＃罫囲み終わり］後",
            "前内側［＃「内側」は罫囲み］後",
        ] {
            let html = one(source);
            assert!(html.contains("前<span class=\"aozora-inline-frame\">内側</span>後"));
            assert_eq!(readable_text(&html), "前内側後");
        }
    }

    #[test]
    fn named_right_ruby_uses_rt_and_leaves_existing_readings_in_place() {
        let html = one("前日本語［＃「日本語」の右に「にほんご<&」のルビ］後");
        assert!(html.contains("<ruby>日本語<rt>にほんご&lt;&amp;</rt></ruby>"));
        assert_eq!(readable_text(&html), "前日本語後");
        assert_eq!(
            one("日本語《にほんご》［＃「日本語」の右に「別の読み」のルビ］"),
            one("日本語《にほんご》")
        );
        assert_eq!(
            one("範囲の指定が無い［＃「日本語」の右に「にほんご」のルビ］"),
            one("範囲の指定が無い")
        );
        assert!(one("読み［＃「読み」の右に「中見出し」のルビ］").contains("<rt>中見出し</rt>"));
    }

    #[test]
    fn a_heading_becomes_a_heading_element() {
        assert_eq!(
            one("［＃５字下げ］第一章［＃「第一章」は中見出し］"),
            "<h2 class=\"heading\" style=\"text-indent:5em;\">第一章</h2>"
        );
    }

    #[test]
    fn a_heading_instruction_on_its_own_line_names_the_line_before() {
        let pieces = convert(&[
            "　　　　一".to_string(),
            "［＃「一」は中見出し］".to_string(),
        ]);
        assert_eq!(pieces.len(), 1);
        let Piece::Paragraph(paragraph) = &pieces[0] else {
            panic!("expected a paragraph");
        };
        assert_eq!(paragraph.heading, Some(2));
    }

    #[test]
    fn an_indent_block_indents_every_line_inside_it() {
        let pieces = convert(&[
            "［＃ここから２字下げ］".to_string(),
            "引用の一行目".to_string(),
            "［＃ここで字下げ終わり］".to_string(),
            "本文に戻る".to_string(),
        ]);
        let htmls: Vec<String> = pieces
            .iter()
            .filter_map(|piece| match piece {
                Piece::Paragraph(paragraph) => Some(paragraph.html(None)),
                Piece::PageBreak => None,
            })
            .collect();
        assert_eq!(
            htmls,
            vec![
                "<p class=\"line\" style=\"margin-inline-start:2em;\">引用の一行目</p>",
                "<p class=\"line\">本文に戻る</p>",
            ]
        );
    }

    #[test]
    fn hanging_indents_place_the_first_line_and_wrapped_lines_independently() {
        let lines = lines_html(&[
            "［＃ここから改行天付き、折り返して３字下げ］",
            "天つき",
            "［＃ここで改行天付き終わり］",
            "［＃ここから３字下げ、折り返して５字下げ］",
            "下げる",
            "［＃ここで字下げ終わり］",
            "ふつう",
            "［＃地から３字上げ］行の末尾",
        ]);
        assert!(lines[0].contains("margin-inline-start:3em;text-indent:-3em;"));
        assert!(lines[1].contains("margin-inline-start:5em;text-indent:-2em;"));
        assert_eq!(lines[2], one("ふつう"));
        assert!(lines[3].contains("text-align:end;margin-inline-end:3em;"));
        assert_eq!(
            lines
                .iter()
                .map(|line| readable_text(line))
                .collect::<Vec<_>>(),
            ["天つき", "下げる", "ふつう", "行の末尾"]
        );
    }

    #[test]
    fn an_emphasis_block_is_reopened_on_every_line() {
        let pieces = convert(&[
            "［＃ここから傍点］".to_string(),
            "一行目".to_string(),
            "二行目".to_string(),
            "［＃ここで傍点終わり］".to_string(),
        ]);
        assert_eq!(pieces.len(), 2);
        let Piece::Paragraph(paragraph) = &pieces[0] else {
            panic!("expected a paragraph");
        };
        assert_eq!(
            paragraph.html(None),
            "<p class=\"line\"><em class=\"sesame\">一行目</em></p>"
        );
    }

    #[test]
    fn ruby_and_emphasis_on_the_same_run_nest_instead_of_crossing() {
        assert_eq!(
            one("　大事《だいじ》［＃「大事」に傍点］に"),
            "<p class=\"line\">　<em class=\"sesame\"><ruby>大事<rt>だいじ</rt></ruby></em>に</p>"
        );
    }

    #[test]
    fn emphasis_opened_in_the_middle_of_a_line_closes_in_the_middle_of_one() {
        assert_eq!(
            one("主人は［＃ここから傍点］めったに［＃ここで傍点終わり］笑わない"),
            "<p class=\"line\">主人は<em class=\"sesame\">めったに</em>笑わない</p>"
        );
    }

    #[test]
    fn emphasis_left_open_at_the_end_of_a_line_carries_on() {
        let pieces = convert(&[
            "一行目は［＃ここから傍点］ここから".to_string(),
            "二行目".to_string(),
            "［＃ここで傍点終わり］".to_string(),
            "三行目".to_string(),
        ]);
        let htmls: Vec<String> = pieces
            .iter()
            .filter_map(|piece| match piece {
                Piece::Paragraph(paragraph) => Some(paragraph.html(None)),
                Piece::PageBreak => None,
            })
            .collect();
        assert_eq!(
            htmls,
            vec![
                "<p class=\"line\">一行目は<em class=\"sesame\">ここから</em></p>",
                "<p class=\"line\"><em class=\"sesame\">二行目</em></p>",
                "<p class=\"line\">三行目</p>",
            ]
        );
    }

    #[test]
    fn a_line_that_is_only_a_missing_character_is_not_a_blank_line() {
        assert_eq!(
            one("※［＃「魚＋完」、第3水準2-2-23］"),
            "<p class=\"line\"><span class=\"gaiji\">魚＋完</span></p>"
        );
    }

    #[test]
    fn a_page_break_is_its_own_piece() {
        let pieces = convert(&[
            "一".to_string(),
            "［＃改ページ］".to_string(),
            "二".to_string(),
        ]);
        assert!(matches!(pieces[1], Piece::PageBreak));
        assert_eq!(pieces.len(), 3);
    }

    #[test]
    fn a_missing_character_falls_back_to_its_description() {
        // 表に無い面区点 (2 面 2 区) と、面区点の無い注記
        assert_eq!(
            one("※［＃「魚＋完」、第3水準2-2-23］"),
            "<p class=\"line\"><span class=\"gaiji\">魚＋完</span></p>"
        );
        assert_eq!(
            one("※［＃「魚＋完」、第3水準1-95-1］"),
            "<p class=\"line\"><span class=\"gaiji\">魚＋完</span></p>"
        );
        assert_eq!(
            one("※［＃「魚＋完」、fig01.png］"),
            "<p class=\"line\"><span class=\"gaiji\">魚＋完</span></p>"
        );
        assert_eq!(
            one("※［＃ハートマーク、U+2665、10-1］"),
            "<p class=\"line\">\u{2665}</p>"
        );
    }

    #[test]
    fn a_jis_x_0213_code_becomes_its_character() {
        // 第3水準 (1 面) ・第4水準 (2 面)・説明の無い面区点・ページと行が付いたもの
        assert_eq!(
            one("※［＃「てへん＋劣」、第3水準1-84-77］"),
            "<p class=\"line\">挘</p>"
        );
        assert_eq!(
            one("※［＃「てへん＋劣」、第3水準1-84-77、123-4］"),
            "<p class=\"line\">挘</p>"
        );
        assert_eq!(
            one("※［＃「晫」、第4水準2-14-6］"),
            "<p class=\"line\">晫</p>"
        );
        assert_eq!(
            one("※［＃「𪚲」、第4水準2-94-86］"),
            "<p class=\"line\">\u{2a6b2}</p>"
        );
        assert_eq!(
            one("※［＃二の字点、1-2-22、5-1］"),
            "<p class=\"line\">〻</p>"
        );
        // 結合文字との 2 つの符号位置になる字は、2 つとも出す
        assert_eq!(
            one("※［＃「か」に半濁点、1-4-87］"),
            "<p class=\"line\">か\u{309a}</p>"
        );
        // 説明の中の数は面区点ではない
        assert_eq!(
            one("※［＃「1-2-3」、第3水準1-84-77］"),
            "<p class=\"line\">挘</p>"
        );
        // U+ が先
        assert_eq!(
            one("※［＃「x」、U+2665、第3水準1-84-77］"),
            "<p class=\"line\">\u{2665}</p>"
        );
    }

    /// リーダーが読書位置に数える文字 (`src/reader/textPosition.ts`): 文字のノードのうち、
    /// `rt`・`rp` の中を除いたもの。
    fn readable_text(html: &str) -> String {
        let mut out = String::new();
        let mut hidden = 0;
        let mut rest = html;
        while let Some(at) = rest.find(['<', '&']) {
            if hidden == 0 {
                out.push_str(&rest[..at]);
            }
            rest = &rest[at..];
            if rest.starts_with('&') {
                let end = rest.find(';').expect("entity");
                if hidden == 0 {
                    out.push(match &rest[..=end] {
                        "&amp;" => '&',
                        "&lt;" => '<',
                        "&gt;" => '>',
                        entity => panic!("{entity}"),
                    });
                }
                rest = &rest[end + 1..];
                continue;
            }
            let end = rest.find('>').expect("tag");
            let tag = &rest[1..end];
            if tag == "rt" || tag == "rp" {
                hidden += 1;
            } else if tag == "/rt" || tag == "/rp" {
                hidden -= 1;
            }
            rest = &rest[end + 1..];
        }
        if hidden == 0 {
            out.push_str(rest);
        }
        out
    }

    /// 大きな作品での変換の速さ。`cargo test --release -- --ignored --nocapture conversion_speed`
    #[test]
    #[ignore]
    fn conversion_speed_with_and_without_jis_notation() {
        let plain: Vec<String> = (0..30000)
            .map(|i| {
                format!("　これは{i}番目の行で、疾風《はやて》が野を渡り、挘の字と晫の字がある。")
            })
            .collect();
        let notated: Vec<String> = (0..30000)
            .map(|i| format!("　これは{i}番目の行で、疾風《はやて》が野を渡り、※［＃「てへん＋劣」、第3水準1-84-77、1-1］の字と※［＃「晫」、第4水準2-14-6、1-1］の字がある。"))
            .collect();
        for (name, lines) in [("plain", &plain), ("notated", &notated)] {
            let bytes: usize = lines.iter().map(String::len).sum();
            let start = std::time::Instant::now();
            let pieces = convert(lines);
            println!(
                "{name}: {} bytes, {} lines, {:?}",
                bytes,
                pieces.len(),
                start.elapsed()
            );
        }
    }

    #[test]
    fn a_jis_character_counts_as_the_one_character_it_is() {
        // 注記を書いた行の読める文字は、その字を直接書いた行と同じ
        assert_eq!(
            readable_text(&one(
                "前※［＃「てへん＋劣」、第3水準1-84-77］後※［＃「晫」、第4水準2-14-6］末"
            )),
            "前挘後晫末"
        );
        assert_eq!(
            readable_text(&one("前※［＃「か」に半濁点、1-4-87］後")),
            "前か\u{309a}後"
        );
    }

    #[test]
    fn a_jis_character_can_be_the_base_of_ruby_and_part_of_a_heading_name() {
        assert_eq!(
            one("※［＃「てへん＋劣」、第3水準1-84-77］《れつ》"),
            "<p class=\"line\"><ruby>挘<rt>れつ</rt></ruby></p>"
        );
        let pieces = convert(&[
            "※［＃「てへん＋劣」、第3水準1-84-77］の章［＃「挘の章」は大見出し］".into(),
        ]);
        let Piece::Paragraph(paragraph) = &pieces[0] else {
            panic!("paragraph")
        };
        assert_eq!(paragraph.text, "挘の章");
        assert_eq!(paragraph.heading, Some(1));
    }

    #[test]
    fn the_table_matches_known_code_points() {
        for (plane, row, cell, expected) in [
            (1, 1, 1, "\u{3000}"),
            // 1-1-29 は U+2015 (CP932 の ― と同じ字。iconv は U+2014)、1-2-54・1-2-55 は読書 UD が持つ
            // U+FF5F・U+FF60 (Python の euc_jis_2004 は U+2985・U+2986)。iconv との照合で決めた値
            (1, 1, 29, "\u{2015}"),
            (1, 2, 54, "\u{ff5f}"),
            (1, 2, 55, "\u{ff60}"),
            (1, 2, 22, "\u{303b}"),
            (1, 13, 21, "\u{2160}"),
            (1, 84, 77, "\u{6318}"),
            (1, 94, 94, "\u{7e6b}"),
            (2, 1, 1, "\u{20089}"),
            (2, 94, 86, "\u{2a6b2}"),
        ] {
            assert_eq!(
                lookup_jis(plane, row, cell).as_deref(),
                Some(expected),
                "{plane}-{row}-{cell}"
            );
        }
        // 2 面の区は 1・3・4・5・8・12〜15・78〜94 だけ
        for row in [2, 6, 7, 9, 10, 11, 16, 77] {
            assert!(
                (1..=94).all(|cell| lookup_jis(2, row, cell).is_none()),
                "row {row}"
            );
        }
        assert!(
            lookup_jis(3, 1, 1).is_none()
                && lookup_jis(1, 0, 1).is_none()
                && lookup_jis(1, 1, 95).is_none()
        );
    }

    #[test]
    fn the_jis_x_0208_part_of_the_table_agrees_with_encoding_rs() {
        // 1 面の区点のうち、JIS X 0208 の字 (EUC-JP の 2 バイト) は encoding_rs の EUC-JP と同じ字を引く。
        // 規格の対応が違う字 (WHATWG は一部を別の字にする) は、数を数えて上限を決める
        let mut compared = 0;
        let mut different = Vec::new();
        for row in 1..=84usize {
            for cell in 1..=94usize {
                let bytes = [0xA0 + row as u8, 0xA0 + cell as u8];
                let (decoded, _, had_errors) = encoding_rs::EUC_JP.decode(&bytes);
                if had_errors {
                    continue;
                }
                let Some(ours) = lookup_jis(1, row, cell) else {
                    continue;
                };
                compared += 1;
                if ours != decoded {
                    different.push((row, cell, ours, decoded.to_string()));
                }
            }
        }
        assert!(compared > 6000, "compared {compared}");
        // JIS X 0208 は 1〜84 区。WHATWG の EUC-JP は、1-1-32 ＼ や 1-2-18 ～ などの数字を別の字にする
        assert!(different.len() <= 8, "{different:?}");
    }

    #[test]
    fn kaeri_and_okurigana_are_empty_marks_after_the_character_they_belong_to() {
        assert_eq!(
            one("不［＃レ］亦説［＃（バ）］乎"),
            "<p class=\"line\">不<span class=\"aozora-kaeri\" data-kunten=\"レ\"></span>亦説<span class=\"aozora-okuri\" data-kunten=\"バ\"></span>乎</p>"
        );
        // 返り点の種類: 順序の印と、レ、または両方
        for mark in [
            "一", "二", "三", "四", "上", "中", "下", "甲", "乙", "丙", "丁", "天", "地", "人",
            "レ", "一レ", "上レ", "甲レ", "天レ",
        ] {
            assert_eq!(
                one(&format!("字［＃{mark}］")),
                format!("<p class=\"line\">字<span class=\"aozora-kaeri\" data-kunten=\"{mark}\"></span></p>")
            );
        }
        // 送り仮名はかなだけの括弧書き
        for kana in ["ム", "ニ", "ベカラ", "ンバ", "ダ", "ずんば", "ヲ゛"] {
            assert_eq!(
                one(&format!("字［＃（{kana}）］")),
                format!("<p class=\"line\">字<span class=\"aozora-okuri\" data-kunten=\"{kana}\"></span></p>")
            );
        }
        // 返り点でも送り仮名でもないものは、これまでどおり落とす
        for note in [
            "レレ",
            "二レレ",
            "一二",
            "（図）",
            "（）",
            "（ア）（イ）",
            "（アイウエオカキクケ）",
            "レ字点",
            "（ム",
        ] {
            assert_eq!(
                one(&format!("字［＃{note}］")),
                "<p class=\"line\">字</p>",
                "{note}"
            );
        }
    }

    #[test]
    fn kunten_add_no_text_and_keep_the_reading_position() {
        let plain = "子曰、學而時習之、不亦説乎。人不知而不慍、為可見。";
        let marked = "子曰、學而時習之、不［＃レ］亦説［＃（バ）］乎。人不［＃二］知［＃一］而不［＃レ］慍［＃（ム）］、為［＃（ス）］可［＃一レ］見［＃（ル）］。";
        let marked_html = one(marked);
        // マークは文字のノードを持たない (読書位置・検索・コピーに入らない)
        for mark in ["aozora-kaeri", "aozora-okuri"] {
            let mut rest = marked_html.as_str();
            while let Some(at) = rest.find(mark) {
                rest = &rest[at..];
                let close = rest.find("</span>").unwrap();
                assert!(rest[..close].ends_with("\">"), "{}", &rest[..close]);
                rest = &rest[close..];
            }
        }
        assert_eq!(readable_text(&marked_html), plain);
        // ルビの基底は、マークを挟んだ同じ種類の字の連なり (マークは基底の文字を数えない)
        assert_eq!(
            one("不［＃レ］亦《また》"),
            "<p class=\"line\"><ruby>不<span class=\"aozora-kaeri\" data-kunten=\"レ\"></span>亦<rt>また</rt></ruby></p>"
        );
        assert_eq!(
            one("不［＃レ］｜亦《また》"),
            "<p class=\"line\">不<span class=\"aozora-kaeri\" data-kunten=\"レ\"></span><ruby>亦<rt>また</rt></ruby></p>"
        );
        // 傍点の範囲に入る (マークが範囲の途中に挟まっても、閉じ忘れない)
        assert_eq!(
            one("不［＃レ］亦説［＃「不亦説」に傍点］"),
            "<p class=\"line\"><em class=\"sesame\">不<span class=\"aozora-kaeri\" data-kunten=\"レ\"></span>亦説</em></p>"
        );
    }

    #[test]
    fn a_left_ruby_wraps_the_text_it_names_and_counts_like_any_ruby() {
        assert_eq!(
            one("これは漢字［＃「漢字」の左に「かんじ」のルビ］です"),
            "<p class=\"line\">これは<ruby class=\"aozora-ruby-left\">漢字<rt>かんじ</rt></ruby>です</p>"
        );
        // 右のルビがもうある字は、右のルビを残して、左の読みは出さない (入れ子のルビは WebKit が
        // 内側の読みを描かない)。一部だけが重なるときも同じ
        assert_eq!(
            one("漢字《かんじ》［＃「漢字」の左に「ひだり」のルビ］"),
            "<p class=\"line\"><ruby>漢字<rt>かんじ</rt></ruby></p>"
        );
        assert_eq!(
            one("漢字《かんじ》［＃「字」の左に「じ」のルビ］"),
            "<p class=\"line\"><ruby>漢字<rt>かんじ</rt></ruby></p>"
        );
        // 右のルビが別の字にあれば、左のルビは付く
        assert_eq!(
            one("疾風《はやて》と青空［＃「青空」の左に「あおぞら」のルビ］"),
            "<p class=\"line\"><ruby>疾風<rt>はやて</rt></ruby>と<ruby class=\"aozora-ruby-left\">青空<rt>あおぞら</rt></ruby></p>"
        );
        // 読みは本文の文字ではない (読書位置に数えない)
        assert_eq!(
            readable_text(&one("前漢字［＃「漢字」の左に「かんじ」のルビ］後")),
            "前漢字後"
        );
        // 読みの中の記号は文字として出る。読みが空・閉じていないものは落とす
        assert_eq!(
            one("字［＃「字」の左に「<&」のルビ］"),
            "<p class=\"line\"><ruby class=\"aozora-ruby-left\">字<rt>&lt;&amp;</rt></ruby></p>"
        );
        for note in [
            "「字」の左に「」のルビ",
            "「字」の左に「あ」のルビ付き",
            "「字」の左にルビ",
        ] {
            assert_eq!(
                one(&format!("字［＃{note}］")),
                "<p class=\"line\">字</p>",
                "{note}"
            );
        }
        // 名指した字が無ければ何もしない
        assert_eq!(
            one("字［＃「無」の左に「む」のルビ］"),
            "<p class=\"line\">字</p>"
        );
    }

    #[test]
    fn a_warichu_wraps_its_text_in_a_box_two_lines_tall_and_keeps_every_character() {
        // 字数の半分 (切り上げ) が 1 行の長さ
        assert_eq!(
            one("前［＃割り注］甲乙丙丁戊［＃割り注終わり］後"),
            "<p class=\"line\">前<span class=\"aozora-warichu\" style=\"inline-size:3em;\">甲乙丙丁戊</span>後</p>"
        );
        // 改行があれば、いちばん長い行
        assert_eq!(
            one("［＃割り注］甲乙［＃改行］丙丁戊［＃割り注終わり］"),
            "<p class=\"line\"><span class=\"aozora-warichu\" style=\"inline-size:3em;\">甲乙<br />丙丁戊</span></p>"
        );
        // 閉じ忘れは行の終わりで閉じる。閉じるだけの注記と空の割り注は何も包まない
        assert_eq!(
            one("前［＃割り注］甲乙"),
            "<p class=\"line\">前<span class=\"aozora-warichu\" style=\"inline-size:1em;\">甲乙</span></p>"
        );
        assert_eq!(one("前［＃割り注終わり］後"), "<p class=\"line\">前後</p>");
        assert_eq!(
            one("前［＃割り注］［＃割り注終わり］後"),
            "<p class=\"line\">前後</p>"
        );
        // 続けて 2 つ。割り注の中のルビ・エスケープ
        assert_eq!(
            one("［＃割り注］甲乙［＃割り注終わり］［＃割り注］<丙》丁［＃割り注終わり］"),
            "<p class=\"line\"><span class=\"aozora-warichu\" style=\"inline-size:1em;\">甲乙</span><span class=\"aozora-warichu\" style=\"inline-size:2em;\">&lt;丙》丁</span></p>"
        );
        // 割り注の字も、ほかの字と同じく読書位置に数える (注記を除いた文と同じ)
        assert_eq!(
            readable_text(&one("前［＃割り注］甲乙丙丁戊［＃割り注終わり］後")),
            "前甲乙丙丁戊後"
        );
        assert_eq!(
            readable_text(&one(
                "前［＃割り注］東京《とうきょう》［＃改行］大阪《おおさか》［＃割り注終わり］後"
            )),
            "前東京大阪後"
        );
    }

    fn lines_html(lines: &[&str]) -> Vec<String> {
        let lines: Vec<String> = lines.iter().map(|line| line.to_string()).collect();
        convert(&lines)
            .iter()
            .filter_map(|piece| match piece {
                Piece::Paragraph(paragraph) => Some(paragraph.html(None)),
                Piece::PageBreak => None,
            })
            .collect()
    }

    #[test]
    fn a_frame_block_marks_its_first_and_last_lines() {
        assert_eq!(
            lines_html(&[
                "前",
                "［＃ここから罫囲み］",
                "一行目",
                "",
                "二行目",
                "［＃ここで罫囲み終わり］",
                "後",
            ]),
            vec![
                "<p class=\"line\">前</p>",
                "<p class=\"line aozora-frame aozora-frame-first\">一行目</p>",
                "<p class=\"line blank aozora-frame\"><br /></p>",
                "<p class=\"line aozora-frame aozora-frame-last\">二行目</p>",
                "<p class=\"line\">後</p>",
            ]
        );
        // 1 行だけなら最初で最後。閉じ忘れは最後の印が付かない。閉じるだけの指示は何もしない
        assert_eq!(
            lines_html(&[
                "［＃ここから罫囲み］",
                "ただ 1 行",
                "［＃ここで罫囲み終わり］"
            ]),
            vec![
                "<p class=\"line aozora-frame aozora-frame-first aozora-frame-last\">ただ 1 行</p>"
            ]
        );
        assert_eq!(
            lines_html(&["［＃ここから罫囲み］", "終わりが無い"]),
            vec!["<p class=\"line aozora-frame aozora-frame-first\">終わりが無い</p>"]
        );
        assert_eq!(
            lines_html(&["［＃ここで罫囲み終わり］", "ふつう"]),
            vec!["<p class=\"line\">ふつう</p>"]
        );
        // 字下げと重ねる
        assert_eq!(
            lines_html(&[
                "［＃ここから２字下げ］",
                "［＃ここから罫囲み］",
                "字下げした囲み",
                "［＃ここで罫囲み終わり］",
                "［＃ここで字下げ終わり］",
            ]),
            vec!["<p class=\"line aozora-frame aozora-frame-first aozora-frame-last\" style=\"margin-inline-start:2em;\">字下げした囲み</p>"]
        );
    }

    #[test]
    fn a_measure_block_limits_the_length_of_every_line_inside_it() {
        assert_eq!(
            lines_html(&[
                "［＃ここから２０字詰め］",
                "詰めた行",
                "［＃ここで字詰め終わり］",
                "戻る",
            ]),
            vec![
                "<p class=\"line\" style=\"max-inline-size:20em;\">詰めた行</p>",
                "<p class=\"line\">戻る</p>",
            ]
        );
        // 全角の数字・漢数字、上限、数の無いもの
        assert!(lines_html(&["［＃ここから３０字詰め］", "x"])[0].contains("max-inline-size:30em;"));
        assert!(lines_html(&["［＃ここから十五字詰め］", "x"])[0].contains("max-inline-size:15em;"));
        assert!(
            lines_html(&["［＃ここから９９９字詰め］", "x"])[0].contains("max-inline-size:80em;")
        );
        assert_eq!(
            lines_html(&["［＃ここから字詰め］", "x"]),
            vec!["<p class=\"line\">x</p>"]
        );
        // 罫囲みと重ねると、囲みも同じ字数になる
        assert_eq!(
            lines_html(&[
                "［＃ここから２０字詰め］",
                "［＃ここから罫囲み］",
                "歌",
                "［＃ここで罫囲み終わり］",
                "［＃ここで字詰め終わり］",
            ]),
            vec!["<p class=\"line aozora-frame aozora-frame-first aozora-frame-last\" style=\"max-inline-size:20em;\">歌</p>"]
        );
    }

    #[test]
    fn a_same_line_or_window_heading_wraps_only_the_heading_text() {
        let same = "一　本文が続く［＃「一」は同行中見出し］";
        assert_eq!(
            lines_html(&[same]),
            vec!["<p class=\"line\"><span class=\"aozora-inline-heading\" data-level=\"2\">一</span>　本文が続く</p>"]
        );
        assert_eq!(
            lines_html(&["序　はじめに［＃「序」は窓大見出し］続く文"]),
            vec!["<p class=\"line\"><span class=\"aozora-window-heading\" data-level=\"1\">序</span>　はじめに続く文</p>"]
        );
        // 大中小の無い窓見出しは中見出し
        assert!(lines_html(&["甲　本文［＃「甲」は窓見出し］"])[0].contains("data-level=\"2\""));
        // 行は見出しではない (読める文字は注記なしの同じ文)。目次には見出しの字だけ
        let pieces = convert(&[same.to_string()]);
        let Piece::Paragraph(paragraph) = &pieces[0] else {
            panic!("paragraph")
        };
        assert_eq!(paragraph.heading, Some(2));
        assert_eq!(paragraph.heading_label.as_deref(), Some("一"));
        assert_eq!(readable_text(&paragraph.html(None)), "一　本文が続く");
        // ふつうの見出しはこれまでどおり行全体
        assert_eq!(
            lines_html(&["一［＃「一」は中見出し］"]),
            vec!["<h2 class=\"heading\">一</h2>"]
        );
        // 前の行を見出しにする形は、同行・窓には使えない (名指した字を包む相手が無い)
        assert_eq!(
            lines_html(&["一　本文", "［＃「一」は同行中見出し］"]),
            vec![
                "<p class=\"line\">一　本文</p>",
                "<p class=\"line blank\"><br /></p>"
            ]
        );
    }

    #[test]
    fn markup_characters_in_the_text_are_escaped() {
        assert_eq!(one("a<b>&c"), "<p class=\"line\">a&lt;b&gt;&amp;c</p>");
    }

    #[test]
    fn an_unknown_instruction_is_dropped() {
        assert_eq!(
            one("本文［＃ここに図］の続き"),
            "<p class=\"line\">本文の続き</p>"
        );
    }

    #[test]
    fn numbers_are_read_in_either_script() {
        assert_eq!(count("３字下げ"), 3);
        assert_eq!(count("十二字下げ"), 12);
        assert_eq!(count("二十字下げ"), 20);
        assert_eq!(count("字下げ"), 0);
    }

    #[test]
    fn a_blank_line_keeps_its_space() {
        assert_eq!(one(""), "<p class=\"line blank\"><br /></p>");
    }
}
