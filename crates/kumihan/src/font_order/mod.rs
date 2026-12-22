//! 字を組む字体の候補の順。
//!
//! 指定の家族で組めない字は、次の順で字体を探す。この順は、以前使っていた cosmic-text の字体の探し方と同じになるように作ってあり、
//! 控えの値（`tests.rs`）と合うことを確かめている。
//!
//! 1. 指定の家族（太さが同じ面、または太さの軸がその太さを含む可変の面。等幅は別の道）
//! 2. 字の文字種ごとの表（OS とロケールで決まる）
//! 3. 共通の表（OS で決まる）
//! 4. 残りの全部の面（禁じる家族を持つ面を除く）
//!
//! 面の並べ方（`MatchKey`）は、絵文字でない面、太さの差、幅の差、傾きの差、太さ、幅、番号の順。
//! 結論は同じ順の `Vec<ID>` で、読み込めない面を飛ばすのは呼ぶ側に任せる。
//!
//! 等幅の道は、面ごとの「字を持っている数」を数えない。どの面も 0 として扱うので、足りない字の数は
//! 語の字数で決まる。

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use fontdb::{Database, FaceInfo, Family, Query, Stretch, Style, Weight, ID};
use unicode_script::Script;

mod tables;

/// 代わりの字体の表を持つ OS。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Os {
    Unix,
    Windows,
    Macos,
}

impl Os {
    /// 動いている OS の表（OS ごとの表から選ぶ）。
    #[cfg(target_os = "windows")]
    pub(crate) const HOST: Os = Os::Windows;
    #[cfg(target_os = "macos")]
    pub(crate) const HOST: Os = Os::Macos;
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    pub(crate) const HOST: Os = Os::Unix;

    pub(crate) fn common(self) -> &'static [&'static str] {
        match self {
            Os::Unix => tables::unix::common_fallback(),
            Os::Windows => tables::windows::common_fallback(),
            Os::Macos => tables::macos::common_fallback(),
        }
    }

    pub(crate) fn forbidden(self) -> &'static [&'static str] {
        match self {
            Os::Unix => tables::unix::forbidden_fallback(),
            Os::Windows => tables::windows::forbidden_fallback(),
            Os::Macos => tables::macos::forbidden_fallback(),
        }
    }

    pub(crate) fn script(self, script: Script, locale: &str) -> &'static [&'static str] {
        match self {
            Os::Unix => tables::unix::script_fallback(script, locale),
            Os::Windows => tables::windows::script_fallback(script, locale),
            Os::Macos => tables::macos::script_fallback(script, locale),
        }
    }
}

/// 字体を探す指定。
#[derive(Clone, Copy, Debug)]
pub(crate) struct Request<'a> {
    pub(crate) family: Family<'a>,
    pub(crate) weight: Weight,
    pub(crate) stretch: Stretch,
    pub(crate) style: Style,
}

/// 面の並べ替えの鍵。フィールドの並びが比べる順（派生の `Ord` が使う）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct MatchKey {
    not_emoji: bool,
    weight_diff: u16,
    stretch_diff: u16,
    style_diff: u8,
    weight: u16,
    stretch: u16,
    id: ID,
    variable_weight_match: bool,
}

impl MatchKey {
    fn new(request: &Request<'_>, face: &FaceInfo, db: &Database) -> Self {
        let weight_diff = request.weight.0.abs_diff(face.weight.0);
        let style_diff = match (request.style, face.style) {
            (Style::Normal, Style::Normal)
            | (Style::Italic, Style::Italic)
            | (Style::Oblique, Style::Oblique) => 0,
            (Style::Italic, Style::Oblique) | (Style::Oblique, Style::Italic) => 1,
            _ => 2,
        };
        Self {
            // 絵文字の面かどうかは、PostScript 名に `Emoji` を含むかで見る。
            not_emoji: !face.post_script_name.contains("Emoji"),
            weight_diff,
            stretch_diff: request
                .stretch
                .to_number()
                .abs_diff(face.stretch.to_number()),
            style_diff,
            weight: face.weight.0,
            stretch: face.stretch.to_number(),
            id: face.id,
            variable_weight_match: weight_diff != 0
                && weight_axis_includes(db, face.id, request.weight.0),
        }
    }

    /// 家族名で指すとき、この面が候補になるか。
    fn matches_weight(&self, any_weight: bool) -> bool {
        any_weight || self.weight_diff == 0 || self.variable_weight_match
    }
}

