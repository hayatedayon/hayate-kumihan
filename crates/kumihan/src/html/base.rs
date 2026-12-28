//! 章の `<base href>`。
//!
//! 相対の参照を、`<base>` を当てた形に書き換える。本の中を指す `<base>` のときは根からのパス
//! （`/…`）にし、本の外を指す `<base>` のときは URL にする。解くのは、これまでと同じ所
//! （[`crate::book::resolve`] など）が行う。

use std::borrow::Cow;
use std::cell::{Cell, OnceCell};

use super::{
    attr_value, attributes, foreign_close_tags, local_of, prepare, tag_attr, tag_local_name,
    CloseTags, Lexer,
};
use crate::book::{is_outside_url, url_scheme};

/// 土台（章のフォルダを付けた後）の長さの上限（バイト）。
pub(crate) const MAX_BASE_BYTES: usize = 1024;

/// 書き換えで増やしてよいバイト数の、元の文字列の長さに足す分。
const MAX_ADDED_BYTES: usize = 1 << 20;

/// 書き換えで増やしてよいバイト数の残り。元の文字列（章、目次の文書、HTML の文書）ごとに 1 つ持つ。
pub(crate) struct Allowance {
    left: usize,
    /// 足りなくなった。これより後の参照は書き換えない。
    pub(crate) used_up: bool,
}

impl Allowance {
    pub(crate) fn new(source_len: usize) -> Self {
        Self {
            left: source_len.saturating_add(MAX_ADDED_BYTES),
            used_up: false,
        }
    }

    fn take(&mut self, bytes: usize) -> bool {
        match self.left.checked_sub(bytes) {
            Some(left) if !self.used_up => {
                self.left = left;
                true
            }
            _ => {
                self.used_up = true;
                false
            }
        }
    }
}

/// 本文の参照を `<base>` で書き換えうる属性の種類。数える側（[`references`]）と書き換える側
/// （[`Base::attribute`]）は、どちらもこの一覧を通る。
#[derive(Clone, Copy)]
enum Rewritable {
    /// 値の全体が参照（`srcset` はコンマで区切った参照の並び）。
    Url,
    /// 値の中の `url()`。
    Style,
}

impl Rewritable {
    /// 属性の名前（接頭辞を除いた物）の種類。大文字と小文字は区別しない。
    fn of(name: &str) -> Option<Rewritable> {
        if ["href", "src", "poster", "data-src", "srcset"]
            .iter()
            .any(|url| name.eq_ignore_ascii_case(url))
        {
            Some(Rewritable::Url)
        } else {
            name.eq_ignore_ascii_case("style")
                .then_some(Rewritable::Style)
        }
    }
}

/// 値の中の `url(` の数。
fn count_urls(value: &str) -> usize {
    value
        .as_bytes()
        .windows(4)
        .filter(|at| at.eq_ignore_ascii_case(b"url("))
        .count()
}

/// 土台を知らないまま本文の読みが使った参照が、土台で変わりうるか。章の途中の `<base>` を見つけた
/// ときに、変わりうる参照があった章だけを頭から読み直す。
#[derive(Default)]
pub(crate) struct UsedWithoutBase {
    /// 本の中を指す土台で変わる参照を使った。本の外を指す土台でも変わる。
    inside: Cell<bool>,
    /// 本の外を指す土台で変わる参照を使った。
    outside: Cell<bool>,
}

impl UsedWithoutBase {
    /// 属性 `name` の値を使った。`link` は、`href` がリンクの行き先のとき。
    pub(crate) fn note(&self, name: &str, value: &str, link: bool) {
        if self.inside.get() {
            return;
        }
        match Rewritable::of(name) {
            Some(Rewritable::Url) => {
                let complete = if link {
                    url_scheme(value.trim()).is_some()
                } else {
                    is_outside_url(value)
                };
                if Base::Inside(String::new()).changes(value, complete) {
                    self.inside.set(true);
                    self.outside.set(true);
                } else if Base::Outside(String::new()).changes(value, complete) {
                    self.outside.set(true);
                }
            }
            Some(Rewritable::Style) if count_urls(value) > 0 => {
                crate::css::map_urls(value, false, |url| {
                    self.note("src", url, false);
                    None
                });
            }
            Some(Rewritable::Style) | None => {}
        }
    }

    /// 使った参照が、`base` を当てると変わりうる。
    pub(crate) fn changed_by(&self, base: &Base) -> bool {
        match base {
            Base::Inside(_) => self.inside.get(),
            Base::Outside(_) => self.outside.get(),
            Base::LeftOut => false,
        }
    }
}

