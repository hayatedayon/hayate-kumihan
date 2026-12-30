//! 字を組む字体の候補の順。
//!
//! 指定の家族で組めない字は、次の順で字体を探す。この順は、以前使っていた cosmic-text の字体の探し方に合わせて作り、
//! 控えの値（`tests.rs`）と合うことを確かめている。違うのは漢字の表の引き方で、漢字の字体の地域を、
//! 言語の主な部分で決め（決まらなければ日本）、香港の並びには、近い繁体字の台湾の家族を続けた。
//!
//! 1. 指定の家族（太さが同じ面、または太さの軸がその太さを含む可変の面。等幅は別の道）
//! 2. 字の文字種ごとの表（OS と、漢字の字体の地域（`HanForm`）で決まる）
//! 3. 共通の表（OS で決まる）。欧文の字を含む語の全角の約物のように、地域の表を共通の表の後ろで引く語
//!    （`AFTER_COMMON`）では、共通の表のうち漢字まで持つ家族（macOS の `Arial Unicode MS`）を、地域の表の
//!    後ろに回す
//! 4. 残りの全部の面（禁じる家族を持つ面を除く）
//!
//! 太字（600 以上）を求めたときだけ、面の太さが 600 の線の同じ側か違う側かで扱いを分ける。600 未満を求めたときは、
//! どの太さの面も同じ側として扱い、太字の面しか持たない家族でも、その面を使う（消える強調が無いため）。
//! 2 と 3 は、それぞれの段の中で、求めた太さと同じ側の面を持つ家族を表の順にたどり、600 未満を求めたときに
//! 太字の面しか無い家族は、その段の最後に置く。家族ごとに足すのは、太さちょうどの面（可変の軸が含む面を含む）が
//! あればそれ、無ければ同じ側の近い面（`css_weight_rank`。幅 → 斜体 → 太さの順）。先の家族の近い太さは、
//! 後ろの家族のちょうどの太さより先になる（CSS と同じく、家族を先に決めて、その中で太さを選ぶ）。
//! 指定の家族の近い面は、同じ側のものだけを先頭に置き、違う側（太字を求めて細い面しか無い）は、表の家族に任せる。
//! 表の違う側の面は、全部の段のあと（総当たりの前。指定の家族の違う側の面が先）に回す。
//! 合成の太字は無い（合成があるのは斜体だけ）ので、太字がどこにも無い機械では細い面になる。
//! 4 の総当たりは、地域を見ずに太さの近い順に並べる。表の家族がどれも入っていない機械では、地域の違う漢字になる
//! ことがあり、これは残る制限である。
//!
//! 面の並べ方（`MatchKey`）は、絵文字でない面、太さの差、幅の差、傾きの差、太さ、幅、番号の順。
//! 結論は同じ順の `Vec<ID>` で、読み込めない面を飛ばすのは呼ぶ側に任せる。
//!
//! 等幅の総称（`monospace`）の道は、家族の名前でなく `Request::monospace` の旗で決める。指定の家族（解いた
//! 総称の家族）の太さちょうどの面か、同じ側の近い面を先頭に置くのは、ほかの指定と同じである。違うのは、
//! 指定の家族でない等幅の面も候補にすることで、置く場所は語で分かれる。
//!
//! - 欧文の語（文字種の無い語）: 指定の家族 → ほかの等幅の面 → 表。
//! - 文字種を持つ語（漢字・かな・ハングルなど）: 指定の家族 → 表 → ほかの等幅の面。地域の等幅の家族の表は
//!   持たないので、漢字は、本の言語のゴシックになる。全角の約物を持つ欧文の語（`AFTER_COMMON` で地域の表を
//!   引く語）も同じ順にして、約物を地域の字体にする。
//!
//! 指定の家族の面が 1 つも入っていない機械では、ほかの等幅の面の先頭を、指定の家族の代わりに置く。
//!
//! どの等幅の家族にも太字が無いときは、欧文の語は細い等幅になり、文字種を持つ語は表の家族の太字になる。
//! 欧文の語では等幅の幅を保つことを、文字種を持つ語では強調を保つことを、先にする。

use std::collections::HashMap;
use std::sync::Arc;

use fontdb::{Database, FaceInfo, Family, Query, Stretch, Style, Weight, ID};
use unicode_script::Script;

mod language;
mod tables;

