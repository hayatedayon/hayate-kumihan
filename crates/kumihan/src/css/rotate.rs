//! 設定が本の向きを上書きしたときの、向きの読み替え。
//!
//! 本の指定は、その要素のもともとの向きで「行の向き・積む向き」に読み替えてから、組む向きへ当てる。
//! 論理の指定は先にもともとの向きの物理の指定に直し、計算したあとで辺と寸法をまとめて回す。
//! 画像の寸法、背景、変形、影は回さない。

use std::borrow::Cow;

use super::{split_value_tokens, ComputedStyle, ElementWritingMode, MatchedDecl};

/// 字と行の流れる向き。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Flow {
    pub vertical: bool,
    /// 縦書きで、行を左から右へ積む（`vertical-lr`・`sideways-lr`）。
    lr: bool,
    /// 行の始まりが逆の側（横書きは右、縦書きは下）。
    rtl: bool,
}

/// 辺の番号。
const TOP: usize = 0;
const RIGHT: usize = 1;
const BOTTOM: usize = 2;
const LEFT: usize = 3;
const NAMES: [&str; 4] = ["top", "right", "bottom", "left"];
/// 角（左上・右上・右下・左下）の挟む 2 辺。
const CORNERS: [[usize; 2]; 4] = [[TOP, LEFT], [TOP, RIGHT], [BOTTOM, RIGHT], [BOTTOM, LEFT]];

impl Flow {
    /// 要素の指定した向き。`writing_mode` が無ければ `unmarked_vertical`。
    pub fn of(
        writing_mode: Option<ElementWritingMode>,
        rtl: bool,
        unmarked_vertical: bool,
    ) -> Self {
        let vertical = writing_mode.map_or(unmarked_vertical, ElementWritingMode::is_vertical);
        let lr = matches!(
            writing_mode,
            Some(ElementWritingMode::VerticalLr | ElementWritingMode::SidewaysLr)
        );
        let rtl = if vertical {
            writing_mode == Some(ElementWritingMode::SidewaysLr)
        } else {
            rtl
        };
        Self { vertical, lr, rtl }
    }

    /// 組版が実際に流す向き。縦は右から左へ行を積み、行は上から始まる。
    fn laid(vertical: bool, rtl: bool) -> Self {
        Self {
            vertical,
            lr: false,
            rtl: !vertical && rtl,
        }
    }

    /// 積みはじめ・行の終わり・積み終わり・行の始まりの辺。
    pub fn sides(self) -> [usize; 4] {
        let [block_start, mut inline_end, block_end, mut inline_start] =
            match (self.vertical, self.lr) {
                (false, _) => [TOP, RIGHT, BOTTOM, LEFT],
                (true, false) => [RIGHT, BOTTOM, LEFT, TOP],
                (true, true) => [LEFT, BOTTOM, RIGHT, TOP],
            };
        if self.rtl {
            std::mem::swap(&mut inline_start, &mut inline_end);
        }
        [block_start, inline_end, block_end, inline_start]
    }
}

/// 組む向きに読み替える要素 1 つ分の状態。
#[derive(Clone, Copy)]
pub(super) struct Turn {
    /// 要素のもともとの向き。
    pub from: Flow,
    /// 組む向き。
    pub to: Flow,
}