/// `before` の終わりで、タグの名前が始まるか。`<` の直後と、`<` で始まる接頭辞の `:` の直後。
fn opens_tag(before: &[u8]) -> bool {
    match before {
        [.., b'<'] => true,
        [prefix @ .., b':'] => {
            prefix
                .iter()
                .rev()
                .find(|&&c| c.is_ascii_whitespace() || matches!(c, b'<' | b'>' | b'/'))
                == Some(&b'<')
        }
        _ => false,
    }
}

/// `start` の開きタグが行内の `svg`・`math` なら、閉じタグの後ろの位置。中は HTML の要素では
/// ないので、そこに書いた `base` は土台にしない。本文の読みと [`Base::find`] が同じ決まりで飛ばす。
pub(super) fn foreign_end(
    foreign: &OnceCell<CloseTags>,
    xhtml: &str,
    tag: &str,
    name: &str,
    start: usize,
) -> Option<usize> {
    if tag.starts_with('/') || tag.ends_with('/') {
        return None;
    }
    let which = match name {
        "svg" => CloseTags::SVG,
        "math" => CloseTags::MATH,
        _ => return None,
    };
    foreign
        .get_or_init(|| foreign_close_tags(xhtml))
        .end_at(which, start)
}

/// 1 章の相対の参照の土台。`href` が空か、`?` と `#` だけの `<base>` では作らない。
///
/// 章の土台は、文書で最初の、`href` を持つ `<base>`（`<head>` の外に書いた物も含む）。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum Base {
    /// 本の中の、`/` で始まり `/` で終わるフォルダ。`..` は解かずに持ち、解く側に任せる。
    Inside(String),
    /// 本の外の URL。
    Outside(String),
    /// 上限を超えるので使わない `<base>`。参照は、章の場所から解く。
    LeftOut,
}

impl Base {
    /// `chapter_href` の章に書いた `<base href="…">` の土台。
    pub(crate) fn new(chapter_href: &str, href: &str) -> Option<Base> {
        let mut href = href.trim().to_string();
        href.retain(|c| !c.is_ascii_control());
        if href.starts_with("//") || url_scheme(&href).is_some() && is_outside_url(&href) {
            let url = match href.strip_prefix("//") {
                Some(rest) => format!("https://{rest}"),
                None => href,
            };
            // `//` の無い URL（`data:` など）には、相対の参照をつなげない。
            return url
                .contains("://")
                .then(|| Base::within_length(Base::Outside(url)));
        }
        let path = href
            .split(['#', '?'])
            .next()
            .unwrap_or("")
            .replace('\\', "/");
        if path.is_empty() {
            return None;
        }
        let mut joined = String::from("/");
        if let Some(rooted) = path.strip_prefix('/') {
            joined.push_str(rooted.trim_start_matches('/'));
        } else {
            if let Some((dir, _)) = chapter_href.rsplit_once('/') {
                // 章の名前は復号した後のパスなので、解く側がもう 1 度復号しても変わらない形にする。
                for c in dir
                    .trim_start_matches('/')
                    .chars()
                    .filter(|c| !c.is_ascii_control())
                {
                    match c {
                        '%' => joined.push_str("%25"),
                        '?' => joined.push_str("%3F"),
                        '#' => joined.push_str("%23"),
                        c => joined.push(c),
                    }
                }
                joined.push('/');
            }
            joined.push_str(&path);
        }
        if matches!(joined.rsplit('/').next(), Some("." | "..")) {
            joined.push('/');
        } else {
            joined.truncate(joined.rfind('/').map_or(1, |at| at + 1));
        }
        Some(Base::within_length(Base::Inside(joined)))
    }

    fn within_length(base: Base) -> Base {
        if base.len() > MAX_BASE_BYTES {
            Base::LeftOut
        } else {
            base
        }
    }

    fn len(&self) -> usize {
        match self {
            Base::Inside(text) | Base::Outside(text) => text.len(),
            Base::LeftOut => 0,
        }
    }

    /// 開きタグが `href` を持つ `<base>` なら、その土台。外側の `None` は、ほかのタグ。
    pub(crate) fn of_tag(chapter_href: &str, tag: &str) -> Option<Option<Base>> {
        if tag.starts_with('/') || tag_local_name(tag) != "base" {
            return None;
        }
        let href = tag_attr(tag, "href")?;
        Some(Base::new(chapter_href, &href))
    }