pub(crate) use language::HanForm;
pub(crate) use tables::mincho;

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

    /// 共通の表のうち、漢字や約物まで持ち、地域の字形を持たない家族。`AFTER_COMMON` の後ろに文字種が
    /// ある語では、その文字種の表より後ろで引く。
    fn catch_all(self) -> &'static [&'static str] {
        match self {
            Os::Macos => &["Arial Unicode MS"],
            Os::Unix | Os::Windows => &[],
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
    /// 等幅の道を通る（`family` は、解いた総称の家族の名前）。
    pub(crate) monospace: bool,
    /// 指定の家族のあと、文字種の表の前に、漢字・かな・ハングルを地域の明朝で引く。
    pub(crate) mincho: bool,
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
    /// 面が持つ太さの範囲（軸の無い面は、面の太さだけ）。
    range: (u16, u16),
}

impl MatchKey {
    fn new(request: &Request<'_>, face: &FaceInfo, db: &Database, axes: &mut AxisCache) -> Self {
        // 後でほどく本の面は、データベースの太さが宣言の値で、求める太さは字体の値から決める。
        // 内部の名前の面は 1 つなので、太さで外さない。傾きと `weight`・`range` は宣言の値のままで、
        // 面が 1 つなので結果に効かない。
        let weight_diff = if crate::fonts::is_read_late(face) {
            0
        } else {
            request.weight.0.abs_diff(face.weight.0)
        };
        let style_diff = match (request.style, face.style) {
            (Style::Normal, Style::Normal)
            | (Style::Italic, Style::Italic)
            | (Style::Oblique, Style::Oblique) => 0,
            (Style::Italic, Style::Oblique) | (Style::Oblique, Style::Italic) => 1,
            _ => 2,
        };
        let variable_weight_match =
            weight_diff != 0 && weight_axis_includes(db, axes, face.id, request.weight.0);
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
            variable_weight_match,
            range: face_weight_range(axes, face),
        }
    }

    /// 太さがちょうどの面か（可変の軸が含む面も含む）の否定。近い面を探す道が対象にする面。
    fn is_near(&self) -> bool {
        !self.matches_weight(false)
    }

    /// この面を、求めた太さの近い面として先に使ってよいか。600 未満を求めたときは、どの面もよい。
    /// 太字を求めたときは、面の太さ（範囲に求めた太さを収めた値）が 600 以上のものだけ。
    fn same_side(&self, desired: u16) -> bool {
        let (lo, hi) = self.range;
        desired < BOLD_LINE || desired.clamp(lo.min(hi), lo.max(hi)) >= BOLD_LINE
    }

    /// 家族名で指すとき、この面が候補になるか。
    fn matches_weight(&self, any_weight: bool) -> bool {
        any_weight || self.weight_diff == 0 || self.variable_weight_match
    }
}

/// 面ごとの太さの軸の範囲（字体のファイルを開いて読むので、1 度だけ調べて覚える）。
type AxisCache = HashMap<ID, Option<(f32, f32)>>;

/// 太字とみなす太さの下限（CSS の 600 以上）。太字を求めたときに、細い面を太字の代わりに使ってよいかを
/// 決める。
const BOLD_LINE: u16 = 600;

/// 面の太さの軸の範囲（字体のファイルを 1 度だけ読んで覚える）。
fn weight_axis(db: &Database, axes: &mut AxisCache, id: ID) -> Option<(f32, f32)> {
    use skrifa::MetadataProvider;
    *axes.entry(id).or_insert_with(|| {
        db.with_face_data(id, |data, index| {
            let font = skrifa::FontRef::from_index(data, index).ok()?;
            let axis = font.axes().get_by_tag(skrifa::Tag::new(b"wght"))?;
            Some((axis.min_value(), axis.max_value()))
        })
        .flatten()
    })
}

/// 面に太さの軸があり、その範囲が `weight` を含むか。
fn weight_axis_includes(db: &Database, axes: &mut AxisCache, id: ID, weight: u16) -> bool {
    let w = f32::from(weight);
    weight_axis(db, axes, id).is_some_and(|(low, high)| w >= low && w <= high)
}

/// 面が持つ太さの範囲。軸があれば軸の範囲（整数に収める）、無ければ面の太さだけ。
/// 軸は、`MatchKey::new` が先に調べて覚えているので、ここでは覚えた分だけを見る。
fn face_weight_range(axes: &AxisCache, face: &FaceInfo) -> (u16, u16) {
    let weight = face.weight.0;
    match axes.get(&face.id).copied().flatten() {
        Some((low, high)) => {
            let (low, high) = (low.ceil() as u16, high.floor() as u16);
            if low <= high {
                (low, high)
            } else {
                (weight, weight)
            }
        }
        None => (weight, weight),
    }
}

