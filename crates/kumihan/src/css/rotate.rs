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
    pub fn laid(vertical: bool, rtl: bool) -> Self {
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

/// 要素の指定した `writing-mode`（最後の読める指定、無ければ継いだ指定）と、右から左か。
/// 利用者のスタイルシートの指定は本の書かれ方を表さないので、本の段の指定だけを読む。
/// CSS 全体の値は、`initial` が横書き（左から右）、`inherit`・`unset` が親の値。`revert` は飛ばす。
pub(super) fn declared(
    matched: &[MatchedDecl<'_>],
    parent: &ComputedStyle,
) -> (Option<ElementWritingMode>, bool) {
    let last = |names: &[&str]| {
        matched
            .iter()
            .rev()
            .filter(|d| {
                // UA の指定は、`dir` 属性の `direction` を持つ。
                d.0 == super::tier::UA
                    || (super::tier::BOOK..=super::tier::INLINE_IMPORTANT).contains(&d.0)
            })
            .filter(|d| names.contains(&d.5.as_ref()))
            .map(|d| d.6.trim())
            .find(|v| !matches!(super::wide::parse(v), Some(super::wide::Wide::Revert)))
            .map(|v| (super::wide::parse(v), v.to_ascii_lowercase()))
    };
    let writing_mode = match last(&["writing-mode", "-epub-writing-mode"]) {
        Some((None, v)) => Some(ElementWritingMode::parse(&v)),
        Some((Some(super::wide::Wide::Initial), _)) => Some(ElementWritingMode::HorizontalTb),
        _ => parent.writing_mode,
    };
    let rtl = match last(&["direction"]) {
        Some((None, v)) => v == "rtl",
        Some((Some(super::wide::Wide::Initial), _)) => false,
        _ => parent.direction_rtl,
    };
    (writing_mode, rtl)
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
        let (writing_mode, rtl) = declared(matched, parent);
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
pub(super) fn physical<'a>(
    prop: &'a str,
    value: &'a str,
    flow: Flow,
) -> [Option<(Cow<'a, str>, Cow<'a, str>)>; 3] {
    let [block_start, inline_end, block_end, inline_start] = flow.sides().map(|i| NAMES[i]);
    let one = |name: String| [Some((Cow::Owned(name), Cow::Borrowed(value))), None, None];
    let two = |family: &str, start: &str, end: &str| {
        let mut tokens = split_value_tokens(value).into_iter();
        let Some(first) = tokens.next() else {
            return [None, None, None];
        };
        let second = tokens.next().unwrap_or_else(|| first.clone());
        let name = |side: &str| Cow::Owned(format!("{family}{side}"));
        [
            Some((name(start), Cow::Owned(first))),
            Some((name(end), Cow::Owned(second))),
            None,
        ]
    };
    match prop {
        "margin-block-start" => one(format!("margin-{block_start}")),
        "margin-block-end" => one(format!("margin-{block_end}")),
        "margin-block" => two("margin-", block_start, block_end),
        "margin-inline-start" => one(format!("margin-{inline_start}")),
        "margin-inline-end" => one(format!("margin-{inline_end}")),
        "margin-inline" => two("margin-", inline_start, inline_end),
        "padding-block-start" => one(format!("padding-{block_start}")),
        "padding-block-end" => one(format!("padding-{block_end}")),
        "padding-block" => two("padding-", block_start, block_end),
        "padding-inline" => two("padding-", inline_start, inline_end),
        "padding-inline-start" => one(format!("padding-{inline_start}")),
        "padding-inline-end" => one(format!("padding-{inline_end}")),
        "inset-block-start" => one(block_start.to_string()),
        "inset-block-end" => one(block_end.to_string()),
        "inset-inline-start" => one(inline_start.to_string()),
        "inset-inline-end" => one(inline_end.to_string()),
        "inset-block" => two("", block_start, block_end),
        "inset-inline" => two("", inline_start, inline_end),
        _ => {
            // 辺の線の指定（`border-block-start-width` など）と角（`border-start-end-radius`）。
            let side = |name: &str| match name {
                "block-start" => Some(block_start),
                "block-end" => Some(block_end),
                "inline-start" => Some(inline_start),
                "inline-end" => Some(inline_end),
                _ => None,
            };
            if let Some(rest) = prop.strip_prefix("border-") {
                if let Some((name, part)) = rest.rsplit_once('-') {
                    if matches!(part, "width" | "color" | "style") {
                        if let Some(side) = side(name) {
                            return one(format!("border-{side}-{part}"));
                        }
                        let pair = match name {
                            "block" => Some((block_start, block_end)),
                            "inline" => Some((inline_start, inline_end)),
                            _ => None,
                        };
                        if let Some((start, end)) = pair {
                            let [a, b, _] = two("border-", start, end);
                            let with = |d: Option<(Cow<'a, str>, Cow<'a, str>)>| {
                                d.map(|(n, v)| (Cow::Owned(format!("{n}-{part}")), v))
                            };
                            return [with(a), with(b), None];
                        }
                    }
                }
                let corner = match rest {
                    "start-start-radius" => Some((block_start, inline_start)),
                    "start-end-radius" => Some((block_start, inline_end)),
                    "end-start-radius" => Some((block_end, inline_start)),
                    "end-end-radius" => Some((block_end, inline_end)),
                    _ => None,
                };
                if let Some((a, b)) = corner {
                    let (vertical, horizontal) = if matches!(a, "top" | "bottom") {
                        (a, b)
                    } else {
                        (b, a)
                    };
                    return one(format!("border-{vertical}-{horizontal}-radius"));
                }
            }
            [
                Some((Cow::Borrowed(prop), Cow::Borrowed(value))),
                None,
                None,
            ]
        }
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
    let set = style.padding_set;
    style.padding_set = source
        .into_iter()
        .enumerate()
        .fold(0, |bits, (side, from)| bits | (((set >> from) & 1) << side));
    let mut auto = [0, 1, 2, 3].map(|i| style.margin_auto & (1 << i) != 0);
    turn(&mut auto, source);
    style.margin_auto = (0..4).fold(0, |bits, i| bits | (u8::from(auto[i]) << i));
    turn(&mut style.padding_sides, source);
    style.padding = style.padding_sides[0];
    // `border_width` と `border_color` は辺によらない値（辺の最大と、色の無い辺の色）なので回さない。
    turn(&mut style.border_widths, source);
    let given = style.width_given;
    style.width_given = source
        .into_iter()
        .enumerate()
        .fold(given & !super::BORDERS_GIVEN, |bits, (side, from)| {
            bits | (((given >> from) & 1) << side)
        });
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sideways_lr_starts_its_lines_at_the_bottom() {
        let flow = Flow::of(Some(ElementWritingMode::SidewaysLr), false, false);
        assert_eq!(flow.sides(), [LEFT, TOP, RIGHT, BOTTOM]);
        // `direction` は、この向きの辺の割り当てを変えない。
        assert_eq!(
            Flow::of(Some(ElementWritingMode::SidewaysLr), true, false),
            flow
        );
    }
}
