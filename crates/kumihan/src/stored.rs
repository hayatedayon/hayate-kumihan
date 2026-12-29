//! `serde` で書き出す [`LayoutSettings`] の形。
//!
//! 書き出しには `format`（形の版の番号）を持たせる。読むときは、公開した古い版の形を受けて今の形に
//! 直し、知らない版と `format` の無い物は誤りにする。同じ版の中で欠けた欄は既定の値にする。
//!
//! 形を変えるとき（欄の追加・削除・改名、値の意味や列挙の変更を含む）:
//! 1. [`LayoutSettings::FORMAT`] を 1 つ上げる。
//! 2. [`Stored::into_settings`] に、前の版の番号から今の形に直す腕を足す。外した欄は、読むために
//!    [`Stored`] に残す。列挙は文字列で持っているので、版ごとの読み方をここに書ける。
//! 3. 欄の型を変えるときは、同じ名前を使い回さず、新しい名前の欄にする。古い名前の欄は
//!    [`Stored`] に残して直す。
//! 4. `tests/serde-golden/<公開する版>/` に今の形の見本を足し、`tests/serde_golden.rs` の版の
//!    並びに足す。公開した版の見本は書き換えない。結果の型と範囲の見本は
//!    `src/serde_results_tests.rs` の版の並びに足す。

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::{
    Color, ColorScheme, GenericFamily, Hyphenation, LayoutSettings, LinePitchMode, NonLinear,
    PageSide, WritingMode,
};

#[derive(Serialize, Deserialize)]
#[serde(default)]
struct Stored {
    format: Option<u32>,
    page_width: f32,
    page_height: f32,
    margin: Option<f32>,
    margin_top: Option<f32>,
    margin_right: Option<f32>,
    margin_bottom: Option<f32>,
    margin_left: Option<f32>,
    first_page_side: Option<String>,
    max_line_length: Option<f32>,
    font_size: f32,
    font_family: String,
    override_css_font_family: bool,
    latin_font_family: Option<String>,
    generic_families: Families,
    line_pitch: Option<f32>,
    line_pitch_mode: String,
    ruby_scale: f32,
    ruby_visible: bool,
    letter_spacing: f32,
    writing_mode: Option<String>,
    text_color: Option<Color>,
    background_color: Option<Color>,
    override_css_color: bool,
    non_linear: String,
    color_scheme: String,
    user_css: Option<String>,
    default_language: Option<String>,
    hyphenation: String,
    /// 版 0（テストの中だけの作り物の古い版）の字の大きさの欄。
    #[cfg(test)]
    #[serde(skip_serializing)]
    old_font_px: Option<f32>,
}

/// 総称ごとの字体の表。鍵は文字列で持ち、書くときは総称の順のままにする。
struct Families(Vec<(String, Vec<String>)>);

impl Serialize for Families {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map(self.0.iter().map(|(name, list)| (name, list)))
    }
}

impl<'de> Deserialize<'de> for Families {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let map = BTreeMap::<String, Vec<String>>::deserialize(deserializer)?;
        Ok(Self(map.into_iter().collect()))
    }
}

/// 列挙の 1 つの値と、今の版での書き出しの文字列の表。網羅の `match` なので、値を足すと
/// コンパイルエラーになる。
macro_rules! names {
    (
        $type:ty, $name:ident, $parse:ident, $check:ident, $what:literal,
        $($variant:ident => $text:literal),+
    ) => {
        /// 列挙を単独で書き出した文字列（公開の derive）が、この表と同じことを確かめる。
        #[cfg(test)]
        fn $check() {
            for value in [$(<$type>::$variant),+] {
                let alone = serde_json::to_value(value).unwrap();
                assert_eq!(alone, serde_json::Value::String($name(value)));
                assert_eq!(serde_json::from_value::<$type>(alone).unwrap(), value);
            }
        }

        fn $name(value: $type) -> String {
            match value {
                $(<$type>::$variant => $text,)+
            }
            .to_string()
        }

        fn $parse(text: &str) -> Result<$type, String> {
            match text {
                $($text => Ok(<$type>::$variant),)+
                other => Err(format!(concat!("unknown ", $what, " `{}`"), other)),
            }
        }
    };
}

