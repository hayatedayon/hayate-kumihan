//! 同じ family の字体を何度も宣言する本で、章ごとに、その章の宣言の字体を選べるようにする。
//!
//! 本の字体の一覧（[`FontAlias`]）は本に 1 つで、同じ太さと傾きの候補が並ぶと前の物が選ばれる。
//! そういう候補がある本だけ、章を組むときに、章の CSS の宣言を前に出した一覧を作る。

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use crate::book::prepare::may_declare_fonts;
use crate::book::{Book, BookWarningKind, Warnings, MAX_RESOURCE_BYTES};
use crate::css::{font_face_data_urls, FontFace, StyleSheet};
use crate::{FontAlias, Limit};

/// 1 つの章から読むスタイルの指定の数の上限。
pub(crate) const MAX_CHAPTER_STYLE_REFS: usize = 64;

/// `@import` をたどる深さの上限。
pub(crate) const MAX_IMPORT_DEPTH: usize = 8;

/// 1 つの `@font-face` の宣言の番号。[`Declarations`] が振る。
pub(crate) type Declaration = u32;

/// 本を開くときに見つけた `@font-face` の宣言。宣言を持つシート（`<style>` なら章）のフォルダと
/// 宣言の中身が同じ物は、同じ番号になる。
#[derive(Debug, Clone, Default)]
pub(crate) struct Declarations {
    ids: HashMap<String, Declaration>,
    /// 番号ごとの family（小文字）。
    families: Vec<String>,
    /// family ごとの宣言の指定。[`Declarations::competing`] を決めるまで控える。
    traits: HashMap<String, Vec<Traits>>,
    competing: bool,
}

/// 宣言が書いた、面の選び分けに使う指定。書いていない物はどれとも重なる。
#[derive(Debug, Clone)]
struct Traits {
    weight: Option<(u16, u16)>,
    italic: Option<bool>,
    ranges: Vec<(u32, u32)>,
}

impl Traits {
    fn of(face: &FontFace) -> Self {
        Self {
            weight: face.weight.map(|w| (w, face.weight_max.unwrap_or(w))),
            italic: face.italic,
            ranges: face.unicode_ranges.clone(),
        }
    }

    fn overlaps(&self, other: &Self) -> bool {
        let weights = match (self.weight, other.weight) {
            (Some(a), Some(b)) => a.0 <= b.1 && b.0 <= a.1,
            _ => true,
        };
        let styles = match (self.italic, other.italic) {
            (Some(a), Some(b)) => a == b,
            _ => true,
        };
        weights
            && styles
            && (self.ranges.is_empty()
                || other.ranges.is_empty()
                || self
                    .ranges
                    .iter()
                    .any(|a| other.ranges.iter().any(|b| a.0 <= b.1 && b.0 <= a.1)))
    }
}

/// 1 つの family で、重なりを 1 つずつ比べる宣言の数の上限。超える family は競うと数える。
const MAX_COMPARED_DECLARATIONS: usize = 64;

impl Declarations {
    fn key(href: &str, face: &FontFace) -> String {
        let dir = href.rfind('/').map_or("", |at| &href[..at]);
        // 章の数だけ作るので、欄の名前は書かず、たいてい無い指定は有る時だけ足す。
        let FontFace {
            family,
            src,
            other_srcs,
            weight,
            weight_max,
            weight_auto,
            italic,
            unicode_ranges,
            display,
            stretch,
            ranges_cut: _,
            metrics,
        } = face;
        let fields = (
            family,
            src,
            other_srcs,
            (weight, weight_max, weight_auto, italic),
            unicode_ranges,
            (display, stretch),
        );
        let mut key = format!("{dir}\0{fields:?}");
        if metrics.iter().any(Option::is_some) {
            key.push_str(&format!("{metrics:?}"));
        }
        key
    }