/// CSS の font-weight の照合で、面（太さの範囲が `lo..=hi`）が要求の太さ `desired` にどれだけ遠いか。
/// 小さいほど先に選ばれる。要求が範囲に入る面がいちばん近く、そのあとは、要求が 400 未満なら軽い方（近い順）→
/// 重い方、500 より大きければ重い方→軽い方、400〜500 なら 500 までの重い方→軽い方→500 より重い方の順。
/// 本の字体の `@font-face` の面の選び方（`layout.rs`）と、代わりの字体の探し方（この中）が共有する。
pub(crate) fn css_weight_rank(desired: u16, lo: u16, hi: u16) -> u32 {
    let (lo, hi) = (lo.min(hi), lo.max(hi));
    if (lo..=hi).contains(&desired) {
        return 0;
    }
    let below = hi < desired;
    let distance = u32::from(if below { desired - hi } else { lo - desired });
    let tier: u32 = if desired < 400 {
        if below {
            1
        } else {
            2
        }
    } else if desired > 500 {
        if below {
            2
        } else {
            1
        }
    } else if !below && lo <= 500 {
        1
    } else if below {
        2
    } else {
        3
    };
    tier * 100_000 + distance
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
    /// 指定の家族に太さちょうどの面が無いとき、同じ側（`MatchKey::same_side`）で、いちばん近い面。
    /// 等幅でない指定の先頭に、`default` の代わりに置く。違う側の面は使わず、表の家族に任せる。
    default_near: Option<ID>,
    /// 指定の家族に、ちょうどの面も同じ側の面も無いとき、いちばん近い違う側の面。最後の手段で、
    /// 表の家族の違う側の面より先に使う（太字がどこにも無い機械で、指定の家族の字体を保つため）。
    default_other: Option<ID>,
    /// 家族ごとの、太さがちょうどでない面（近い順）。同じ側と違う側に分ける。
    near: HashMap<String, Near>,
    /// 文字種の組ごとの、先頭の並び（語によらない。等幅の指定は、語が空でないときだけ）。覚える数に
    /// 上限がある。漢字・注音を含む組は、漢字の字体の地域ごとに別の並びを持つ（`HeadSlots`）。
    /// 語ごとに引くので、速いハッシュにする。鍵は本の字の文字種の並びなので、種を持つ。
    heads: HashMap<Vec<Script>, HeadSlots, foldhash::fast::RandomState>,
    /// `heads` に足した組の数。上限に達したら、足した番号がいちばん小さい組を捨てる。
    heads_added: u64,
}

/// 家族の、太さがちょうどでない面。同じ側（`MatchKey::same_side`）のものと、違う側のもの（どちらも近い順）。
#[derive(Clone, Default)]
struct Near {
    same: Vec<ID>,
    other: Vec<ID>,
    /// 600 未満を求めたのに、`same` が太字の面だけ（軽い面を持たない家族）。
    bold_only: bool,
}

/// 先頭の並びの覚え。漢字の字体の地域に依る組は地域ごとに 1 つ（`by_form`、添字は `HanForm::index`）、
/// 依らない組（かなやハングルだけなど）は `shared` の 1 つを共有する。枠を分けてあるので、地域を足しても、
/// 地域の枠が共有の枠と重ならない。
#[derive(Default)]
struct HeadSlots {
    added: u64,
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
pub(crate) fn is_shared_punctuation(c: char) -> bool {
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
    /// 指定の鍵から、`matches` の番号。
    entries: HashMap<String, usize>,
    matches: Vec<Matches>,
    /// `last` の指定の番号。同じ指定が続く間は、鍵を引き直さない。
    current: Option<usize>,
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
        self.forget_matches();
        self.axes.clear();
        self.last = None;
    }