    /// `<base>` のタグがありうるか。名前は大文字でも、接頭辞つきでも書ける。
    fn may_be_in(text: &str) -> bool {
        let bytes = text.as_bytes();
        text.match_indices(['b', 'B']).any(|(at, _)| {
            let named = bytes
                .get(at..at + 4)
                .is_some_and(|name| name.eq_ignore_ascii_case(b"base"));
            let ended = bytes
                .get(at + 4)
                .is_some_and(|c| c.is_ascii_whitespace() || matches!(c, b'/' | b'>'));
            named && ended && opens_tag(&bytes[..at])
        })
    }

    /// 章の土台。`cleaned` は下ごしらえを通した字。本を開くときに 1 度だけ読む所が使う。
    pub(crate) fn find(chapter_href: &str, cleaned: &str) -> Option<Base> {
        if !Base::may_be_in(cleaned) {
            return None;
        }
        let mut lexer = Lexer::new(cleaned);
        let foreign = OnceCell::new();
        while let Some(lexeme) = lexer.next_lexeme() {
            let Some(tag) = lexer.body(&lexeme) else {
                continue;
            };
            if let Some(base) = Base::of_tag(chapter_href, tag) {
                return base;
            }
            let name = tag_local_name(tag);
            if let Some(end) = foreign_end(&foreign, cleaned, tag, &name, lexeme.start) {
                lexer.seek(end);
            }
        }
        None
    }

    /// [`Base::find`] を、下ごしらえの前の字から。
    pub(crate) fn of_document(href: &str, xhtml: &str) -> Option<Base> {
        if !Base::may_be_in(xhtml) {
            return None;
        }
        Base::find(href, &prepare(xhtml))
    }

    /// 章の本文の参照に当てる土台。本文の読み（[`Base::for_text`]）と同じ判定をする。
    pub(crate) fn of_chapter(chapter_href: &str, xhtml: &str) -> Option<Base> {
        if !Base::may_be_in(xhtml) {
            return None;
        }
        let cleaned = prepare(xhtml);
        Base::find(chapter_href, &cleaned).map(|base| base.for_text(&cleaned))
    }

    /// 章の本文の参照を全部書き換えても、増える量が上限に収まるときはこの土台、収まらないときは
    /// [`Base::LeftOut`]。本文は読み方を変えて何度も読むので、途中までは書き換えず、どの読み方でも
    /// 同じ答えになるようにする。
    pub(crate) fn for_text(self, cleaned: &str) -> Base {
        let plain = self.len() + 2;
        let styled = 2 * self.len() + 4;
        let mut left = Allowance::new(cleaned.len());
        // `plain` は `styled` の半分、参照は字の長さより多くならず、`style` の `url(` は 4 バイト
        // なので、長さの半分の数の `styled` が収まる章は、数えなくてよい。
        if (cleaned.len() / 2 + 1).saturating_mul(styled) <= left.left {
            return self;
        }
        let (refs, styles) = references(cleaned);
        if left.take(refs.saturating_mul(plain)) && left.take(styles.saturating_mul(styled)) {
            self
        } else {
            Base::LeftOut
        }
    }

