//! 設定の値の範囲（`LayoutSettings::validate` の doc の表）のテスト。
//! 範囲の中の値は丸めても変わらず、範囲の外の値は範囲の端になり、ページ割りの鍵は丸めた値で決まる。

use crate::cache::settings_cache_key;
use crate::{earlier_default_settings, LayoutSettings, NonLinear, WritingMode};

fn in_range_cases() -> Vec<LayoutSettings> {
    let mut cases = vec![LayoutSettings::default(), earlier_default_settings()];
    let s = LayoutSettings {
        margin_top: Some(10.0),
        margin_right: Some(0.0),
        margin_bottom: Some(60.0),
        margin_left: Some(199.0),
        line_pitch: Some(30.0),
        max_line_length: Some(300.0),
        ruby_scale: 0.4,
        letter_spacing: 1.5,
        writing_mode: Some(WritingMode::Vertical),
        non_linear: NonLinear::InFlow,
        ..LayoutSettings::default()
    };
    cases.push(s);
    let s = LayoutSettings {
        page_width: 64.0,
        page_height: 16384.0,
        margin: Some(0.0),
        font_size: 4.0,
        ruby_scale: 0.2,
        letter_spacing: -2.0,
        ..LayoutSettings::default()
    };
    cases.push(s);
    let s = LayoutSettings {
        page_width: 400.0,
        page_height: 400.0,
        margin: Some(40.0),
        font_size: 320.0,
        line_pitch: Some(3200.0),
        ruby_scale: 1.0,
        ..LayoutSettings::default()
    };
    cases.push(s);
    cases
}

#[test]
fn values_inside_their_ranges_are_not_changed() {
    for s in in_range_cases() {
        s.validate().unwrap();
        assert_eq!(s.normalized(), s);
        assert_eq!(settings_cache_key(&s), settings_cache_key(&s.normalized()));
    }
}

#[test]
fn values_outside_their_ranges_become_the_nearest_value_of_the_range() {
    let rounded = |change: &dyn Fn(&mut LayoutSettings)| {
        let mut s = LayoutSettings::default();
        change(&mut s);
        s.validate().unwrap();
        s.normalized()
    };
    assert_eq!(rounded(&|s| s.page_width = 10.0).page_width, 64.0);
    assert_eq!(rounded(&|s| s.page_height = 1e9).page_height, 16384.0);
    // 全辺の余白は長い辺（800）の 1/3 までで（辺ごとの 1/3 は組むときに掛ける）、辺ごとの余白は
    // その辺の向き（高さ 800）の 1/3 まで。
    assert_eq!(
        rounded(&|s| s.margin = Some(500.0)).margin,
        Some(800.0 / 3.0)
    );
    assert_eq!(
        rounded(&|s| s.margin_top = Some(500.0)).margin_top,
        Some(800.0 / 3.0)
    );
    assert_eq!(
        rounded(&|s| s.margin_left = Some(500.0)).margin_left,
        Some(200.0)
    );
    assert_eq!(rounded(&|s| s.font_size = 1.0).font_size, 4.0);
    // 字の大きさの上限は、余白を引いた版面（510 x 710）の短い辺。指定の無い辺は 45 とみなすので、
    // `margin` が `None` でも 45 でも同じ。
    assert_eq!(rounded(&|s| s.font_size = 5000.0).font_size, 510.0);
    assert_eq!(
        rounded(&|s| {
            s.margin = Some(45.0);
            s.font_size = 5000.0;
        })
        .font_size,
        510.0
    );
    // 行送りと字間は、丸めた後の字の大きさ（21）の倍数。
    assert_eq!(
        rounded(&|s| s.line_pitch = Some(1.0)).line_pitch,
        Some(10.5)
    );
    assert_eq!(
        rounded(&|s| s.line_pitch = Some(1e6)).line_pitch,
        Some(210.0)
    );
    assert_eq!(
        rounded(&|s| s.letter_spacing = -100.0).letter_spacing,
        -10.5
    );
    assert_eq!(rounded(&|s| s.letter_spacing = 100.0).letter_spacing, 42.0);
    assert_eq!(rounded(&|s| s.ruby_scale = 0.05).ruby_scale, 0.2);
    assert_eq!(rounded(&|s| s.ruby_scale = 5.0).ruby_scale, 1.0);
    assert_eq!(
        rounded(&|s| s.max_line_length = Some(3.0)).max_line_length,
        Some(21.0)
    );
}