    fn forget_matches(&mut self) {
        self.entries.clear();
        self.matches.clear();
        self.current = None;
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
    monospace: bool,
    mincho: bool,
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
            monospace: request.monospace,
            mincho: request.mincho,
        }
    }

    /// 控えを入れ替える。前の控えの確保を使い回す。
    fn set(&mut self, os: Os, extra_forbidden: &[&str], request: &Request<'_>) {
        self.os = os;
        self.extra_forbidden.truncate(extra_forbidden.len());
        for (i, family) in extra_forbidden.iter().enumerate() {
            match self.extra_forbidden.get_mut(i) {
                Some(slot) => {
                    slot.clear();
                    slot.push_str(family);
                }
                None => self.extra_forbidden.push((*family).to_string()),
            }
        }
        match (&mut self.family, request.family) {
            (OwnedFamily::Name(slot), Family::Name(name)) => {
                slot.clear();
                slot.push_str(name);
            }
            (slot, family) => {
                *slot = match (family, generic_code(family)) {
                    (Family::Name(name), _) => OwnedFamily::Name(name.to_string()),
                    (_, code) => OwnedFamily::Generic(code.unwrap_or(0)),
                };
            }
        }
        self.weight = request.weight;
        self.stretch = request.stretch;
        self.style = request.style;
        self.monospace = request.monospace;
        self.mincho = request.mincho;
    }

    fn is(&self, os: Os, extra_forbidden: &[&str], request: &Request<'_>) -> bool {
        self.os == os
            && self.weight == request.weight
            && self.stretch == request.stretch
            && self.style == request.style
            && self.monospace == request.monospace
            && self.mincho == request.mincho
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
        "\u{0}{:?}\u{0}{}\u{0}{:?}\u{0}{:?}\u{0}{}\u{0}{}",
        request.family,
        request.weight.0,
        request.stretch,
        request.style,
        request.monospace,
        request.mincho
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
    if cache.matches.len() >= MATCH_CACHE_LIMIT {
        cache.forget_matches();
    }
    if !cache
        .last
        .as_ref()
        .is_some_and(|last| last.is(os, extra_forbidden, request))
    {
        cache.current = None;
        request_key(&mut cache.key, os, extra_forbidden, request);
        match cache.last.as_mut() {
            Some(last) => last.set(os, extra_forbidden, request),
            None => cache.last = Some(LastRequest::of(os, extra_forbidden, request)),
        }
    }
    if cache.current.is_none() {
        cache.current = cache.entries.get(cache.key.as_str()).copied();
    }
    if cache.current.is_none() {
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
        let (default_near, default_other) = if default.is_none() {
            let near = near_faces(db, &keys, request, family_name);
            let other = near.same.is_empty().then(|| near.other.first().copied());
            (near.same.first().copied(), other.flatten())
        } else {
            (None, None)
        };
        cache.current = Some(cache.matches.len());
        cache.entries.insert(cache.key.clone(), cache.matches.len());
        cache.matches.push(Matches {
            keys,
            first: HashMap::new(),
            tail,
            default,
            default_near,
            default_other,
            near: HashMap::new(),
            heads: HashMap::default(),
            heads_added: 0,
        });
    }
    let Some(matches) = cache.current.and_then(|i| cache.matches.get_mut(i)) else {
        // 入れたばかりなので、ここへは来ない。
        return Order {
            head: Arc::new(Vec::new()),
            tail: Arc::from(Vec::new()),
        };
    };
    let is_mono = request.monospace;
    let Matches {
        keys,
        first,
        tail,
        default,
        default_near,
        default_other,
        near,
        heads,
        heads_added,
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

    // `AFTER_COMMON` の前の文字種（語が持つ漢字・かななど）と、後ろの文字種（欧文の語の全角の約物で足す
    // 地域の表）。
    let split = scripts
        .iter()
        .position(|&script| script == AFTER_COMMON)
        .unwrap_or(scripts.len());
    let (early, late) = scripts.split_at(split);
    let late = late.get(1..).unwrap_or(&[]);

    // ほかの等幅の面。空の語は、指定の家族にちょうどの面があれば、足さない。
    let (mut mono_same, mut mono_other) = if is_mono && !(word.is_empty() && default.is_some()) {
        let chosen = default.map(|key| key.id).or(*default_near);
        other_monospace_faces(db, keys, request, chosen)
    } else {
        (Vec::new(), Vec::new())
    };
    // 欧文の語は、ほかの等幅の面を表の前に置く。文字種を持つ語と、全角の約物で地域の表を引く欧文の語は、
    // 表の後ろに置く。
    let mono_first = early.is_empty() && late.is_empty();

    // 文字種ごとの表と、共通の表。段ごとに、求めた太さと同じ側の面を持つ家族を表の順にたどる。600 未満を
    // 求めたときに太字の面しか無い家族は、その段の最後に置く。
    // `AFTER_COMMON` より後ろの文字種は、共通の表の後ろで引く（それも 1 つの段）。後ろの文字種があるときは、
    // 共通の表のうち何でも持つ家族（`Os::catch_all`）を、さらにその段の後ろで引く（約物の字形を、本文と
    // 太字で同じ地域の家族にそろえる）。
    // 家族ごとに、ちょうどの面があればそれを（同じ家族の別の太さは足さない）、無ければ同じ側の近い面を足す。
    // 違う側の面（太字を求めたときの細い面）は、全部の段のあと（総当たりの前）に回す。段の中に置くと、
    // 太字を求めたのに、その段の細い面があとの段の太字の面（括弧など、2 つの段が共に持つ字）より先に選ばれ、
    // 強調が消えるため。段に太字の面があっても落とさない（太字の家族が持たない字は、総当たりより先に、
    // 表の家族の細い面で出す）。
    let mut stage = |out: &mut Vec<Vec<ID>>, deferred: &mut Vec<Vec<ID>>, families: &[&str]| {
        let mut bold_only: Vec<Vec<ID>> = Vec::new();
        for family in families {
            let exact = first
                .entry((*family).to_string())
                .or_insert_with(|| faces_with_family(db, keys, family));
            if !exact.is_empty() {
                out.push(exact.clone());
                continue;
            }
            let found = near
                .entry((*family).to_string())
                .or_insert_with(|| near_faces(db, keys, request, family));
            if found.bold_only {
                bold_only.push(found.same.clone());
            } else if !found.same.is_empty() {
                out.push(found.same.clone());
            } else if !found.other.is_empty() {
                deferred.push(found.other.clone());
            }
        }
        out.append(&mut bold_only);
    };
    let mut deferred: Vec<Vec<ID>> = Vec::new();
    // 指定の家族（等幅の道では、解いた総称の家族）。太さちょうどの面か、同じ側の近い面。
    let mut head_face = default.map(|key| key.id).or(*default_near);
    if is_mono && head_face.is_none() {
        // 総称の家族が入っていなければ、ほかの等幅の面の先頭を代わりにする。全角の約物を持つ欧文の語は、
        // 家族があって太字が無いときも、表より先にほかの等幅の面の先頭を置く（欧文の字を等幅で出す）。
        if default_other.is_none() && !mono_same.is_empty() {
            head_face = Some(mono_same.remove(0));
        } else if early.is_empty() && !late.is_empty() {
            if !mono_same.is_empty() {
                head_face = Some(mono_same.remove(0));
            } else if !mono_other.is_empty() {
                head_face = Some(mono_other.remove(0));
            }
        }
    }
    out.extend(head_face.map(|id| vec![id]));
    // 本文が明朝のときは、指定の家族に無い漢字・かな・ハングルを、表のゴシックより先に明朝で引く。
    // 地域は表と同じで、かなは日本、ハングルは韓国、漢字と注音は `han`。全角の約物で後ろに足す表の分も
    // ここに入れて、同じ語の漢字と約物の調子をそろえる（頭の家族に無い欧文の記号は、共通の表の家族
    // より先に明朝の欧文になる。欧文の語でほかの等幅の面を表より先に置く等幅の道とは、順が逆）。
    // ただし頭の面が無いときは、後ろの表の分の明朝を共通の表の後ろに置く。先に置くと、「abc。」の欧文だけが
    // 明朝になり、「ABC」の欧文（共通の表の家族）と違う面になるため。
    let mincho_of = |part: &[Script]| -> Vec<&'static str> {
        if !request.mincho || is_mono {
            return Vec::new();
        }
        part.iter()
            .filter_map(|&script| match script {
                Script::Han | Script::Bopomofo => Some(han),
                Script::Hiragana | Script::Katakana => Some(HanForm::Ja),
                Script::Hangul => Some(HanForm::Ko),
                _ => None,
            })
            .flat_map(|region| mincho(os, region))
            .collect()
    };
    let mut head_mincho = mincho_of(early);
    let mut after_common_mincho = mincho_of(late);
    if head_face.is_some() {
        head_mincho.append(&mut after_common_mincho);
    }
    stage(&mut out, &mut deferred, &head_mincho);
    if mono_first {
        out.extend(mono_same.iter().map(|&id| vec![id]));
        // 太字を求めて、どの等幅の家族にも太字が無ければ、表の太字より先に、細い等幅で出す。
        out.extend(mono_other.iter().map(|&id| vec![id]));
    }

    let early_families: Vec<&str> = early
        .iter()
        .flat_map(|&script| os.script(script, han).iter().copied())
        .collect();
    stage(&mut out, &mut deferred, &early_families);
    let late_families: Vec<&str> = late
        .iter()
        .flat_map(|&script| os.script(script, han).iter().copied())
        .collect();
    let catch_all = if late_families.is_empty() {
        &[]
    } else {
        os.catch_all()
    };
    let common: Vec<&str> = os
        .common()
        .iter()
        .copied()
        .filter(|family| !catch_all.contains(family))
        .collect();
    stage(&mut out, &mut deferred, &common);
    stage(&mut out, &mut deferred, &after_common_mincho);
    stage(&mut out, &mut deferred, &late_families);
    stage(&mut out, &mut deferred, catch_all);
    if !mono_first {
        out.extend(mono_same.iter().map(|&id| vec![id]));
    }
    // 指定の家族の違う側の面（あれば）を先に、そのあとに表の違う側の面。等幅の道でも同じにする。
    out.extend(default_other.map(|id| vec![id]));
    out.extend(deferred);
    if !mono_first {
        out.extend(mono_other.iter().map(|&id| vec![id]));
    }
    let head = Arc::new(out);
    if cacheable {
        // 上限で捨てるのは、新しい組を足すときだけ（覚えてある組に別の地域の枠を足すときは捨てない）。
        if let Some(slots) = heads.get_mut(scripts) {
            slots.put(slot, Arc::clone(&head));
        } else {
            if heads.len() >= HEADS_LIMIT {
                // 全部を捨てると、上限より多い組が交互に出る章で、語ごとに作り直す。
                let oldest = heads
                    .iter()
                    .min_by_key(|(_, slots)| slots.added)
                    .map(|(scripts, _)| scripts.clone());
                if let Some(oldest) = oldest {
                    heads.remove(&oldest);
                }
            }
            *heads_added += 1;
            let mut slots = HeadSlots {
                added: *heads_added,
                ..HeadSlots::default()
            };
            slots.put(slot, Arc::clone(&head));
            heads.insert(scripts.to_vec(), slots);
        }
    }
    Order {
        head,
        tail: Arc::clone(tail),
    }
}

