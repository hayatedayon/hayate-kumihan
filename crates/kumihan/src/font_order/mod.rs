//! 字を組む字体の候補の順。
//!
//! 指定の家族で組めない字は、次の順で字体を探す。この順は、以前使っていた cosmic-text の字体の探し方に合わせて作り、
//! 控えの値（`tests.rs`）と合うことを確かめている。違うのは漢字の表の引き方で、漢字の字体の地域を、
//! 言語の主な部分で決め（決まらなければ日本）、香港の並びには、近い繁体字の台湾の家族を続けた。
//!
//! 1. 指定の家族（太さが同じ面、または太さの軸がその太さを含む可変の面。等幅は別の道）
//! 2. 字の文字種ごとの表（OS と、漢字の字体の地域（`HanForm`）で決まる）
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

mod language;
mod tables;

pub(crate) use language::HanForm;

/// 代わりの字体の表を持つ OS。
///
/// 動いている OS の分しか作らないが、ほかの OS の表も、どの OS のテストでも照らせるように持つ。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(test), allow(dead_code))]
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

    pub(crate) fn script(self, script: Script, han: HanForm) -> &'static [&'static str] {
        match self {
            Os::Unix => tables::unix::script_fallback(script, han),
            Os::Windows => tables::windows::script_fallback(script, han),
            Os::Macos => tables::macos::script_fallback(script, han),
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
    fn new(request: &Request<'_>, face: &FaceInfo, db: &Database, axes: &mut AxisCache) -> Self {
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
                && weight_axis_includes(db, axes, face.id, request.weight.0),
        }
    }

    /// 家族名で指すとき、この面が候補になるか。
    fn matches_weight(&self, any_weight: bool) -> bool {
        any_weight || self.weight_diff == 0 || self.variable_weight_match
    }
}

/// 面ごとの太さの軸の範囲（字体のファイルを開いて読むので、1 度だけ調べて覚える）。
type AxisCache = HashMap<ID, Option<(f32, f32)>>;

/// 面に太さの軸があり、その範囲が `weight` を含むか。
fn weight_axis_includes(db: &Database, axes: &mut AxisCache, id: ID, weight: u16) -> bool {
    use skrifa::MetadataProvider;
    let axis = *axes.entry(id).or_insert_with(|| {
        db.with_face_data(id, |data, index| {
            let font = skrifa::FontRef::from_index(data, index).ok()?;
            let axis = font.axes().get_by_tag(skrifa::Tag::new(b"wght"))?;
            Some((axis.min_value(), axis.max_value()))
        })
        .flatten()
    });
    let w = f32::from(weight);
    axis.is_some_and(|(low, high)| w >= low && w <= high)
}

/// 全部の面を指定に近い順に並べる。`query` が選ぶ 1 つは先頭に動かす。
fn match_keys(db: &Database, axes: &mut AxisCache, request: &Request<'_>) -> Vec<MatchKey> {
    let mut keys: Vec<MatchKey> = db
        .faces()
        .map(|face| MatchKey::new(request, face, db, axes))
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
            keys.insert(0, MatchKey::new(request, face, db, axes));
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
    /// 家族名ごとの、条件に合う面（太さが同じか、可変の軸が含む面）の全部。使う側は、読み込める
    /// 最初の面を使う（最初の面が読み込めないときは、同じ家族の次の面）。
    first: HashMap<String, Vec<ID>>,
    /// 残りの全部の面（禁じる家族を持つ面を除く）。
    tail: Arc<[ID]>,
    /// 指定の家族の面（太さが同じ最初の面）。等幅でない指定の先頭に置く。
    default: Option<MatchKey>,
    /// 文字種の組ごとの、先頭の並び（語によらない。等幅の指定は、語が空でないときだけ）。覚える数に
    /// 上限がある。漢字・注音を含む組は、漢字の字体の地域ごとに別の並びを持つ（`HeadSlots`）。
    heads: HashMap<Vec<Script>, HeadSlots>,
}

/// 先頭の並びの覚え。漢字の字体の地域に依る組は地域ごとに 1 つ（`by_form`、添字は `HanForm::index`）、
/// 依らない組（かなやハングルだけなど）は `shared` の 1 つを共有する。枠を分けてあるので、地域を足しても、
/// 地域の枠が共有の枠と重ならない。
#[derive(Default)]
struct HeadSlots {
    by_form: [Option<Arc<Vec<Vec<ID>>>>; HanForm::COUNT],
    shared: Option<Arc<Vec<Vec<ID>>>>,
}

impl HeadSlots {
    fn get(&self, han: Option<HanForm>) -> Option<&Arc<Vec<Vec<ID>>>> {
        match han {
            Some(han) => self.by_form[han.index()].as_ref(),
            None => self.shared.as_ref(),
        }
    }

