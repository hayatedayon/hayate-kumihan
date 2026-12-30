//! 全部のプロパティに書ける `inherit`・`initial`・`unset`・`revert`。
//!
//! - `inherit`: 親の計算した値を取る。
//! - `initial`: 初期値にする。
//! - `unset`: 継ぐプロパティなら `inherit`、継がないなら `initial`。
//! - `revert`: UA の宣言の値に戻す。UA に宣言が無ければ `unset`。
//! - `revert-layer`: `unset` と同じに扱う（層ごとの巻き戻しは持たない）。
//!
//! プロパティごとに、それが書き込む `ComputedStyle` の欄と、継ぐかどうかを表で持つ。表に無い
//! プロパティは、今までどおり宣言を値として読み、初期値に戻る。

#![allow(clippy::clone_on_copy)]

use super::{
    ascii_lower, CellVAlign, ComputedStyle, EdgeRules, Hyphens, BORDERS_GIVEN, COLUMN_RULE_GIVEN,
    OUTLINE_GIVEN,
};

/// `bits` の「幅を書いた」の印を `src` から写す。
fn cp_given(dst: &mut ComputedStyle, src: &ComputedStyle, bits: u8) {
    dst.width_given = (dst.width_given & !bits) | (src.width_given & bits);
}

/// `inherit` などの、全部のプロパティに書けるキーワード。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Wide {
    Inherit,
    Initial,
    Unset,
    Revert,
}

/// 宣言の値がこのキーワードなら返す。
pub(super) fn parse(v: &str) -> Option<Wide> {
    match &*ascii_lower(v.trim()) {
        "inherit" => Some(Wide::Inherit),
        "initial" => Some(Wide::Initial),
        "unset" | "revert-layer" => Some(Wide::Unset),
        "revert" => Some(Wide::Revert),
        _ => None,
    }
}

type Copier = fn(&mut ComputedStyle, &ComputedStyle);

macro_rules! cp {
    ($d:ident, $s:ident; $($f:ident),*) => { $( $d.$f = $s.$f.clone(); )* };
}

/// 重ねた背景の欄を写す。
macro_rules! copy_backgrounds {
    ($d:ident, $s:ident; $($f:ident),*) => {{
        let source = $s.backgrounds.as_deref().cloned().unwrap_or_default();
        $d.change_backgrounds(|b| { $( b.$f = source.$f; )* });
    }};
}

macro_rules! table {
    ($( [$($name:literal),+] $inh:literal $([$($long:literal),+])? => |$d:ident, $s:ident| $body:block )*) => {
        /// プロパティの、(継ぐか, 書き込む欄を src から写す関数)。表に無ければ `None`。
        fn lookup(prop: &str) -> Option<(bool, Copier)> {
            match prop {
                $( $($name)|+ => Some(($inh, |$d: &mut ComputedStyle, $s: &ComputedStyle| $body)), )*
                _ => None,
            }
        }

        /// 表の行の、名前と、継ぐかと、まとめ書きの中身。表に無ければ `None`。
        pub(super) fn row(prop: &str) -> Option<Row> {
            match prop {
                $( $($name)|+ => Some(Row {
                    name: [$($name),+][0],
                    inherited: $inh,
                    longhands: &[$($($long),+)?],
                }), )*
                _ => None,
            }
        }
    };
}

/// 表の行。
#[derive(Debug, Clone, Copy)]
pub(super) struct Row {
    /// 行の代表の名前。同じ行の名前は、同じプロパティの別の書き方。
    pub name: &'static str,
    pub inherited: bool,
    /// まとめ書きが書き込む、個別の名前。個別のプロパティは空。
    pub longhands: &'static [&'static str],
}

/// まとめ書きの中身の名前のうち、表の行が無い個別のプロパティ。
pub(super) fn longhand_without_row(prop: &str) -> bool {
    matches!(prop, "column-rule-width" | "column-rule-color")
}