names!(
    LinePitchMode, line_pitch_mode_name, parse_line_pitch_mode, check_line_pitch_mode,
    "line pitch mode", Override => "override", Base => "base"
);
names!(PageSide, page_side_name, parse_page_side, check_page_side, "page side", Left => "left", Right => "right");
names!(
    WritingMode, writing_mode_name, parse_writing_mode, check_writing_mode, "writing mode",
    Vertical => "vertical", Horizontal => "horizontal"
);
names!(
    NonLinear, non_linear_name, parse_non_linear, check_non_linear, "non-linear setting",
    OutOfFlow => "out-of-flow", InFlow => "in-flow"
);
names!(
    ColorScheme, color_scheme_name, parse_color_scheme, check_color_scheme, "color scheme",
    Light => "light", Dark => "dark"
);
names!(
    Hyphenation, hyphenation_name, parse_hyphenation, check_hyphenation, "hyphenation",
    Auto => "auto", FollowCss => "follow-css", Off => "off"
);
names!(
    GenericFamily, generic_family_name, parse_generic_family, check_generic_family, "generic family",
    Serif => "serif", SansSerif => "sans-serif", Monospace => "monospace",
    Cursive => "cursive", Fantasy => "fantasy", Math => "math"
);

impl Default for Stored {
    fn default() -> Self {
        let mut stored = Self::from(&LayoutSettings::default());
        stored.format = None;
        stored
    }
}

impl From<&LayoutSettings> for Stored {
    fn from(settings: &LayoutSettings) -> Self {
        // 欄を 1 つ足すとコンパイルエラーになるように、`..` を付けずにすべての欄を取り出す。
        let LayoutSettings {
            page_width,
            page_height,
            margin,
            margin_top,
            margin_right,
            margin_bottom,
            margin_left,
            first_page_side,
            max_line_length,
            font_size,
            font_family,
            override_css_font_family,
            latin_font_family,
            generic_families,
            line_pitch,
            line_pitch_mode,
            ruby_scale,
            ruby_visible,
            letter_spacing,
            writing_mode,
            text_color,
            background_color,
            override_css_color,
            non_linear,
            color_scheme,
            user_css,
            default_language,
            hyphenation,
        } = settings.clone();
        Self {
            format: Some(LayoutSettings::FORMAT),
            page_width,
            page_height,
            margin,
            margin_top,
            margin_right,
            margin_bottom,
            margin_left,
            first_page_side: first_page_side.map(page_side_name),
            max_line_length,
            font_size,
            font_family,
            override_css_font_family,
            latin_font_family,
            generic_families: Families(
                generic_families
                    .into_iter()
                    .map(|(family, names)| (generic_family_name(family), names))
                    .collect(),
            ),
            line_pitch,
            line_pitch_mode: line_pitch_mode_name(line_pitch_mode),
            ruby_scale,
            ruby_visible,
            letter_spacing,
            writing_mode: writing_mode.map(writing_mode_name),
            text_color,
            background_color,
            override_css_color,
            non_linear: non_linear_name(non_linear),
            color_scheme: color_scheme_name(color_scheme),
            user_css: user_css.map(|css| css.to_string()),
            default_language,
            hyphenation: hyphenation_name(hyphenation),
            #[cfg(test)]
            old_font_px: None,
        }
    }
}