/// 面に太さの軸があり、その範囲が `weight` を含むか。
fn weight_axis_includes(db: &Database, id: ID, weight: u16) -> bool {
    use skrifa::MetadataProvider;
    db.with_face_data(id, |data, index| {
        let font = skrifa::FontRef::from_index(data, index).ok()?;
        let axis = font.axes().get_by_tag(skrifa::Tag::new(b"wght"))?;
        let w = f32::from(weight);
        Some(w >= axis.min_value() && w <= axis.max_value())
    }) == Some(Some(true))
}

/// 全部の面を指定に近い順に並べる。`query` が選ぶ 1 つは先頭に動かす。
fn match_keys(db: &Database, request: &Request<'_>) -> Vec<MatchKey> {
    let mut keys: Vec<MatchKey> = db
        .faces()
        .map(|face| MatchKey::new(request, face, db))
        .collect();
    keys.sort();
    let query = Query {
        families: &[request.family],
        weight: request.weight,
        stretch: request.stretch,
        style: request.style,
    };
    if let Some(id) = db.query(&query) {
        if let Some(i) = keys.iter().position(|key| key.id == id) {
            let key = keys.remove(i);
            keys.insert(0, key);
        } else if let Some(face) = db.face(id) {
            keys.insert(0, MatchKey::new(request, face, db));
        }
    }
    keys
}

fn face_has_family(db: &Database, id: ID, family: &str) -> bool {
    db.face(id)
        .is_some_and(|face| face.families.iter().any(|(name, _)| name == family))
}

/// 等幅の面か（絵文字の面は除く）。
fn is_monospace(db: &Database, id: ID) -> bool {
    db.face(id)
        .is_some_and(|face| face.monospaced && !face.post_script_name.contains("Emoji"))
}

/// 等幅の候補の並べ替えの鍵。小さい順に使う。既定の等幅の面は両方の差が `None` で、必ず先頭になる。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct MonoKey {
    weight_diff: Option<u16>,
    non_matches: Option<usize>,
    weight: u16,
    id: ID,
}

/// 指定ごとに覚えておく、面の並べ方と、家族ごとの最初の面と、総当たりの残り。
struct Matches {
    keys: Vec<MatchKey>,
    /// 家族名ごとの、条件に合う最初の面（太さが同じか、可変の軸が含む面）。
    first: HashMap<String, Option<ID>>,
    /// 残りの全部の面（禁じる家族を持つ面を除く）。
    tail: Arc<[ID]>,
    /// 指定の家族の面（太さが同じ最初の面）。等幅でない指定の先頭に置く。
    default: Option<MatchKey>,
    /// 文字種の組ごとの、先頭の並び（等幅でない指定だけ。語によらない）。覚える数に上限がある。
    heads: HashMap<Vec<Script>, Arc<[ID]>>,
}

/// 覚えておく先頭の並びの数の上限（指定ごと）。
const HEADS_LIMIT: usize = 64;

/// 候補の並び。先頭の並びと、残りの全部の面（覚えたものを共有する）。
pub(crate) struct Order {
    head: Arc<[ID]>,
    tail: Arc<[ID]>,
}

impl Order {
    /// 使う順の面。
    pub(crate) fn iter(&self) -> impl Iterator<Item = ID> + '_ {
        self.head.iter().chain(self.tail.iter()).copied()
    }

    pub(crate) fn to_vec(&self) -> Vec<ID> {
        self.iter().collect()
    }
}

/// 指定に近い順の面の並べ方を、指定ごとに覚える。字体の一覧が変わったら `clear` する。
#[derive(Default)]
pub(crate) struct MatchCache {
    entries: HashMap<String, Matches>,
    /// 指定の鍵を組み立てる場所（毎回確保しない）。
    key: String,
}

/// 覚える指定の数の上限。これを超えたら、全部捨てて数え直す。
const MATCH_CACHE_LIMIT: usize = 256;

impl MatchCache {
    /// 字体の一覧が変わったとき（面を足した・外した）に呼ぶ。
    pub(crate) fn clear(&mut self) {
        self.entries.clear();
    }
}

fn request_key(out: &mut String, os: Os, extra_forbidden: &[&str], request: &Request<'_>) {
    use std::fmt::Write as _;
    out.clear();
    let _ = write!(out, "{os:?}\u{0}");
    for (i, family) in extra_forbidden.iter().enumerate() {
        if i > 0 {
            out.push('\u{1}');
        }
        out.push_str(family);
    }
    let _ = write!(
        out,
        "\u{0}{:?}\u{0}{}\u{0}{:?}\u{0}{:?}",
        request.family, request.weight.0, request.stretch, request.style
    );
}

