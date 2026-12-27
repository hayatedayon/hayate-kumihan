//! 同じ family の字体を何度も宣言する本で、章ごとに、その章の宣言の字体を選べるようにする。
//!
//! 本の字体の一覧（[`FontAlias`]）は本に 1 つで、同じ太さと傾きの候補が並ぶと前の物が選ばれる。
//! そういう候補がある本だけ、章を組むときに、章の CSS の宣言を前に出した一覧を作る。

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock};

use crate::book::prepare::may_declare_fonts;
use crate::book::{Book, BookWarningKind, Warnings, MAX_RESOURCE_BYTES};
use crate::css::{font_face_data_urls, FontFace, StyleSheet};
use crate::{FontAlias, Limit};

/// 1 つの章から読むスタイルの指定の数の上限。
pub(crate) const MAX_CHAPTER_STYLE_REFS: usize = 64;

/// `@import` をたどる深さの上限。
pub(crate) const MAX_IMPORT_DEPTH: usize = 8;

/// 1 つの `@font-face` の宣言の控え。宣言を持つシート（`<style>` なら章）のフォルダと、宣言の中身。
pub(crate) type Declaration = Arc<str>;

/// `href` のシートが持つ `face` の控え。同じフォルダの同じ宣言は同じ値になる。
pub(crate) fn declaration_key(href: &str, face: &FontFace) -> Declaration {
    let dir = href.rfind('/').map_or("", |at| &href[..at]);
    format!("{dir}\0{face:?}").into()
}

/// 本の `@font-face` の宣言の並び。本を開くときに 1 度だけ求める。
#[derive(Debug, Clone, Default)]
pub(crate) struct FontOrders {
    /// 本全体の CSS で組む章の並び。
    pub(crate) book: Arc<[Declaration]>,
    /// 自分の CSS で組む章の並び。鍵は章のファイル名。同じ参照の並びの章は分け合う。
    pub(crate) chapters: HashMap<String, Arc<[Declaration]>>,
    /// どの参照からも条件の合わない形でしか読まないシート。字体を登録しない。
    pub(crate) skipped: HashSet<String>,
}

impl FontOrders {
    /// 章の CSS が本全体の CSS の上に重なる本（`BookBuilder`）で、全部の章に掛かるシート（名前が
    /// 空の項目）の宣言を、章の宣言の前に置く。
    pub(crate) fn put_common_first(&mut self, css_files: &[(String, String)]) {
        let common: Vec<Declaration> = css_files
            .iter()
            .filter(|(href, css)| href.is_empty() && may_declare_fonts(css))
            .flat_map(|(href, css)| {
                let faces = StyleSheet::parse(css).font_faces;
                faces
                    .into_iter()
                    .map(move |face| declaration_key(href, &face))
            })
            .collect();
        if common.is_empty() {
            return;
        }
        // 分け合っている並びは、分け合ったまま作り直す。
        let mut joined: HashMap<*const Declaration, Arc<[Declaration]>> = HashMap::new();
        for order in self.chapters.values_mut() {
            *order = Arc::clone(
                joined
                    .entry(order.as_ptr())
                    .or_insert_with(|| common.iter().chain(order.iter()).cloned().collect()),
            );
        }
    }

    /// `href` の章の並び。CSS の重なりの順（`@import` した先は、した側の前）。
    fn of(&self, href: &str) -> &[Declaration] {
        self.chapters.get(href).unwrap_or(&self.book)
    }
}

/// 字体の一覧と、family ごとの表。
#[derive(Debug, Clone, Default)]
pub(crate) struct FontTable {
    list: Vec<FontAlias>,
    /// family（小文字）ごとの `list` の番号。一覧の順。
    families: HashMap<String, Vec<usize>>,
    /// [`contested`] の答え。1 度だけ求める。
    contested: OnceLock<bool>,
}

impl FontTable {
    pub(crate) fn new(list: Vec<FontAlias>) -> Self {
        let mut families: HashMap<String, Vec<usize>> = HashMap::new();
        for (at, alias) in list.iter().enumerate() {
            families.entry(alias.family.clone()).or_default().push(at);
        }
        Self {
            list,
            families,
            contested: OnceLock::new(),
        }
    }

    /// family が `name`（小文字）の面。一覧の順。
    pub(crate) fn family(&self, name: &str) -> impl Iterator<Item = &FontAlias> {
        self.families
            .get(name)
            .into_iter()
            .flatten()
            .map(|&at| &self.list[at])
    }

    fn contested(&self) -> bool {
        *self.contested.get_or_init(|| contested(&self.list))
    }
}

impl std::ops::Deref for FontTable {
    type Target = [FontAlias];

    fn deref(&self) -> &[FontAlias] {
        &self.list
    }
}

/// 1 冊が持てる `data:` の字体の数の上限。
pub(crate) const MAX_DATA_FONTS: usize = 1024;

