//! 言語の文字列から、同じ符号位置の漢字を描く字体の地域（日本・韓国・中国の簡体・台湾・香港）を決める。
//!
//! 読むのは、BCP 47 の言語の札のうち、主な言語・文字（`Hans`・`Hant`。台湾の `Hanb`・`Bopo` と、古い
//! Windows の `zh-CHS`・`zh-CHT` を含む）・地域の 3 つだけ。`.` と `@` から後ろ（環境変数の値の飾り）は読まない。確保をせず、
//! ASCII の比べだけで読み、どんなバイト列でも落ちない。漢字の字体を決められない言語（`en` や、読めない
//! 値）は「何も言わない」（`None`）にして、呼ぶ側が外側の言語や次の候補を使う。

/// 漢字の字体の地域。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum HanForm {
    /// 日本。
    Ja,
    /// 韓国。
    Ko,
    /// 中国の簡体。
    Sc,
    /// 台湾の繁体。
    Tc,
    /// 香港の繁体。
    Hk,
}

impl HanForm {
    /// どこからも言語が決まらないときの字体。
    pub(crate) const DEFAULT: HanForm = HanForm::Ja;

    /// 地域の数。
    pub(crate) const COUNT: usize = 5;

    /// 覚えの枠の添字（0 から `COUNT` の手前まで）。保存する鍵の `code` とは別で、並びの都合で
    /// 変えてよい。
    pub(crate) const fn index(self) -> usize {
        match self {
            HanForm::Ja => 0,
            HanForm::Ko => 1,
            HanForm::Sc => 2,
            HanForm::Tc => 3,
            HanForm::Hk => 4,
        }
    }

    /// 保存する鍵に書く、固定の番号（1 から。一度決めたら変えない）。
    pub(crate) const fn code(self) -> u8 {
        match self {
            HanForm::Ja => 1,
            HanForm::Ko => 2,
            HanForm::Sc => 3,
            HanForm::Tc => 4,
            HanForm::Hk => 5,
        }
    }

    /// 札が、漢字の字体の地域を決めない、ほかの言語（`en`・`fr` など）を指していると分かるか。
    /// 主な言語が 2〜3 字の英字で、日本語・韓国語・中国語の系統でないものだけを指す。空の値、読めない値
    /// （壊れた部分、数字など）、言語が決まらない値（`und`・`mul`・`mis`・`zxx`）は、何も分からないので偽。
    pub(crate) fn names_other_language(tag: &str) -> bool {
        if HanForm::of_language(tag).is_some() {
            return false;
        }
        let bytes = tag.as_bytes();
        let bytes = bytes.get(..64).unwrap_or(bytes).trim_ascii();
        let end = bytes
            .iter()
            .position(|&b| b == b'.' || b == b'@')
            .unwrap_or(bytes.len());
        let mut parts = Parts {
            rest: Some(&bytes[..end]),
        };
        let Some(Some(primary)) = parts.next() else {
            return false;
        };
        (2..=3).contains(&primary.len())
            && primary.iter().all(u8::is_ascii_alphabetic)
            && ![&b"und"[..], b"mul", b"mis", b"zxx"]
                .iter()
                .any(|name| eq(primary, name))
    }