    /// 本文の属性 `name` の値に土台を当てる。`Rewritable` の一覧に無い属性は、そのまま返す。
    /// `link` は、`href` がリンクの行き先のとき（画像・字体の参照ではないとき）。
    pub(crate) fn attribute<'a>(&self, name: &str, value: &'a str, link: bool) -> Cow<'a, str> {
        match Rewritable::of(name) {
            // `#` だけのリンクは、同じ章の中を指したままにする。
            Some(Rewritable::Url) if link => self.apply(value, url_scheme(value.trim()).is_some()),
            Some(Rewritable::Url) => self.apply(value, is_outside_url(value)),
            // 宣言の並びに `@import` は書けないので、`url()` だけを読む。
            Some(Rewritable::Style) => crate::css::map_urls(value, false, |url| {
                match self.apply(url, is_outside_url(url)) {
                    Cow::Borrowed(_) => None,
                    Cow::Owned(changed) => Some(changed),
                }
            }),
            None => Cow::Borrowed(value),
        }
    }

    /// `complete` はそれだけで行き先が決まる参照。
    fn changes(&self, url: &str, complete: bool) -> bool {
        let trimmed = url.trim();
        if complete
            || trimmed.is_empty()
            || trimmed.starts_with('#')
            || trimmed.bytes().any(|b| b.is_ascii_control())
        {
            return false;
        }
        match self {
            // `//` で始まる参照は、本の外を指す。
            Base::Inside(_) => !trimmed.starts_with(['/', '\\']),
            Base::Outside(_) => true,
            Base::LeftOut => false,
        }
    }

    fn apply<'a>(&self, url: &'a str, complete: bool) -> Cow<'a, str> {
        if !self.changes(url, complete) {
            return Cow::Borrowed(url);
        }
        let trimmed = url.trim();
        match self {
            Base::Inside(dir) => Cow::Owned(format!("{dir}{trimmed}")),
            Base::Outside(base) => Cow::Owned(join_url(base, trimmed)),
            Base::LeftOut => Cow::Borrowed(url),
        }
    }

    /// リンクの行き先に土台を当てる。`left` に収まる間だけ。
    pub(crate) fn link_within<'a>(&self, href: &'a str, left: &mut Allowance) -> Cow<'a, str> {
        let complete = url_scheme(href.trim()).is_some();
        if self.changes(href, complete) && left.take(self.len() + 2) {
            self.apply(href, complete)
        } else {
            Cow::Borrowed(href)
        }
    }

    /// HTML の属性の値に書き戻すリンク。逃がして増える分も数える。
    pub(crate) fn attr_link_within<'a>(&self, href: &'a str, left: &mut Allowance) -> Cow<'a, str> {
        let complete = url_scheme(href.trim()).is_some();
        let (Base::Inside(base) | Base::Outside(base)) = self else {
            return Cow::Borrowed(href);
        };
        if !self.changes(href, complete) {
            return Cow::Borrowed(href);
        }
        // 逃がす字は、長い物でも 1 字が 6 バイトになる。
        let special = |text: &str| text.bytes().filter(|b| b"&<>\"'".contains(b)).count();
        let added = base.len() + 5 * (special(base) + special(href)) + 2;
        if left.take(added) {
            self.apply(href, complete)
        } else {
            Cow::Borrowed(href)
        }
    }

    /// シートの `url()` と `@import` の参照に土台を当てる。`left` に収まる間だけ。
    pub(crate) fn css_within<'a>(&self, css: &'a str, left: &mut Allowance) -> Cow<'a, str> {
        // 引用符と `\` は逃がすので、土台は 2 倍まで長くなる。
        let added = 2 * self.len() + 4;
        let left = std::cell::RefCell::new(left);
        crate::css::map_urls(css, true, |url| {
            let goes = self.changes(url, is_outside_url(url)) && left.borrow_mut().take(added);
            goes.then(|| self.apply(url, is_outside_url(url)).into_owned())
        })
    }

    /// 画像・CSS・字体の参照に土台を当てる。`left` に収まる間だけ。
    pub(crate) fn resource_within<'a>(&self, url: &'a str, left: &mut Allowance) -> Cow<'a, str> {
        let complete = is_outside_url(url);
        if self.changes(url, complete) && left.take(self.len() + 2) {
            self.apply(url, complete)
        } else {
            Cow::Borrowed(url)
        }
    }
}

/// 本文の字の中の参照の数と、`style` 属性の `url()` の数。書き換える所より少なく数えないように、
/// タグの名前を見ず、閉じタグも含めて全部のタグを数える。
pub(crate) fn references(cleaned: &str) -> (usize, usize) {
    let (mut refs, mut styles) = (0, 0);
    let mut lexer = Lexer::new(cleaned);
    while let Some(lexeme) = lexer.next_lexeme() {
        let Some(tag) = lexer.body(&lexeme) else {
            continue;
        };
        for attr in attributes(tag.strip_prefix('/').unwrap_or(tag)) {
            let name = local_of(attr.name);
            match Rewritable::of(name) {
                Some(Rewritable::Url) if name.eq_ignore_ascii_case("srcset") => {
                    refs += 1 + attr.value.matches(',').count();
                }
                Some(Rewritable::Url) => refs += 1,
                Some(Rewritable::Style) => styles += count_urls(&attr_value(attr.value)),
                None => {}
            }
        }
    }
    (refs, styles)
}

