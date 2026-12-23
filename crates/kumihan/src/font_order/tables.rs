//! OS ごとの、代わりの字体の名前の表。もとは cosmic-text 0.19 の表を写したデータで（香港の並びだけ、近い繁体字の台湾の家族を続けた）、3 つとも常に
//! コンパイルする（どの表を使うかだけを `cfg` で選ぶので、Linux の CI で 3 つとも検査できる）。

use super::HanForm;
use unicode_script::Script;

/// unix の表。
pub(crate) mod unix {
    use super::{HanForm, Script};

    // Fallbacks to use after any script specific fallbacks
    pub(crate) fn common_fallback() -> &'static [&'static str] {
        //TODO: abstract style (sans/serif/monospaced)
        &[
            /* Sans-serif fallbacks */
            "Noto Sans",
            /* More sans-serif fallbacks */
            "DejaVu Sans",
            "FreeSans",
            /* Mono fallbacks */
            "Noto Sans Mono",
            "DejaVu Sans Mono",
            "FreeMono",
            /* Symbols fallbacks */
            "Noto Sans Symbols",
            "Noto Sans Symbols2",
            /* Emoji fallbacks*/
            "Noto Color Emoji",
            //TODO: Add CJK script here for doublewides?
        ]
    }

    // Fallbacks to never use
    pub(crate) fn forbidden_fallback() -> &'static [&'static str] {
        &[]
    }

    fn han_unification(han: HanForm) -> &'static [&'static str] {
        match han {
            // Japan
            HanForm::Ja => &["Noto Sans CJK JP"],
            // Korea
            HanForm::Ko => &["Noto Sans CJK KR"],
            // Hong Kong（その家族が入っていない機械では、近い繁体字の台湾の家族に落とす）
            HanForm::Hk => &["Noto Sans CJK HK", "Noto Sans CJK TC"],
            // Taiwan
            HanForm::Tc => &["Noto Sans CJK TC"],
            // Simplified Chinese (mainland China)
            HanForm::Sc => &["Noto Sans CJK SC"],
        }
    }

    // Fallbacks to use per script
    pub(crate) fn script_fallback(script: Script, han: HanForm) -> &'static [&'static str] {
        //TODO: abstract style (sans/serif/monospaced)
        match script {
            Script::Adlam => &["Noto Sans Adlam", "Noto Sans Adlam Unjoined"],
            Script::Arabic => &["Noto Sans Arabic"],
            Script::Armenian => &["Noto Sans Armenian"],
            Script::Bengali => &["Noto Sans Bengali"],
            Script::Bopomofo => han_unification(han),
            //TODO: DejaVu Sans would typically be selected for braille characters,
            // but this breaks alignment when used alongside monospaced text.
            // By requesting the use of FreeMono first, this issue can be avoided.
            Script::Braille => &["FreeMono"],
            Script::Buhid => &["Noto Sans Buhid"],
            Script::Chakma => &["Noto Sans Chakma"],
            Script::Cherokee => &["Noto Sans Cherokee"],
            Script::Deseret => &["Noto Sans Deseret"],
            Script::Devanagari => &["Noto Sans Devanagari"],
            Script::Ethiopic => &["Noto Sans Ethiopic"],
            Script::Georgian => &["Noto Sans Georgian"],
            Script::Gothic => &["Noto Sans Gothic"],
            Script::Grantha => &["Noto Sans Grantha"],
            Script::Gujarati => &["Noto Sans Gujarati"],
            Script::Gurmukhi => &["Noto Sans Gurmukhi"],
            Script::Han => han_unification(han),
            Script::Hangul => han_unification(HanForm::Ko),
            Script::Hanunoo => &["Noto Sans Hanunoo"],
            Script::Hebrew => &["Noto Sans Hebrew"],
            Script::Hiragana => han_unification(HanForm::Ja),
            Script::Javanese => &["Noto Sans Javanese"],
            Script::Kannada => &["Noto Sans Kannada"],
            Script::Katakana => han_unification(HanForm::Ja),
            Script::Khmer => &["Noto Sans Khmer"],
            Script::Lao => &["Noto Sans Lao"],
            Script::Malayalam => &["Noto Sans Malayalam"],
            Script::Mongolian => &["Noto Sans Mongolian"],
            Script::Myanmar => &["Noto Sans Myanmar"],
            Script::Oriya => &["Noto Sans Oriya"],
            Script::Runic => &["Noto Sans Runic"],
            Script::Sinhala => &["Noto Sans Sinhala"],
            Script::Syriac => &["Noto Sans Syriac"],
            Script::Tagalog => &["Noto Sans Tagalog"],
            Script::Tagbanwa => &["Noto Sans Tagbanwa"],
            Script::Tai_Le => &["Noto Sans Tai Le"],
            Script::Tai_Tham => &["Noto Sans Tai Tham"],
            Script::Tai_Viet => &["Noto Sans Tai Viet"],
            Script::Tamil => &["Noto Sans Tamil"],
            Script::Telugu => &["Noto Sans Telugu"],
            Script::Thaana => &["Noto Sans Thaana"],
            Script::Thai => &["Noto Sans Thai"],
            //TODO: no sans script?
            Script::Tibetan => &["Noto Serif Tibetan"],
            Script::Tifinagh => &["Noto Sans Tifinagh"],
            Script::Vai => &["Noto Sans Vai"],
            //TODO: Use han_unification?
            Script::Yi => &["Noto Sans Yi", "Noto Sans CJK SC"],
            _ => &[],
        }
    }
}