    /// 言語の札から、漢字の字体の地域。決められなければ `None`。
    pub(crate) fn of_language(tag: &str) -> Option<HanForm> {
        // 先頭から 64 バイトまでを読めば足りる（長い私用の部分で、言語が消えない）。
        let bytes = tag.as_bytes();
        let bytes = bytes.get(..64).unwrap_or(bytes).trim_ascii();
        // `.` と `@` から後ろは、札でなく環境変数の値の飾り（`zh_TW.Big5`・`ko_KR.UTF-8`・`ja_JP@euro`）
        // なので、そこを札の終わりとして読む。
        let end = bytes
            .iter()
            .position(|&b| b == b'.' || b == b'@')
            .unwrap_or(bytes.len());
        let bytes = &bytes[..end];
        let mut parts = Parts { rest: Some(bytes) };
        let primary = parts.next()??;
        let mut extension_yue = false;
        let kind = if eq(primary, b"ja") || eq(primary, b"jpn") {
            Chinese::Japanese
        } else if eq(primary, b"ko") || eq(primary, b"kor") {
            Chinese::Korean
        } else if [
            &b"zh"[..],
            b"zho",
            b"chi",
            b"cmn",
            b"nan",
            b"hak",
            b"wuu",
            b"gan",
            b"hsn",
            b"cdo",
        ]
        .iter()
        .any(|name| eq(primary, name))
        {
            Chinese::Plain
        } else if eq(primary, b"yue") {
            Chinese::Yue
        } else if eq(primary, b"lzh") {
            Chinese::Classical
        } else {
            return None;
        };

        // 主な言語のあとの部分を読む。拡張の言語（`zh-yue`）、文字、地域の順。単独の文字（`u`・`x`）が
        // 出たら、そこで打ち切る。
        let mut script: Option<Script> = None;
        let mut region: Option<Region> = None;
        let mut saw_extension = false;
        for part in parts {
            let part = part?;
            if part.len() == 1 {
                break;
            }
            if !saw_extension
                && script.is_none()
                && region.is_none()
                && part.len() == 3
                && part.iter().all(u8::is_ascii_alphabetic)
            {
                saw_extension = true;
                extension_yue = eq(part, b"yue");
                // 古い Windows の名前（`zh-CHT` は繁体、`zh-CHS` は簡体）は、文字の指定として読む。
                if eq(primary, b"zh") {
                    if eq(part, b"cht") {
                        script = Some(Script::Hant);
                    } else if eq(part, b"chs") {
                        script = Some(Script::Hans);
                    }
                }
            } else if script.is_none() && region.is_none() && part.len() == 4 {
                script = if eq(part, b"hans") {
                    Some(Script::Hans)
                } else if eq(part, b"hant") || eq(part, b"hanb") || eq(part, b"bopo") {
                    // `Hanb`（漢字と注音）と `Bopo`（注音）は、台湾の繁体字の本の札。
                    Some(Script::Hant)
                } else {
                    Some(Script::Other)
                };
            } else if region.is_none()
                && ((part.len() == 2 && part.iter().all(u8::is_ascii_alphabetic))
                    || (part.len() == 3 && part.iter().all(u8::is_ascii_digit)))
            {
                region = Some(if eq(part, b"cn") || eq(part, b"sg") || eq(part, b"my") {
                    Region::Mainland
                } else if eq(part, b"tw") {
                    Region::Taiwan
                } else if eq(part, b"hk") || eq(part, b"mo") {
                    Region::HongKong
                } else {
                    Region::Other
                });
            }
        }
        match kind {
            Chinese::Japanese => return Some(HanForm::Ja),
            Chinese::Korean => return Some(HanForm::Ko),
            _ => {}
        }
        let kind = if extension_yue { Chinese::Yue } else { kind };
        // 香港の言語（広東語）は、文字が簡体でなく、地域が中国・台湾でもないとき（書かれていないときと、
        // `yue-US` のように香港と関係の無い地域が付いたとき）、香港とみなす。漢文は、文字が書かれていなければ
        // 繁体とみなす。
        if kind == Chinese::Yue && matches!(region, None | Some(Region::Other)) {
            region = Some(Region::HongKong);
        }
        if kind == Chinese::Classical && script.is_none() {
            script = Some(Script::Hant);
        }
        Some(match (script, region) {
            (Some(Script::Hans), _) => HanForm::Sc,
            (Some(Script::Hant), Some(Region::HongKong)) => HanForm::Hk,
            (Some(Script::Hant), _) => HanForm::Tc,
            (_, Some(Region::Taiwan)) => HanForm::Tc,
            (_, Some(Region::HongKong)) => HanForm::Hk,
            _ => HanForm::Sc,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Chinese {
    Japanese,
    Korean,
    Plain,
    Yue,
    Classical,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Script {
    Hans,
    Hant,
    Other,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Region {
    Mainland,
    Taiwan,
    HongKong,
    Other,
}

/// 大文字と小文字を区別せずに比べる（`name` は小文字）。
fn eq(part: &[u8], name: &[u8]) -> bool {
    part.eq_ignore_ascii_case(name)
}

/// `-` と `_` で分けた部分。1〜8 字の英数字でない部分は、`None`（札が壊れている）として返す。
struct Parts<'a> {
    rest: Option<&'a [u8]>,
}

impl<'a> Iterator for Parts<'a> {
    type Item = Option<&'a [u8]>;

    fn next(&mut self) -> Option<Self::Item> {
        let rest = self.rest?;
        let end = rest.iter().position(|&b| b == b'-' || b == b'_');
        let (part, next) = match end {
            Some(i) => (&rest[..i], Some(&rest[i + 1..])),
            None => (rest, None),
        };
        self.rest = next;
        let valid = (1..=8).contains(&part.len()) && part.iter().all(u8::is_ascii_alphanumeric);
        // 壊れた部分が出たら、そこで読みを止める（`?` で札ごと捨てる）。
        if !valid {
            self.rest = None;
        }
        Some(valid.then_some(part))
    }
}

#[cfg(test)]
mod tests {
    use super::HanForm::{self, *};

    fn form(tag: &str) -> Option<HanForm> {
        HanForm::of_language(tag)
    }

    #[test]
    fn another_language_is_told_from_an_unreadable_value() {
        for tag in [
            "en",
            "en-US",
            "EN",
            "fr",
            "de_DE",
            "pt-BR",
            "eng",
            "ru",
            "en-!!x",
            " en ",
            "en_US.UTF-8",
            "en@euro",
        ] {
            assert!(HanForm::names_other_language(tag), "{tag:?}");
        }
        for tag in [
            "",
            " ",
            "!!",
            "123",
            "e",
            "x-private",
            "und",
            "mul",
            "mis",
            "zxx",
            "en!!x",
            "-en",
            "ja",
            "ko",
            "zh",
            "zh-TW",
            "yue",
            "lzh",
            "jpn",
        ] {
            assert!(!HanForm::names_other_language(tag), "{tag:?}");
        }
        // 長すぎる主な部分、環境変数の飾りだけの値、非 ASCII。
        for tag in ["english", "あ", ".UTF-8", "@euro", "ENGLISH-us"] {
            assert!(!HanForm::names_other_language(tag), "{tag:?}");
        }
        assert!(!HanForm::names_other_language(&"e".repeat(100_000)));
    }

    #[test]
    fn japanese_and_korean_are_read_by_the_primary_part() {
        for tag in [
            "ja",
            "ja-JP",
            "ja_JP",
            "JA-jp",
            "jpn",
            "ja-u-ca-japanese",
            "ja-Jpan-JP",
        ] {
            assert_eq!(form(tag), Some(Ja), "{tag:?}");
        }
        for tag in ["ko", "ko-KR", "kor", "ko_KR", "ko-Kore"] {
            assert_eq!(form(tag), Some(Ko), "{tag:?}");
        }
    }

    #[test]
    fn chinese_is_told_by_the_script_before_the_region() {
        for tag in [
            "zh",
            "zh-CN",
            "zh-SG",
            "zh-Hans",
            "zh-Hans-CN",
            "cmn-Hans",
            "zh-Hans-TW",
            "zh-MY",
            "zho",
            "chi",
            "zh-XX",
        ] {
            assert_eq!(form(tag), Some(Sc), "{tag:?}");
        }
        for tag in [
            "zh-TW",
            "zh-Hant",
            "zh-Hant-TW",
            "zh-Hant-CN",
            "zh-Hant-US",
            "lzh",
            "lzh-TW",
        ] {
            assert_eq!(form(tag), Some(Tc), "{tag:?}");
        }
        for tag in [
            "zh-HK",
            "zh-Hant-HK",
            "zh-MO",
            "zh-Hant-MO",
            "yue",
            "yue-HK",
            "yue-Hant",
            "yue-US",
            "yue-Hant-US",
            "yue-JP",
            "zh-yue-US",
            "zh-yue",
            "zh-yue-HK",
        ] {
            assert_eq!(form(tag), Some(Hk), "{tag:?}");
        }
        for tag in [
            "yue-Hans",
            "yue-Hans-US",
            "yue-CN",
            "zh-yue-Hans",
            "lzh-Hans",
            "nan",
            "hak",
            "wuu",
            "gan",
            "hsn",
            "cdo",
        ] {
            assert_eq!(form(tag), Some(Sc), "{tag:?}");
        }
        // 知らない地域が付いた `zh` は簡体のまま（`harfrust` の表も `zh-xx` を `ZHS` とする）。
        for tag in ["zh-US", "zh-AU", "zh-GB", "zh-158", "zh-344"] {
            assert_eq!(form(tag), Some(Sc), "{tag:?}");
        }
        assert_eq!(form("nan-TW"), Some(Tc));
        // 広東語でも、地域が台湾なら台湾の字体。
        assert_eq!(form("yue-TW"), Some(Tc));
        assert_eq!(form("zh-cmn-Hans"), Some(Sc));
    }

    #[test]
    fn a_language_without_han_or_a_broken_value_says_nothing() {
        for tag in [
            "",
            " ",
            "und",
            "en",
            "en-US",
            "C",
            "POSIX",
            "*",
            "x-foo",
            "zh-",
            "-zh",
            "zh--TW",
            "jp",
            "ｊａ",
            "ja\u{0}",
            "ja\n",
            "ja-JP\u{0}",
            "fr-CA",
            "zh-Hant-TW-abcdefghi",
        ] {
            // 「ja\n」と、前後の空白だけは、空白を除いて読む。
            let expected = if tag == "ja\n" { Some(Ja) } else { None };
            assert_eq!(form(tag), expected, "{tag:?}");
        }
    }

    /// 環境変数の値（`LANG` など）の飾りは、札の終わりとして読む。
    #[test]
    fn the_decoration_of_an_environment_value_ends_the_tag() {
        for (tag, expected) in [
            ("ja_JP.UTF-8", Some(Ja)),
            ("ja-JP.UTF-8", Some(Ja)),
            ("ja@calendar", Some(Ja)),
            ("ko_KR.UTF-8", Some(Ko)),
            ("zh_TW.Big5", Some(Tc)),
            ("zh_CN.UTF-8", Some(Sc)),
            ("zh_HK.UTF-8@euro", Some(Hk)),
            ("zh_TW@modifier", Some(Tc)),
            ("en_US.UTF-8", None),
            ("C.UTF-8", None),
            (".UTF-8", None),
            ("@euro", None),
            ("ja\u{0}.UTF-8", None),
        ] {
            assert_eq!(form(tag), expected, "{tag:?}");
        }
    }

    /// 繁体字を表す、`Hant` 以外の札。
    #[test]
    fn the_other_tags_of_traditional_and_simplified_chinese_are_read() {
        for tag in [
            "zh-Hanb",
            "zh-Hanb-TW",
            "zh-Bopo",
            "zh-CHT",
            "zh-cht",
            "zh-CHT-TW",
            "zho-Hanb",
        ] {
            assert_eq!(form(tag), Some(Tc), "{tag:?}");
        }
        assert_eq!(form("zh-CHT-HK"), Some(Hk));
        assert_eq!(form("zh-Hanb-HK"), Some(Hk));
        for tag in ["zh-CHS", "zh-chs", "zh-CHS-CN", "zh-CHS-TW"] {
            assert_eq!(form(tag), Some(Sc), "{tag:?}");
        }
        // `CHT` は、`zh` の直後だけ。ほかの言語では、拡張の言語として読み飛ばす。
        assert_eq!(form("cmn-CHT"), Some(Sc));
    }

    #[test]
    fn the_private_use_part_and_the_extensions_are_not_read() {
        assert_eq!(
            form("zh-Hant-HK-x-whatever-longer-than-eight-chars"),
            Some(Hk)
        );
        assert_eq!(form("ja-x-private"), Some(Ja));
        assert_eq!(form("zh-u-ca-chinese-TW"), Some(Sc));
        // 長い値は、先頭から 64 バイトまでを読む。
        let long = format!("zh-Hant-HK-x-{}", "a".repeat(200));
        assert_eq!(form(&long), Some(Hk));
        let long = format!("{}-ja", "a".repeat(100));
        assert_eq!(form(&long), None);
    }

    #[test]
    fn any_bytes_are_read_without_panicking() {
        // 乱数の列（固定の種）で、壊れた値も長い値も読む。
        let alphabet: &[&str] = &[
            "ja",
            "zh",
            "yue",
            "-",
            "_",
            "Hant",
            "Hans",
            "HK",
            "x",
            "u",
            "1",
            "\u{0}",
            "ｚ",
            "é",
            " ",
            "a",
            "TW",
            "12345678",
            "123456789",
        ];
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        for _ in 0..20_000 {
            let mut tag = String::new();
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let count = (state % 12) as usize;
            for k in 0..count {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                tag.push_str(alphabet[(state >> (k % 8)) as usize % alphabet.len()]);
            }
            let _ = form(&tag);
        }
    }

    /// `HanForm` と OpenType の言語（`JAN`・`KOR`・`ZHS`・`ZHT`・`ZHH`）の対応が、`harfrust` の表とずれない。
    #[test]
    fn the_forms_agree_with_the_opentype_language_of_harfrust() {
        use harfrust::{Language, Script};
        let tag = |language: &str| {
            let language: Language = language.parse().expect("言語の札");
            let (_, languages) = Script::tags_for_language(None, Some(&language));
            languages
                .as_slice()
                .first()
                .map(|tag| String::from_utf8_lossy(&tag.to_be_bytes()).into_owned())
                .unwrap_or_default()
        };
        for (language, expected) in [
            ("ja", Ja),
            ("ja-JP", Ja),
            ("ko", Ko),
            ("zh", Sc),
            ("zh-CN", Sc),
            ("zh-SG", Sc),
            ("zh-Hans", Sc),
            ("zh-TW", Tc),
            ("zh-Hant", Tc),
            ("zh-HK", Hk),
            ("yue", Hk),
        ] {
            let open_type = match expected {
                Ja => "JAN ",
                Ko => "KOR ",
                Sc => "ZHS ",
                Tc => "ZHT ",
                Hk => "ZHH ",
            };
            assert_eq!(form(language), Some(expected), "{language}");
            assert_eq!(tag(language), open_type, "{language}");
        }
        // マカオは、harfrust の表でも香港の次に引かれる（香港の字体に寄せる）。
        assert_eq!(form("zh-MO"), Some(Hk));
    }
}