/// CSS の `@font-face` が `data:` で持つ字体。
#[derive(Default)]
pub(crate) struct DataFonts {
    /// 名前、URL、宣言を持つファイル名。見つけた順。
    found: Vec<(String, Box<str>, String)>,
    names: HashSet<String>,
    /// 数の上限を超える字体を持っていた最初のファイル名。
    over: Option<String>,
    /// 同じ `<style>` を章の数だけ読み直さないための控え。鍵は中身で、値は置き換えた後の中身。
    seen: HashMap<String, Option<String>>,
}

impl DataFonts {
    /// `css` の `@font-face` の `data:` の URL を、短い名前に置き換えて控える。CSS は章の数だけ
    /// 写すことがあるので、base64 の字を残さない。CSS の解析の上限は置き換えた後の中身に掛かる。
    pub(crate) fn take(&mut self, href: &str, css: &mut String) {
        if !has(css.as_bytes(), b"data:") || !may_declare_fonts(css) {
            return;
        }
        if let Some(known) = self.seen.get(css.as_str()) {
            if let Some(known) = known {
                css.clone_from(known);
            }
            return;
        }
        let mut end = css.len().min(MAX_RESOURCE_BYTES as usize);
        while !css.is_char_boundary(end) {
            end -= 1;
        }
        let urls = font_face_data_urls(&css[..end]);
        if urls.is_empty() {
            self.seen.insert(css.clone(), None);
            return;
        }
        let mut rewritten = String::new();
        let mut copied = 0;
        for (range, url) in urls {
            let name = crate::data_url::name_of(&url);
            rewritten.push_str(&css[copied..range.start]);
            rewritten.push_str(&name);
            copied = range.end;
            if self.names.contains(&name) {
                continue;
            }
            if self.names.len() >= MAX_DATA_FONTS {
                self.over.get_or_insert_with(|| href.to_string());
                continue;
            }
            self.names.insert(name.clone());
            self.found.push((name, url.into(), href.to_string()));
        }
        rewritten.push_str(&css[copied..]);
        let original = std::mem::replace(css, rewritten);
        self.seen.insert(original, Some(css.clone()));
    }

    /// 控えた字体をほどいて、本の字体に名前で足す。`total` は本の字体の合計で、`limit` を超える字体は
    /// ほどく前に長さで断る。
    pub(crate) fn add_to(
        self,
        fonts: &mut HashMap<String, Arc<Vec<u8>>>,
        total: &mut usize,
        limit: usize,
        warnings: &mut Warnings,
    ) {
        if let Some(href) = &self.over {
            warnings.push(BookWarningKind::LimitReached(Limit::FontBytes), Some(href));
        }
        for (name, url, href) in self.found {
            if fonts.contains_key(&name) {
                continue;
            }
            // base64 の 4 字が 3 バイト。末尾の詰め物の分は大きく見積もらない。
            let payload = url.split_once(',').map_or("", |(_, payload)| payload);
            let least = (payload.len() / 4 * 3).saturating_sub(2);
            let over =
                |len: usize| len as u64 > MAX_RESOURCE_BYTES || total.saturating_add(len) > limit;
            if over(least) {
                warnings.push(BookWarningKind::LimitReached(Limit::FontBytes), Some(&href));
                continue;
            }
            match crate::data_url::decode(&url) {
                Some(bytes) if over(bytes.len()) => {
                    warnings.push(BookWarningKind::LimitReached(Limit::FontBytes), Some(&href));
                }
                Some(bytes) => {
                    *total += bytes.len();
                    fonts.insert(name, Arc::new(bytes));
                }
                None => warnings.push(BookWarningKind::ResourceUnreadable, Some(&href)),
            }
        }
    }
}

fn has(text: &[u8], word: &[u8]) -> bool {
    text.windows(word.len())
        .any(|w| w.eq_ignore_ascii_case(word))
}

/// `@import` の文（`;` の手前まで）が指す先。
pub(crate) fn import_target(statement: &str) -> Option<String> {
    let url = || {
        let start = statement.find("url(")? + 4;
        let rest = &statement[start..];
        let url = rest[..rest.find(')')?].trim().trim_matches(['"', '\'']);
        (!url.is_empty()).then(|| url.to_string())
    };
    url().or_else(|| {
        let q = statement.find(['"', '\''])?;
        let quote = statement.as_bytes()[q] as char;
        let tail = &statement[q + 1..];
        Some(tail[..tail.find(quote)?].to_string())
    })
}

