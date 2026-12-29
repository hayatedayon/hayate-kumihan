//! `image-set()`（`-webkit-image-set()`）の候補の選び方。

use super::{split_top_level, split_value_tokens, url_token};

const NAME: &[u8] = b"image-set";

/// 読める画像の種類（`type()` と `<source type>`）。
pub(crate) fn supported_image_type(kind: &str) -> bool {
    matches!(
        kind.trim().to_ascii_lowercase().as_str(),
        "image/png"
            | "image/jpeg"
            | "image/gif"
            | "image/webp"
            | "image/svg+xml"
            | "image/avif"
            | "image/bmp"
    )
}

/// `before` の直後の `(` が、`image-set(` の始まりか。
pub(super) fn opens_image_set(before: &[u8]) -> bool {
    let Some(at) = before.len().checked_sub(NAME.len()) else {
        return false;
    };
    let ident = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_');
    before[at..].eq_ignore_ascii_case(NAME) && {
        let head = &before[..at];
        !head.last().is_some_and(ident)
            || head.len().checked_sub(8).is_some_and(|from| {
                head[from..].eq_ignore_ascii_case(b"-webkit-")
                    && !head[..from].last().is_some_and(ident)
            })
    }
}

/// 値の中の最初の画像の参照。`url()` はその参照、`image-set()` は選んだ候補の参照。
pub(crate) fn image_url(value: &str) -> Option<String> {
    let url = value.find("url(");
    let set = value
        .match_indices('(')
        .map(|(at, _)| at)
        .take_while(|&at| url.is_none_or(|url| at < url))
        .find(|&at| opens_image_set(&value.as_bytes()[..at]));
    match set {
        Some(open) => pick(&value[open + 1..closing(&value[open + 1..])? + open + 1]),
        None => {
            let (url, _) = url_token(&value[url? + 4..])?;
            (!url.is_empty()).then(|| url.to_string())
        }
    }
}

/// `(` の直後からの、対になる `)` の位置。
fn closing(rest: &str) -> Option<usize> {
    let mut depth = 0usize;
    let mut quote = None;
    let mut escaped = false;
    for (at, c) in rest.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match (quote, c) {
            (_, '\\') => escaped = true,
            (Some(open), _) if c == open => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '(') => depth += 1,
            (None, ')') if depth == 0 => return Some(at),
            (None, ')') => depth -= 1,
            (None, _) => {}
        }
    }
    None
}

/// 候補の並びから 1 つ選ぶ。`srcset` の `x` と同じで、2 倍で頭打ちにした一番高い解像度。同じなら先。
fn pick(options: &str) -> Option<String> {
    let mut best: Option<(f64, String)> = None;
    for option in split_top_level(options, ',') {
        let Some((url, resolution)) = candidate(&option) else {
            continue;
        };
        let score = resolution.min(2.0);
        if best.as_ref().is_none_or(|(s, _)| score > *s) {
            best = Some((score, url));
        }
    }
    best.map(|(_, url)| url)
}

/// 1 つの候補の参照と解像度（1 倍を 1 とする）。画像でない・読めない種類の候補は `None`。
fn candidate(option: &str) -> Option<(String, f64)> {
    let mut tokens = split_value_tokens(option).into_iter();
    let image = tokens.next()?;
    let lower = image.to_ascii_lowercase();
    let url = if lower.starts_with("url(") {
        url_token(&image[4..])?.0.to_string()
    } else if image.starts_with(['"', '\'']) {
        super::unquote_pub(&image)
    } else {
        return None;
    };
    let mut resolution = 1.0;
    for token in tokens {
        let token = token.to_ascii_lowercase();
        if let Some(kind) = token.strip_prefix("type(") {
            let kind = kind.strip_suffix(')')?.trim().trim_matches(['"', '\'']);
            if !supported_image_type(kind) {
                return None;
            }
            continue;
        }
        let units = [
            ("dppx", 1.0),
            ("dpcm", 2.54 / 96.0),
            ("dpi", 1.0 / 96.0),
            ("x", 1.0),
        ];
        let (number, factor) = units
            .iter()
            .find_map(|&(unit, factor)| Some((token.strip_suffix(unit)?, factor)))?;
        resolution = number.parse::<f64>().ok().filter(|n| *n > 0.0)? * factor;
    }
    (!url.is_empty()).then_some((url, resolution))
}

/// `image-set()` の直下に文字列で書いた `data:` を `url()` にする。`url()` と同じく短い名前にできる。
pub(super) fn data_strings_as_urls(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let mut out = String::new();
    let mut copied = 0;
    let mut depth = 0usize;
    let mut set = None;
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'\\' => at += 2,
            quote @ (b'"' | b'\'') => {
                let mut end = at + 1;
                while end < bytes.len() && bytes[end] != quote {
                    end += 1 + usize::from(bytes[end] == b'\\');
                }
                if end >= bytes.len() {
                    break;
                }
                if set == Some(depth) && crate::book::is_data_url(&value[at + 1..end]) {
                    out.push_str(&value[copied..at]);
                    out.push_str("url(");
                    out.push_str(&value[at..=end]);
                    out.push(')');
                    copied = end + 1;
                }
                at = end + 1;
            }
            b'(' => {
                depth += 1;
                if set.is_none() && opens_image_set(&bytes[..at]) {
                    set = Some(depth);
                }
                at += 1;
            }
            b')' => {
                if set == Some(depth) {
                    set = None;
                }
                depth = depth.saturating_sub(1);
                at += 1;
            }
            _ => at += 1,
        }
    }
    if copied == 0 {
        return None;
    }
    out.push_str(&value[copied..]);
    Some(out)
}

#[cfg(test)]
mod tests;