    fn put(&mut self, han: Option<HanForm>, head: Arc<Vec<Vec<ID>>>) {
        match han {
            Some(han) => self.by_form[han.index()] = Some(head),
            None => self.shared = Some(head),
        }
    }
}

/// 文字種の並び（`candidates_cached` の `scripts`）の中で、これより後ろの文字種を、共通の表の
/// **後ろ**で引く印。欧文の字を含む語（「Apple。」）に足した約物の文字種に使う。欧文は共通の表の
/// 家族のまま、約物だけが地域の家族になる。欧文以外の文字種（キリル・ギリシャ・アラビアなど。漢字・かな・注音を
/// 含まない語）に付いた全角の約物にも使う。文字種としては現れない `Unknown` を使う。
pub(crate) const AFTER_COMMON: Script = Script::Unknown;

/// 文字種が空の語（約物・全角の記号だけの語、欧文の字に約物が付いた語など。呼ぶ側が Common・
/// Inherited・Latin・Unknown を捨てた後で空だったもの）を、どの文字種の表で引くか。
///
/// - 字の Script_Extensions が Han を含み、Latin を含まない字（、。「」・〜 など）か、全角の記号・数字・
///   英字・小さい形の約物・CJK の単位の記号の範囲の字（！？（）：など。拡張が Common だけで、拡張では
///   拾えない）があれば `Han`。
/// - そうでなく、拡張がかなだけの字（ー゛゜）があれば `Katakana`。
/// - 欧文と共用の字（“ ” ‘ ’ … ‥ — ―）は、`han_decided`（本・要素・設定の言語が漢字の地域を決めている）
///   ときだけ `Han`。決まっていないとき（言語が無い、`en` など、OS の言語だけ）は対象にしない。
/// - ほかの欧文と共用の字（· ※ など）と ASCII は対象外で、`None`（今まで通り、共通の表と総当たり）。
///
/// 足す文字種は 1 つだけで、並びの覚え（`heads`）の鍵の文字種は、今ある `[Han]`・`[Katakana]` と同じ。
pub(crate) fn punctuation_script(word: &str, han_decided: bool) -> Option<Script> {
    use unicode_script::UnicodeScript as _;
    let mut kana = false;
    for c in word.chars() {
        if c.is_ascii() {
            continue;
        }
        if is_fullwidth_symbol(c) || (han_decided && is_shared_punctuation(c)) {
            return Some(Script::Han);
        }
        let ext = c.script_extension();
        if ext.contains_script(Script::Latin) {
            continue;
        }
        if ext.contains_script(Script::Han) {
            return Some(Script::Han);
        }
        if ext.contains_script(Script::Katakana) {
            kana = true;
        }
    }
    kana.then_some(Script::Katakana)
}

/// 語に、`punctuation_script` が拾いうる字（欧文と共用の約物の範囲、CJK の記号・全角の範囲）が 1 字でもあるか。
/// 欧文以外の文字種の長い本で、語ごとに文字種の拡張を引かないための、安い前置きの検査（範囲の外の字だけの語は、
/// `punctuation_script` が必ず `None`）。
pub(crate) fn may_have_punctuation(word: &str) -> bool {
    word.chars().any(|c| {
        matches!(
            c as u32,
            0x2010..=0x2027 | 0x2E80..=0x9FFF | 0xF900..=0xFAFF | 0xFE10..=0xFFEE | 0x10000..
        )
    })
}

/// 語が欧文の字（Latin の文字種の字か、ASCII の英数字）を含むか。
pub(crate) fn has_latin_letters(word: &str) -> bool {
    use unicode_script::UnicodeScript as _;
    word.chars()
        .any(|c| c.is_ascii_alphanumeric() || (!c.is_ascii() && c.script() == Script::Latin))
}

/// 欧文と共用の約物（Script_Extensions が Common だけ）のうち、日本語・中国語・韓国語の本では
/// 全角の字形で使う字。
fn is_shared_punctuation(c: char) -> bool {
    matches!(
        c as u32,
        0x2014 | 0x2015 | 0x2018 | 0x2019 | 0x201C | 0x201D | 0x2025 | 0x2026
    )
}

/// 全角の記号・数字・英字、小さい形の約物（割り当てのある字）、CJK の互換の単位の記号の範囲
/// （Script_Extensions が Common だけの字があるので、拡張では拾えない）。
fn is_fullwidth_symbol(c: char) -> bool {
    matches!(
        c as u32,
        0x3000..=0x303F
            // 丸数字の続き（㉑〜、㊱〜㊿）と、囲み字の記号。拡張が Han のほかに Latin も含むので、拡張では拾えない。
            | 0x3248..=0x325F
            | 0x327F
            | 0x32B1..=0x32BF
            | 0x32CC..=0x32CF
            | 0x3300..=0x33FF
            | 0xFE10..=0xFE1F
            | 0xFE30..=0xFE52
            | 0xFE54..=0xFE66
            | 0xFE68..=0xFE6B
            | 0xFF01..=0xFF60
            | 0xFFE0..=0xFFE6
    )
}