    /// `href` のシートが持つ `face` の番号。初めての宣言には、次の番号を振る。
    pub(crate) fn number(&mut self, href: &str, face: &FontFace) -> Declaration {
        // `ids` と `families` の長さはいつも同じで、番号は `families` の位置。
        let next = self.families.len() as Declaration;
        let id = *self.ids.entry(Self::key(href, face)).or_insert(next);
        if id == next {
            let family = face.family.to_ascii_lowercase();
            if !self.competing {
                let new = Traits::of(face);
                match self.traits.get_mut(&family) {
                    Some(known) => {
                        self.competing = known.len() >= MAX_COMPARED_DECLARATIONS
                            || known.iter().any(|k| k.overlaps(&new));
                        known.push(new);
                    }
                    None => {
                        self.traits.insert(family.clone(), vec![new]);
                    }
                }
            }
            self.families.push(family);
        }
        id
    }

    /// 番号を振った宣言なら、その番号。
    pub(crate) fn get(&self, href: &str, face: &FontFace) -> Option<Declaration> {
        self.ids.get(&Self::key(href, face)).copied()
    }

    /// 同じ family に、同じ字を取り合いうる宣言が 2 つ以上あるか。
    pub(crate) fn competing(&self) -> bool {
        self.competing
    }

    fn family(&self, id: Declaration) -> &str {
        &self.families[id as usize]
    }
}

/// 本の `@font-face` の宣言の並び。本を開くときに 1 度だけ求める。
#[derive(Debug, Clone, Default)]
pub(crate) struct FontOrders {
    /// 並びの番号が指す宣言。
    pub(crate) declarations: Declarations,
    /// 本全体の CSS で組む章の並び。
    pub(crate) book: Arc<[Declaration]>,
    /// 自分の CSS で組む章の並び。鍵は章のファイル名。同じ参照の並びの章は分け合う。
    pub(crate) chapters: HashMap<String, Arc<[Declaration]>>,
    /// どの参照からも条件の合わない形でしか読まないシート。字体を登録しない。
    pub(crate) skipped: HashSet<String>,
    /// どの章の参照にも出ないシートが `@font-face` を持つ。
    pub(crate) unlinked: bool,
}