/// `scheme://…` の URL に、相対の参照をつなぐ（RFC 3986 の 5.3）。
fn join_url(base: &str, reference: &str) -> String {
    let base = base.split('#').next().unwrap_or(base);
    let Some((scheme, rest)) = base.split_once("://") else {
        return reference.to_string();
    };
    if reference.starts_with("//") {
        return format!("{scheme}:{reference}");
    }
    let end = rest.find(['/', '?']).unwrap_or(rest.len());
    let (authority, rest) = rest.split_at(end);
    let base_path = rest.split('?').next().unwrap_or("");
    let at = reference.find(['?', '#']).unwrap_or(reference.len());
    let (path, tail) = reference.split_at(at);
    if path.is_empty() {
        return format!("{scheme}://{authority}{base_path}{tail}");
    }
    let joined = if path.starts_with('/') {
        path.to_string()
    } else {
        let dir = base_path.rfind('/').map_or("/", |at| &base_path[..=at]);
        format!("{dir}{path}")
    };
    let mut parts: Vec<&str> = Vec::new();
    let mut folder = false;
    for part in joined.split('/').skip(1) {
        folder = matches!(part, "." | "..");
        match part {
            "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    let mut out = format!("{scheme}://{authority}/{}", parts.join("/"));
    if folder && !out.ends_with('/') {
        out.push('/');
    }
    out.push_str(tail);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inside(href: &str) -> Option<Base> {
        Base::new("OEBPS/text/c.xhtml", href)
    }

    #[test]
    fn a_base_in_the_book_makes_a_rooted_folder() {
        let dir = |s: &str| Some(Base::Inside(s.into()));
        assert_eq!(inside("../images/"), dir("/OEBPS/text/../images/"));
        assert_eq!(inside("../images/x"), dir("/OEBPS/text/../images/"));
        assert_eq!(inside(".."), dir("/OEBPS/text/../"));
        assert_eq!(inside("/a/?q"), dir("/a/"));
        assert_eq!(inside(""), None);
        assert_eq!(inside("#x"), None);
        assert_eq!(Base::new("a%20b/c.xhtml", "d/"), dir("/a%2520b/d/"));
    }

    #[test]
    fn a_base_is_found_however_the_tag_is_written() {
        let dir = Some(Base::Inside("/d/".into()));
        for head in [
            r#"<base href="/d/">"#,
            r#"<BASE HREF="/d/">"#,
            r#"<h:Base href="/d/"/>"#,
        ] {
            let xhtml = format!("<html><head>{head}</head><body/></html>");
            assert_eq!(Base::of_chapter("c.xhtml", &xhtml), dir, "{head}");
        }
        // `href` を持つ最初の 1 つ。`<head>` の外でもよい。
        let body = r#"<html><head><base target="_top"/></head><body><p/><base href="/d/"/><base href="/e/"/></body></html>"#;
        assert_eq!(Base::of_chapter("c.xhtml", body), dir);
        for none in [
            "<p>database, base:base</p>",
            "<p>a:base and &lt;base, x:Base> or <baseline/></p>",
            r#"<!-- <base href="/d/"> -->"#,
            r#"<script><base href="/d/"></script>"#,
        ] {
            assert_eq!(Base::of_chapter("c.xhtml", none), None, "{none}");
        }
    }

    #[test]
    fn a_relative_reference_is_joined_to_a_url() {
        for (reference, joined) in [
            ("g", "http://a/b/c/g"),
            ("./g/", "http://a/b/c/g/"),
            ("/g", "http://a/g"),
            ("//g", "http://g"),
            ("?y", "http://a/b/c/d;p?y"),
            ("g#s", "http://a/b/c/g#s"),
            ("..", "http://a/b/"),
            ("../../g", "http://a/g"),
            ("../../../g", "http://a/g"),
        ] {
            assert_eq!(join_url("http://a/b/c/d;p?q", reference), joined);
        }
        assert_eq!(join_url("http://a", "g"), "http://a/g");
    }

    #[test]
    fn only_a_reference_a_base_would_change_asks_for_a_second_reading() {
        let inside = Base::Inside("/d/".into());
        let outside = Base::Outside("http://a/".into());
        let changed = |name: &str, value: &str, link: bool| {
            let used = UsedWithoutBase::default();
            used.note(name, value, link);
            (
                used.changed_by(&inside),
                used.changed_by(&outside),
                used.changed_by(&Base::LeftOut),
            )
        };
        assert_eq!(changed("href", "#a", true), (false, false, false));
        assert_eq!(changed("href", "http://b/", true), (false, false, false));
        assert_eq!(
            changed("src", "data:image/png,x", false),
            (false, false, false)
        );
        assert_eq!(changed("src", "/a.png", false), (false, true, false));
        assert_eq!(changed("src", "a.png", false), (true, true, false));
        assert_eq!(changed("style", "color: red", false), (false, false, false));
        assert_eq!(changed("style", "a: URL(b)", false), (true, true, false));
        assert_eq!(changed("alt", "a.png", false), (false, false, false));
    }
}