/// 先頭の並びが、漢字の字体の地域に依る文字種か（表が地域で変わるのは、漢字と注音だけ）。
fn depends_on_han(scripts: &[Script]) -> bool {
    scripts
        .iter()
        .any(|script| matches!(script, Script::Han | Script::Bopomofo))
}

/// 覚えておく先頭の並びの数の上限（指定ごと）。
const HEADS_LIMIT: usize = 64;

/// 候補の並び。先頭の並びと、残りの全部の面（覚えたものを共有する）。
pub(crate) struct Order {
    /// 先頭の並び。1 つの組は、同じ家族の面で、読み込める最初の 1 つだけを使う。
    head: Arc<Vec<Vec<ID>>>,
    tail: Arc<[ID]>,
}

impl Order {
    /// 使う順の面の組。組の中は、使う順（最初に読み込めたものを使い、残りは飛ばす）。
    pub(crate) fn groups(&self) -> impl Iterator<Item = &[ID]> + '_ {
        self.head
            .iter()
            .map(Vec::as_slice)
            .chain(self.tail.chunks(1))
    }

    /// どの面も読み込める前提の並び（組の最初の面だけ）。テストで控えと照らすのに使う。
    #[cfg(test)]
    pub(crate) fn to_vec(&self) -> Vec<ID> {
        self.groups()
            .filter_map(|group| group.first().copied())
            .collect()
    }
}

/// 指定に近い順の面の並べ方を、指定ごとに覚える。字体の一覧が変わったら `clear` する。
#[derive(Default)]
pub(crate) struct MatchCache {
    entries: HashMap<String, Matches>,
    /// 面ごとの太さの軸の範囲。
    axes: AxisCache,
    /// 前に引いた指定（同じ指定が続くとき、鍵を組み立て直さない）。
    last: Option<LastRequest>,
    /// 指定の鍵を組み立てる場所（毎回確保しない）。
    key: String,
}

/// 覚える指定の数の上限。これを超えたら、全部捨てて数え直す。
const MATCH_CACHE_LIMIT: usize = 256;

impl MatchCache {
    /// 字体の一覧が変わったとき（面を足した・外した）に呼ぶ。
    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.axes.clear();
        self.last = None;
    }
}

/// 前に引いた指定の控え。`Request` と同じ内容を持ち、確保せずに比べられる。
struct LastRequest {
    os: Os,
    extra_forbidden: Vec<String>,
    family: OwnedFamily,
    weight: Weight,
    stretch: Stretch,
    style: Style,
}

enum OwnedFamily {
    Name(String),
    /// 総称の家族（名前を持たないもの）の種類。
    Generic(u8),
}

/// 総称の家族の種類（名前の家族は `None`）。
fn generic_code(family: Family<'_>) -> Option<u8> {
    match family {
        Family::Name(_) => None,
        Family::Serif => Some(0),
        Family::SansSerif => Some(1),
        Family::Cursive => Some(2),
        Family::Fantasy => Some(3),
        Family::Monospace => Some(4),
    }
}

impl LastRequest {
    fn of(os: Os, extra_forbidden: &[&str], request: &Request<'_>) -> Self {
        Self {
            os,
            extra_forbidden: extra_forbidden.iter().map(|s| (*s).to_string()).collect(),
            family: match (request.family, generic_code(request.family)) {
                (Family::Name(name), _) => OwnedFamily::Name(name.to_string()),
                (_, code) => OwnedFamily::Generic(code.unwrap_or(0)),
            },
            weight: request.weight,
            stretch: request.stretch,
            style: request.style,
        }
    }