impl Stored {
    /// 読んだ版の形を、今の設定に直す。
    fn into_settings(self) -> Result<LayoutSettings, String> {
        match self.format {
            Some(LayoutSettings::FORMAT) => {}
            #[cfg(test)]
            Some(0) => {
                let font_size = self.old_font_px.unwrap_or(self.font_size);
                // 版 0 は、暗い配色を `night` と書いていた（テストの作り物）。
                let color_scheme = match self.color_scheme.as_str() {
                    "night" => color_scheme_name(ColorScheme::Dark),
                    _ => self.color_scheme,
                };
                return Self {
                    format: Some(LayoutSettings::FORMAT),
                    font_size,
                    color_scheme,
                    ..self
                }
                .into_settings();
            }
            Some(other) => {
                return Err(format!(
                    "these settings are written in format {other}, which this version does not read"
                ))
            }
            None => return Err("these settings have no `format` number".to_string()),
        }
        Ok(LayoutSettings {
            page_width: self.page_width,
            page_height: self.page_height,
            margin: self.margin,
            margin_top: self.margin_top,
            margin_right: self.margin_right,
            margin_bottom: self.margin_bottom,
            margin_left: self.margin_left,
            first_page_side: self
                .first_page_side
                .as_deref()
                .map(parse_page_side)
                .transpose()?,
            max_line_length: self.max_line_length,
            font_size: self.font_size,
            font_family: self.font_family,
            override_css_font_family: self.override_css_font_family,
            latin_font_family: self.latin_font_family,
            generic_families: self
                .generic_families
                .0
                .into_iter()
                .map(|(name, list)| Ok((parse_generic_family(&name)?, list)))
                .collect::<Result<_, String>>()?,
            line_pitch: self.line_pitch,
            // 後の版が値を足しても読めるように、知らない値は既定にする。
            line_pitch_mode: parse_line_pitch_mode(&self.line_pitch_mode).unwrap_or_default(),
            ruby_scale: self.ruby_scale,
            ruby_visible: self.ruby_visible,
            letter_spacing: self.letter_spacing,
            writing_mode: self
                .writing_mode
                .as_deref()
                .map(parse_writing_mode)
                .transpose()?,
            text_color: self.text_color,
            background_color: self.background_color,
            override_css_color: self.override_css_color,
            non_linear: parse_non_linear(&self.non_linear)?,
            color_scheme: parse_color_scheme(&self.color_scheme)?,
            user_css: self.user_css.map(Into::into),
            default_language: self.default_language,
            hyphenation: parse_hyphenation(&self.hyphenation)?,
        })
    }
}

/// Written as a map with a `format` number. See the note on saving in the
/// documentation of [`LayoutSettings`].
impl Serialize for LayoutSettings {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        Stored::from(self).serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for LayoutSettings {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Stored::deserialize(deserializer)?
            .into_settings()
            .map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use crate::LayoutSettings;

    fn read(json: &str) -> Result<LayoutSettings, serde_json::Error> {
        serde_json::from_str(json)
    }

    #[test]
    fn an_old_format_is_turned_into_the_current_settings() {
        let settings =
            read(r#"{"format":0,"old_font_px":30.0,"ruby_visible":false,"color_scheme":"night"}"#)
                .unwrap();
        assert_eq!(settings.color_scheme, crate::ColorScheme::Dark);
        assert_eq!(settings.font_size, 30.0);
        assert!(!settings.ruby_visible);
        assert_eq!(settings.page_width, LayoutSettings::default().page_width);
    }

    #[test]
    fn a_newer_format_and_a_missing_number_are_errors() {
        // 新しい版の物は、知らない値があっても、版の番号を理由に断る。
        let newer = read(r#"{"format":2,"color_scheme":"sepia"}"#).unwrap_err();
        assert!(newer.to_string().contains("format 2"), "{newer}");
        let value = read(r#"{"format":1,"color_scheme":"sepia"}"#).unwrap_err();
        assert!(value.to_string().contains("sepia"), "{value}");
        let none = read(r#"{"font_size":30.0}"#).unwrap_err();
        assert!(none.to_string().contains("no `format`"), "{none}");
        assert!(read("{}").is_err());
    }

    #[test]
    fn fields_left_out_of_a_format_take_their_default() {
        let settings = read(r#"{"format":1}"#).unwrap();
        assert_eq!(settings, LayoutSettings::default());
    }

    #[test]
    fn an_enum_written_alone_has_the_text_of_the_table() {
        super::check_line_pitch_mode();
        super::check_page_side();
        super::check_writing_mode();
        super::check_non_linear();
        super::check_color_scheme();
        super::check_hyphenation();
        super::check_generic_family();
    }

    #[test]
    fn any_bytes_and_deep_nesting_are_errors_and_never_panic() {
        let deep = format!("{{\"format\":1,\"x\":{}", "[".repeat(100_000));
        for text in [
            "",
            "[",
            "null",
            "{\"format\":-1}",
            "{\"format\":1,\"font_size\":\"a\"}",
            &deep,
        ] {
            assert!(read(text).is_err(), "{:?}", &text[..text.len().min(40)]);
        }
    }
}