/// 表の行が無く、当てる所だけが読むプロパティと、それが書き込みうるプロパティ。どれを書き込むかは
/// 値や要素の向きで変わるので、ここからは分からない。
pub(super) fn may_write(prop: &str) -> &'static [&'static str] {
    const BORDER: &[&str] = &[
        "border-top-width",
        "border-right-width",
        "border-bottom-width",
        "border-left-width",
        "border-top-color",
        "border-right-color",
        "border-bottom-color",
        "border-left-color",
        "border-top-style",
        "border-right-style",
        "border-bottom-style",
        "border-left-style",
    ];
    match prop {
        "place-items" => &["align-items", "justify-items"],
        "place-content" => &["align-content", "justify-content"],
        "place-self" => &["align-self", "justify-self"],
        "grid" | "grid-template" => &[
            "grid-template-areas",
            "grid-template-rows",
            "grid-template-columns",
        ],
        "grid-column" => &["grid-column-start", "grid-column-end"],
        "grid-row" => &["grid-row-start", "grid-row-end"],
        "inline-size" | "block-size" => &["width", "height"],
        "min-inline-size" | "min-block-size" => &["min-width", "min-height"],
        "max-inline-size" | "max-block-size" => &["max-width", "max-height"],
        "border-inline"
        | "border-block"
        | "border-inline-start"
        | "border-inline-end"
        | "border-block-start"
        | "border-block-end" => BORDER,
        "translate" | "rotate" | "scale" => &["transform"],
        _ => &[],
    }
}

