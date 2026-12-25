//! 本の向きの判定: 文字を右から左に書く言語か、本を縦書きにするか。

/// 右から左に書く文字の札。
const RTL_SCRIPTS: [&str; 7] = ["arab", "hebr", "syrc", "thaa", "nkoo", "adlm", "rohg"];
/// 文字の札が無いとき、ふつう右から左の文字で書く主な言語。IANA の言語の札の登録で文字の札を省く言語
/// （`Suppress-Script`）と、CLDR の likelySubtags がアラビア文字を補う言語、それらと同じ言語の別の札。
/// ラテン文字でも広く書く言語（`ku` など）は入れない。
const RTL_LANGUAGES: [&str; 31] = [
    "ar", "ara", "arb", "arz", "azb", "bal", "ckb", "dv", "fa", "fas", "he", "heb", "iw", "ji",
    "ks", "lrc", "mzn", "per", "pnb", "prs", "ps", "pus", "sd", "snd", "syr", "ug", "uig", "ur",
    "urd", "yi", "yid",
];

/// 言語の札が、右から左に書く文字の言語を指すか。札の区切りは `-` と `_` で、大文字小文字は分けない。
/// 文字の札があれば文字で決める（`ar-Latn` は右から左でない）。`.`・`@` から後ろは読まない。
pub(crate) fn is_rtl_language(tag: &str) -> bool {
    // 先頭の 64 バイトで足りる。
    let tag = tag.trim_ascii();
    let tag = &tag[..tag.floor_char_boundary(64)];
    let tag = tag.split(['.', '@']).next().unwrap_or("");
    let mut parts = tag.split(['-', '_']);
    let primary = parts.next().unwrap_or("");
    // 単独の文字（`u`・`x`）から後ろは拡張と私用の部分で、文字の札ではない。
    let script = parts
        .take_while(|part| part.len() > 1)
        .find(|part| part.len() == 4 && part.bytes().all(|b| b.is_ascii_alphabetic()));
    let is = |list: &[&str], part: &str| list.iter().any(|name| part.eq_ignore_ascii_case(name));
    match script {
        Some(script) => is(&RTL_SCRIPTS, script),
        None => is(&RTL_LANGUAGES, primary) || primary.eq_ignore_ascii_case("nqo"),
    }
}

/// スタイルシートが縦に流す `writing-mode`（`vertical-*`・`sideways-*`。`-epub-` 付きも含む）を書いているか。
pub(crate) fn declares_vertical(css: &str) -> bool {
    let squashed: String = css.chars().filter(|c| !c.is_whitespace()).collect();
    squashed.contains("writing-mode:vertical") || squashed.contains("writing-mode:sideways-")
}

/// 本を縦書きにするか。CSS が縦書きを言えば縦書き。CSS が言わず、ページが右から左に進むだけの本は、
/// 本の言語（`language` は最初の値）が右から左に書く文字の言語なら横書き、それ以外は縦書き。
pub(crate) fn is_vertical(
    css_vertical: bool,
    rtl_progression: bool,
    language: Option<&str>,
) -> bool {
    css_vertical || (rtl_progression && !language.is_some_and(is_rtl_language))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn right_to_left_tags_are_told_apart() {
        for tag in [
            "ar",
            "AR",
            "ar-EG",
            "ar_EG",
            "ar_EG.UTF-8",
            " he ",
            "iw",
            "heb",
            "fa-IR",
            "ur",
            "yi",
            "ji",
            "ckb",
            "nqo",
            "ks",
            "azb",
            "pnb",
            "prs",
            "arb",
            "arz",
            "mzn",
            "lrc",
            "bal",
            "ug-Arab-CN",
            "und-Hebr",
            "ku-Arab",
            "pa_arab_PK",
            "az-Arab",
            "ar-u-nu-latn",
            "ar-x-latn",
        ] {
            assert!(is_rtl_language(tag), "{tag}");
        }
        for tag in [
            "",
            "ja",
            "ja-JP",
            "zh-Hant",
            "ko",
            "en",
            "fr",
            "ar-Latn",
            "ar_latn_EG",
            "ug-Cyrl",
            "sd-Deva",
            "he-Latn-IL",
            "ks-Deva",
            "ku",
            "und",
            "arn",
            "x-ar",
            "en-x-Arab",
        ] {
            assert!(!is_rtl_language(tag), "{tag}");
        }
    }

    #[test]
    fn css_wins_and_the_spine_alone_depends_on_the_language() {
        assert!(is_vertical(true, false, Some("ar")));
        assert!(is_vertical(true, true, Some("he")));
        assert!(!is_vertical(false, true, Some("ar")));
        assert!(is_vertical(false, true, Some("ja")));
        assert!(is_vertical(false, true, Some("en")));
        assert!(is_vertical(false, true, None));
        assert!(!is_vertical(false, false, Some("ja")));
    }

    #[test]
    fn a_vertical_writing_mode_is_found_with_spaces_and_the_prefix() {
        assert!(declares_vertical("html { writing-mode : vertical-rl }"));
        assert!(declares_vertical("body{-epub-writing-mode:\n vertical-lr}"));
        assert!(declares_vertical("html{writing-mode:sideways-rl}"));
        assert!(declares_vertical("html{writing-mode:sideways-lr}"));
        assert!(!declares_vertical("body{writing-mode:horizontal-tb}"));
    }
}
