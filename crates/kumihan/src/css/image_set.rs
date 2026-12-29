//! `image-set()`（`-webkit-image-set()`）の候補の選び方。

use super::url_token;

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

/// `image-set()` の候補として見る数の上限。後ろの候補は読まない。
const MAX_CANDIDATES: usize = 32;

/// `image-set()` の書き方が誤り（0 以下の解像度や、読めない字句）。仕様では宣言ごと無効になる。
#[derive(Debug)]
struct Invalid;

/// 値の中の最初の画像の参照。`url()` はその参照、`image-set()` は選んだ候補の参照。
pub(crate) fn image_url(value: &str) -> Option<String> {
    let url = value.find("url(");
    let set = value
        .match_indices('(')
        .map(|(at, _)| at)
        .take_while(|&at| url.is_none_or(|url| at < url))
        .find(|&at| opens_image_set(&value.as_bytes()[..at]));
    match set {
        Some(open) => {
            let inner = &value[open + 1..];
            pick(&inner[..find_at_top(inner, ')')?]).ok()?
        }
        None => {
            let (url, _) = url_token(&value[url? + 4..])?;
            (!url.is_empty()).then(|| url.to_string())
        }
    }
}

/// 値の中の `image-set()` に、勾配の関数があるか。閉じていない物は、後ろの全部を中と数える。
pub(super) fn holds_gradient(value: &str) -> bool {
    value
        .match_indices('(')
        .filter(|&(at, _)| opens_image_set(&value.as_bytes()[..at]))
        .any(|(at, _)| {
            let inner = &value[at + 1..];
            let end = find_at_top(inner, ')').unwrap_or(inner.len());
            inner[..end].to_ascii_lowercase().contains("gradient(")
        })
}

/// 値に、書き方の誤った `image-set()` があるか。閉じていない物は数えない。
pub(super) fn has_invalid_image_set(value: &str) -> bool {
    let bytes = value.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'\\' => at += 2,
            quote @ (b'"' | b'\'') => {
                at += 1;
                while at < bytes.len() && bytes[at] != quote {
                    at += 1 + usize::from(bytes[at] == b'\\');
                }
                at += 1;
            }
            b'(' if opens_image_set(&bytes[..at]) => {
                let inner = &value[at + 1..];
                let Some(end) = find_at_top(inner, ')') else {
                    return false;
                };
                if pick(&inner[..end]).is_err() {
                    return true;
                }
                at += end + 2;
            }
            _ => at += 1,
        }
    }
    false
}

/// 引用符と丸かっこの外で、最初の `target` の位置。
fn find_at_top(rest: &str, target: char) -> Option<usize> {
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
            (None, _) if depth == 0 && c == target => return Some(at),
            (None, '"' | '\'') => quote = Some(c),
            (None, '(') => depth += 1,
            (None, ')') => depth = depth.saturating_sub(1),
            (None, _) => {}
        }
    }
    None
}

/// コンマで区切った候補。先頭の `MAX_CANDIDATES` 個まで。
fn candidates(options: &str) -> impl Iterator<Item = &str> {
    let mut rest = Some(options);
    std::iter::from_fn(move || {
        let all = rest?;
        let at = find_at_top(all, ',');
        rest = at.map(|at| &all[at + 1..]);
        Some(at.map_or(all, |at| &all[..at]))
    })
    .take(MAX_CANDIDATES)
}

/// 候補の並びから 1 つ選ぶ。`srcset` の `x` と同じで、2 倍で頭打ちにした一番高い解像度。同じなら先。
fn pick(options: &str) -> Result<Option<String>, Invalid> {
    let mut best: Option<(f64, String)> = None;
    for option in candidates(options) {
        let Some((url, resolution)) = candidate(option)? else {
            continue;
        };
        let score = resolution.min(2.0);
        if best.as_ref().is_none_or(|(s, _)| score > *s) {
            best = Some((score, url));
        }
    }
    Ok(best.map(|(_, url)| url))
}

/// `text` が `prefix` で始まれば、その後ろ。大文字と小文字は区別しない。
fn after_ignoring_case<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let head = text.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &text[prefix.len()..])
}

/// 1 つの候補の参照と解像度（1 倍を 1 とする）。描けない画像・読めない種類の候補は `None`。
fn candidate(option: &str) -> Result<Option<(String, f64)>, Invalid> {
    let option = option.trim();
    // 解像度と `type()` は、画像のすぐ後ろに空白を置かずに書いてもよい。
    let (url, mut rest) = if let Some(body) = after_ignoring_case(option, "url(") {
        let (url, used) = url_token(body).ok_or(Invalid)?;
        (Some(url.to_string()), &body[used..])
    } else if let Some(quote @ ('"' | '\'')) = option.chars().next() {
        let mut escaped = false;
        let end = option[1..]
            .find(|c| {
                let found = c == quote && !escaped;
                escaped = c == '\\' && !escaped;
                found
            })
            .ok_or(Invalid)?
            + 2;
        (Some(super::unquote_pub(&option[..end])), &option[end..])
    } else {
        // 勾配などの、描けないが画像ではある関数は飛ばす。前置きの付いた名前も同じ。
        let (name, body) = option.split_once('(').ok_or(Invalid)?;
        let name = name.to_ascii_lowercase();
        let plain = name
            .strip_prefix("-webkit-")
            .or_else(|| name.strip_prefix("-moz-"))
            .unwrap_or(&name);
        if !(plain.ends_with("gradient")
            || matches!(plain, "cross-fade" | "element" | "image" | "paint" | "src"))
        {
            return Err(Invalid);
        }
        let end = find_at_top(body, ')').ok_or(Invalid)?;
        (None, &body[end + 1..])
    };
    let mut resolution = 1.0;
    let mut usable = true;
    loop {
        rest = rest.trim_start();
        if rest.is_empty() {
            break;
        }
        if let Some(body) = after_ignoring_case(rest, "type(") {
            let end = find_at_top(body, ')').ok_or(Invalid)?;
            let kind = body[..end].trim().trim_matches(['"', '\'']);
            usable &= supported_image_type(kind);
            rest = &body[end + 1..];
            continue;
        }
        // `calc()` などの式の解像度は計算しない。その候補を飛ばす。
        if let Some(body) = ["calc(", "min(", "max(", "clamp("]
            .iter()
            .find_map(|head| after_ignoring_case(rest, head))
        {
            let end = find_at_top(body, ')').ok_or(Invalid)?;
            usable = false;
            rest = &body[end + 1..];
            continue;
        }
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let token = rest[..end].to_ascii_lowercase();
        rest = &rest[end..];
        let units = [
            ("dppx", 1.0),
            ("dpcm", 2.54 / 96.0),
            ("dpi", 1.0 / 96.0),
            ("x", 1.0),
        ];
        let (number, factor) = units
            .iter()
            .find_map(|&(unit, factor)| Some((token.strip_suffix(unit)?, factor)))
            .ok_or(Invalid)?;
        resolution = number
            .parse::<f64>()
            .ok()
            .filter(|n| *n > 0.0)
            .ok_or(Invalid)?
            * factor;
    }
    Ok(url
        .filter(|url| usable && !url.is_empty())
        .map(|url| (url, resolution)))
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