/// 章を組むときの字体の一覧。
///
/// 章の CSS が宣言する family は、その章の宣言の面だけを持ち、後に書かれた宣言を先にする。章が
/// 宣言しない family は、本の一覧の順のまま後ろに残る。章で一覧が変わらない本では、本の一覧を
/// そのまま返す。
pub(crate) fn chapter_aliases<'a>(
    book: &Book,
    href: &str,
    aliases: &'a FontTable,
) -> Cow<'a, FontTable> {
    let order = book.font_orders.of(href);
    if order.is_empty() || aliases.is_empty() {
        return Cow::Borrowed(aliases);
    }
    // 宣言の控えから、章の中で最後に現れる位置。
    let last: HashMap<&str, usize> = order.iter().map(|key| &**key).zip(0..).collect();
    let mut own: Vec<(usize, &FontAlias)> = Vec::new();
    let mut rest: Vec<&FontAlias> = Vec::new();
    for alias in aliases.iter() {
        let at = alias.declared.iter().filter_map(|key| last.get(&**key));
        match at.max() {
            Some(&at) => own.push((at, alias)),
            None => rest.push(alias),
        }
    }
    if own.is_empty() {
        return Cow::Borrowed(aliases);
    }
    // 字体を持たない字を組む面は一覧の先頭の family から引くので、family の順は章で最初に
    // 宣言した順にし、同じ family の中だけを後の宣言から並べる。
    let mut first: HashMap<&str, usize> = HashMap::new();
    for &(at, alias) in &own {
        let entry = first.entry(alias.family.as_str()).or_insert(at);
        *entry = (*entry).min(at);
    }
    let before = rest.len();
    rest.retain(|alias| !first.contains_key(alias.family.as_str()));
    if rest.len() == before && !aliases.contested() {
        return Cow::Borrowed(aliases);
    }
    own.sort_by_key(|&(at, alias)| (first[alias.family.as_str()], std::cmp::Reverse(at)));
    Cow::Owned(FontTable::new(
        own.into_iter()
            .map(|(_, alias)| alias)
            .chain(rest)
            .cloned()
            .collect(),
    ))
}

/// 同じ family、傾きで太さの重なる、違う字体の候補があるか。
fn contested(aliases: &[FontAlias]) -> bool {
    let mut sorted: Vec<&FontAlias> = aliases.iter().collect();
    sorted.sort_by_key(|a| (a.family.as_str(), a.italic, a.weight));
    // 同じ family と傾きの並びで、ここまでの太さの上の端が最も高い物と比べる。
    let mut widest: Option<&FontAlias> = None;
    for alias in sorted {
        match widest {
            Some(w) if w.family == alias.family && w.italic == alias.italic => {
                if alias.weight <= w.weight_max
                    && (alias.actual != w.actual || alias.unicode_ranges != w.unicode_ranges)
                {
                    return true;
                }
                if alias.weight_max > w.weight_max {
                    widest = Some(alias);
                }
            }
            _ => widest = Some(alias),
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alias(family: &str, weight: u16, weight_max: u16, actual: &str) -> FontAlias {
        FontAlias {
            family: family.into(),
            weight,
            weight_max,
            italic: false,
            actual: actual.into(),
            unicode_ranges: Vec::new(),
            declared: Vec::new(),
        }
    }

    #[test]
    fn a_list_is_made_per_chapter_only_when_faces_compete() {
        let regular = alias("a", 400, 400, "r");
        assert!(!contested(&[
            regular.clone(),
            alias("a", 700, 700, "b"),
            alias("b", 400, 400, "x"),
        ]));
        assert!(!contested(&[regular.clone(), regular.clone()]));
        assert!(contested(&[regular.clone(), alias("a", 400, 400, "other")]));
        // 太さの範囲の端が重なる候補。間に別の太さの面があっても見つける。
        assert!(contested(&[
            alias("a", 100, 900, "v"),
            alias("a", 200, 200, "v"),
            alias("a", 500, 500, "m"),
        ]));
    }

    #[test]
    fn only_data_urls_of_font_faces_are_replaced() {
        let one = "data:font/ttf;base64,AAEA";
        let two = "data:font/ttf;base64,AAEAAAA=";
        let keep = format!(
            "/* @font-face {{ src: url({one}) }} */ p {{ background: url({one}) }} \
             q::before {{ content: \"@font-face {{ src: url({one}) }}\" }}"
        );
        let rules = |a: &str, b: &str| {
            format!(
                "@font-face /* }} */ {{ src: url({a}); }} @FONT-FACE{{ src: URL(\"{b}\") }} \
                 @font-face {{ src: url( '{a}' ), url({b}) }}"
            )
        };
        let mut css = format!("{keep}{}{keep}", rules(one, two));
        let mut fonts = DataFonts::default();
        fonts.take("s.css", &mut css);
        let [a, b] = [one, two].map(crate::data_url::name_of);
        assert_eq!(css, format!("{keep}{}{keep}", rules(&a, &b)));
        assert_eq!(fonts.found.len(), 2);
    }

    #[test]
    fn the_number_of_data_fonts_of_a_book_has_a_limit() {
        let mut css: String = (0..=MAX_DATA_FONTS)
            .map(|i| format!("@font-face {{ src: url(data:,{i}) }}"))
            .collect();
        let mut fonts = DataFonts::default();
        fonts.take("s.css", &mut css);
        assert_eq!(fonts.found.len(), MAX_DATA_FONTS);
        assert!(!css.contains("data:,"));
        let mut warnings = Warnings::default();
        fonts.add_to(&mut HashMap::new(), &mut 0, usize::MAX, &mut warnings);
        assert!(warnings.0.iter().any(|w| w.kind
            == BookWarningKind::LimitReached(Limit::FontBytes)
            && w.href.as_deref() == Some("s.css")));
    }
}