#[test]
fn rounding_twice_changes_nothing_and_the_key_follows_the_rounded_values() {
    let wild = LayoutSettings {
        page_width: 3.0,
        margin: Some(900.0),
        font_size: 9999.0,
        line_pitch: Some(0.01),
        ruby_scale: 9.0,
        letter_spacing: -50.0,
        max_line_length: Some(1.0),
        ..LayoutSettings::default()
    };
    wild.validate().unwrap();
    let once = wild.normalized();
    assert_eq!(once.normalized(), once);
    assert_eq!(settings_cache_key(&wild), settings_cache_key(&once));
    // 同じ組み方になる設定は同じ鍵で、違う組み方になる設定は違う鍵。
    let mut other = once.clone();
    other.ruby_scale = 0.9;
    assert_ne!(settings_cache_key(&other), settings_cache_key(&once));
}

#[test]
fn the_with_methods_make_the_same_settings_as_assignment() {
    use crate::{Color, ColorScheme, GenericFamily, Hyphenation, PageSide};
    let fonts = std::collections::BTreeMap::from([(GenericFamily::Monospace, vec!["M".into()])]);
    let by_method = LayoutSettings::default()
        .with_page_width(700.0)
        .with_page_height(900.0)
        .with_margin(10.0)
        .with_margins(1.0, 2.0, 3.0, 4.0)
        .with_first_page_side(PageSide::Left)
        .with_max_line_length(300.0)
        .with_font_size(18.0)
        .with_font_family("A")
        .with_override_css_font_family(true)
        .with_latin_font_family("B")
        .with_generic_families(fonts.clone())
        .with_line_pitch(30.0)
        .with_ruby_scale(0.4)
        .with_ruby_visible(false)
        .with_letter_spacing(1.0)
        .with_writing_mode(WritingMode::Vertical)
        .with_text_color(Color::rgb(1, 2, 3))
        .with_background_color(Color::rgb(4, 5, 6))
        .with_override_css_color(true)
        .with_non_linear(NonLinear::InFlow)
        .with_color_scheme(ColorScheme::Dark)
        .with_user_css("p {}")
        .with_default_language("ko")
        .with_hyphenation(Hyphenation::Off);
    let by_assignment = LayoutSettings {
        page_width: 700.0,
        page_height: 900.0,
        margin: Some(10.0),
        margin_top: Some(1.0),
        margin_right: Some(2.0),
        margin_bottom: Some(3.0),
        margin_left: Some(4.0),
        first_page_side: Some(PageSide::Left),
        max_line_length: Some(300.0),
        font_size: 18.0,
        font_family: "A".to_string(),
        override_css_font_family: true,
        latin_font_family: Some("B".to_string()),
        generic_families: fonts,
        line_pitch: Some(30.0),
        ruby_scale: 0.4,
        ruby_visible: false,
        letter_spacing: 1.0,
        writing_mode: Some(WritingMode::Vertical),
        text_color: Some(Color::rgb(1, 2, 3)),
        background_color: Some(Color::rgb(4, 5, 6)),
        override_css_color: true,
        non_linear: NonLinear::InFlow,
        color_scheme: ColorScheme::Dark,
        user_css: Some("p {}".into()),
        default_language: Some("ko".to_string()),
        hyphenation: Hyphenation::Off,
    };
    assert_eq!(by_method, by_assignment);

    // どの欄も既定と違う値を入れてあることを確かめる。欄を足すと、ここがコンパイルエラーになる。
    macro_rules! every_field_differs {
        ($($field:ident),*) => {{
            let default = LayoutSettings::default();
            let LayoutSettings { $($field),* } = by_assignment;
            $(assert_ne!($field, default.$field, stringify!($field));)*
        }};
    }
    every_field_differs!(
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
        hyphenation
    );

    let one_by_one = LayoutSettings::default()
        .with_generic_family(GenericFamily::Monospace, ["M"])
        .with_generic_family(GenericFamily::Serif, vec!["S".to_string()]);
    assert_eq!(one_by_one.generic_families.len(), 2);
    assert_eq!(
        one_by_one.generic_families[&GenericFamily::Monospace],
        ["M"]
    );
}