impl FontOrders {
    /// 章の CSS が本全体の CSS の上に重なる本（`BookBuilder`）で、全部の章に掛かるシート（名前が
    /// 空の項目）の宣言を、章の宣言の前に置く。
    pub(crate) fn put_common_first(&mut self, css_files: &[(String, String)]) {
        let mut common: Vec<Declaration> = Vec::new();
        for (href, css) in css_files {
            if href.is_empty() && may_declare_fonts(css) {
                for face in StyleSheet::font_faces_of(css) {
                    common.push(self.declarations.number(href, &face));
                }
            }
        }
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
    fn of(&self, href: &str) -> &Arc<[Declaration]> {
        self.chapters.get(href).unwrap_or(&self.book)
    }
}

/// 1 つの family の、太さと傾きの指定が同じ面の組。字ごとに、`unicode-range` に入る面を順に引く。
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct FaceGroup {
    /// 先に引く面が先。範囲の無い面があれば、そこで終わる。
    pub(crate) faces: Vec<GroupFace>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct GroupFace {
    /// 面を引く内部の名前。
    pub(crate) actual: String,
    /// 始まりの順で、重ならない範囲。空はすべての字。
    ranges: Box<[(u32, u32)]>,
}

impl GroupFace {
    fn new(actual: &str, ranges: &[(u32, u32)]) -> Self {
        let mut sorted = ranges.to_vec();
        sorted.sort_unstable();
        let mut merged: Vec<(u32, u32)> = Vec::with_capacity(sorted.len());
        for (lo, hi) in sorted.into_iter().filter(|(lo, hi)| lo <= hi) {
            match merged.last_mut() {
                Some(last) if lo <= last.1.saturating_add(1) => last.1 = last.1.max(hi),
                _ => merged.push((lo, hi)),
            }
        }
        // どの字にも当たらない範囲は、空（すべての字）にしない。
        if merged.is_empty() && !ranges.is_empty() {
            merged.push((u32::MAX, u32::MAX));
        }
        Self {
            actual: actual.to_string(),
            ranges: merged.into(),
        }
    }

    /// `c` がこの面の範囲に入るか。
    pub(crate) fn covers(&self, c: char) -> bool {
        let code = u32::from(c);
        self.ranges.is_empty()
            || self
                .ranges
                .get(self.ranges.partition_point(|&(_, hi)| hi < code))
                .is_some_and(|&(lo, _)| lo <= code)
    }
}

impl FaceGroup {
    /// 内部の名前と範囲の組から作る。
    #[cfg(test)]
    pub(crate) fn of(faces: &[(&str, &[(u32, u32)])]) -> Arc<Self> {
        Arc::new(Self {
            faces: faces
                .iter()
                .map(|&(actual, ranges)| GroupFace::new(actual, ranges))
                .collect(),
        })
    }

    /// すべての字を持つ 1 面だけか。範囲の無い面と同じなので、組にしない。
    fn is_whole(&self) -> bool {
        matches!(&*self.faces, [face] if matches!(*face.ranges, [] | [(0, 0x10_FFFF..)]))
    }

    /// `c` を範囲に持つ面があるか。
    pub(crate) fn covers(&self, c: char) -> bool {
        self.faces.iter().any(|face| face.covers(c))
    }
}

/// 字体の一覧と、family ごとの表。写しは同じ中身を分け合う。
#[derive(Debug, Clone, Default)]
pub(crate) struct FontTable(Arc<Table>);

#[derive(Debug, Default)]
struct Table {
    list: Vec<FontAlias>,
    /// family（小文字）ごとの `list` の番号。一覧の順。
    families: HashMap<String, Vec<usize>>,
    /// [`contested`] の答え。1 度だけ求める。
    contested: OnceLock<bool>,
    /// 章が `@font-face` で宣言するのに、面が 1 つも無い family（小文字）。
    absent: HashSet<String>,
    /// 初めて読むときにほどく面があるか。
    lazy: bool,
    /// 本の一覧が控える、章の順ごとの一覧。古い物が先。章を組むスレッドが分け合う。章の一覧は
    /// 使わない。
    by_order: Mutex<Vec<KeptOrder>>,
    /// 組の先頭の面の番号ごとの組。同じ指定には同じ組を返す。
    groups: Mutex<HashMap<usize, Arc<FaceGroup>>>,
}

/// 控える章の順の数の上限。超えたら古い順の物から捨てる。一覧は順から作り直せるので、捨てても
/// 結果は変わらない。
const MAX_KEPT_ORDERS: usize = 8;

/// 章の順と、その章の一覧。本の一覧のままの章は `None`。
type KeptOrder = (Arc<[Declaration]>, Option<FontTable>);

impl FontTable {
    pub(crate) fn new(list: Vec<FontAlias>) -> Self {
        Self::with_absent(list, HashSet::new())
    }

    fn with_absent(list: Vec<FontAlias>, absent: HashSet<String>) -> Self {
        let mut families: HashMap<String, Vec<usize>> = HashMap::new();
        for (at, alias) in list.iter().enumerate() {
            families.entry(alias.family.clone()).or_default().push(at);
        }
        Self(Arc::new(Table {
            lazy: list.iter().any(|alias| alias.lazy),
            list,
            families,
            absent,
            ..Table::default()
        }))
    }

    /// 同じ中身を分け合う一覧か。
    pub(crate) fn is_same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// 内部の名前が `actual` の面が、初めて読むときにほどく面か。
    pub(crate) fn is_lazy(&self, actual: &str) -> bool {
        self.0.lazy && self.0.list.iter().any(|a| a.lazy && a.actual == actual)
    }

    pub(crate) fn has_lazy(&self) -> bool {
        self.0.lazy
    }

    fn by_order(&self) -> MutexGuard<'_, Vec<KeptOrder>> {
        self.0
            .by_order
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// 章の順ごとに控えた一覧を捨てる。
    pub(crate) fn forget_orders(&self) {
        *self.by_order() = Vec::new();
    }

    /// 控えている章の順の数。
    #[cfg(test)]
    pub(crate) fn kept_orders(&self) -> usize {
        self.by_order().len()
    }

    /// `order` の章の一覧。本の一覧のままなら `None`。控えに無ければ `make` で作る。
    fn for_order(
        &self,
        order: &Arc<[Declaration]>,
        make: impl FnOnce() -> Option<FontTable>,
    ) -> Option<FontTable> {
        let mut kept = self.by_order();
        // 並びは使った順で、古い方から捨てる。
        if let Some(at) = kept.iter().position(|(known, _)| known == order) {
            kept[at..].rotate_left(1);
            return kept.last().and_then(|(_, table)| table.clone());
        }
        let table = make();
        if kept.len() == MAX_KEPT_ORDERS {
            kept.remove(0);
        }
        kept.push((Arc::clone(order), table.clone()));
        table
    }

    /// `name`（大文字でもよい）が、章の宣言した family で、面が無いか。CSS では、そういう名前は
    /// 同じ名前のほかの字体にも当たらない。
    pub(crate) fn is_absent(&self, name: &str) -> bool {
        !self.0.absent.is_empty() && self.0.absent.contains(&name.to_ascii_lowercase())
    }

    /// family が `name`（小文字）の面。一覧の順。
    pub(crate) fn family(&self, name: &str) -> impl Iterator<Item = &FontAlias> {
        self.0
            .families
            .get(name)
            .into_iter()
            .flatten()
            .map(|&at| &self.0.list[at])
    }

    /// `chosen`（[`FontTable::family`] から選んだ面）を先頭にする組。範囲の無い面を選んだときは、
    /// その面がすべての字を持つので `None`。
    pub(crate) fn group(&self, chosen: &FontAlias) -> Option<Arc<FaceGroup>> {
        if chosen.unicode_ranges.is_empty() {
            return None;
        }
        let same = |other: &&FontAlias| {
            other.italic == chosen.italic
                && other.weight == chosen.weight
                && other.weight_max == chosen.weight_max
        };
        let at = *self
            .0
            .families
            .get(&chosen.family)?
            .iter()
            .find(|&&at| std::ptr::eq(&self.0.list[at], chosen))?;
        let mut groups = self.0.groups.lock().unwrap_or_else(PoisonError::into_inner);
        let group = groups.entry(at).or_insert_with(|| {
            let mut faces: Vec<GroupFace> = Vec::new();
            for other in self.family(&chosen.family).filter(same) {
                let face = GroupFace::new(&other.actual, &other.unicode_ranges);
                if !faces.contains(&face) {
                    faces.push(face);
                }
                if other.unicode_ranges.is_empty() {
                    break;
                }
            }
            Arc::new(FaceGroup { faces })
        });
        (!group.is_whole()).then(|| Arc::clone(group))
    }

    fn contested(&self) -> bool {
        *self.0.contested.get_or_init(|| contested(&self.0.list))
    }
}

impl std::ops::Deref for FontTable {
    type Target = [FontAlias];

    fn deref(&self) -> &[FontAlias] {
        &self.0.list
    }
}

/// 1 冊が持てる `data:` の字体の数の上限。
pub(crate) const MAX_DATA_FONTS: usize = 1024;

/// CSS の `@font-face` が `data:` で持つ字体。1 冊で 1 つを使い、数の上限は本の全体で数える。
/// 字体は見つけたときにほどくので、元の CSS は控えない。
pub(crate) struct DataFonts {
    /// ほどいた字体と名前。[`DataFonts::add_to`] が取り出す。
    decoded: Vec<(String, Arc<Vec<u8>>)>,
    names: HashSet<String>,
    /// 本の字体の合計と、その上限。
    total: usize,
    limit: usize,
    /// 数の上限を超える字体を持っていた最初のファイル名。知らせたら `Some(None)`。
    over: Option<Option<String>>,
    /// 使わなかった字体の知らせと、宣言を持つファイル名。
    refused: Vec<(BookWarningKind, String)>,
    /// 同じ `<style>` を章の数だけ読み直さないための控え。鍵は中身で、値は置き換えた後の中身。
    seen: HashMap<String, Option<String>>,
}

impl DataFonts {
    /// `total` は本の字体の合計で、`limit` を超える字体はほどく前に長さで断る。
    pub(crate) fn new(total: usize, limit: usize) -> Self {
        Self {
            decoded: Vec::new(),
            names: HashSet::new(),
            total,
            limit,
            over: None,
            refused: Vec::new(),
            seen: HashMap::new(),
        }
    }

    /// `css` の `@font-face` の `data:` の URL を、短い名前に置き換えて控える。CSS は章の数だけ
    /// 写すことがあるので、base64 の字を残さない。CSS の解析の上限は置き換えた後の中身に掛かる。
    pub(crate) fn take(&mut self, href: &str, css: &mut String) {
        if has(css.as_bytes(), b"data:") && may_declare_fonts(css) {
            self.replace(href, css);
        }
    }

    /// 章の `<style>` の [`DataFonts::take`]。同じ中身は 1 度だけ走査する。
    pub(crate) fn take_style(&mut self, href: &str, css: &mut String) {
        if !has(css.as_bytes(), b"data:") || !may_declare_fonts(css) {
            return;
        }
        if let Some(known) = self.seen.get(css) {
            if let Some(known) = known {
                css.clone_from(known);
            }
            return;
        }
        match self.replace(href, css) {
            Some(original) => self.seen.insert(original, Some(css.clone())),
            None => self.seen.insert(css.clone(), None),
        };
    }

    /// `css` の字体の `data:` を名前に置き換えて、字体をほどく。置き換えたら元の中身を返す。
    fn replace(&mut self, href: &str, css: &mut String) -> Option<String> {
        let mut end = css.len().min(MAX_RESOURCE_BYTES as usize);
        while !css.is_char_boundary(end) {
            end -= 1;
        }
        let urls = font_face_data_urls(&css[..end]);
        if urls.is_empty() {
            return None;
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
                self.over.get_or_insert_with(|| Some(href.to_string()));
                continue;
            }
            self.names.insert(name.clone());
            match self.decode(&url) {
                Ok(bytes) => self.decoded.push((name, Arc::new(bytes))),
                Err(kind) => self.refused.push((kind, href.to_string())),
            }
        }
        rewritten.push_str(&css[copied..]);
        Some(std::mem::replace(css, rewritten))
    }

    /// 字体を 1 つほどいて、合計に数える。
    fn decode(&mut self, url: &str) -> Result<Vec<u8>, BookWarningKind> {
        let past_limit = BookWarningKind::LimitReached(Limit::FontBytes);
        // base64 の 4 字が 3 バイト。末尾の詰め物の分は大きく見積もらない。
        let payload = url.split_once(',').map_or("", |(_, payload)| payload);
        let least = (payload.len() / 4 * 3).saturating_sub(2);
        let over = |len: usize| {
            len as u64 > MAX_RESOURCE_BYTES || self.total.saturating_add(len) > self.limit
        };
        if over(least) {
            return Err(past_limit);
        }
        match crate::data_url::decode(url) {
            Some(bytes) if over(bytes.len()) => Err(past_limit),
            Some(bytes) => {
                self.total += bytes.len();
                Ok(bytes)
            }
            None => Err(BookWarningKind::ResourceUnreadable),
        }
    }

    /// ほどいた字体を本の字体に名前で足し、使わなかった字体を知らせる。
    pub(crate) fn add_to(
        &mut self,
        fonts: &mut HashMap<String, Arc<Vec<u8>>>,
        warnings: &mut Warnings,
    ) {
        if let Some(href) = self.over.as_mut().and_then(Option::take) {
            warnings.push(BookWarningKind::LimitReached(Limit::DataFonts), Some(&href));
        }
        for (kind, href) in self.refused.drain(..) {
            warnings.push(kind, Some(&href));
        }
        fonts.extend(self.decoded.drain(..));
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

/// 本の字体の一覧の、同じ family の中を、本全体の順（`book`）で後に書かれた宣言が先になるように
/// 並べる。`book` に無い面は、後ろに元の順で残る。family の順は変えない。
pub(crate) fn put_later_first(aliases: &mut [FontAlias], book: &[Declaration]) {
    if book.is_empty() {
        return;
    }
    let at: HashMap<Declaration, usize> = book.iter().copied().zip(0..).collect();
    let mut first: HashMap<String, usize> = HashMap::new();
    for (index, alias) in aliases.iter().enumerate() {
        first.entry(alias.family.clone()).or_insert(index);
    }
    aliases.sort_by_cached_key(|alias| {
        let last = alias.declared.iter().filter_map(|id| at.get(id)).max();
        (first[&alias.family], std::cmp::Reverse(last.copied()))
    });
}

/// 章を組むときの字体の一覧。
///
/// 章の CSS が宣言する family は、その章の宣言の面だけを持ち、後に書かれた宣言を先にする。章が
/// 宣言しない family は、本の一覧の順のまま後ろに残る。章が宣言した family の面の字体が 1 つも
/// 読めないときは、ほかの章の同じ family の面も残さず、[`FontTable::is_absent`] の名前にする。
/// 章で一覧が変わらない本では、本の一覧をそのまま返す。
pub(crate) fn chapter_aliases<'a>(
    book: &Book,
    href: &str,
    aliases: &'a FontTable,
) -> Cow<'a, FontTable> {
    let order = book.font_orders.of(href);
    if order.is_empty() {
        return Cow::Borrowed(aliases);
    }
    match aliases.for_order(order, || table_of(book, order, aliases)) {
        Some(table) => Cow::Owned(table),
        None => Cow::Borrowed(aliases),
    }
}

/// `order` の章の一覧。本の一覧と同じになる章は `None`。
fn table_of(book: &Book, order: &[Declaration], aliases: &FontTable) -> Option<FontTable> {
    // 宣言の控えから、章の中で最後に現れる位置。
    let last: HashMap<Declaration, usize> = order.iter().copied().zip(0..).collect();
    let mut own: Vec<(usize, &FontAlias)> = Vec::new();
    let mut rest: Vec<&FontAlias> = Vec::new();
    for alias in aliases.iter() {
        let at = alias.declared.iter().filter_map(|key| last.get(key));
        match at.max() {
            Some(&at) => own.push((at, alias)),
            None => rest.push(alias),
        }
    }
    // 字体を持たない字を組む面は一覧の先頭の family から引くので、family の順は章で最初に
    // 宣言した順にし、同じ family の中だけを後の宣言から並べる。
    let mut first: HashMap<&str, usize> = HashMap::new();
    for &(at, alias) in &own {
        let entry = first.entry(alias.family.as_str()).or_insert(at);
        *entry = (*entry).min(at);
    }
    let before = rest.len();
    let declared: HashSet<&str> = order
        .iter()
        .map(|&id| book.font_orders.declarations.family(id))
        .collect();
    rest.retain(|alias| !declared.contains(alias.family.as_str()));
    let absent: HashSet<String> = declared
        .iter()
        .filter(|&&family| !first.contains_key(family))
        .map(|&family| family.to_string())
        .collect();
    // 章の面が 1 つも無く、外す family も無い章は、本の一覧のまま。
    if absent.is_empty() && rest.len() == before && (own.is_empty() || !aliases.contested()) {
        return None;
    }
    own.sort_by_key(|&(at, alias)| (first[alias.family.as_str()], std::cmp::Reverse(at)));
    let list = own
        .into_iter()
        .map(|(_, alias)| alias)
        .chain(rest)
        .cloned()
        .collect();
    Some(FontTable::with_absent(list, absent))
}

/// 同じ字を取り合う候補（同じ family と傾きで、太さと範囲が重なる、違う字体）があるか。
fn contested(aliases: &[FontAlias]) -> bool {
    // 範囲 1 つごとに分けて、始まりの順に見る。範囲の無い面はすべての字を持つ。
    let mut parts: Vec<(&str, bool, u32, u32, &FontAlias)> = aliases
        .iter()
        .flat_map(|alias| {
            let ranges: &[(u32, u32)] = match &alias.unicode_ranges[..] {
                [] => &[(0, u32::MAX)],
                ranges => ranges,
            };
            ranges
                .iter()
                .map(move |&(lo, hi)| (alias.family.as_str(), alias.italic, lo, hi, alias))
        })
        .collect();
    parts.sort_by_key(|&(family, italic, lo, ..)| (family, italic, lo));
    // 同じ family と傾きで、今の範囲にまだ届いている前の範囲。
    let mut open: Vec<(u32, &FontAlias)> = Vec::new();
    let mut group = None;
    for (family, italic, lo, hi, alias) in parts {
        if group != Some((family, italic)) {
            group = Some((family, italic));
            open.clear();
        }
        open.retain(|&(end, _)| end >= lo);
        // 比べる相手が多すぎる並びは、競うと数える。章ごとの一覧を作るだけで、結果は変わらない。
        if open.len() > MAX_COMPARED_DECLARATIONS
            || open.iter().any(|&(_, other)| {
                other.weight <= alias.weight_max
                    && alias.weight <= other.weight_max
                    && (other.actual != alias.actual
                        || other.unicode_ranges != alias.unicode_ranges)
            })
        {
            return true;
        }
        open.push((hi, alias));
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
            unicode_ranges: Arc::default(),
            lazy: false,
            declared: Vec::new(),
        }
    }