/// `word` を組む字体の候補を、使う順に返す。同じ面が何度か出ることがある（指定の家族にも表にも
/// あるときなど）ので、重ねずに使うかは呼ぶ側が決める。
///
/// `extra_forbidden` は、OS の表の禁じる家族に足して、最後の総当たりが選ばない家族（本の字体の印）。
pub(crate) fn candidates(
    db: &Database,
    os: Os,
    extra_forbidden: &[&str],
    locale: &str,
    request: &Request<'_>,
    scripts: &[Script],
    word: &str,
) -> Vec<ID> {
    candidates_cached(
        &mut MatchCache::default(),
        db,
        os,
        extra_forbidden,
        locale,
        request,
        scripts,
        word,
    )
    .to_vec()
}

/// `candidates` と同じ。面の並べ方などを `cache` に覚えて、次からは使い回す。
#[allow(clippy::too_many_arguments)]
pub(crate) fn candidates_cached(
    cache: &mut MatchCache,
    db: &Database,
    os: Os,
    extra_forbidden: &[&str],
    locale: &str,
    request: &Request<'_>,
    scripts: &[Script],
    word: &str,
) -> Order {
    if cache.entries.len() >= MATCH_CACHE_LIMIT {
        cache.entries.clear();
    }
    request_key(&mut cache.key, os, extra_forbidden, request);
    if !cache.entries.contains_key(cache.key.as_str()) {
        let keys = match_keys(db, request);
        let forbidden: Vec<&&str> = os.forbidden().iter().chain(extra_forbidden).collect();
        let tail: Arc<[ID]> = keys
            .iter()
            .filter(|key| {
                forbidden
                    .iter()
                    .all(|family| !face_has_family(db, key.id, family))
            })
            .map(|key| key.id)
            .collect();
        let family_name = db.family_name(&request.family);
        let default = keys
            .iter()
            .filter(|key| key.matches_weight(false))
            .find(|key| face_has_family(db, key.id, family_name))
            .copied();
        cache.entries.insert(
            cache.key.clone(),
            Matches {
                keys,
                first: HashMap::new(),
                tail,
                default,
                heads: HashMap::new(),
            },
        );
    }
    let matches = cache
        .entries
        .get_mut(cache.key.as_str())
        .expect("入れたばかり");
    let is_mono = request.family == Family::Monospace;
    let Matches {
        keys,
        first,
        tail,
        default,
        heads,
    } = matches;
    if !is_mono {
        if let Some(head) = heads.get(scripts) {
            return Order {
                head: Arc::clone(head),
                tail: Arc::clone(tail),
            };
        }
    }
    let default = *default;
    let mut out = Vec::new();

    // 指定の家族。
    if !is_mono {
        out.extend(default.map(|key| key.id));
    } else {
        let word_chars = word.chars().count();
        let mut buffer = BTreeSet::new();
        // 字を持つ数は常に 0 とみなす（モジュールの説明を見る）。
        let mut done = false;
        if let Some(key) = default {
            if word_chars == 0 {
                out.push(key.id);
                done = true;
            } else {
                buffer.insert(MonoKey {
                    weight_diff: None,
                    non_matches: None,
                    weight: key.weight,
                    id: key.id,
                });
            }
        }
        if !done {
            for key in keys.iter().filter(|key| key.matches_weight(true)) {
                if Some(key.id) != default.map(|d| d.id) && is_monospace(db, key.id) {
                    buffer.insert(MonoKey {
                        weight_diff: Some(key.weight_diff),
                        non_matches: Some(word_chars),
                        weight: key.weight,
                        id: key.id,
                    });
                }
            }
            out.extend(buffer.into_iter().map(|key| key.id));
        }
    }

    // 文字種ごとの表と、共通の表。家族ごとに、条件に合う最初の面だけを使う。
    let mut first_of = |family: &str| -> Option<ID> {
        if let Some(found) = first.get(family) {
            return *found;
        }
        let found = first_with_family(db, keys, family);
        first.insert(family.to_string(), found);
        found
    };
    for &script in scripts {
        for family in os.script(script, locale) {
            out.extend(first_of(family));
        }
    }
    for family in os.common() {
        out.extend(first_of(family));
    }
    let head: Arc<[ID]> = out.into();
    if !is_mono {
        if heads.len() >= HEADS_LIMIT {
            heads.clear();
        }
        heads.insert(scripts.to_vec(), Arc::clone(&head));
    }
    Order {
        head,
        tail: Arc::clone(tail),
    }
}

fn first_with_family(db: &Database, keys: &[MatchKey], family: &str) -> Option<ID> {
    keys.iter()
        .filter(|key| key.matches_weight(false))
        .find(|key| face_has_family(db, key.id, family))
        .map(|key| key.id)
}

#[cfg(test)]
mod tests;