table! {
    // 文字
    ["font-size"] true => |d, s| { cp!(d, s; font_size); }
    ["font-family"] true => |d, s| { cp!(d, s; font_family); }
    ["font-weight"] true => |d, s| { cp!(d, s; font_weight); }
    ["font-style"] true => |d, s| { cp!(d, s; italic); }
    ["font-variant-caps"] true => |d, s| { cp!(d, s; small_caps, all_small_caps); }
    ["font-variant"] true ["font-variant-caps", "font-variant-numeric", "font-variant-ligatures", "font-variant-position", "font-variant-east-asian", "font-variant-alternates"] => |d, s| {
        cp!(d, s; small_caps, all_small_caps, font_variant_numeric, font_variant_ligatures,
            font_variant_position, font_variant_east_asian, font_variant_alternates);
    }
    ["font-variant-numeric"] true => |d, s| { cp!(d, s; font_variant_numeric); }
    ["font-variant-ligatures"] true => |d, s| { cp!(d, s; font_variant_ligatures); }
    ["font-variant-position"] true => |d, s| { cp!(d, s; font_variant_position); }
    ["font-variant-east-asian"] true => |d, s| { cp!(d, s; font_variant_east_asian); }
    ["font-variant-alternates"] true => |d, s| { cp!(d, s; font_variant_alternates); }
    ["font-feature-settings"] true => |d, s| { cp!(d, s; font_feature_settings); }
    ["font-kerning"] true => |d, s| { cp!(d, s; font_kerning); }
    ["font-stretch", "font-width"] true => |d, s| { cp!(d, s; font_stretch); }
    ["font-variation-settings"] true => |d, s| { cp!(d, s; font_variation_settings); }
    ["font"] true ["font-size", "line-height", "font-family", "font-weight", "font-style", "font-stretch", "font-size-adjust", "font-kerning", "font-variant-caps", "font-variant-numeric", "font-variant-ligatures", "font-variant-position", "font-variant-east-asian", "font-variant-alternates"] => |d, s| {
        cp!(d, s; font_size, font_family, font_weight, italic, small_caps, all_small_caps,
            font_stretch, line_height, font_size_adjust);
    }
    ["color"] true => |d, s| { cp!(d, s; color, color_set); }
    ["line-height"] true => |d, s| { cp!(d, s; line_height); }
    ["font-size-adjust"] true => |d, s| {
        cp!(d, s; font_size_adjust);
        d.from_font_face = super::inherited_from_font_face(s);
    }
    ["text-indent"] true => |d, s| {
        cp!(d, s; text_indent);
        d.edges.copy_from(s.edges, EdgeRules::INDENT);
    }
    ["text-align"] true => |d, s| { cp!(d, s; text_align, text_align_set); }
    ["text-align-last"] true => |d, s| { cp!(d, s; text_align_last); }
    ["text-combine-upright", "-epub-text-combine"] true => |d, s| {
        cp!(d, s; text_combine_upright, text_combine_max_digits);
    }
    ["tab-size"] true => |d, s| { cp!(d, s; tab_size); }
    ["hyphenate-limit-chars"] true => |d, s| { cp!(d, s; hyphenate_limit_chars); }
    ["hyphenate-limit-lines"] true => |d, s| { cp!(d, s; hyphenate_limit_lines); }
    ["hyphenate-character"] true => |d, s| { cp!(d, s; hyphenate_character); }
    ["text-wrap", "text-wrap-mode", "text-wrap-style"] true => |d, s| { cp!(d, s; text_wrap); }
    ["letter-spacing"] true => |d, s| { cp!(d, s; letter_spacing); }
    ["word-spacing"] true => |d, s| { cp!(d, s; word_spacing); }
    ["hyphens", "-epub-hyphens", "-webkit-hyphens"] true => |d, s| { cp!(d, s; hyphens); }
    ["white-space"] true => |d, s| { cp!(d, s; white_space); }
    ["word-break"] true => |d, s| { cp!(d, s; break_all, keep_all); }
    ["overflow-wrap", "word-wrap"] true => |d, s| { cp!(d, s; overflow_wrap); }
    ["line-break"] true => |d, s| { cp!(d, s; line_break); }
    ["text-justify"] true => |d, s| { cp!(d, s; text_justify); }
    ["hanging-punctuation"] true => |d, s| { d.edges.copy_from(s.edges, EdgeRules::HANG); }
    ["direction"] true => |d, s| { cp!(d, s; direction_rtl); }
    ["image-orientation"] true => |d, s| { d.images.set_as_stored(s.images.as_stored()); }
    ["image-rendering"] true => |d, s| { d.images.set_rendering(s.images.rendering()); }
    ["writing-mode", "-epub-writing-mode"] true => |d, s| { cp!(d, s; writing_mode); }
    ["text-orientation"] true => |d, s| { cp!(d, s; text_orientation); }
    ["text-transform"] true => |d, s| { cp!(d, s; text_transform); }
    ["text-spacing-trim"] true => |d, s| { cp!(d, s; text_spacing_trim); }
    ["text-autospace"] true => |d, s| { cp!(d, s; text_autospace); }
    ["ruby-overhang"] true => |d, s| { cp!(d, s; ruby_overhang); }
    ["ruby-position"] true => |d, s| { cp!(d, s; ruby_under); }
    ["ruby-align"] true => |d, s| { cp!(d, s; ruby_align); }
    ["quotes"] true => |d, s| { cp!(d, s; quotes); }
    ["text-shadow"] true => |d, s| { cp!(d, s; text_shadow); }
    ["text-fill-color"] true => |d, s| { let from = s.text_paint(); d.change_text_paint(|p| p.fill = from.fill); }
    ["text-stroke-width"] true => |d, s| { let from = s.text_paint(); d.change_text_paint(|p| p.width = from.width); }
    ["text-stroke-color"] true => |d, s| { let from = s.text_paint(); d.change_text_paint(|p| p.color = from.color); }
    ["text-stroke"] true ["text-stroke-width", "text-stroke-color"] => |d, s| { let from = s.text_paint(); d.change_text_paint(|p| (p.width, p.color) = (from.width, from.color)); }
    ["paint-order"] true => |d, s| { let from = s.text_paint(); d.change_text_paint(|p| p.stroke_first = from.stroke_first); }
    ["text-underline-offset"] true => |d, s| { cp!(d, s; text_underline_offset); }
    ["text-underline-position"] true => |d, s| { d.edges.copy_from(s.edges, EdgeRules::POSITION); }
    ["text-emphasis"] true ["text-emphasis-style", "text-emphasis-color"] => |d, s| { cp!(d, s; text_emphasis, emphasis_mark, emphasis_color, emphasis_under); }
    ["text-emphasis-style"] true => |d, s| { cp!(d, s; text_emphasis, emphasis_mark); }
    ["text-emphasis-color"] true => |d, s| { cp!(d, s; emphasis_color); }
    ["text-emphasis-position"] true => |d, s| { cp!(d, s; emphasis_under); }
    ["caret-color"] true => |d, s| { cp!(d, s; caret_color); }
    ["orphans"] true => |d, s| { cp!(d, s; orphans); }
    ["widows"] true => |d, s| { cp!(d, s; widows); }
    ["visibility"] true => |d, s| { cp!(d, s; visibility_hidden, visibility_collapse); }
    ["list-style-type"] true => |d, s| { cp!(d, s; list_style_type); }
    ["list-style-position"] true => |d, s| { cp!(d, s; list_style_position); }
    ["list-style-image"] true => |d, s| { cp!(d, s; list_style_image); }
    ["list-style"] true ["list-style-type", "list-style-position", "list-style-image"] => |d, s| { cp!(d, s; list_style_type, list_style_position, list_style_image); }
    ["caption-side"] true => |d, s| { cp!(d, s; caption_side); }
    ["empty-cells"] true => |d, s| { cp!(d, s; empty_cells); }
    ["border-collapse"] true => |d, s| { cp!(d, s; border_collapse); }
    ["border-spacing"] true => |d, s| { cp!(d, s; border_spacing); }
    // 継がない文字まわり
    ["text-decoration"] false ["text-decoration-line", "text-decoration-color", "text-decoration-thickness", "text-decoration-style"] => |d, s| { cp!(d, s; underline, overline, line_through); }
    ["text-decoration-line"] false => |d, s| { cp!(d, s; underline, overline, line_through); }
    ["text-decoration-color"] false => |d, s| { cp!(d, s; decoration_color); }
    ["text-decoration-thickness"] false => |d, s| { cp!(d, s; decoration_thickness); }
    ["text-decoration-style"] false => |d, s| { cp!(d, s; decoration_style); }
    ["unicode-bidi"] false => |d, s| { cp!(d, s; unicode_bidi); }
    ["text-overflow"] false => |d, s| { cp!(d, s; text_overflow); }
    ["vertical-align"] false => |d, s| { cp!(d, s; cell_valign); d.baseline_shift = s.own_shift; d.own_shift = s.own_shift; d.flags.set_box_align(s.box_align()); }
    ["initial-letter"] false => |d, s| { cp!(d, s; initial_letter); }
    ["content"] false => |d, s| { cp!(d, s; content); }
    ["counter-reset"] false => |d, s| { cp!(d, s; counter_reset); }
    ["counter-increment"] false => |d, s| { cp!(d, s; counter_increment); }
    ["counter-set"] false => |d, s| { cp!(d, s; counter_set); }
    // 箱
    ["margin"] false ["margin-top", "margin-right", "margin-bottom", "margin-left"] => |d, s| { cp!(d, s; margin_top, margin_bottom, margin_left, margin_right, margin_pct, margin_set, margin_auto); }
    ["margin-top"] false => |d, s| { d.margin_top = s.margin_top; d.margin_pct[0] = s.margin_pct[0]; d.margin_set[0] = s.margin_set[0]; d.margin_auto = (d.margin_auto & !1) | (s.margin_auto & 1); }
    ["margin-right"] false => |d, s| { d.margin_right = s.margin_right; d.margin_pct[1] = s.margin_pct[1]; d.margin_set[1] = s.margin_set[1]; d.margin_auto = (d.margin_auto & !2) | (s.margin_auto & 2); }
    ["margin-bottom"] false => |d, s| { d.margin_bottom = s.margin_bottom; d.margin_pct[2] = s.margin_pct[2]; d.margin_set[2] = s.margin_set[2]; d.margin_auto = (d.margin_auto & !4) | (s.margin_auto & 4); }
    ["margin-left"] false => |d, s| { d.margin_left = s.margin_left; d.margin_pct[3] = s.margin_pct[3]; d.margin_set[3] = s.margin_set[3]; d.margin_auto = (d.margin_auto & !8) | (s.margin_auto & 8); }
    ["padding"] false ["padding-top", "padding-right", "padding-bottom", "padding-left"] => |d, s| { cp!(d, s; padding_sides, padding_pct); d.padding_set = 0xf; }
    ["padding-top"] false => |d, s| { d.padding_sides[0] = s.padding_sides[0]; d.padding_pct[0] = s.padding_pct[0]; d.padding_set |= 1; }
    ["padding-right"] false => |d, s| { d.padding_sides[1] = s.padding_sides[1]; d.padding_pct[1] = s.padding_pct[1]; d.padding_set |= 2; }
    ["padding-bottom"] false => |d, s| { d.padding_sides[2] = s.padding_sides[2]; d.padding_pct[2] = s.padding_pct[2]; d.padding_set |= 4; }
    ["padding-left"] false => |d, s| { d.padding_sides[3] = s.padding_sides[3]; d.padding_pct[3] = s.padding_pct[3]; d.padding_set |= 8; }
    ["width"] false => |d, s| { cp!(d, s; width, width_is_percent); d.size_pct[0] = s.size_pct[0]; }
    ["height"] false => |d, s| { cp!(d, s; height, height_is_percent); d.size_pct[1] = s.size_pct[1]; }
    ["min-width"] false => |d, s| { cp!(d, s; min_width); d.size_pct[4] = s.size_pct[4]; }
    ["max-width"] false => |d, s| { cp!(d, s; max_width); d.size_pct[2] = s.size_pct[2]; }
    ["min-height"] false => |d, s| { cp!(d, s; min_height); d.size_pct[5] = s.size_pct[5]; }
    ["max-height"] false => |d, s| { cp!(d, s; max_height); d.size_pct[3] = s.size_pct[3]; }
    ["box-sizing"] false => |d, s| { cp!(d, s; box_sizing); }
    ["overflow"] false ["overflow-x", "overflow-y"] => |d, s| { cp!(d, s; overflow_x, overflow_y); }
    ["overflow-x"] false => |d, s| { cp!(d, s; overflow_x); }
    ["overflow-y"] false => |d, s| { cp!(d, s; overflow_y); }
    ["aspect-ratio"] false => |d, s| { cp!(d, s; aspect_ratio); }
    ["float"] false => |d, s| { cp!(d, s; float); }
    ["clear"] false => |d, s| { cp!(d, s; clear); }
    ["display"] false => |d, s| { cp!(d, s; display, display_none); d.flags.set_own_block(s.flags.own_block()); }
    ["position"] false => |d, s| { cp!(d, s; position); }
    ["top"] false => |d, s| { d.inset[0] = s.inset[0]; }
    ["right"] false => |d, s| { d.inset[1] = s.inset[1]; }
    ["bottom"] false => |d, s| { d.inset[2] = s.inset[2]; }
    ["left"] false => |d, s| { d.inset[3] = s.inset[3]; }
    ["inset"] false ["top", "right", "bottom", "left"] => |d, s| { cp!(d, s; inset); }
    ["z-index"] false => |d, s| { cp!(d, s; z_index, z_index_auto); }
    ["opacity"] false => |d, s| { cp!(d, s; opacity); }
    ["column-count"] false => |d, s| { cp!(d, s; column_count); }
    ["column-width"] false => |d, s| { cp!(d, s; column_width); }
    ["column-gap"] false => |d, s| { cp!(d, s; column_gap, gap_pct); }
    ["columns"] false ["column-count", "column-width"] => |d, s| { cp!(d, s; column_count, column_width); }
    ["column-span"] false => |d, s| { cp!(d, s; column_span_all); }
    ["column-rule"] false ["column-rule-width", "column-rule-style", "column-rule-color"] => |d, s| { cp!(d, s; column_rule, column_rule_style); cp_given(d, s, COLUMN_RULE_GIVEN); }
    ["column-rule-style"] false => |d, s| { cp!(d, s; column_rule_style); }
    ["break-before", "page-break-before"] false => |d, s| { cp!(d, s; page_break_before, break_before_parity, break_before_column); }
    ["break-after", "page-break-after"] false => |d, s| { cp!(d, s; page_break_after, break_after_avoid, break_after_parity, break_after_column); }
    ["break-inside", "page-break-inside"] false => |d, s| { cp!(d, s; break_inside_avoid); }
    ["page"] false => |d, s| { cp!(d, s; page_name); }
    // 背景・枠・効果
    ["background-color"] false => |d, s| { cp!(d, s; background_color); }
    ["background-image"] false => |d, s| { copy_backgrounds!(d, s; pictures, over); }
    ["background-size"] false => |d, s| { copy_backgrounds!(d, s; sizes); }
    ["background-position"] false => |d, s| { copy_backgrounds!(d, s; positions); }
    ["background-repeat"] false => |d, s| { copy_backgrounds!(d, s; repeats); }
    ["background-clip", "-webkit-background-clip"] false => |d, s| { copy_backgrounds!(d, s; clips); }
    ["background-origin"] false => |d, s| { copy_backgrounds!(d, s; origins); }
    ["background"] false ["background-color", "background-image", "background-size", "background-position", "background-repeat", "background-clip", "background-origin"] => |d, s| {
        cp!(d, s; background_color);
        copy_backgrounds!(d, s; pictures, sizes, positions, repeats, clips, origins, over);
    }
    ["border-image"] false ["border-image-source", "border-image-slice", "border-image-width", "border-image-outset", "border-image-repeat"] => |d, s| { cp!(d, s; border_image_gradient, border_image_source, border_image_slice, border_image_repeat, border_image_box); }
    ["border-image-source"] false => |d, s| { cp!(d, s; border_image_gradient, border_image_source); }
    ["border-image-slice"] false => |d, s| { cp!(d, s; border_image_slice); }
    ["border-image-repeat"] false => |d, s| { cp!(d, s; border_image_repeat); }
    ["border-image-width"] false => |d, s| {
        let width = s.border_image_box.as_ref().and_then(|b| b.width);
        if width.is_some() || d.border_image_box.is_some() {
            d.border_image_box.get_or_insert_default().width = width;
        }
    }
    ["border-image-outset"] false => |d, s| {
        let outset = s.border_image_box.as_ref().and_then(|b| b.outset);
        if outset.is_some() || d.border_image_box.is_some() {
            d.border_image_box.get_or_insert_default().outset = outset;
        }
    }
    ["border"] false ["border-top-width", "border-right-width", "border-bottom-width", "border-left-width", "border-top-color", "border-right-color", "border-bottom-color", "border-left-color", "border-top-style", "border-right-style", "border-bottom-style", "border-left-style", "border-image-source"] => |d, s| { cp!(d, s; border_width, border_widths, border_colors, border_styles); cp_given(d, s, BORDERS_GIVEN); }
    ["border-width"] false ["border-top-width", "border-right-width", "border-bottom-width", "border-left-width"] => |d, s| { cp!(d, s; border_width, border_widths); cp_given(d, s, BORDERS_GIVEN); }
    ["border-color"] false ["border-top-color", "border-right-color", "border-bottom-color", "border-left-color"] => |d, s| { cp!(d, s; border_colors); }
    ["border-style"] false ["border-top-style", "border-right-style", "border-bottom-style", "border-left-style"] => |d, s| { cp!(d, s; border_styles); }
    ["border-top"] false ["border-top-width", "border-top-color", "border-top-style"] => |d, s| { d.border_widths[0] = s.border_widths[0]; cp_given(d, s, 1 << 0); d.border_colors[0] = s.border_colors[0]; d.border_styles[0] = s.border_styles[0]; }
    ["border-right"] false ["border-right-width", "border-right-color", "border-right-style"] => |d, s| { d.border_widths[1] = s.border_widths[1]; cp_given(d, s, 1 << 1); d.border_colors[1] = s.border_colors[1]; d.border_styles[1] = s.border_styles[1]; }
    ["border-bottom"] false ["border-bottom-width", "border-bottom-color", "border-bottom-style"] => |d, s| { d.border_widths[2] = s.border_widths[2]; cp_given(d, s, 1 << 2); d.border_colors[2] = s.border_colors[2]; d.border_styles[2] = s.border_styles[2]; }
    ["border-left"] false ["border-left-width", "border-left-color", "border-left-style"] => |d, s| { d.border_widths[3] = s.border_widths[3]; cp_given(d, s, 1 << 3); d.border_colors[3] = s.border_colors[3]; d.border_styles[3] = s.border_styles[3]; }
    ["border-top-width"] false => |d, s| { d.border_widths[0] = s.border_widths[0]; cp_given(d, s, 1 << 0); }
    ["border-right-width"] false => |d, s| { d.border_widths[1] = s.border_widths[1]; cp_given(d, s, 1 << 1); }
    ["border-bottom-width"] false => |d, s| { d.border_widths[2] = s.border_widths[2]; cp_given(d, s, 1 << 2); }
    ["border-left-width"] false => |d, s| { d.border_widths[3] = s.border_widths[3]; cp_given(d, s, 1 << 3); }
    ["border-top-color"] false => |d, s| { d.border_colors[0] = s.border_colors[0]; }
    ["border-right-color"] false => |d, s| { d.border_colors[1] = s.border_colors[1]; }
    ["border-bottom-color"] false => |d, s| { d.border_colors[2] = s.border_colors[2]; }
    ["border-left-color"] false => |d, s| { d.border_colors[3] = s.border_colors[3]; }
    ["border-top-style"] false => |d, s| { d.border_styles[0] = s.border_styles[0]; }
    ["border-right-style"] false => |d, s| { d.border_styles[1] = s.border_styles[1]; }
    ["border-bottom-style"] false => |d, s| { d.border_styles[2] = s.border_styles[2]; }
    ["border-left-style"] false => |d, s| { d.border_styles[3] = s.border_styles[3]; }
    ["border-radius"] false ["border-top-left-radius", "border-top-right-radius", "border-bottom-right-radius", "border-bottom-left-radius"] => |d, s| { cp!(d, s; border_radius, border_radii); }
    ["border-top-left-radius"] false => |d, s| { d.border_radii[0] = s.border_radii[0]; }
    ["border-top-right-radius"] false => |d, s| { d.border_radii[1] = s.border_radii[1]; }
    ["border-bottom-right-radius"] false => |d, s| { d.border_radii[2] = s.border_radii[2]; }
    ["border-bottom-left-radius"] false => |d, s| { d.border_radii[3] = s.border_radii[3]; }
    ["outline"] false ["outline-width", "outline-color", "outline-style"] => |d, s| { cp!(d, s; outline_width, outline_color, outline_style); cp_given(d, s, OUTLINE_GIVEN); }
    ["outline-width"] false => |d, s| { cp!(d, s; outline_width); cp_given(d, s, OUTLINE_GIVEN); }
    ["outline-color"] false => |d, s| { cp!(d, s; outline_color); }
    ["outline-style"] false => |d, s| { cp!(d, s; outline_style); }
    ["outline-offset"] false => |d, s| { cp!(d, s; outline_offset); }
    ["box-shadow"] false => |d, s| { cp!(d, s; box_shadow); }
    ["object-fit"] false => |d, s| { cp!(d, s; object_fit); }
    ["object-position"] false => |d, s| { cp!(d, s; object_position); }
    ["transform"] false => |d, s| { cp!(d, s; transform); }
    ["transform-origin"] false => |d, s| { cp!(d, s; transform_origin); }
    ["filter"] false => |d, s| { cp!(d, s; filter); }
    ["backdrop-filter"] false => |d, s| { cp!(d, s; backdrop_filter); }
    ["mix-blend-mode"] false => |d, s| { cp!(d, s; mix_blend_mode); }
    ["background-blend-mode"] false => |d, s| { copy_backgrounds!(d, s; blends); }
    ["isolation"] false => |d, s| { cp!(d, s; isolation); }
    ["box-decoration-break", "-webkit-box-decoration-break"] false => |d, s| {
        cp!(d, s; decoration_clone);
    }
    ["clip-path"] false => |d, s| { cp!(d, s; clip_path, clip_center_px); }
    ["mask"] false ["mask-image", "mask-mode"] => |d, s| { cp!(d, s; mask_image, mask_gradient, mask_luminance); }
    ["mask-image", "-webkit-mask-image"] false => |d, s| { cp!(d, s; mask_image, mask_gradient); }
    ["mask-mode"] false => |d, s| { cp!(d, s; mask_luminance); }
    ["accent-color"] false => |d, s| { cp!(d, s; accent_color); }
    // 並べ方
    ["flex-direction"] false => |d, s| { cp!(d, s; flex_direction); }
    ["flex-wrap"] false => |d, s| { cp!(d, s; flex_wrap); }
    ["flex-flow"] false ["flex-direction", "flex-wrap"] => |d, s| { cp!(d, s; flex_direction, flex_wrap); }
    ["justify-content"] false => |d, s| { cp!(d, s; justify_content); }
    ["align-items"] false => |d, s| { cp!(d, s; align_items); }
    ["align-self"] false => |d, s| { cp!(d, s; align_self); }
    ["align-content"] false => |d, s| { cp!(d, s; align_content); }
    ["justify-items"] false => |d, s| { cp!(d, s; justify_items); }
    ["justify-self"] false => |d, s| { cp!(d, s; justify_self); }
    ["gap", "grid-gap"] false ["row-gap", "column-gap"] => |d, s| { cp!(d, s; gap, gap_pct, row_gap_pct); }
    ["row-gap", "grid-row-gap"] false => |d, s| {
        d.gap.0 = s.gap.0;
        d.row_gap_pct = s.row_gap_pct;
    }
    ["flex-grow"] false => |d, s| { cp!(d, s; flex_grow); }
    ["flex-shrink"] false => |d, s| { cp!(d, s; flex_shrink); }
    ["flex-basis"] false => |d, s| { cp!(d, s; flex_basis, basis_pct); }
    ["flex"] false ["flex-grow", "flex-shrink", "flex-basis"] => |d, s| { cp!(d, s; flex_grow, flex_shrink, flex_basis, basis_pct); }
    ["order"] false => |d, s| { cp!(d, s; order); }
    ["grid-template-columns"] false => |d, s| { cp!(d, s; grid_template_columns); }
    ["grid-template-rows"] false => |d, s| { cp!(d, s; grid_template_rows); }
    ["grid-auto-flow"] false => |d, s| { cp!(d, s; grid_auto_flow); }
    ["grid-auto-columns"] false => |d, s| { cp!(d, s; grid_auto_columns); }
    ["grid-auto-rows"] false => |d, s| { cp!(d, s; grid_auto_rows); }
    ["table-layout"] false => |d, s| { cp!(d, s; table_layout); }
}