/// windows の表。
pub(crate) mod windows {
    use super::{HanForm, Script};

    // Fallbacks to use after any script specific fallbacks
    pub(crate) fn common_fallback() -> &'static [&'static str] {
        //TODO: abstract style (sans/serif/monospaced)
        &[
            "Segoe UI",
            "Segoe UI Emoji",
            "Segoe UI Symbol",
            "Segoe UI Historic",
            //TODO: Add CJK script here for doublewides?
        ]
    }

    // Fallbacks to never use
    pub(crate) fn forbidden_fallback() -> &'static [&'static str] {
        &[]
    }

    fn han_unification(han: HanForm) -> &'static [&'static str] {
        //TODO!
        match han {
            // Japan
            HanForm::Ja => &["Yu Gothic"],
            // Korea
            HanForm::Ko => &["Malgun Gothic"],
            // Hong Kong"
            HanForm::Hk => &["MingLiU_HKSCS", "Microsoft JhengHei UI"],
            // Taiwan
            HanForm::Tc => &["Microsoft JhengHei UI"],
            // Simplified Chinese (mainland China)
            HanForm::Sc => &["Microsoft YaHei UI"],
        }
    }

    // Fallbacks to use per script
    pub(crate) fn script_fallback(script: Script, han: HanForm) -> &'static [&'static str] {
        //TODO: better match https://github.com/chromium/chromium/blob/master/third_party/blink/renderer/platform/fonts/win/font_fallback_win.cc#L99
        match script {
            Script::Adlam => &["Ebrima"],
            Script::Bengali => &["Nirmala UI"],
            Script::Canadian_Aboriginal => &["Gadugi"],
            Script::Chakma => &["Nirmala UI"],
            Script::Cherokee => &["Gadugi"],
            Script::Devanagari => &["Nirmala UI"],
            Script::Ethiopic => &["Ebrima"],
            Script::Gujarati => &["Nirmala UI"],
            Script::Gurmukhi => &["Nirmala UI"],
            Script::Han => han_unification(han),
            Script::Hangul => han_unification(HanForm::Ko),
            Script::Hiragana => han_unification(HanForm::Ja),
            Script::Javanese => &["Javanese Text"],
            Script::Kannada => &["Nirmala UI"],
            Script::Katakana => han_unification(HanForm::Ja),
            Script::Khmer => &["Leelawadee UI"],
            Script::Lao => &["Leelawadee UI"],
            Script::Malayalam => &["Nirmala UI"],
            Script::Mongolian => &["Mongolian Baiti"],
            Script::Myanmar => &["Myanmar Text"],
            Script::Oriya => &["Nirmala UI"],
            Script::Sinhala => &["Nirmala UI"],
            Script::Tamil => &["Nirmala UI"],
            Script::Telugu => &["Nirmala UI"],
            Script::Thaana => &["MV Boli"],
            Script::Thai => &["Leelawadee UI"],
            Script::Tibetan => &["Microsoft Himalaya"],
            Script::Tifinagh => &["Ebrima"],
            Script::Vai => &["Ebrima"],
            Script::Yi => &["Microsoft Yi Baiti"],
            _ => &[],
        }
    }
}

/// macos の表。
pub(crate) mod macos {
    use super::{HanForm, Script};