    fn is(&self, os: Os, extra_forbidden: &[&str], request: &Request<'_>) -> bool {
        self.os == os
            && self.weight == request.weight
            && self.stretch == request.stretch
            && self.style == request.style
            && self.extra_forbidden.len() == extra_forbidden.len()
            && self
                .extra_forbidden
                .iter()
                .zip(extra_forbidden)
                .all(|(a, b)| a == b)
            && match (&self.family, request.family) {
                (OwnedFamily::Name(a), Family::Name(b)) => a == b,
                (OwnedFamily::Generic(a), other) => generic_code(other) == Some(*a),
                _ => false,
            }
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
/// 覚えない道なので、覚える道（`candidates_cached`）と並びが同じことを、テストで照らすのに使う。
#[cfg(test)]
pub(crate) fn candidates(
    db: &Database,
    os: Os,
    extra_forbidden: &[&str],
    han: HanForm,
    request: &Request<'_>,
    scripts: &[Script],
    word: &str,
) -> Vec<ID> {
    candidates_cached(
        &mut MatchCache::default(),
        db,
        os,
        extra_forbidden,
        han,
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
    han: HanForm,
    request: &Request<'_>,
    scripts: &[Script],
    word: &str,
) -> Order {
    if cache.entries.len() >= MATCH_CACHE_LIMIT {
        cache.entries.clear();
    }
    if !cache
        .last
        .as_ref()
        .is_some_and(|last| last.is(os, extra_forbidden, request))
    {
        request_key(&mut cache.key, os, extra_forbidden, request);
        cache.last = Some(LastRequest::of(os, extra_forbidden, request));
    }
    if !cache.entries.contains_key(cache.key.as_str()) {
        let keys = match_keys(db, &mut cache.axes, request);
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
    let Some(matches) = cache.entries.get_mut(cache.key.as_str()) else {
        // 入れたばかりなので、ここへは来ない。
        return Order {
            head: Arc::new(Vec::new()),
            tail: Arc::from(Vec::new()),
        };
    };
    let is_mono = request.family == Family::Monospace;
    let Matches {
        keys,
        first,
        tail,
        default,
        heads,
    } = matches;
    // 先頭の並びは語によらない。ただし等幅の指定は、語が空のときだけ並びが違う（既定の面だけ）。
    let cacheable = !is_mono || !word.is_empty();
    // 地域に依る組は地域の枠、依らない組は共有の枠（`None`）。
    let slot = depends_on_han(scripts).then_some(han);
    if cacheable {
        if let Some(head) = heads.get(scripts).and_then(|slots| slots.get(slot)) {
            return Order {
                head: Arc::clone(head),
                tail: Arc::clone(tail),
            };
        }
    }
    let default = *default;
    let mut out: Vec<Vec<ID>> = Vec::new();

    // 指定の家族。
    if !is_mono {
        out.extend(default.map(|key| vec![key.id]));
    } else {
        let word_chars = word.chars().count();
        let mut buffer = BTreeSet::new();
        // 字を持つ数は常に 0 とみなす（モジュールの説明を見る）。
        let mut done = false;
        if let Some(key) = default {
            if word_chars == 0 {
                out.push(vec![key.id]);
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
            out.extend(buffer.into_iter().map(|key| vec![key.id]));
        }
    }

    // 文字種ごとの表と、共通の表。家族ごとに、条件に合う面（読み込める最初の 1 つを使う）。
    let mut faces_of = |family: &str| -> Vec<ID> {
        if let Some(found) = first.get(family) {
            return found.clone();
        }
        let found = faces_with_family(db, keys, family);
        first.insert(family.to_string(), found.clone());
        found
    };
    // `AFTER_COMMON` より後ろの文字種は、共通の表の後ろで引く。
    let split = scripts
        .iter()
        .position(|&script| script == AFTER_COMMON)
        .unwrap_or(scripts.len());
    let (early, late) = scripts.split_at(split);
    let late = late.get(1..).unwrap_or(&[]);
    let mut add = |out: &mut Vec<Vec<ID>>, families: &[&str]| {
        for family in families {
            let faces = faces_of(family);
            if !faces.is_empty() {
                out.push(faces);
            }
        }
    };
    for &script in early {
        add(&mut out, os.script(script, han));
    }
    add(&mut out, os.common());
    for &script in late {
        add(&mut out, os.script(script, han));
    }
    let head = Arc::new(out);
    if cacheable {
        // 上限で捨てるのは、新しい組を足すときだけ（覚えてある組に別の地域の枠を足すときは捨てない）。
        if !heads.contains_key(scripts) && heads.len() >= HEADS_LIMIT {
            heads.clear();
        }
        if let Some(slots) = heads.get_mut(scripts) {
            slots.put(slot, Arc::clone(&head));
        } else {
            let mut slots = HeadSlots::default();
            slots.put(slot, Arc::clone(&head));
            heads.insert(scripts.to_vec(), slots);
        }
    }
    Order {
        head,
        tail: Arc::clone(tail),
    }
}

/// 家族の面のうち、条件（太さが同じか、可変の軸が含む）に合うもの全部（一覧の順）。
fn faces_with_family(db: &Database, keys: &[MatchKey], family: &str) -> Vec<ID> {
    keys.iter()
        .filter(|key| key.matches_weight(false))
        .filter(|key| face_has_family(db, key.id, family))
        .map(|key| key.id)
        .collect()
}

#[cfg(test)]
mod tests;