/// 家族の、太さがちょうどでない面を、近い順に並べて、同じ側（`MatchKey::same_side`）と違う側に分ける。
/// 近さは、幅 → 斜体 → 太さ（CSS の照合と同じ。`css_weight_rank`）の順。
fn near_faces(db: &Database, keys: &[MatchKey], request: &Request<'_>, family: &str) -> Near {
    let desired = request.weight.0;
    let mut near: Vec<&MatchKey> = keys
        .iter()
        .filter(|key| key.is_near() && face_has_family(db, key.id, family))
        .collect();
    near.sort_by_key(|key| {
        (
            key.stretch_diff,
            key.style_diff,
            css_weight_rank(desired, key.range.0, key.range.1),
            key.weight,
            key.id,
        )
    });
    let (same, other): (Vec<&MatchKey>, Vec<&MatchKey>) =
        near.into_iter().partition(|key| key.same_side(desired));
    let bold_only =
        desired < BOLD_LINE && !same.is_empty() && same.iter().all(|key| key.range.0 >= BOLD_LINE);
    Near {
        bold_only,
        same: same.into_iter().map(|key| key.id).collect(),
        other: other.into_iter().map(|key| key.id).collect(),
    }
}

/// `chosen` を除く等幅の面を、求めた太さと同じ側（`MatchKey::same_side`）と違う側に分ける。どちらも
/// `css_weight_rank` の順。同じ順位の中では指定の家族を先にし、違う側では、指定の家族の面を太さより
/// 先に置く。
fn other_monospace_faces(
    db: &Database,
    keys: &[MatchKey],
    request: &Request<'_>,
    chosen: Option<ID>,
) -> (Vec<ID>, Vec<ID>) {
    let desired = request.weight.0;
    let family_name = db.family_name(&request.family);
    let mut faces: Vec<(bool, bool, u32, bool, u16, ID)> = keys
        .iter()
        .filter(|key| Some(key.id) != chosen && is_monospace(db, key.id))
        .map(|key| {
            let thin = !key.same_side(desired);
            let other_family = !face_has_family(db, key.id, family_name);
            (
                thin,
                thin && other_family,
                css_weight_rank(desired, key.range.0, key.range.1),
                other_family,
                key.weight,
                key.id,
            )
        })
        .collect();
    faces.sort_unstable();
    let (same, other): (Vec<_>, Vec<_>) = faces.into_iter().partition(|face| !face.0);
    (
        same.into_iter().map(|face| face.5).collect(),
        other.into_iter().map(|face| face.5).collect(),
    )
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
mod mono_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod weight_tests;