    // Fallbacks to use after any script specific fallbacks
    pub(crate) fn common_fallback() -> &'static [&'static str] {
        &[
            ".SF NS",
            "Menlo",
            "Apple Color Emoji",
            "Geneva",
            "Arial Unicode MS",
        ]
    }

    // Fallbacks to never use
    pub(crate) fn forbidden_fallback() -> &'static [&'static str] {
        &[".LastResort"]
    }

    fn han_unification(han: HanForm) -> &'static [&'static str] {
        match han {
            // Japan
            HanForm::Ja => &["Hiragino Sans"],
            // Korea
            HanForm::Ko => &["Apple SD Gothic Neo"],
            // Hong Kong（その家族が入っていない機械では、近い繁体字の台湾の家族に落とす）
            HanForm::Hk => &["PingFang HK", "PingFang TC", "Heiti TC", "Songti TC"],
            // Taiwan（PingFang が一覧に出ない機械がある。Heiti TC には太字が無いので、太字は Songti TC）
            HanForm::Tc => &["PingFang TC", "Heiti TC", "Songti TC"],
            // Simplified Chinese (mainland China)（PingFang が一覧に出ない機械は Hiragino Sans GB から）
            HanForm::Sc => &["PingFang SC", "Hiragino Sans GB", "Heiti SC", "Songti SC"],
        }
    }

    // Fallbacks to use per script
    pub(crate) fn script_fallback(script: Script, han: HanForm) -> &'static [&'static str] {
        //TODO: abstract style (sans/serif/monospaced)
        //TODO: pull more data from about:config font.name-list.sans-serif in Firefox
        match script {
            Script::Adlam => &["Noto Sans Adlam"],
            Script::Arabic => &["Geeza Pro"],
            Script::Armenian => &["Noto Sans Armenian"],
            Script::Bengali => &["Bangla Sangam MN"],
            Script::Buhid => &["Noto Sans Buhid"],
            Script::Canadian_Aboriginal => &["Euphemia UCAS"],
            Script::Chakma => &["Noto Sans Chakma"],
            Script::Devanagari => &["Devanagari Sangam MN"],
            Script::Ethiopic => &["Kefa", "Kefa III"],
            Script::Gothic => &["Noto Sans Gothic"],
            Script::Grantha => &["Grantha Sangam MN"],
            Script::Gujarati => &["Gujarati Sangam MN"],
            Script::Gurmukhi => &["Gurmukhi Sangam MN"],
            Script::Han => han_unification(han),
            Script::Hangul => han_unification(HanForm::Ko),
            Script::Hanunoo => &["Noto Sans Hanunoo"],
            Script::Hebrew => &["Arial"],
            Script::Hiragana => han_unification(HanForm::Ja),
            Script::Javanese => &["Noto Sans Javanese"],
            Script::Kannada => &["Noto Sans Kannada"],
            Script::Katakana => han_unification(HanForm::Ja),
            Script::Khmer => &["Khmer Sangam MN"],
            Script::Lao => &["Lao Sangam MN"],
            Script::Malayalam => &["Malayalam Sangam MN"],
            Script::Mongolian => &["Noto Sans Mongolian"],
            Script::Myanmar => &["Noto Sans Myanmar"],
            Script::Oriya => &["Noto Sans Oriya"],
            Script::Sinhala => &["Sinhala Sangam MN"],
            Script::Syriac => &["Noto Sans Syriac"],
            Script::Tagalog => &["Noto Sans Tagalog"],
            Script::Tagbanwa => &["Noto Sans Tagbanwa"],
            Script::Tai_Le => &["Noto Sans Tai Le"],
            Script::Tai_Tham => &["Noto Sans Tai Tham"],
            Script::Tai_Viet => &["Noto Sans Tai Viet"],
            Script::Tamil => &["InaiMathi"],
            Script::Telugu => &["Telugu Sangam MN", "Kohinoor Telugu"],
            Script::Thaana => &["Noto Sans Thaana"],
            Script::Thai => &["Ayuthaya", "Thonburi"],
            Script::Tibetan => &["Kailasa"],
            Script::Tifinagh => &["Noto Sans Tifinagh"],
            Script::Vai => &["Noto Sans Vai"],
            //TODO: Use han_unification?
            Script::Yi => &["Noto Sans Yi", "PingFang SC"],
            _ => &[],
        }
    }
}

/// 本文の家族が入っていないときに使う明朝の家族。前にあるものを先に使う。
///
/// Windows と macOS は、OS の明朝の後ろに、Unix と同じ Noto の明朝を置く（OS の明朝が無いときだけ使う）。
pub(crate) fn mincho(os: super::Os, han: HanForm) -> impl Iterator<Item = &'static str> {
    use super::Os;
    let own: &[&str] = match (os, han) {
        (Os::Windows, HanForm::Ja) => &["Yu Mincho", "MS Mincho"],
        (Os::Windows, HanForm::Sc) => &["SimSun"],
        (Os::Windows, HanForm::Tc) => &["PMingLiU"],
        (Os::Windows, HanForm::Hk) => &["MingLiU_HKSCS", "PMingLiU"],
        (Os::Windows, HanForm::Ko) => &["Batang"],
        (Os::Macos, HanForm::Ja) => &["Hiragino Mincho ProN"],
        (Os::Macos, HanForm::Sc) => &["Songti SC"],
        (Os::Macos, HanForm::Tc | HanForm::Hk) => &["Songti TC"],
        (Os::Macos, HanForm::Ko) => &["AppleMyungjo"],
        (Os::Unix, _) => &[],
    };
    let noto: &[&str] = match han {
        HanForm::Ja => &["Noto Serif CJK JP", "Noto Serif JP"],
        HanForm::Sc => &["Noto Serif CJK SC", "Noto Serif SC"],
        HanForm::Tc => &["Noto Serif CJK TC", "Noto Serif TC"],
        HanForm::Hk => &["Noto Serif CJK HK", "Noto Serif CJK TC"],
        HanForm::Ko => &["Noto Serif CJK KR", "Noto Serif KR"],
    };
    own.iter().chain(noto).copied()
}