/// 表にあるプロパティなら、`kw` を `style` に当てて `true`。表に無いプロパティは何もせず `false`。
/// `parent` は親の計算した値、`initial` は初期値のスタイル。`Revert` は呼ぶ側が UA の宣言に
/// 置き換えるので、ここへ来たときは UA の宣言が無い場合で、`unset` と同じに扱う。
pub(super) fn apply(
    style: &mut ComputedStyle,
    prop: &str,
    kw: Wide,
    parent: &ComputedStyle,
    initial: &ComputedStyle,
) -> bool {
    let Some((inherited, copy)) = lookup(prop) else {
        return false;
    };
    let from_parent = match kw {
        Wide::Inherit => true,
        Wide::Initial => false,
        Wide::Unset | Wide::Revert => inherited,
    };
    copy(style, if from_parent { parent } else { initial });
    // `hyphens` の欄の初期の状態は「CSS が何も言っていない」で、CSS の初期値の `manual` ではない。
    // `initial` と書いた本は `manual` と言っている。
    if kw == Wide::Initial && matches!(prop, "hyphens" | "-epub-hyphens" | "-webkit-hyphens") {
        style.hyphens = Some(Hyphens::Manual);
    }
    // `vertical-align` の表の欄の「指定なし」も CSS の初期値ではない（行と行の集まりに従う）。
    if matches!(kw, Wide::Initial | Wide::Unset) && prop == "vertical-align" {
        style.cell_valign = CellVAlign::Baseline;
    }
    true
}

/// `font-size` が `inherit`・`unset`（継ぐ）なら親の大きさ、`initial` なら初期の大きさ（`medium`）。
pub(super) fn font_size(kw: Wide, parent_font_size: f32, medium: f32) -> f32 {
    match kw {
        Wide::Initial => medium,
        _ => parent_font_size,
    }
}