    #[test]
    fn the_orders_kept_are_the_ones_used_last() {
        let table = FontTable::new(Vec::new());
        let order = |n: usize| -> Arc<[Declaration]> { vec![n as Declaration].into() };
        let made = std::cell::Cell::new(0);
        let take = |n: usize| {
            table.for_order(&order(n), || {
                made.set(made.get() + 1);
                None
            });
        };
        (0..MAX_KEPT_ORDERS).for_each(take);
        // 0 を使ってから 1 つ足すと、捨てるのは 1。
        take(0);
        take(MAX_KEPT_ORDERS);
        assert_eq!(made.get(), MAX_KEPT_ORDERS + 1);
        take(0);
        assert_eq!(made.get(), MAX_KEPT_ORDERS + 1);
        take(1);
        assert_eq!(made.get(), MAX_KEPT_ORDERS + 2);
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
    fn faces_with_separate_ranges_do_not_compete() {
        let part = |actual: &str, ranges: &[(u32, u32)]| FontAlias {
            unicode_ranges: ranges.into(),
            ..alias("a", 400, 400, actual)
        };
        assert!(!contested(&[
            part("x", &[(0x41, 0x5A), (0x3000, 0x30FF)]),
            part("y", &[(0x61, 0x7A)]),
            part("z", &[(0x4E00, 0x9FFF)]),
        ]));
        assert!(contested(&[
            part("x", &[(0x41, 0x5A), (0x3000, 0x30FF)]),
            part("y", &[(0x61, 0x7A)]),
            part("z", &[(0x30FF, 0x4E00)]),
        ]));
        // 範囲の無い面は、どの字にも重なる。
        assert!(contested(&[part("x", &[]), part("y", &[(0x61, 0x7A)])]));
        // 同じ字体を違う範囲で宣言しても、重ならなければ競わない。
        assert!(!contested(&[
            part("x", &[(0x41, 0x5A)]),
            part("x", &[(0x61, 0x7A)]),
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
        let mut fonts = DataFonts::new(0, usize::MAX);
        fonts.take("s.css", &mut css);
        let [a, b] = [one, two].map(crate::data_url::name_of);
        assert_eq!(css, format!("{keep}{}{keep}", rules(&a, &b)));
        assert_eq!(fonts.names.len(), 2);
    }

    #[test]
    fn the_number_of_data_fonts_of_a_book_has_a_limit() {
        let mut css: String = (0..=MAX_DATA_FONTS)
            .map(|i| format!("@font-face {{ src: url(data:,{i}) }}"))
            .collect();
        let mut fonts = DataFonts::new(0, usize::MAX);
        fonts.take("s.css", &mut css);
        assert_eq!(fonts.names.len(), MAX_DATA_FONTS);
        assert!(!css.contains("data:,"));
        let mut warnings = Warnings::default();
        fonts.add_to(&mut HashMap::new(), &mut warnings);
        assert!(warnings.0.iter().any(|w| w.kind
            == BookWarningKind::LimitReached(Limit::DataFonts)
            && w.href.as_deref() == Some("s.css")));
    }
}