impl Turn {
    /// 要素のもともとの向きは、本の段の最後の読める指定、継いだ指定、`unmarked_vertical` の順に
    /// 決める。利用者のスタイルシートの指定は本の書かれ方を表さない。
    pub fn of(
        matched: &[MatchedDecl<'_>],
        parent: &ComputedStyle,
        unmarked_vertical: bool,
        target_vertical: bool,
    ) -> Self {
        let last = |names: &[&str]| {
            matched
                .iter()
                .rev()
                .filter(|d| (super::tier::BOOK..=super::tier::INLINE_IMPORTANT).contains(&d.0))
                .filter(|d| names.contains(&d.5.as_ref()))
                .map(|d| d.6.trim())
                .find(|v| super::wide::parse(v).is_none())
                .map(str::to_ascii_lowercase)
        };
        let writing_mode = last(&["writing-mode", "-epub-writing-mode"])
            .map(|v| ElementWritingMode::parse(&v))
            .or(parent.writing_mode);
        let rtl = last(&["direction"]).map_or(parent.direction_rtl, |v| v == "rtl");
        Self {
            from: Flow::of(writing_mode, rtl, unmarked_vertical),
            to: Flow::laid(target_vertical, rtl),
        }
    }

    pub fn turns(self) -> bool {
        self.from != self.to
    }

    /// 寸法の縦と横が入れ替わるか。
    pub fn swaps_axes(self) -> bool {
        self.from.vertical != self.to.vertical
    }

    /// 親の計算した値を、親の指定したとおりの向きに戻した写し。`inherit` が引く。
    pub fn unturned_parent(
        parent: &ComputedStyle,
        unmarked_vertical: bool,
        target_vertical: bool,
    ) -> ComputedStyle {
        let turn = Turn {
            from: Flow::of(parent.writing_mode, parent.direction_rtl, unmarked_vertical),
            to: Flow::laid(target_vertical, parent.direction_rtl),
        };
        let mut parent = parent.clone();
        // 画像は子を持たないので、寸法はいつも戻してよい。
        rotate(&mut parent, turn.to, turn.from, false);
        parent
    }
}

/// 論理の指定を、`flow` の向きの物理の指定に直す。ほかの指定はそのまま返す。
/// `margin-inline-start`・`padding-inline-start` は向きによらない欄に入るので直さない。
pub(super) fn physical<'a>(
    prop: &'a str,
    value: &'a str,
    flow: Flow,
) -> [Option<(Cow<'a, str>, Cow<'a, str>)>; 2] {
    let [block_start, inline_end, block_end, inline_start] = flow.sides().map(|i| NAMES[i]);
    let one = |name: String| [Some((Cow::Owned(name), Cow::Borrowed(value))), None];
    let two = |family: &str, start: &str, end: &str| {
        let mut tokens = split_value_tokens(value).into_iter();
        let Some(first) = tokens.next() else {
            return [None, None];
        };
        let second = tokens.next().unwrap_or_else(|| first.clone());
        let name = |side: &str| Cow::Owned(format!("{family}{side}"));
        [
            Some((name(start), Cow::Owned(first))),
            Some((name(end), Cow::Owned(second))),
        ]
    };
    match prop {
        "margin-block-start" => one(format!("margin-{block_start}")),
        "margin-block-end" => one(format!("margin-{block_end}")),
        "margin-block" => two("margin-", block_start, block_end),
        "padding-block-start" => one(format!("padding-{block_start}")),
        "padding-block-end" => one(format!("padding-{block_end}")),
        "padding-block" => two("padding-", block_start, block_end),
        "padding-inline" => two("padding-", inline_start, inline_end),
        "padding-inline-end" => one(format!("padding-{inline_end}")),
        "inset-block-start" => one(block_start.to_string()),
        "inset-block-end" => one(block_end.to_string()),
        "inset-inline-start" => one(inline_start.to_string()),
        "inset-inline-end" => one(inline_end.to_string()),
        _ => [Some((Cow::Borrowed(prop), Cow::Borrowed(value))), None],
    }
}

/// `from` の向きの辺と寸法を、`to` の向きへ回す。`keep_size` は画像を出す箱。
pub(super) fn rotate(style: &mut ComputedStyle, from: Flow, to: Flow, keep_size: bool) {
    // 回した後の辺が、回す前のどの辺か。
    let mut source = [0; 4];
    for (new, old) in to.sides().into_iter().zip(from.sides()) {
        source[new] = old;
    }
    fn turn<T: Clone>(sides: &mut [T; 4], source: [usize; 4]) {
        let old = sides.clone();
        *sides = source.map(|i| old[i].clone());
    }
    let mut margin = [
        style.margin_top,
        style.margin_right,
        style.margin_bottom,
        style.margin_left,
    ];
    turn(&mut margin, source);
    [
        style.margin_top,
        style.margin_right,
        style.margin_bottom,
        style.margin_left,
    ] = margin;
    turn(&mut style.margin_pct, source);
    turn(&mut style.margin_set, source);
    turn(&mut style.padding_sides, source);
    style.padding = style.padding_sides[0];
    // `border_width` と `border_color` は辺によらない値（辺の最大と、色の無い辺の色）なので回さない。
    turn(&mut style.border_widths, source);
    turn(&mut style.border_width_given, source);
    turn(&mut style.border_colors, source);
    turn(&mut style.border_styles, source);
    turn(&mut style.inset, source);
    let radii = style.border_radii;
    style.border_radii = CORNERS.map(|[a, b]| {
        let (a, b) = (source[a], source[b]);
        let old = CORNERS
            .iter()
            .position(|c| c.contains(&a) && c.contains(&b));
        old.map_or(0.0, |i| radii[i])
    });
    if from.vertical == to.vertical {
        return;
    }
    std::mem::swap(&mut style.overflow_x, &mut style.overflow_y);
    style.border_spacing = (style.border_spacing.1, style.border_spacing.0);
    if !keep_size {
        std::mem::swap(&mut style.width, &mut style.height);
        std::mem::swap(&mut style.width_is_percent, &mut style.height_is_percent);
        std::mem::swap(&mut style.min_width, &mut style.min_height);
        std::mem::swap(&mut style.max_width, &mut style.max_height);
        style.aspect_ratio = style.aspect_ratio.filter(|r| *r > 0.0).map(|r| 1.0 / r);
    }
}
