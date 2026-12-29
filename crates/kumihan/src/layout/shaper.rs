//! 文字列を整形して、字形（`Glyph`）の列にする `Shaper`。

use super::hyphenate::{Dictionaries, WordLang};
use super::native_shaper::{GroupFaces, RawGlyph, ShapeLevels};
use super::{
    east_asian_width, narrowed_pair, resolve_font_alias_entry, resolve_transform,
    rotate_in_vertical, setting_families, tighten_yakumono, yakumono_pair, FamilyChoice, Glyph,
    GlyphDeco, GlyphMarks, Item, PaintStyle, RunStyle, SettingFamily, ShapeStyle,
};
use crate::chapter_fonts::{FaceGroup, FontTable, GroupFace};
use crate::css::{AdjustMetric, SizeAdjust, TextOrientation};
use crate::display::{DisplayEffects, PaintMarks};
use crate::fonts::cff_bound::CffMeter;
use crate::fonts::{FontSystem, VerticalForms};
use crate::GenericFamily;
use fontdb::{Family, Stretch, Style, Weight};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

/// 式の字体を引いた家族の名前を覚える数の上限。
const MAX_MATH_NAMES: usize = 256;

/// アプリが選んで入っていた総称の家族の名前（`GenericFamily` の順）。選んでいなければ `None`。
pub(super) type ChosenGenerics = [Option<String>; GenericFamily::ALL.len()];

/// 字体が持つ太さと、可変の字体の `wght` 軸の範囲。
type BookWeight = (u16, Option<(u16, u16)>);

/// 1 章の数式が、斜めの線と円に使う点の数の上限。
pub(super) const MAX_CHAPTER_DOTS: usize = 200_000;

/// 章の式の、伸ばす演算子の部品に使える字形の数の上限。
pub(super) const MAX_CHAPTER_PIECES: usize = 200_000;

/// 整形で見た、何文字かを受け持つ字形。
struct SeenLigature {
    /// 最初に見た字の並び。同じ並びなら分け方を作り直さない。
    text: Box<str>,
    /// 部分ごとの字数。分けられなければ `None`。
    chars: Option<Box<[u16]>>,
    /// 字間を足す前の前進幅（em）。
    advance: f32,
    /// 同じ鍵で、分け方の違う字の並びもあった。
    mixed: bool,
}

/// 1 回の組版で控える、字形の無い字の種類の上限。
const MAX_MISSING_CHARS: usize = 4096;

/// `font-size-adjust` で量る量の、字の大きさに対する比の下限。
const MIN_ASPECT: f32 = 0.05;

/// `svg_script_family` の答えを覚える数の上限。超えた問いは解かずに `None` にする。書記体系は
/// [`SVG_SCRIPT_PROBES`](super::SVG_SCRIPT_PROBES) の数までなので、超えるのは字の指定が何百通りもある本。
/// 超えた後の絵は、面の代わりを探す並びだけで描く。
const MAX_SVG_FAMILIES: usize = 1_024;

/// `svg_script_family` の問い。
type SvgAsked = (
    String,
    u16,
    bool,
    bool,
    bool,
    crate::font_order::HanForm,
    char,
);

pub(super) struct Shaper<'a> {
    pub(super) fs: &'a mut FontSystem,
    /// 組んでいる段落の本文の字（位置の順）。縦組みで欧文の中の省略記号とダッシュを見分けるのに
    /// 使い、ほかのときは空。
    pub(super) block_chars: Vec<(u32, char)>,
    /// 整形する文字列の字の番号から本文の位置への直し方。番号が本文の位置と同じときは `None`。
    pub(super) plain: Option<super::PlainPositions>,
    /// 縦組みで半角と全角の空白を字形のまま出す（`pre` の空白は行の頭でも描き、タブは
    /// タブ位置まで送るので）。ほかは幅だけの項目にする。
    pub(super) keep_blanks: bool,
    /// 面ごとの `vert` の置き換えの覚え。
    vertical_forms: HashMap<fontdb::ID, Arc<VerticalForms>>,
    /// 字の引き直しで、区間の中の 1 まとまりを整形している間は真。
    nested: bool,
    /// 引き直しの中の整形が取った、立てる字の差。外側の区間が引き直した字形に移して使う。
    nested_shifts: HashMap<(u32, fontdb::ID, u16), UprightDelta>,
    /// 何文字かを受け持つ字形の分け方。分けられない字形も `None` で覚えて、字体を読み直さない。
    ligatures: HashMap<crate::ligature::Key, SeenLigature>,
    /// [`Shaper::note_ligatures`] が使い回す、区間の字の頭のバイトの位置。
    starts: Vec<usize>,
    /// 字体の合字内キャレットの覚え（鍵と部分の数ごと）。
    carets: HashMap<(crate::ligature::Key, usize), Option<Box<[f32]>>>,
    /// 数式の字体を家族の名前ごとに調べた結果。MATH 表が無ければ `None`。
    math_fonts: HashMap<std::sync::Arc<str>, Option<super::math_table::MathMetrics>>,
    /// アプリが `math` に並べた家族のうち、入っている物。式のある章でだけ表の有無を見る。
    math_chosen: Vec<Arc<str>>,
    math_inks: HashMap<(fontdb::ID, u16), Option<(f32, f32)>>,
    /// `font-size-adjust` で掛け直した字の大きさの上限（`font-size` の上限と同じ）。
    size_cap: f32,
    /// `font-size-adjust` で量った、面ごとの量と字の大きさの比。
    aspects: HashMap<(fontdb::ID, AdjustMetric), Option<f32>>,
    math_glyphs: HashMap<(fontdb::ID, u16), Option<std::sync::Arc<super::math_table::GlyphMath>>>,
    math_constructions:
        HashMap<(fontdb::ID, u16, bool), Option<std::sync::Arc<super::math_table::Construction>>>,
    /// この章の数式が、斜めの線と円にまだ使える点の数。
    pub(super) math_dots: usize,
    /// 部品か点の残りが足りなかった式がある。
    pub(super) shape_spent: bool,
    /// 字形を量る手間の上限で、量れない字形があった。
    pub(super) bounds_spent: bool,
    /// 章の残りの部品の字形の数。[`MAX_CHAPTER_PIECES`] から減る。
    pub(super) math_pieces: usize,
    /// 行内の要素の `line-height` を持つ字を作った。区間を作る所で読んで戻す。
    pub(super) line_heights_seen: bool,
    /// 今の区間に、組ごとに置いたルビがある。
    pub(super) pairs_seen: bool,
    /// 数式を分ける所を探すのに使い回す入れ物。
    pub(super) break_scratch: super::math::BreakScratch,
    /// 字体の名前（小文字）に当たる、字体の一覧の家族名。無ければ `None`。
    installed: HashMap<String, Option<Arc<str>>, foldhash::fast::RandomState>,
    /// `svg_script_family` の答え（家族、太さ、斜体、明朝、等幅、地域、代表の字ごと）。
    svg_families: HashMap<SvgAsked, Option<(fontdb::ID, String)>>,
    /// `installed` を引く小文字の名前を作るのに使い回す入れ物。
    lowercase: String,
    /// 設定の `font_family`。
    body_setting: String,
    /// アプリが選んだ総称の家族（`GenericFamily` の順）。入っている名前だけを持つ。
    generics: ChosenGenerics,
    /// `body_setting` と地域から決めた本文の家族。最初に使うときに決める。
    body: Option<FamilyChoice>,
    /// 欧文の本か（`latin_book`）。
    latin: bool,
    word_lang: Option<WordLang>,
    dictionaries: std::sync::Arc<Dictionaries>,
    /// この章で辞書を引いた語の覚え。
    point_cache: std::sync::Arc<super::word_runs::PointCache>,
    /// この章で最近整形したハイフンの字形（書式、字の大きさ、横倒しか）。並びごとに整形し直さない。
    hyphen_glyphs: Vec<(super::RunStyle, u32, bool, std::sync::Arc<Glyph>)>,
    /// 総称を書いていない字で、明朝の段を使うか（`setting_wants_mincho`）。最初に使うときに決める。
    setting_mincho: Option<bool>,
    /// システムや利用者の字体の面があるか。無いと、代わりの字体を探しても何も見つからない（本の字体は
    /// その本が名指ししたときしか使わない）ので、字体を決められない字は `own` で組む。
    has_other_fonts: bool,
    /// 組む本の `@font-face` の面（`has_other_fonts` が偽のときの、最後の頼み）。名指しの無い字は、
    /// 最初の面の家族の面から、要求の太さにいちばん近いものを選ぶ。
    own: FontTable,
    /// 引いた、初めて読むときにほどく面と、ほどけなかったか。
    lazy_faces: HashMap<Arc<str>, bool>,
    /// 本の面の、内部の家族名から番号を引く表。初めて要るときに 1 度だけ作る。
    book_ids: Option<HashMap<String, fontdb::ID>>,
    /// この組版で引いた組。
    groups: Vec<Arc<GroupFaces>>,
    /// 本の字体の内部の家族名ごとの、字体が持つ太さと、可変の字体の `wght` 軸の範囲。
    book_weights: HashMap<String, Option<BookWeight>>,
    /// 整形の状態。
    native: super::native_shaper::NativeShaper,
    /// 設定の `latin_font_family`。
    latin_setting: Option<String>,
    /// `latin_setting` から決めた欧文の家族。最初に使うときに決める。
    latin_choice: Option<Option<FamilyChoice>>,
    /// 家族の名前・太さ・斜体から引いた面の覚え。
    face_ids: HashMap<(String, u16, bool), Option<fontdb::ID>>,
    /// 面がその字を持つかの覚え。
    coverage: HashMap<(fontdb::ID, char), bool>,
    /// 本か設定が決めた、漢字の代わりの字体を選ぶ地域。`None` なら、OS の言語の地域を使う。
    han: Option<crate::font_order::HanForm>,
    /// 組版の呼び出しの止める印。長い本文の整形は、語の切れ目ごとに確かめて抜ける。
    shared: Option<&'a super::RunShared>,
    /// 約物の字形が字の前半分に収まるか（`ink_in_front_half`）。鍵は (字体, 字形, 縦で立てるか)。
    front_ink: HashMap<(fontdb::ID, u16, bool), Option<bool>>,
    /// CFF の字形を量る手間と、量った結果。章ごと。
    cff_meter: CffMeter,
    /// どの字体にも字形が無かった字（[`LayoutWarningKind::GlyphsMissing`](crate::LayoutWarningKind) にする）。
    missing: std::collections::BTreeSet<char>,
    /// 無い字の代わりに描いた U+FFFD の字形（字体と番号）。
    missing_marks: Vec<(fontdb::ID, u16)>,
}

/// 字形の描く形が、送る向きの前半分に収まるか。横は字の左半分、縦で立てる字は上半分（和文の字体の
/// 字の枠の上端は、基線の 0.88em 上）。外形を読めない字形（ビットマップの字体など）は、収まるとみる。
/// 本に入った CFF・CFF2 の字体の字形で、量れない物は分からず、`None`。
/// 描画の基線の位置（枠の上端から 0.88em）を変えるときは、この判定も一緒に変える。
fn ink_in_front_half(
    fs: &FontSystem,
    font: fontdb::ID,
    glyph: u16,
    upright: bool,
    meter: &mut CffMeter,
    stopped: &dyn Fn() -> bool,
) -> Option<bool> {
    let book = fs.db().face(font).is_some_and(crate::fonts::is_book_face);
    fs.db()
        .with_face_data(font, |data, index| {
            let mut walk = |units| meter.right_bottom_top(font, data, index, units, glyph, stopped);
            let Some(b) = super::math_table::glyph_box(data, index, glyph, &mut walk) else {
                return (!book || !super::math_table::needs_outline_for_box(data, index))
                    .then_some(true);
            };
            // 曲線の制御点まで含むので、少しの余りを持たせる。
            Some(if upright {
                b.y_min >= 0.36 * b.units
            } else {
                b.x_max <= 0.52 * b.units
            })
        })
        .unwrap_or(Some(true))
}

impl<'a> Shaper<'a> {
    pub(super) fn new(fs: &'a mut FontSystem) -> Self {
        let has_other_fonts = fs
            .db()
            .faces()
            .any(|face| !crate::fonts::is_book_face(face));
        Self {
            fs,
            block_chars: Vec::new(),
            plain: None,
            keep_blanks: false,
            vertical_forms: HashMap::new(),
            nested: false,
            nested_shifts: HashMap::new(),
            ligatures: HashMap::new(),
            starts: Vec::new(),
            carets: HashMap::new(),
            math_dots: MAX_CHAPTER_DOTS,
            shape_spent: false,
            bounds_spent: false,
            math_pieces: MAX_CHAPTER_PIECES,
            line_heights_seen: false,
            pairs_seen: false,
            break_scratch: Default::default(),
            math_fonts: HashMap::new(),
            math_chosen: Vec::new(),
            math_inks: HashMap::new(),
            aspects: HashMap::new(),
            size_cap: f32::MAX,
            math_glyphs: HashMap::new(),
            math_constructions: HashMap::new(),
            installed: HashMap::default(),
            lowercase: String::new(),
            svg_families: HashMap::new(),
            body_setting: String::new(),
            generics: ChosenGenerics::default(),
            body: None,
            latin: false,
            front_ink: HashMap::new(),
            cff_meter: CffMeter::default(),
            word_lang: None,
            dictionaries: Default::default(),
            point_cache: Default::default(),
            hyphen_glyphs: Vec::new(),
            setting_mincho: None,
            has_other_fonts,
            own: FontTable::default(),
            lazy_faces: HashMap::new(),
            book_ids: None,
            groups: Vec::new(),
            book_weights: HashMap::new(),
            latin_setting: None,
            latin_choice: None,
            face_ids: HashMap::new(),
            coverage: HashMap::new(),
            native: super::native_shaper::NativeShaper::new(super::MAX_DISPLAY_ITEMS),
            missing: std::collections::BTreeSet::new(),
            missing_marks: Vec::new(),
            han: None,
            shared: None,
        }
    }

    /// `font-size-adjust` で掛け直した字の大きさも、`font-size` と同じ上限で止める。
    pub(super) fn with_size_cap(mut self, cap: f32) -> Self {
        self.size_cap = cap.max(1.0);
        self
    }

    /// これまでに整形して、どの字体にも字形が無かった字を取り出す。
    pub(super) fn take_missing(&mut self) -> std::collections::BTreeSet<char> {
        std::mem::take(&mut self.missing)
    }

    pub(super) fn with_run_shared(mut self, shared: &'a super::RunShared) -> Self {
        self.shared = Some(shared);
        self.dictionaries = std::sync::Arc::clone(&shared.dictionaries);
        self.point_cache = std::sync::Arc::new(super::word_runs::PointCache::new(
            std::sync::Arc::clone(&shared.dictionaries),
        ));
        self
    }

    /// 字形を広げる側も、組版の表示項目の上限で止まるようにする。
    pub(super) fn with_item_limit(mut self, limit: usize) -> Self {
        self.native = super::native_shaper::NativeShaper::new(limit);
        self
    }

    /// 本の字体の面を引く太さ。名指しの面は、要求の太さが面の太さと同じか、可変の字体の軸の
    /// 範囲に入るときしか選ばれないので、面が持つ太さ（可変なら要求を軸の範囲に収めた太さ）で引く。
    /// どの面を使うか（CSS の照合と、太字を任せるか）は、これより前に決めてある。
    fn book_weight(&mut self, name: &str, requested: u16) -> u16 {
        if !self.book_weights.contains_key(name) {
            let found = self
                .fs
                .db()
                .faces()
                .find(|face| {
                    crate::fonts::is_book_face(face)
                        && face.families.first().is_some_and(|(n, _)| n == name)
                })
                .map(|face| face.id);
            let entry = found.and_then(|id| {
                let axis = crate::fonts::weight_axis_of(self.fs, id);
                let range = axis.map(|(lo, hi)| (lo.ceil() as u16, hi.floor() as u16));
                Some((self.fs.traits(id)?.0, range))
            });
            self.book_weights.insert(name.to_string(), entry);
        }
        match self.book_weights[name] {
            Some((_, Some((lo, hi)))) if lo <= hi => requested.clamp(lo, hi),
            Some((face_weight, _)) => face_weight,
            None => requested,
        }
    }

    /// 面が、太字を出せないシステムや利用者の字体か。本の字体と、可変で軸が 700 を含む字体は、
    /// 太字を出せる。それ以外は、字体が持つ太さが 600 未満のとき。
    fn face_is_thin(&mut self, id: fontdb::ID) -> bool {
        let Some(face) = self.fs.db().face(id) else {
            return false;
        };
        if crate::fonts::is_book_face(face) || face.weight.0 >= 600 {
            return false;
        }
        let covers_bold = crate::fonts::weight_axis_of(self.fs, id)
            .is_some_and(|(min, max)| min <= 700.0 && 700.0 <= max);
        !covers_bold
    }

    /// 組む本の字体のうち、最初のものの内部の家族名を渡す。
    /// 字形を増やす余地を、章の字数に比例させる。
    pub(super) fn with_chapter_chars(mut self, chars: usize) -> Self {
        self.native.limit_to_chapter(chars);
        self
    }

    /// 1 回の呼び出しで章をいくつも組むときに、章の頭で呼ぶ。
    pub(super) fn start_chapter(&mut self) {
        self.native.start_chapter();
    }

    /// 本の言語（なければ設定の既定の言語）から決めた地域を渡す。
    pub(super) fn with_han(mut self, han: Option<crate::font_order::HanForm>) -> Self {
        self.han = han;
        self
    }

    /// 設定の `font_family` を渡す。
    pub(super) fn with_body_family(mut self, setting: &str) -> Self {
        self.body_setting = setting.to_string();
        self.body = None;
        self.setting_mincho = None;
        self
    }

    /// 設定の `latin_font_family` を渡す。
    pub(super) fn with_latin_family(mut self, setting: Option<&str>) -> Self {
        self.latin_setting = setting.map(str::to_string);
        self.latin_choice = None;
        self
    }

    /// 設定の `generic_families` を渡す。総称ごとに、並びの入っている最初の家族にする。
    pub(super) fn with_generic_families(
        mut self,
        chosen: &BTreeMap<GenericFamily, Vec<String>>,
    ) -> Self {
        for (slot, generic) in GenericFamily::ALL.into_iter().enumerate() {
            let found = chosen
                .get(&generic)
                .into_iter()
                .flatten()
                .map(|name| name.trim())
                .filter(|name| !name.is_empty())
                .find_map(|name| self.installed_name(name).map(|found| found.to_string()));
            self.generics[slot] = found;
        }
        let math: Vec<_> = chosen
            .get(&GenericFamily::Math)
            .into_iter()
            .flatten()
            .map(|name| name.trim())
            .filter(|name| !name.is_empty())
            .filter_map(|name| self.installed_name(name).cloned())
            .collect();
        self.math_chosen = math;
        self.body = None;
        self.setting_mincho = None;
        self
    }

    /// アプリが `generic` の家族を選び、それが入っているか。
    pub(super) fn chose_generic(&self, generic: GenericFamily) -> bool {
        self.generics[generic as usize].is_some()
    }

    pub(super) fn chosen_generics(&self) -> &ChosenGenerics {
        &self.generics
    }

    /// 総称の行き先の家族の名前。アプリが選んだものか、無ければ字体の一覧の総称の名前。
    fn generic_name(&self, generic: GenericFamily, default: Family<'_>) -> String {
        match &self.generics[generic as usize] {
            Some(name) => name.clone(),
            None => self.fs.db().family_name(&default).to_string(),
        }
    }

    /// 総称の家族を、アプリが選んだ名前にする。選んでいない `cursive` と `fantasy` は総称の serif。
    fn generic_choice(&self, chosen: FamilyChoice) -> FamilyChoice {
        let (generic, default) = match chosen {
            FamilyChoice::Serif => (GenericFamily::Serif, FamilyChoice::Serif),
            FamilyChoice::SansSerif => (GenericFamily::SansSerif, FamilyChoice::SansSerif),
            FamilyChoice::Cursive => (GenericFamily::Cursive, FamilyChoice::Serif),
            FamilyChoice::Fantasy => (GenericFamily::Fantasy, FamilyChoice::Serif),
            other => return other,
        };
        match &self.generics[generic as usize] {
            Some(name) => FamilyChoice::Name(name.as_str().into()),
            None if matches!(generic, GenericFamily::Cursive | GenericFamily::Fantasy) => {
                self.generic_choice(FamilyChoice::Serif)
            }
            None => default,
        }
    }

    /// 欧文の本かを渡す。
    pub(super) fn with_word_lang(mut self, lang: Option<WordLang>) -> Self {
        self.word_lang = lang;
        self
    }

    /// 要素が言語を示さない語の、辞書の選び方（本の言語、設定の既定の順）。
    pub(super) fn word_lang(&self) -> Option<WordLang> {
        self.word_lang
    }

    pub(super) fn dictionaries(&self) -> &std::sync::Arc<Dictionaries> {
        &self.dictionaries
    }

    pub(super) fn point_cache(&self) -> &std::sync::Arc<super::word_runs::PointCache> {
        &self.point_cache
    }

    /// 行末に描くハイフンの字形。`turned` は横倒しの語に付けるもの。
    pub(super) fn hyphen(
        &mut self,
        style: &super::RunStyle,
        size: f32,
        turned: bool,
    ) -> Option<std::sync::Arc<Glyph>> {
        /// 覚える数。同じ書式の並びが続くので、少しでよい。
        const KEEP: usize = 8;
        let bits = size.to_bits();
        if let Some((.., hyphen)) = self
            .hyphen_glyphs
            .iter()
            .find(|(s, b, t, _)| *b == bits && *t == turned && s == style)
        {
            return Some(std::sync::Arc::clone(hyphen));
        }
        let text = style.shape.hyphenate_character.as_deref().unwrap_or("-");
        let mut hyphen = self.shape(text, size, false, style, 0).into_iter().next()?;
        hyphen.marks.set_annotation(true);
        hyphen.char_len = 0;
        if turned {
            hyphen.marks.set_turned(true);
        }
        let hyphen = std::sync::Arc::new(hyphen);
        if self.hyphen_glyphs.len() == KEEP {
            self.hyphen_glyphs.remove(0);
        }
        self.hyphen_glyphs
            .push((style.clone(), bits, turned, std::sync::Arc::clone(&hyphen)));
        Some(hyphen)
    }

    pub(super) fn with_latin(mut self, latin: bool) -> Self {
        self.latin = latin;
        self
    }

    pub(super) fn with_own_fonts(mut self, aliases: &FontTable) -> Self {
        self.own = aliases.clone();
        self
    }

    /// 字体を決められない字を組む、本の字体の面。
    fn own_face(&self, style: &ShapeStyle) -> Option<FamilyChoice> {
        let first = self.own.first()?;
        let alias = resolve_font_alias_entry(&self.own, &first.family, style.weight, style.italic)
            .unwrap_or(first);
        Some(FamilyChoice::Book {
            name: alias.actual.as_str().into(),
            weights: (alias.weight, alias.weight_max),
            italic: alias.italic,
        })
    }

    /// `name` に当たる、字体の一覧の家族名。CSS と同じく大文字と小文字は区別しないが、字体を引くときは
    /// 一覧の綴りで引く。本の字体の面と内部の名前は数えない（大文字にした内部の名前で、ほかに開いている
    /// 本の字体を指せないように。本の字体は別名で引く）。
    fn installed_name(&mut self, name: &str) -> Option<&Arc<str>> {
        let mut lowercase = std::mem::take(&mut self.lowercase);
        let key: &str = if name.bytes().any(|b| b.is_ascii_uppercase()) {
            lowercase.clear();
            lowercase.push_str(name);
            lowercase.make_ascii_lowercase();
            &lowercase
        } else {
            name
        };
        if !self.installed.contains_key(key) {
            let mut found = None;
            let families = self
                .fs
                .db()
                .faces()
                .filter(|face| !crate::fonts::is_book_face(face))
                .flat_map(|face| &face.families)
                .filter(|(family, _)| !family.starts_with(crate::fonts::BOOK_FAMILY_PREFIX));
            for (family, _) in families {
                if family == name {
                    found = Some(family.clone());
                    break;
                }
                if found.is_none() && family.eq_ignore_ascii_case(name) {
                    found = Some(family.clone());
                }
            }
            self.installed.insert(key.to_string(), found.map(Arc::from));
        }
        let found = self.installed.get(key).and_then(Option::as_ref);
        self.lowercase = lowercase;
        found
    }

    /// 字体の名前の字体が、字体の一覧にあるか。
    pub(super) fn is_installed(&mut self, name: &str) -> bool {
        self.installed_name(name).is_some()
    }

    /// 本文の家族。設定の `font_family` の並びの、入っている最初の家族か総称。どれも無いときと、
    /// `serif` に当たったときは、本の言語（なければ設定の既定の言語、OS の言語）の地域の明朝のうち
    /// 入っている最初の家族。要素の言語では変えない。明朝も無ければ、並びの最初の名前のままにして、
    /// 代わりの字体の探し方に任せる（欧文だけが総称の serif になって、漢字と違う調子にならないように
    /// する）。欧文の本は、明朝より先に総称の serif にする（入っていなければ明朝）。
    fn body_family(&mut self) -> FamilyChoice {
        if let Some(body) = &self.body {
            return body.clone();
        }
        let setting = std::mem::take(&mut self.body_setting);
        let body = self.resolve_body_family(&setting);
        self.body_setting = setting;
        self.body = Some(body.clone());
        body
    }

    fn resolve_body_family(&mut self, setting: &str) -> FamilyChoice {
        let mut first_name = None;
        for family in setting_families(setting) {
            match family {
                SettingFamily::Name(name) => {
                    if let Some(found) = self.installed_name(name) {
                        return FamilyChoice::Name(Arc::clone(found));
                    }
                    first_name.get_or_insert(name);
                }
                SettingFamily::Serif => break,
                SettingFamily::SansSerif => return FamilyChoice::SansSerif,
                SettingFamily::Monospace => return FamilyChoice::Monospace,
                SettingFamily::Cursive => return FamilyChoice::Cursive,
                SettingFamily::Fantasy => return FamilyChoice::Fantasy,
            }
        }
        if self.latin && self.installed_generic_serif().is_some() {
            return FamilyChoice::Serif;
        }
        self.mincho()
            .unwrap_or_else(|| FamilyChoice::Name(first_name.unwrap_or_default().into()))
    }

    /// 総称の serif の家族の名前。その家族が入っていなければ `None`。
    pub(super) fn installed_generic_serif(&mut self) -> Option<String> {
        let name = self.generic_name(GenericFamily::Serif, Family::Serif);
        self.is_installed(&name).then_some(name)
    }

    /// CSS の並びに総称が無い字で、漢字・かな・ハングルを明朝の段で引くか。設定の並びの最初の総称が
    /// `serif` なら引き、ほかの総称なら引かない。総称が無い設定は、本文の名前が明朝の表の家族のときと、
    /// 名前が 1 つも入っていないときに引く。
    fn setting_wants_mincho(&mut self) -> bool {
        if let Some(wants) = self.setting_mincho {
            return wants;
        }
        let setting = std::mem::take(&mut self.body_setting);
        let wants = self.resolve_setting_mincho(&setting);
        self.body_setting = setting;
        self.setting_mincho = Some(wants);
        wants
    }

    fn resolve_setting_mincho(&mut self, setting: &str) -> bool {
        use crate::font_order::HanForm;
        let generic = setting_families(setting).find_map(|family| match family {
            SettingFamily::Name(_) => None,
            SettingFamily::Serif => Some(true),
            SettingFamily::SansSerif
            | SettingFamily::Monospace
            | SettingFamily::Cursive
            | SettingFamily::Fantasy => Some(false),
        });
        if let Some(wants) = generic {
            return wants;
        }
        let installed = setting_families(setting).find_map(|family| match family {
            SettingFamily::Name(name) => self.installed_name(name).map(|found| found.to_string()),
            _ => None,
        });
        let Some(installed) = installed else {
            return true;
        };
        let os = self.fs.os();
        [
            HanForm::Ja,
            HanForm::Ko,
            HanForm::Sc,
            HanForm::Tc,
            HanForm::Hk,
        ]
        .into_iter()
        .any(|han| crate::font_order::mincho(os, han).any(|name| name == installed))
    }

    /// 本の言語（なければ設定の既定の言語）が決めた地域。OS の言語は見ない。
    pub(super) fn book_han(&self) -> Option<crate::font_order::HanForm> {
        self.han
    }

    /// 本の言語（なければ設定の既定の言語、OS の言語）の地域。明朝を選ぶ地域。
    pub(super) fn region(&self) -> crate::font_order::HanForm {
        self.han.unwrap_or_else(|| self.fs.han())
    }

    /// OS と地域の明朝の表の、入っている最初の家族。
    fn mincho(&mut self) -> Option<FamilyChoice> {
        self.installed_mincho()
            .map(|name| FamilyChoice::Name(name.into()))
    }

    /// `mincho` の家族の名前。
    pub(super) fn installed_mincho(&mut self) -> Option<&'static str> {
        let han = self.region();
        crate::font_order::mincho(self.fs.os(), han).find(|name| self.is_installed(name))
    }

    /// 本文の家族が明朝のときの、その家族の名前。SVG の中の、家族を書いていない字も、この家族にする。
    pub(super) fn body_mincho(&mut self) -> Option<&'static str> {
        let mincho = self.installed_mincho()?;
        matches!(self.body_family(), FamilyChoice::Name(name) if name.as_ref() == mincho)
            .then_some(mincho)
    }

    /// SVG の字体の一覧で、設定の `serif` が写す家族。本文の明朝で、欧文の本は総称の serif の語
    /// （総称の serif が入っていないときは明朝）。
    pub(super) fn svg_serif(&mut self) -> Option<&'static str> {
        if self.latin && self.installed_generic_serif().is_some() {
            return Some("serif");
        }
        self.installed_mincho()
    }

    /// SVG の字体の一覧へ必ず写す本文の家族の名前と、それが漢字を持つ明朝か。本文が欧文の本の総称の
    /// serif ならその家族、明朝ならその明朝。
    pub(super) fn svg_body(&mut self) -> Option<(String, bool)> {
        if let Some(mincho) = self.body_mincho() {
            return Some((mincho.to_string(), true));
        }
        if !self.latin {
            return None;
        }
        let body = self.body_family();
        if !matches!(
            body,
            FamilyChoice::Serif | FamilyChoice::Cursive | FamilyChoice::Fantasy
        ) {
            return None;
        }
        // `cursive` と `fantasy` の本文は、アプリが選んだ家族、選んでいなければ総称の serif。
        match self.generic_choice(body) {
            FamilyChoice::Serif => self.installed_generic_serif().map(|name| (name, false)),
            FamilyChoice::Name(name) => Some((name.to_string(), false)),
            _ => None,
        }
    }

    /// 式の字を組む家族と、その字体の MATH 表の寸法。`math` に効く CSS の家族の並び、OS によくある
    /// 数学用の字体の順で、表を持つ最初の家族。無ければ `None`。
    pub(super) fn math_font(
        &mut self,
        style: &ShapeStyle,
    ) -> Option<(FamilyChoice, super::math_table::MathMetrics)> {
        let listed = std::iter::once(&style.family).chain(&style.family_rest);
        for family in listed {
            let found = match family {
                // 解けない `math` は、次の家族を見る。
                FamilyChoice::Math => self.generic_math(),
                FamilyChoice::Name(name) => {
                    let name = self
                        .installed_name(name)
                        .map_or_else(|| Arc::clone(name), Arc::clone);
                    self.math_metrics(&name)
                        .map(|metrics| (FamilyChoice::Name(name), metrics))
                }
                FamilyChoice::Book { name, .. } => self
                    .math_metrics(name)
                    .map(|metrics| (family.clone(), metrics)),
                _ => continue,
            };
            if found.is_some() {
                return found;
            }
        }
        self.generic_math()
    }

    /// 総称の `math` の家族。アプリが並べた家族、OS によくある数学用の字体の順で、表を持つ最初の家族。
    fn generic_math(&mut self) -> Option<(FamilyChoice, super::math_table::MathMetrics)> {
        for i in 0..self.math_chosen.len() {
            let name = Arc::clone(&self.math_chosen[i]);
            if let Some(metrics) = self.math_metrics(&name) {
                return Some((FamilyChoice::Name(name), metrics));
            }
        }
        // OS の字体は字体を足し引きするまで変わらないので、答えは字体の一覧に覚える。
        if self.fs.math_system.is_none() {
            let found = super::math_table::SYSTEM_MATH_FONTS
                .into_iter()
                .find_map(|name| {
                    let metrics = self.math_metrics(name)?;
                    Some((Arc::<str>::from(name), metrics))
                });
            self.fs.math_system = Some(found);
        }
        self.fs
            .math_system
            .clone()
            .flatten()
            .map(|(name, metrics)| (FamilyChoice::Name(name), metrics))
    }

    /// 字形の斜体の補正と角の寄せ。引いた結果は 1024 字形まで覚える。
    pub(super) fn glyph_math(
        &mut self,
        id: fontdb::ID,
        glyph: u16,
    ) -> Option<std::sync::Arc<super::math_table::GlyphMath>> {
        if let Some(found) = self.math_glyphs.get(&(id, glyph)) {
            return found.clone();
        }
        let found = self.fs.get_font(id).and_then(|font| {
            super::math_table::glyph_math(font.data(), font.index(), glyph).map(std::sync::Arc::new)
        });
        if self.math_glyphs.len() < 1024 {
            self.math_glyphs.insert((id, glyph), found.clone());
        }
        found
    }

    /// 字形を伸ばす版と部品。引いた結果は 1024 字形まで覚える。
    pub(super) fn math_construction(
        &mut self,
        id: fontdb::ID,
        glyph: u16,
        vertical: bool,
    ) -> Option<std::sync::Arc<super::math_table::Construction>> {
        if let Some(found) = self.math_constructions.get(&(id, glyph, vertical)) {
            return found.clone();
        }
        let found = self.fs.get_font(id).and_then(|font| {
            super::math_table::construction(font.data(), font.index(), glyph, vertical)
                .map(std::sync::Arc::new)
        });
        if self.math_constructions.len() < 1024 {
            self.math_constructions
                .insert((id, glyph, vertical), found.clone());
        }
        found
    }

    /// 字形の墨の上端と下端。数学用の字体の字だけに使い、引いた値は 4096 字形まで覚える。
    pub(super) fn glyph_ink(&mut self, id: fontdb::ID, glyph: u16) -> Option<(f32, f32)> {
        if let Some(found) = self.math_inks.get(&(id, glyph)) {
            return *found;
        }
        let shared = self.shared;
        let stopped = || shared.is_some_and(super::RunShared::cancelled);
        let meter = &mut self.cff_meter;
        let found = self.fs.get_font(id).and_then(|font| {
            let (data, index) = (font.data(), font.index());
            let mut walk = |units| meter.right_bottom_top(id, data, index, units, glyph, &stopped);
            super::math_table::ink(data, index, glyph, &mut walk)
        });
        // 上限で量れなかった数式の字は、式の形を略したのと同じく知らせる。
        self.bounds_spent |= meter.take_over();
        if self.math_inks.len() < 4096 {
            self.math_inks.insert((id, glyph), found);
        }
        found
    }

    fn math_metrics(&mut self, name: &str) -> Option<super::math_table::MathMetrics> {
        if let Some(found) = self.math_fonts.get(name) {
            return *found;
        }
        // 表の有無を見るだけなので、字体は読み込まない。
        let db = self.fs.db();
        let found = db
            .query(&fontdb::Query {
                families: &[Family::Name(name)],
                ..Default::default()
            })
            .and_then(|id| db.with_face_data(id, super::math_table::MathMetrics::read))
            .flatten();
        if self.math_fonts.len() < MAX_MATH_NAMES {
            self.math_fonts.insert(name.into(), found);
        }
        found
    }

    /// `font-family` の先頭から見て、使える最初の字体か総称。先頭の字体が無いときは、
    /// 後ろの字体のうち、ある字体か総称（`monospace` など）を使う。どれも無ければ本文の家族にする
    /// （`body_family`）。
    ///
    /// システムや利用者の字体が 1 つも無いときは、代わりの字体が見つからないので、本の最初の字体に向ける
    /// （総称の `serif` などと、見つからない名前も）。総称の `monospace` を引く道は、データベースの
    /// 等幅の面を見るので、本の等幅の字体は選ばれうる（`monospaced` の面は印の家族名があっても入る）。
    pub(super) fn usable_family(&mut self, style: &ShapeStyle) -> FamilyChoice {
        let chosen = match self.usable_family_of(style) {
            FamilyChoice::Body => self.body_family(),
            other => other.clone(),
        };
        // CSS の家族名は大文字と小文字を区別しないが、字体を引くときは一覧の綴りで引く。
        let chosen = match chosen {
            FamilyChoice::Name(name) => match self.installed_name(&name) {
                Some(found) => FamilyChoice::Name(Arc::clone(found)),
                None => FamilyChoice::Name(name),
            },
            other => self.generic_choice(other),
        };
        if self.has_other_fonts || self.own.is_empty() {
            return chosen;
        }
        let found = match &chosen {
            FamilyChoice::Name(name) => self.is_installed(name),
            FamilyChoice::Book { .. } => true,
            _ => false,
        };
        match (self.own_face(style), found) {
            (Some(own), false) => own,
            _ => chosen,
        }
    }

    fn usable_family_of<'s>(&mut self, style: &'s ShapeStyle) -> &'s FamilyChoice {
        // 式の外の字では、総称の `math` は入っていない家族と同じ。
        match &style.family {
            FamilyChoice::Name(first) if self.is_installed(first) => return &style.family,
            FamilyChoice::Name(_) | FamilyChoice::Math => {}
            _ => return &style.family,
        }
        for candidate in &style.family_rest {
            match candidate {
                FamilyChoice::Name(name) if !self.is_installed(name) => continue,
                FamilyChoice::Math => continue,
                other => return other,
            }
        }
        &FamilyChoice::Body
    }
}

impl Shaper<'_> {
    /// 1 回の整形が字形の数の上限（表示項目の上限と同じ値）に当たって字形を切ったか。知らせたあとは下ろす。
    /// 前に取り出してから、本の字体の面を読めなかったか。
    pub(super) fn take_broken_face(&mut self) -> bool {
        self.native.take_broken_face()
    }

    pub(super) fn take_glyph_limit_hit(&mut self) -> bool {
        self.native.take_limit_hit()
    }

    /// 章の余地の初めの値。
    pub(super) fn glyph_allowance(&self) -> usize {
        self.native.allowance()
    }

    /// 本文の `svg` の字に書く、この字が選ぶ家族の名前。欧文の字体で組む字なら、その家族が先。
    /// 入っていない家族は含めない。
    pub(super) fn svg_family_names(&mut self, style: &ShapeStyle) -> Vec<String> {
        let latin = if matches!(self.usable_family_of(style), FamilyChoice::Body) {
            self.latin_family()
        } else {
            None
        };
        let head = self.usable_family(style);
        let mut names: Vec<String> = Vec::new();
        for choice in latin.into_iter().chain([head]) {
            let name = match choice {
                FamilyChoice::Book { name, .. } => Some(name.to_string()),
                FamilyChoice::Name(name) => Some(name.to_string()),
                FamilyChoice::Serif => Some(self.generic_name(GenericFamily::Serif, Family::Serif)),
                FamilyChoice::SansSerif => {
                    Some(self.generic_name(GenericFamily::SansSerif, Family::SansSerif))
                }
                FamilyChoice::Monospace => {
                    Some(self.generic_name(GenericFamily::Monospace, Family::Monospace))
                }
                // 式の外の `math` は入っていない家族と同じなので、ここへは来ない。
                FamilyChoice::Body
                | FamilyChoice::Cursive
                | FamilyChoice::Fantasy
                | FamilyChoice::Math => None,
            };
            // 本の字体の面の名前は、一覧の本の字体を除いた探し方では見つからない。
            let name = name.filter(|name| {
                name.starts_with(crate::fonts::BOOK_FAMILY_PREFIX) || self.is_installed(name)
            });
            let name = name.map(|name| super::svg::written_family(&name).to_string());
            if let Some(name) = name.filter(|name| !names.contains(name)) {
                names.push(name);
            }
        }
        names
    }

    /// この字の家族と太さ・斜体で本文の字が `probe` を引く面と、その家族の名前。本の字体は含めない。
    /// 同じ問いは章の中で 1 度だけ解く。
    pub(super) fn svg_script_family(
        &mut self,
        style: &ShapeStyle,
        probe: char,
    ) -> Option<(fontdb::ID, String)> {
        use unicode_script::UnicodeScript as _;
        let from_body = matches!(self.usable_family_of(style), FamilyChoice::Body);
        let choice = match self.usable_family(style) {
            FamilyChoice::Body => self.body_family(),
            other => self.generic_choice(other),
        };
        let monospace = matches!(choice, FamilyChoice::Monospace);
        let name = match choice {
            FamilyChoice::Name(name) | FamilyChoice::Book { name, .. } => name.to_string(),
            FamilyChoice::Serif => self.generic_name(GenericFamily::Serif, Family::Serif),
            FamilyChoice::SansSerif => {
                self.generic_name(GenericFamily::SansSerif, Family::SansSerif)
            }
            FamilyChoice::Monospace => {
                self.generic_name(GenericFamily::Monospace, Family::Monospace)
            }
            // 式の外の `math` は `usable_family` が解かないので、ここへは来ない。
            FamilyChoice::Body
            | FamilyChoice::Cursive
            | FamilyChoice::Fantasy
            | FamilyChoice::Math => return None,
        };
        let mincho = !monospace
            && match style.mincho {
                Some(mincho) if !from_body => mincho,
                _ => self.setting_wants_mincho(),
            };
        let han = style.han.or(self.han).unwrap_or_else(|| self.fs.han());
        let asked = (
            name,
            style.weight,
            style.italic,
            mincho,
            monospace,
            han,
            probe,
        );
        if let Some(found) = self.svg_families.get(&asked) {
            return found.clone();
        }
        if self.svg_families.len() >= MAX_SVG_FAMILIES {
            return None;
        }
        let mut word = [0; 4];
        let order = self.fs.candidates(
            &[crate::fonts::BOOK_FAMILY_MARKER],
            han,
            &crate::font_order::Request {
                family: Family::Name(&asked.0),
                weight: Weight(style.weight),
                stretch: Stretch::Normal,
                style: if style.italic {
                    Style::Italic
                } else {
                    Style::Normal
                },
                monospace,
                mincho,
            },
            &[probe.script()],
            probe.encode_utf8(&mut word),
        );
        let ids: Vec<fontdb::ID> = order.groups().flatten().copied().collect();
        let found = ids.into_iter().find(|&id| {
            self.fs
                .db()
                .face(id)
                .is_some_and(|face| !crate::fonts::is_book_face(face))
                && self.probe_has(id, probe)
        });
        let found = found.and_then(|id| {
            let (name, _) = self.fs.db().face(id)?.families.first()?;
            Some((id, name.clone()))
        });
        self.svg_families.insert(asked, found.clone());
        found
    }

    /// `latin_font_family` の並びの、入っている最初の家族か総称。どれも無ければ `None`。
    fn latin_family(&mut self) -> Option<FamilyChoice> {
        if let Some(choice) = &self.latin_choice {
            return choice.clone();
        }
        let setting = self.latin_setting.take();
        let found = setting.as_deref().and_then(|list| {
            setting_families(list).find_map(|family| match family {
                SettingFamily::Name(name) => self
                    .installed_name(name)
                    .map(|found| FamilyChoice::Name(Arc::clone(found))),
                SettingFamily::Serif => Some(self.generic_choice(FamilyChoice::Serif)),
                SettingFamily::SansSerif => Some(self.generic_choice(FamilyChoice::SansSerif)),
                SettingFamily::Monospace => Some(FamilyChoice::Monospace),
                SettingFamily::Cursive => Some(self.generic_choice(FamilyChoice::Cursive)),
                SettingFamily::Fantasy => Some(self.generic_choice(FamilyChoice::Fantasy)),
            })
        });
        self.latin_setting = setting;
        self.latin_choice = Some(found.clone());
        found
    }

    /// 解いた家族の、指定の太さと斜体に近い面。字体の一覧を引くのは、家族・太さ・斜体ごとに 1 度。
    fn face_of(&mut self, choice: &FamilyChoice, style: &ShapeStyle) -> Option<fontdb::ID> {
        let choice = match choice {
            FamilyChoice::Body => self.body_family(),
            other => self.generic_choice(other.clone()),
        };
        let name = match choice {
            FamilyChoice::Name(name) | FamilyChoice::Book { name, .. } => name.to_string(),
            FamilyChoice::Serif => self.generic_name(GenericFamily::Serif, Family::Serif),
            FamilyChoice::SansSerif => {
                self.generic_name(GenericFamily::SansSerif, Family::SansSerif)
            }
            FamilyChoice::Monospace => {
                self.generic_name(GenericFamily::Monospace, Family::Monospace)
            }
            FamilyChoice::Body
            | FamilyChoice::Cursive
            | FamilyChoice::Fantasy
            | FamilyChoice::Math => return None,
        };
        let db = self.fs.db();
        *self
            .face_ids
            .entry((name, style.weight, style.italic))
            .or_insert_with_key(|(name, weight, italic)| {
                db.query(&fontdb::Query {
                    families: &[Family::Name(name)],
                    weight: Weight(*weight),
                    stretch: Stretch::Normal,
                    style: if *italic {
                        Style::Italic
                    } else {
                        Style::Normal
                    },
                })
            })
    }

    /// `from-font`: 要素の字体の並びで最初に使う面の量を、数にしたもの。量れなければ `none`。
    fn adjust_from_font(&mut self, style: &ShapeStyle) -> SizeAdjust {
        let adjust = style.size_adjust;
        // 継いだ値は、指定した要素の字体で量る。
        let declaring = style.adjust_face.as_deref().map(|face| {
            let mut own = style.clone();
            (own.family, own.family_rest, own.weight, own.italic) = face.clone();
            own
        });
        let style = declaring.as_ref().unwrap_or(style);
        let choice = self.usable_family(style);
        self.face_of(&choice, style)
            .and_then(|id| self.aspect(id, adjust.metric))
            .map_or(SizeAdjust::NONE, |aspect| adjust.with_number(aspect))
    }

    /// 面の量と字の大きさの比。量れなければ `None`。
    fn aspect(&mut self, id: fontdb::ID, metric: AdjustMetric) -> Option<f32> {
        if let Some(&found) = self.aspects.get(&(id, metric)) {
            return found;
        }
        // 比がごく小さい面は、大きさを何十倍にもするので、量れない面として扱う。
        let found = self.measure_aspect(id, metric).filter(|a| *a >= MIN_ASPECT);
        if self.aspects.len() < 1024 {
            self.aspects.insert((id, metric), found);
        }
        found
    }

    #[inline(never)]
    fn measure_aspect(&mut self, id: fontdb::ID, metric: AdjustMetric) -> Option<f32> {
        let font = self.fs.get_font(id)?;
        let font = swash::FontRef::from_index(font.data(), font.index() as usize)?;
        let metrics = font.metrics(&[]);
        let units = f32::from(metrics.units_per_em);
        if units <= 0.0 {
            return None;
        }
        let glyph = |c: char| Some(font.charmap().map(c)).filter(|&g| g != 0);
        let advances = font.glyph_metrics(&[]);
        Some(match metric {
            AdjustMetric::ExHeight if metrics.x_height > 0.0 => metrics.x_height / units,
            // 計量の表に x の高さが無い面は、「x」の字の囲みから量る。
            AdjustMetric::ExHeight => {
                let x = glyph('x')?;
                self.glyph_ink(id, x)?.0
            }
            AdjustMetric::CapHeight => metrics.cap_height / units,
            AdjustMetric::ChWidth => advances.advance_width(glyph('0')?) / units,
            AdjustMetric::IcWidth => advances.advance_width(glyph('水')?) / units,
            AdjustMetric::IcHeight => advances.advance_height(glyph('水')?) / units,
        })
    }

    /// `font-size-adjust`: 字ごとに選んだ面の量に合わせて、大きさと送りとずれを掛け直す。
    /// 量れない面の字はそのままにする。掛けた後の大きさは 1px から `size_cap` に収める。
    #[inline(never)]
    fn adjust_sizes(
        &mut self,
        raw: &mut [RawGlyph],
        deltas: &mut [Option<UprightDelta>],
        target: f32,
        metric: AdjustMetric,
    ) {
        for (i, g) in raw.iter_mut().enumerate() {
            let Some(aspect) = self.aspect(g.font_id, metric) else {
                continue;
            };
            let factor = target / aspect;
            if g.font_size <= 0.0 {
                continue;
            }
            // 値の丸め（1000 分の 1）の分のずれは掛けない。`from-font` の元の面の大きさが変わらない。
            if (factor - 1.0).abs() < 2e-3 {
                continue;
            }
            let size = (g.font_size * factor).clamp(1.0, self.size_cap);
            let factor = size / g.font_size;
            g.font_size = size;
            g.w *= factor;
            g.x_offset *= factor;
            g.y_offset *= factor;
            if let Some(delta) = deltas.get_mut(i).and_then(Option::as_mut) {
                delta.advance *= factor;
                delta.x *= factor;
                delta.y *= factor;
            }
        }
    }

    /// 面の字の表を読んだ数と、覚えた家族の問いの数。
    #[cfg(test)]
    pub(super) fn svg_reads(&self) -> (usize, usize) {
        (self.fs.probe_count(), self.svg_families.len())
    }

    pub(super) fn face_has(&mut self, id: fontdb::ID, c: char) -> bool {
        let db = self.fs.db();
        *self
            .coverage
            .entry((id, c))
            .or_insert_with(|| crate::fonts::face_has_char(db, id, c))
    }

    /// [`face_has`](Self::face_has) を、答えを字体の一覧と同じ間だけ持って。`c` は決まった字
    /// （[`SVG_SCRIPT_PROBES`](super::SVG_SCRIPT_PROBES) の字と「漢」など）だけを渡す。
    pub(super) fn probe_has(&mut self, id: fontdb::ID, c: char) -> bool {
        self.fs.probe_has(id, c)
    }

    /// 設定の字体で組むときに引きうる面の全部。区間の家族に加えて、本文の家族を使う区間は、設定の
    /// 並びの入っている名前と総称、明朝の段の家族を入れる。
    fn setting_faces(&mut self, style: &ShapeStyle) -> Vec<fontdb::ID> {
        let mut families = vec![self.usable_family(style)];
        if matches!(self.usable_family_of(style), FamilyChoice::Body) {
            let setting = std::mem::take(&mut self.body_setting);
            for family in setting_families(&setting) {
                let choice = match family {
                    SettingFamily::Name(name) => self
                        .installed_name(name)
                        .map(|found| FamilyChoice::Name(Arc::clone(found))),
                    SettingFamily::Serif => Some(FamilyChoice::Serif),
                    SettingFamily::SansSerif => Some(FamilyChoice::SansSerif),
                    SettingFamily::Monospace => Some(FamilyChoice::Monospace),
                    SettingFamily::Cursive => Some(FamilyChoice::Cursive),
                    SettingFamily::Fantasy => Some(FamilyChoice::Fantasy),
                };
                families.extend(choice);
            }
            self.body_setting = setting;
            if self.setting_wants_mincho() {
                let han = style.han.unwrap_or_else(|| self.region());
                let mincho = crate::font_order::mincho(self.fs.os(), han)
                    .find(|name| self.is_installed(name));
                families.extend(mincho.map(|name| FamilyChoice::Name(name.into())));
            }
        }
        families
            .iter()
            .filter_map(|family| self.face_of(family, style))
            .collect()
    }

    /// 設定の字体で組む区間を、字ごとに、欧文の字体・設定の字体・本の字体に分ける。分ける必要が
    /// 無ければ `None`。空白と結合する字は前の字の側にする。
    fn split_by_setting_fonts(
        &mut self,
        text: &str,
        style: &ShapeStyle,
    ) -> Option<Vec<(Arc<ShapeStyle>, String)>> {
        if style.face_chosen {
            return None;
        }
        let latin = if matches!(self.usable_family_of(style), FamilyChoice::Body) {
            self.latin_family()
        } else {
            None
        };
        if latin.is_none() && style.book_faces.is_empty() {
            return None;
        }
        // 右から左の字を持つ区間は、分けると並べ直しが崩れるので、分けない。
        if text.chars().any(|c| {
            matches!(
                unicode_bidi::bidi_class(c),
                unicode_bidi::BidiClass::R | unicode_bidi::BidiClass::AL
            )
        }) {
            return None;
        }
        // 幅があいまいな字を和文の字体にするか。要素の言語、本と設定の言語、欧文の本の順で決める。
        let cjk = !style.han_off && (style.han.or(self.han).is_some() || !self.latin);
        // 面は区間ごとに 1 度だけ決めて、字ごとには面がその字を持つかだけを引く。
        let latin_face = latin.as_ref().and_then(|latin| self.face_of(latin, style));
        let own_faces = if style.book_faces.is_empty() {
            Vec::new()
        } else {
            self.setting_faces(style)
        };
        // 本が名指しした家族ごとの面。組は、面ごとに持つ字を引く。
        type BookFace<'a> = (Option<&'a GroupFace>, Option<fontdb::ID>);
        let book_faces: Vec<Vec<BookFace<'_>>> = style
            .book_faces
            .iter()
            .map(|(family, group)| match (family, group) {
                (
                    FamilyChoice::Book {
                        weights, italic, ..
                    },
                    Some(group),
                ) => group
                    .faces
                    .iter()
                    .map(|face| {
                        let family = FamilyChoice::Book {
                            name: face.actual.as_str().into(),
                            weights: *weights,
                            italic: *italic,
                        };
                        (Some(face), self.face_of(&family, style))
                    })
                    .collect(),
                _ => vec![(None, self.face_of(family, style))],
            })
            .collect();
        let choices: Vec<Option<usize>> = text
            .chars()
            .map(|c| {
                if follows_previous(c) {
                    return None;
                }
                if let Some(id) = latin_face {
                    if is_latin_setting_char(c, cjk) && self.face_has(id, c) {
                        return Some(1);
                    }
                }
                if style.book_faces.is_empty() || own_faces.iter().any(|&id| self.face_has(id, c)) {
                    return Some(0);
                }
                let book = book_faces.iter().position(|faces| {
                    faces.iter().any(|&(group_face, id)| {
                        group_face.is_none_or(|face| face.covers(c))
                            && id.is_some_and(|id| self.face_has(id, c))
                    })
                });
                Some(book.map_or(0, |i| i + 2))
            })
            .collect();
        let mut current = choices.iter().find_map(|choice| *choice)?;
        if choices.iter().flatten().all(|&choice| choice == 0) {
            return None;
        }
        let sub_style = |choice: usize| {
            let mut sub = style.clone();
            sub.face_chosen = true;
            match choice {
                0 => {}
                1 => {
                    if let Some(latin) = &latin {
                        sub.family = latin.clone();
                    }
                    sub.family_rest = Vec::new();
                }
                book => {
                    let (family, group) = &style.book_faces[book - 2];
                    sub.family = family.clone();
                    sub.group = group.clone();
                    sub.family_rest = Vec::new();
                }
            }
            Arc::new(sub)
        };
        // 様式は行き先ごとに 1 度だけ作る。
        let mut styles: Vec<Option<Arc<ShapeStyle>>> = vec![None; style.book_faces.len() + 2];
        let mut styled =
            |choice: usize| Arc::clone(styles[choice].get_or_insert_with(|| sub_style(choice)));
        let mut parts = Vec::new();
        let mut run = String::new();
        for (c, choice) in text.chars().zip(&choices) {
            let next = choice.unwrap_or(current);
            if next != current && !run.is_empty() {
                parts.push((styled(current), std::mem::take(&mut run)));
            }
            current = next;
            run.push(c);
        }
        parts.push((styled(current), run));
        Some(parts)
    }

    /// 章の始まりに、量りの上限と、量った結果の覚えを戻す。章の結果が、前に組んだ章に左右されない。
    pub(super) fn forget_measures(&mut self) {
        self.cff_meter = CffMeter::default();
        self.math_inks.clear();
        self.front_ink.clear();
    }

    /// 字形の描く形が、送る向きの前半分に収まるか。字ごとに 1 度だけ調べる。
    pub(super) fn ink_in_front(&mut self, g: &Glyph, upright: bool) -> bool {
        let fs = &*self.fs;
        let shared = self.shared;
        let stopped = || shared.is_some_and(super::RunShared::cancelled);
        let meter = &mut self.cff_meter;
        let measured = *self
            .front_ink
            .entry((g.font_id, g.glyph_id, upright))
            .or_insert_with(|| {
                ink_in_front_half(fs, g.font_id, g.glyph_id, upright, meter, &stopped)
            });
        // 上限で量れなかった約物も、章に 1 回知らせる。
        self.bounds_spent |= meter.take_over();
        // 量れない本の字体は、約物を字の中央に置く繁体の地域では詰めず、ほかは詰める。
        use crate::font_order::HanForm;
        measured.unwrap_or(!matches!(self.han, Some(HanForm::Tc | HanForm::Hk)))
    }

    /// 分けて整形した `glyphs[from..]` を前とつないだ所の約物を詰める。`last` は前の部分までの、送りの
    /// ある最後の字の位置。部分ごとに前を探し直さないように、ここで進めて覚えておく。
    fn tighten_parts(
        &mut self,
        glyphs: &mut [Glyph],
        from: usize,
        last: &mut Option<usize>,
        vertical: bool,
        style: &ShapeStyle,
    ) {
        if !style.spacing_trim {
            return;
        }
        let part = &glyphs[from..];
        #[cfg(test)]
        TIGHTEN_VISITED.with(|v| v.set(v.get() + part.len()));
        let before = *last;
        if let Some(end) = part.iter().rposition(|g| g.advance > 0.0) {
            *last = Some(from + end);
        }
        let (Some(a), Some(b)) = (before, part.iter().position(|g| g.advance > 0.0)) else {
            return;
        };
        let (head, rest) = glyphs.split_at_mut(from);
        let next = &rest[b];
        if !yakumono_pair(head[a].ch, next.ch) {
            return;
        }
        let upright = vertical && !head[a].rotated_in_vertical();
        let spacing = style.letter_spacing;
        let by_font = narrowed_by_font(style, vertical);
        let found = narrowed_pair(&head[a], next, spacing, spacing, by_font, |g| {
            self.ink_in_front(g, upright)
        });
        if let Some((advance, back)) = found {
            head[a].advance = advance;
            let axis = usize::from(upright);
            for mark in &mut head[a + 1..] {
                mark.offset[axis] = mark.offset[axis].saturating_add(back);
            }
        }
    }

    /// 前進幅のある字形が 1 つだけのまとまり（合字と、その上の記号）が何文字かを受け持つとき、
    /// その字形の分け方を控える。
    fn note_ligatures(
        &mut self,
        glyphs: &[Glyph],
        text: &str,
        base_offset: usize,
        vertical: bool,
        size: f32,
    ) {
        // 引き直しの中の整形の字形は、外側の区間の字形を置き換えるだけなので控えない。
        if self.nested || size <= 0.0 || glyphs.iter().all(|g| g.char_len < 2) {
            return;
        }
        let ascii = text.is_ascii();
        self.starts.clear();
        for cluster in glyphs.chunk_by(|a, b| a.char_offset == b.char_offset) {
            let mut advancing = (0..cluster.len()).filter(|&i| cluster[i].advance > 0.0);
            let (Some(at), None) = (advancing.next(), advancing.next()) else {
                continue;
            };
            let Some(glyph) = cluster.get(at).filter(|g| g.char_len >= 2) else {
                continue;
            };
            let key = crate::ligature::Key {
                font: crate::fonts::FontId(glyph.font_id),
                weight: crate::fonts::FontWeight(glyph.weight.0),
                glyph: glyph.glyph_id,
                chars: glyph.char_len,
                upright: vertical && !glyph.rotated_in_vertical(),
            };
            let advance = glyph.advance / size;
            let from = (glyph.char_offset as usize).saturating_sub(base_offset);
            let to = from.saturating_add(usize::from(glyph.char_len));
            let cluster_text = if ascii {
                text.get(from..to)
            } else {
                if self.starts.is_empty() {
                    self.starts
                        .extend(text.char_indices().map(|(byte, _)| byte));
                    self.starts.push(text.len());
                }
                match (self.starts.get(from), self.starts.get(to)) {
                    (Some(&from), Some(&to)) => text.get(from..to),
                    _ => None,
                }
            };
            let cluster_text = cluster_text.unwrap_or_default();
            match self.ligatures.entry(key) {
                std::collections::hash_map::Entry::Vacant(entry) => {
                    entry.insert(SeenLigature {
                        text: cluster_text.into(),
                        chars: crate::ligature::part_lengths(cluster_text),
                        advance,
                        mixed: false,
                    });
                }
                std::collections::hash_map::Entry::Occupied(entry) => {
                    let seen = entry.into_mut();
                    if !seen.mixed && *seen.text != *cluster_text {
                        seen.mixed = crate::ligature::part_lengths(cluster_text) != seen.chars;
                    }
                }
            }
        }
    }

    /// 組んだページに、章ごとの分け方の表を分け合って持たせる。`plain` は章の番号の本文を返す。同じ
    /// 鍵で分け方の違う字の並びがある章だけ呼び、位置ごとに分け方を作る。
    pub(super) fn keep_ligatures(
        &mut self,
        pages: &mut [crate::Page],
        plain: &mut dyn FnMut(usize) -> Option<String>,
    ) {
        for chapter in pages.chunk_by_mut(|a, b| a.chapter_index == b.chapter_index) {
            let table = self.chapter_table(chapter, plain);
            for page in chapter {
                page.ligatures = table.clone();
            }
        }
    }

    /// 1 章のページの字形から、分け方の表を作る。
    fn chapter_table(
        &mut self,
        pages: &[crate::Page],
        plain: &mut dyn FnMut(usize) -> Option<String>,
    ) -> Option<Arc<crate::ligature::Table>> {
        if self.ligatures.is_empty() {
            return None;
        }
        let chapter = pages.first()?.chapter_index;
        let number = u32::try_from(chapter).unwrap_or(u32::MAX);
        let mut table = crate::ligature::Table::default();
        let mut taken = HashSet::new();
        // 分け方が位置で違う字形の、本文の位置と鍵。
        let mut mixed = Vec::new();
        for page in pages {
            for &(chapter, at) in page.ligatures.iter().flat_map(|held| held.unsplit()) {
                table.add_unsplit(chapter, at);
            }
            for item in page.items.read(..) {
                let crate::DisplayItem::Glyph(g) = item else {
                    continue;
                };
                if !g.may_be_ligature() {
                    continue;
                }
                // 縦組みのページの中の横の行もあるので、立てた字と寝かせた字の両方を引く。
                for upright in [false, true] {
                    let key = crate::ligature::Key {
                        font: g.font_id,
                        weight: g.weight,
                        glyph: g.glyph_id,
                        chars: g.char_len,
                        upright,
                    };
                    let Some(seen) = self.ligatures.get(&key) else {
                        continue;
                    };
                    if seen.mixed {
                        mixed.push((g.char_offset, key));
                    } else if taken.insert(key) {
                        let (advance, chars) = (seen.advance, seen.chars.clone());
                        if let Some(chars) = chars {
                            let split = self.split(key, advance, chars);
                            table.push(number, key, None, split);
                        }
                    }
                }
            }
        }
        if !mixed.is_empty() {
            // 位置の順に、本文を 1 回だけ進みながら字の並びを取り出す。
            mixed.sort_unstable_by_key(|&(at, key)| (at, key.chars));
            let text = plain(chapter).unwrap_or_default();
            let mut rest = text.char_indices();
            let mut passed = 0usize;
            let mut here = rest.next();
            for (at, key) in mixed {
                while passed < at as usize && here.is_some() {
                    here = rest.next();
                    passed += 1;
                }
                let Some((from, _)) = here else {
                    break;
                };
                let tail = &text[from..];
                let length = tail
                    .char_indices()
                    .nth(usize::from(key.chars))
                    .map_or(tail.len(), |(byte, _)| byte);
                let Some(chars) = crate::ligature::part_lengths(&tail[..length]) else {
                    continue;
                };
                if let Some(seen) = self.ligatures.get(&key) {
                    let advance = seen.advance;
                    let split = self.split(key, advance, chars);
                    table.push(number, key, Some(at), split);
                }
            }
        }
        if table.is_empty() {
            return None;
        }
        table.finish();
        Some(Arc::new(table))
    }

    fn split(
        &mut self,
        key: crate::ligature::Key,
        advance: f32,
        chars: Box<[u16]>,
    ) -> crate::ligature::Split {
        // 立てた字は、字体の横の位置を使えないので等分する。
        let carets = (!key.upright)
            .then(|| self.font_carets(key, advance, chars.len() - 1))
            .flatten();
        crate::ligature::Split {
            chars,
            advance,
            carets,
        }
    }

    /// [`crate::ligature::font_carets`] を、鍵と数ごとに 1 度だけ字体から読む。
    fn font_carets(
        &mut self,
        key: crate::ligature::Key,
        advance: f32,
        count: usize,
    ) -> Option<Box<[f32]>> {
        let fs = &self.fs;
        self.carets
            .entry((key, count))
            .or_insert_with(|| {
                fs.db()
                    .with_face_data(key.font.0, |data, index| {
                        crate::ligature::font_carets(
                            data, index, key.glyph, key.weight, advance, count,
                        )
                    })
                    .flatten()
            })
            .clone()
    }

    /// 整形して、塗りを付けた字形を返す。
    pub(super) fn shape(
        &mut self,
        text: &str,
        size: f32,
        vertical: bool,
        style: &RunStyle,
        base_offset: usize,
    ) -> Vec<Glyph> {
        let mut glyphs = self.shape_run(text, size, vertical, &style.shape, base_offset);
        paint(&mut glyphs, style);
        self.note_missing(&glyphs);
        glyphs
    }

    /// 返す字形のうち、字が無くて空白か代わりの字になるものの字を控える。整形の途中の引き直しは
    /// 使わないことがあるので、呼び手に返すものだけを見る。
    fn note_missing(&mut self, glyphs: &[Glyph]) {
        for g in glyphs {
            let missing = g.glyph_id == 0 || self.missing_marks.contains(&(g.font_id, g.glyph_id));
            if missing
                && g.ch != '\u{fffd}'
                && crate::fonts::needs_glyph(g.ch)
                && self.missing.len() < MAX_MISSING_CHARS
            {
                self.missing.insert(g.ch);
            }
        }
    }

    /// 控えた字を戻す。試すだけの整形の前に [`Shaper::take_missing`] で取り出し、後で戻す。
    pub(super) fn restore_missing(&mut self, noted: std::collections::BTreeSet<char>) {
        self.missing = noted;
    }

    /// 字形の形と位置を決める。色・リンク・下線などの塗り（`PaintStyle`）は付けないので、呼び手が
    /// `paint` で後から付ける。
    /// `from-font` の区間。整形の本体に足さないように、埋め込まない。
    #[inline(never)]
    fn shape_run_from_font(
        &mut self,
        text: &str,
        size: f32,
        vertical: bool,
        style: &ShapeStyle,
        base_offset: usize,
    ) -> Vec<Glyph> {
        let mut fixed = style.clone();
        fixed.size_adjust = self.adjust_from_font(style);
        self.shape_run(text, size, vertical, &fixed, base_offset)
    }

    /// 指定の本の面がほどけないとき、その面を無い家族にした指定。CSS の次の名前で組む。
    /// ほどくのは、その家族で組むときだけ。
    fn without_unreadable(&mut self, style: &ShapeStyle, text: &str) -> Option<ShapeStyle> {
        // 組は、書かれた字を受け持つ面がどれもほどけないときだけ外す。一部がほどけない組は、整形が
        // 次の面へ進む。先に引く面から確かめ、ほどける面があれば後ろの面は確かめない（ほどかない）。
        let unreadable = match &style.group {
            Some(group) => !text.chars().any(|c| {
                group
                    .faces
                    .iter()
                    .filter(|face| face.covers(c))
                    .any(|face| {
                        !self.is_unreadable(&FamilyChoice::Book {
                            name: face.actual.as_str().into(),
                            weights: (0, 0),
                            italic: false,
                        })
                    })
            }),
            None => self.is_unreadable(&style.family),
        };
        if !unreadable {
            return None;
        }
        self.native.note_broken_face();
        let absent = || FamilyChoice::Name("".into());
        let mut sub = style.clone();
        sub.family = absent();
        sub.group = None;
        if self.is_unreadable(&sub.fallback_family) {
            sub.fallback_family = absent();
        }
        for family in &mut sub.family_rest {
            if self.is_unreadable(family) {
                *family = absent();
            }
        }
        Some(sub)
    }

    /// 組の面の、字体の一覧の番号。組ごとに 1 度だけ引く。
    fn group_faces(&mut self, group: &Arc<FaceGroup>) -> Arc<GroupFaces> {
        if let Some(found) = self
            .groups
            .iter()
            .find(|found| Arc::ptr_eq(&found.group, group))
        {
            return Arc::clone(found);
        }
        let db = self.fs.db();
        let ids = self.book_ids.get_or_insert_with(|| {
            db.faces()
                .filter(|face| crate::fonts::is_book_face(face))
                .flat_map(|face| {
                    face.families
                        .iter()
                        .map(move |(name, _)| (name.clone(), face.id))
                })
                .collect()
        });
        let found = Arc::new(GroupFaces {
            ids: group
                .faces
                .iter()
                .map(|face| ids.get(&face.actual).copied())
                .collect(),
            group: Arc::clone(group),
        });
        self.groups.push(Arc::clone(&found));
        found
    }

    /// `style` の組のうち、`id` の面の内部の名前。
    fn group_face_of(&mut self, style: &ShapeStyle, id: fontdb::ID) -> Option<Arc<str>> {
        let faces = self.group_faces(style.group.as_ref()?);
        let at = faces.ids.iter().position(|&face| face == Some(id))?;
        Some(faces.group.faces[at].actual.as_str().into())
    }

    /// 初めて読むときにほどく本の面で、ほどけないか。
    fn is_unreadable(&mut self, family: &FamilyChoice) -> bool {
        let FamilyChoice::Book { name, .. } = family else {
            return false;
        };
        if !self.own.is_lazy(name) {
            return false;
        }
        if let Some(&broken) = self.lazy_faces.get(name) {
            return broken;
        }
        let db = self.fs.db();
        let ids = self.book_ids.get_or_insert_with(|| {
            db.faces()
                .filter(|face| crate::fonts::is_book_face(face))
                .flat_map(|face| {
                    face.families
                        .iter()
                        .map(move |(name, _)| (name.clone(), face.id))
                })
                .collect()
        });
        let id = ids.get(&**name).copied();
        let broken = id.is_some_and(|id| self.fs.get_font(id).is_none());
        self.lazy_faces.insert(Arc::clone(name), broken);
        broken
    }

    fn shape_run(
        &mut self,
        text: &str,
        size: f32,
        vertical: bool,
        style: &ShapeStyle,
        base_offset: usize,
    ) -> Vec<Glyph> {
        // `from-font` は、分けた区間でも同じ値になるように、要素の字体の量を先に数にする。
        if style.size_adjust.is_from_font() {
            return self.shape_run_from_font(text, size, vertical, style, base_offset);
        }
        // 取り消された呼び出しの結果は捨てるので、字体をほどく前にやめる。
        if self.own.has_lazy() && self.shared.is_some_and(super::RunShared::cancelled) {
            return Vec::new();
        }
        // 範囲の字が 1 つも無ければ、面を引かないのでほどかない。
        let draws_with_family = || match &style.group {
            Some(group) => text.chars().any(|c| group.covers(c)),
            None => true,
        };
        if self.own.has_lazy() && draws_with_family() {
            if let Some(sub) = self.without_unreadable(style, text) {
                return self.shape_run(text, size, vertical, &sub, base_offset);
            }
        }
        #[cfg(test)]
        SHAPE_CALLS.set(SHAPE_CALLS.get() + 1);
        // 組のどの面の範囲にも無い字は、次の家族で組む。結合文字や異体字の選択子、空白などは、
        // 前の字に付ける。
        if let Some(group) = &style.group {
            let outside = |c: char| !group.covers(c) && !follows_previous(c);
            // 頭の字が前の字に付く種類なら、それだけは範囲で決める。
            if text.chars().next().is_some_and(|c| !group.covers(c)) || text.chars().any(outside) {
                let mut parts: Vec<(bool, String, usize)> = Vec::new();
                for (offset, c) in (base_offset..).zip(text.chars()) {
                    match parts.last_mut() {
                        Some((covered, run, _))
                            if follows_previous(c) || *covered == group.covers(c) =>
                        {
                            run.push(c)
                        }
                        _ => parts.push((group.covers(c), c.to_string(), offset)),
                    }
                }
                // 全部が範囲の中（頭の空白などだけが外）なら、分けない。
                if parts.iter().any(|(covered, ..)| !covered) {
                    let mut out = Vec::new();
                    let mut last = None;
                    for (covered, run, offset) in parts {
                        let mut sub = style.clone();
                        if !covered {
                            sub.family = style.fallback_family.clone();
                            sub.group = style.fallback_group.clone();
                            sub.fallback_group = None;
                            // 2 番目の家族の範囲にも無い字は、代わりの字体に任せる。
                            sub.fallback_family = FamilyChoice::Name("".into());
                        }
                        let from = out.len();
                        if !covered && sub.group.is_none() {
                            sub.fallback_family = style.fallback_family.clone();
                        }
                        out.extend(self.shape_run(&run, size, vertical, &sub, offset));
                        self.tighten_parts(&mut out, from, &mut last, vertical, style);
                    }
                    return out;
                }
            }
        }
        // U+001C〜U+001E・U+0085・U+2028・U+2029 は、向きを決める規則で段落の区切りになる。
        // 組版では区切りでなく空白として組む（もとの組み方を変えない）。
        // 1 文字を 1 文字（空白）に置き換えるので、文字の位置は変わらない。
        const SEPARATORS: [char; 6] = [
            '\u{1c}', '\u{1d}', '\u{1e}', '\u{85}', '\u{2028}', '\u{2029}',
        ];
        let separators_replaced;
        let text = if text.contains(SEPARATORS) {
            separators_replaced = text.replace(SEPARATORS, " ");
            separators_replaced.as_str()
        } else {
            text
        };
        if let Some(parts) = self.split_by_setting_fonts(text, style) {
            let mut out = Vec::new();
            let mut last = None;
            let mut offset = base_offset;
            for (sub, run) in parts {
                let from = out.len();
                out.extend(self.shape_run(&run, size, vertical, &sub, offset));
                self.tighten_parts(&mut out, from, &mut last, vertical, style);
                offset += run.chars().count();
            }
            return out;
        }
        // 頭の家族が本文の家族になるか（CSS の `serif` と、名指しがどれも無いときなど）。
        let from_body = matches!(self.usable_family_of(style), FamilyChoice::Body);
        // 本の字体の面を引く太さと、システムや利用者の字体に任せる場合。
        let chosen = self.usable_family(style);
        let mut weight = style.weight;
        // 本の字体に太字が無くてシステムや利用者の字体に任せた面と、その面の太さ。
        let mut left_to_system: Option<(FamilyChoice, u16)> = None;
        let family_name = match &chosen {
            FamilyChoice::Name(name) => Some(name.clone()),
            FamilyChoice::Book { name, weights, .. } => {
                let matched = style
                    .weight
                    .clamp(weights.0.min(weights.1), weights.0.max(weights.1));
                if self.has_other_fonts && style.weight >= 600 && matched < 600 {
                    // 本の字体に太字が無いので、字体の無い名前にして、システムや利用者の字体の
                    // 太字に任せる。
                    left_to_system = Some((chosen.clone(), matched));
                    // 代わりの字体の探し方は、太さちょうどの面を先に選び、なければ近い面を選ぶ。
                    // 要求が 600〜900 のどれでも 700 で引くのは、本の字体に太字が無いときの結果を、
                    // 太さによらず同じに保つため（900 の面を持つ家族だけが、900 で別の面になることを避ける）。
                    weight = 700;
                    Some("".into())
                } else {
                    // 組では、字を受け持つ面の太さを読む（頭の面が字を受け持たなければ読まない）。
                    let used = style.group.as_deref().and_then(|group| {
                        text.chars()
                            .find_map(|c| group.faces.iter().find(|face| face.covers(c)))
                    });
                    weight = self.book_weight(used.map_or(name, |face| &face.actual), style.weight);
                    Some(name.clone())
                }
            }
            _ => None,
        };
        // 等幅の道は、家族の名前でなく旗で決める。家族は、解いた総称の名前で渡す。
        let monospace = matches!(chosen, FamilyChoice::Monospace);
        let monospace_name =
            monospace.then(|| self.generic_name(GenericFamily::Monospace, Family::Monospace));
        let family = match (&family_name, &chosen) {
            (Some(name), _) => Family::Name(name),
            (None, FamilyChoice::Serif) => Family::Serif,
            (None, FamilyChoice::SansSerif) => Family::SansSerif,
            (None, FamilyChoice::Monospace) => {
                Family::Name(monospace_name.as_deref().unwrap_or_default())
            }
            // 名前と本の字体には `family_name` があり、本文の家族は `usable_family` が解いている。
            (
                None,
                FamilyChoice::Name(_)
                | FamilyChoice::Book { .. }
                | FamilyChoice::Body
                | FamilyChoice::Cursive
                | FamilyChoice::Fantasy
                | FamilyChoice::Math,
            ) => {
                debug_assert!(false, "解いていない家族");
                Family::Serif
            }
        };
        let style_of = if style.italic {
            Style::Italic
        } else {
            Style::Normal
        };
        let mut features: Vec<([u8; 4], u32)> = Vec::new();
        if vertical {
            features.push((*b"vert", 1));
        }
        // 縦の区間でも、全部の字が横倒しなら、横の詰めの機能は横向きの送りに効くので残す。
        let turned_run = vertical
            && text
                .chars()
                .all(|c| rotate_in_vertical(c) || matches!(c, ' ' | '\u{a0}' | '\u{ad}'));
        for (tag, value) in &style.font_features {
            // 向きで掛ける機能を選ぶ。整形は横向きなので、縦の機能（上下のずれと縦の送り）はここでは掛けず、
            // 縦の区間の立てる字に後で差を足す。横の送りを詰める機能は、縦の区間の縦の送りにしない。
            let skipped = VERTICAL_FEATURES.contains(&tag.as_str())
                || (vertical && !turned_run && HORIZONTAL_FEATURES.contains(&tag.as_str()));
            if tag.len() == 4 && !skipped {
                let mut bytes = [0u8; 4];
                bytes.copy_from_slice(tag.as_bytes());
                // `ssty` の値は代わりの字形の番号なので、そのまま渡す。ほかは入れるか切るか。
                let value = if tag == "ssty" {
                    *value
                } else {
                    u32::from(*value != 0)
                };
                features.push((bytes, value));
            }
        }
        let stretch = if (style.font_stretch - 100.0).abs() > 0.5 {
            match style.font_stretch {
                x if x < 62.5 => Stretch::UltraCondensed,
                x if x < 75.0 => Stretch::ExtraCondensed,
                x if x < 87.5 => Stretch::Condensed,
                x if x < 100.0 => Stretch::SemiCondensed,
                x if x < 112.5 => Stretch::Normal,
                x if x < 125.0 => Stretch::SemiExpanded,
                x if x < 150.0 => Stretch::Expanded,
                x if x < 200.0 => Stretch::ExtraExpanded,
                _ => Stretch::UltraExpanded,
            }
        } else {
            Stretch::Normal
        };
        let decided_han = style.han.or(self.han);
        // 明朝の段を使うかは、頭の家族を出した側で決める。本の CSS の家族や字体なら CSS の並びの
        // 最初の総称、本文の家族なら設定（本文の設定がゴシックの本で、欧文と漢字の調子を割らないように）。
        let mincho = !monospace
            && match style.mincho {
                Some(mincho) if !from_body => mincho,
                _ => self.setting_wants_mincho(),
            };
        // 組は、引く家族が指定の頭の家族のときだけ渡す。
        let group = style
            .group
            .as_ref()
            .filter(|group| {
                matches!(&chosen, FamilyChoice::Book { name, .. }
                    if group.faces.first().is_some_and(|face| *face.actual == **name))
            })
            .map(|group| self.group_faces(group));
        // 本の字体の面の傾きは、家族を選んだ宣言の値。組の面はどれも同じ傾きの宣言。
        let declared_italic = match &chosen {
            FamilyChoice::Book { italic, .. } => Some(*italic),
            _ => None,
        };
        let spec = super::native_shaper::Spec {
            group: group.as_ref(),
            declared_italic,
            size,
            family,
            monospace,
            mincho,
            weight: Weight(weight),
            stretch,
            style: style_of,
            features: &features,
            extra_forbidden: &[crate::fonts::BOOK_FAMILY_MARKER],
            han: decided_han.unwrap_or_else(|| self.fs.han()),
            han_decided: decided_han.is_some() && !style.han_off,
            stop: self.shared,
            top_to_bottom: false,
        };
        let mut raw: Vec<RawGlyph> =
            self.native
                .shape_line(self.fs, text, &spec, &ShapeLevels::Detect);
        // 整形は途中の語で抜けることがある。途中までの字形は、本文と突き合わせずに捨てる。
        if self.shared.is_some_and(super::RunShared::cancelled) {
            return Vec::new();
        }
        // 本が指定した縦の機能の分。
        let upright_features: Vec<([u8; 4], u32)> = style
            .font_features
            .iter()
            .filter(|(tag, value)| *value != 0 && VERTICAL_FEATURES.contains(&tag.as_str()))
            .filter_map(|(tag, _)| Some((tag.as_bytes().try_into().ok()?, 1)))
            .collect();
        let mut deltas = if vertical && !upright_features.is_empty() {
            self.upright_deltas(text, &spec, &upright_features, &raw)
        } else {
            Vec::new()
        };
        if let Some(target) = style.size_adjust.number() {
            self.adjust_sizes(&mut raw, &mut deltas, target, style.size_adjust.metric);
        }
        // 立てる字の差。字の位置と字形で引くので、後で別の字体に引き直した字形には当たらない。
        let mut shifts: HashMap<(u32, fontdb::ID, u16), UprightDelta> = HashMap::new();
        // Byte offset -> char index map, built once: counting
        // chars per glyph made shaping quadratic in run length.
        // ASCII のみの区間はバイト位置と文字位置が一致するため表を作らない。
        let is_ascii = text.is_ascii();
        // バイト位置ごとの、その位置より前に始まる字の数。字形の数だけ引くので、二分探索しない。
        let (char_map, char_count) = if is_ascii {
            (Vec::new(), text.len())
        } else {
            char_positions(text)
        };
        let char_at = |byte: usize| -> usize {
            if is_ascii {
                byte
            } else {
                char_map.get(byte).map_or(char_count, |&n| n as usize)
            }
        };
        let effects = DisplayEffects {
            shadow: style.text_shadow.clone(),
            transform: resolve_transform(&style.transform_fns, style.transform_origin, size, size),
            clip: style.clip.clone(),
            filter: style.filter.clone(),
            mask: style.mask.clone(),
            mask_luminance: style.mask_luminance,
            ..DisplayEffects::default()
        }
        .into_arc();
        // 区間の字形は、まれな装飾を 1 つの `GlyphDeco` で共有する（全部が既定なら作らない）。
        self.line_heights_seen |= style.line_height != 0.0;
        let deco = GlyphDeco {
            baseline_shift: style.baseline_shift,
            line_height: style.line_height,
            ..GlyphDeco::default()
        };
        let deco: Option<Arc<GlyphDeco>> = (!deco.is_default()).then(|| Arc::new(deco));
        // Snap to character boundaries so a range from the shaper can never split a character.
        let mut glyphs = Vec::with_capacity(char_count);
        // いまのまとまり（同じ位置から始まる字形）が、字体の前進幅 0 をそのまま使うか。
        let mut cluster = (usize::MAX, false);
        for (i, g) in raw.iter().enumerate() {
            if cluster.0 != g.start {
                cluster = (g.start, keeps_zero_advance(text, &raw[i..]));
            }
            let start = text.floor_char_boundary(g.start.min(text.len()));
            let end = text.ceil_char_boundary(g.end.min(text.len())).max(start);
            let ch = text[start..end].chars().next().unwrap_or('\u{fffd}');
            // 前進幅が無い字形は、記号と書式の字と見えない字でなければ字の大きさを空ける。前進幅の表が
            // 壊れた字体や空白の幅が 0 の字体で、字が 1 か所に重ならないようにする。字が無い字形も空ける。
            // 見えない字（Default_Ignorable_Code_Point）でも、字体の字形に前進幅があれば、その幅を使う。
            let keeps = g.w > 0.0
                || (g.glyph_id != 0 && (cluster.1 || crate::speech::is_default_ignorable(ch)));
            let mut glyph = Glyph {
                char_offset: u32::try_from(base_offset + char_at(start)).unwrap_or(u32::MAX),
                char_len: u16::try_from((char_at(end) - char_at(start)).max(1)).unwrap_or(u16::MAX),
                font_id: g.font_id,
                glyph_id: g.glyph_id,
                font_size: g.font_size,
                weight: g.font_weight,
                flags: g.cache_key_flags,
                advance: if keeps {
                    g.w
                } else if style.size_adjust.is_none() {
                    size
                } else {
                    g.font_size
                },
                // 字の大きさを空けた字形は、整形のずれを使わず、空けた場所に置く。
                offset: if keeps {
                    offset_units(g.x_offset, -g.y_offset)
                } else {
                    [0, 0]
                },
                color: PaintStyle::UNPAINTED,
                deco: deco.clone(),
                ch,
                marks: GlyphMarks::default().with_annotation(style.annotation),
                level: 0,
                wrap: crate::layout::word_joins::WordWrap::of(
                    style.line_anywhere,
                    style.break_all,
                    style.overflow_wrap,
                ),
                effects: effects.clone(),
                z_index: 0,
            };
            // `‼⁇⁈⁉` は区切り約物で全角だが、字体の横の幅は狭いことがある。縦で立てるときは 1 字分を
            // 送り、幅の中央に置く。
            if vertical
                && keeps
                && matches!(ch, '\u{203c}' | '\u{2047}'..='\u{2049}')
                && !glyph.rotated_in_vertical()
                && glyph.advance > 0.0
                && glyph.advance < glyph.font_size
            {
                let x = (glyph.font_size - glyph.advance) / 2.0;
                shifts
                    .entry((glyph.char_offset, glyph.font_id, glyph.glyph_id))
                    .or_insert(UprightDelta {
                        advance: 0.0,
                        x,
                        y: 0.0,
                    });
                glyph.advance = glyph.font_size;
            }
            if let Some(delta) = deltas.get(i).copied().flatten() {
                // 差を足すと送りが 0 以下になる字（送りを丸ごと引く字体）は、前の字に付く記号と同じに
                // 扱われてしまうので、差ごと捨てる。
                let emptied = glyph.advance > 0.0 && glyph.advance + delta.advance <= 0.0;
                if keeps && !emptied && !glyph.rotated_in_vertical() {
                    if glyph.advance > 0.0 {
                        glyph.advance += delta.advance;
                    }
                    let centre = shifts
                        .get(&(glyph.char_offset, glyph.font_id, glyph.glyph_id))
                        .map_or(0.0, |d| d.x);
                    shifts.insert(
                        (glyph.char_offset, glyph.font_id, glyph.glyph_id),
                        UprightDelta {
                            x: delta.x + centre,
                            ..delta
                        },
                    );
                }
            }
            glyphs.push(glyph);
        }
        // 太字をシステムや利用者の字体に任せたとき、任せた先に太字が無い（選ばれた面の太さが 600 未満）か、
        // その字体に無い字は、本の字体にあればその字で組む（本の字体は、代わりの字体の探し方からは
        // 使えないので、ここで本の字体を引き直す）。
        if let Some((book, matched)) = left_to_system {
            let mut book_style = style.clone();
            book_style.family = book;
            book_style.weight = matched;
            // 一続きの組み直しは、圏点も付けるので、`emphasis` は元のまま。字ごとの引き直しは字だけ。
            let mut again_style = book_style.clone();
            book_style.emphasis = false;
            // 字間と単語の間隔は、区間の終わりに 1 度だけ足す。
            book_style.letter_spacing = 0.0;
            book_style.word_spacing = 0.0;
            let mut thin_faces: HashMap<fontdb::ID, bool> = HashMap::new();
            let mut is_thin = |this: &mut Self, g: &Glyph| -> bool {
                if g.ch.is_whitespace() || g.glyph_id == 0 {
                    return false;
                }
                *thin_faces
                    .entry(g.font_id)
                    .or_insert_with(|| this.face_is_thin(g.font_id))
            };
            let thin_flags: Vec<bool> = glyphs.iter().map(|g| is_thin(self, g)).collect();
            let visible = glyphs.iter().filter(|g| !g.ch.is_whitespace()).count();
            if visible > 0 && thin_flags.iter().filter(|t| **t).count() == visible {
                // どの字も、太字の無い面で組まれた。本の字体で組み直して、字がすべて有ればそれを使う。
                again_style.emphasis = style.emphasis;
                let again = self.shape_run(text, size, vertical, &again_style, base_offset);
                if again
                    .iter()
                    .all(|g| g.glyph_id != 0 || g.ch.is_whitespace())
                {
                    return again;
                }
            }
            // まとまり（基底の字と結合文字、合字など、同じ文字の位置から始まる字形）ごとに、本の字体で
            // 引き直す。2 つ目以降の字形は、まとまりの組み直しの結果で置き換え、基底の字では置き換えない。
            let mut i = 0;
            while i < glyphs.len() {
                let offset = glyphs[i].char_offset;
                let mut j = i + 1;
                while j < glyphs.len() && glyphs[j].char_offset == offset {
                    j += 1;
                }
                let needs = !glyphs[i].ch.is_whitespace()
                    && (i..j).any(|k| glyphs[k].glyph_id == 0 || thin_flags[k]);
                if needs {
                    let len = glyphs[i..j].iter().map(|g| g.char_len).max().unwrap_or(1);
                    let first = (offset as usize).saturating_sub(base_offset);
                    let cluster: String = text.chars().skip(first).take(len as usize).collect();
                    // 正立の字のずれの向きは、外側の区間でまとめて直す。
                    let nested = std::mem::replace(&mut self.nested, true);
                    self.nested_shifts.clear();
                    let found = self.shape_run(&cluster, size, vertical, &book_style, 0);
                    self.nested = nested;
                    let found_shifts = std::mem::take(&mut self.nested_shifts);
                    if found.len() == j - i {
                        for (g, found) in glyphs[i..j].iter_mut().zip(&found) {
                            if found.glyph_id != 0 {
                                g.font_id = found.font_id;
                                g.glyph_id = found.glyph_id;
                                g.flags = found.flags;
                                g.weight = found.weight;
                                g.advance = found.advance;
                                g.offset = found.offset;
                                let key = (found.char_offset, found.font_id, found.glyph_id);
                                if let Some(delta) = found_shifts.get(&key) {
                                    shifts.insert((g.char_offset, g.font_id, g.glyph_id), *delta);
                                }
                            }
                        }
                    }
                }
                i = j;
            }
        }
        if vertical
            && glyphs
                .iter()
                .any(|g| matches!(g.ch, '\u{201c}' | '\u{201d}'))
        {
            self.vertical_double_quotes(&mut glyphs, size, style);
        }
        if vertical
            && glyphs
                .iter()
                .any(|g| is_dash(g.ch) || is_oriented_mark(g.ch))
        {
            self.vertical_lines(&mut glyphs, text, base_offset, size, style);
        }
        // Missing glyphs (.notdef) would render as blank gaps;
        // substitute U+FFFD so the reader sees something is there.
        // Fallback itself is the font order's job: symbols and
        // monochrome emoji come from system fallback fonts, colour
        // emoji fonts render as silhouettes through the mask path.
        if text != "\u{fffd}"
            && glyphs
                .iter()
                .any(|g| g.glyph_id == 0 && !g.ch.is_whitespace())
        {
            let mut mark_style = style.clone();
            mark_style.emphasis = false;
            if let Some(replacement) = self
                .shape_run("\u{fffd}", size, vertical, &mark_style, 0)
                .into_iter()
                .next()
                .filter(|g| g.glyph_id != 0)
            {
                let mark = (replacement.font_id, replacement.glyph_id);
                if !self.missing_marks.contains(&mark) {
                    self.missing_marks.push(mark);
                }
                for g in &mut glyphs {
                    if g.glyph_id == 0 && !g.ch.is_whitespace() {
                        g.font_id = replacement.font_id;
                        g.glyph_id = replacement.glyph_id;
                        g.flags = replacement.flags;
                        if g.advance <= 0.0 {
                            g.advance = replacement.advance;
                        }
                    }
                }
            }
        }
        // Soft hyphens are break opportunities, not glyphs: the
        // horizontal path splits on them before shaping and
        // inserts Item::Hyphen markers; anywhere else (vertical
        // runs, ruby) they must not occupy a cell or draw.
        glyphs.retain(|g| g.ch != '\u{00ad}');
        if style.spacing_trim {
            // 字体の機能がもう詰めた約物には、重ねて詰めない。
            let by_font = narrowed_by_font(style, vertical);
            tighten_yakumono(&mut glyphs, by_font, |g| {
                let upright = vertical && !g.rotated_in_vertical();
                self.ink_in_front(g, upright)
            });
        }
        // 字間を足す前の前進幅で控える。
        self.note_ligatures(&glyphs, text, base_offset, vertical, size);
        if style.letter_spacing != 0.0 {
            // 記号は前進幅を持たないので広げない。まとまりの中で直前の前進幅のある字形に付くので、
            // その字形に足した分だけ戻して重ねる。
            let mut added = (u32::MAX, 0.0);
            for g in &mut glyphs {
                if g.advance > 0.0 {
                    let spaced = (g.advance + style.letter_spacing).max(1.0);
                    added = (g.char_offset, spaced - g.advance);
                    g.advance = spaced;
                } else if added.0 == g.char_offset {
                    g.offset[0] = g.offset[0].saturating_sub(offset_units(added.1, 0.0)[0]);
                }
            }
        }
        if vertical && !self.nested {
            stand_upright_offsets(&mut glyphs);
            shift_upright(&mut glyphs, &shifts);
        }
        if style.word_spacing != 0.0 {
            for g in &mut glyphs {
                if g.ch == ' ' {
                    g.advance = (g.advance + style.word_spacing).max(1.0);
                }
            }
        }
        if style.emphasis {
            let mut mark_style = style.clone();
            mark_style.emphasis = false;
            let mark_text = style.emphasis_mark.as_deref().unwrap_or("・");
            if let Some(mut mark) = self
                .shape_run(mark_text, size * 0.5, vertical, &mark_style, 0)
                .into_iter()
                .next()
            {
                mark.marks.set_annotation(true);
                // 圏点は空白と約物（句読点・かっこなど）以外の字形にだけ付ける。印を足した装飾を 1 つだけ作り、
                // 空白以外の字形で共有する（空白の字形は元の装飾のまま）。
                let with_mark = Arc::new(GlyphDeco {
                    emphasis: Some(Box::new(mark)),
                    emphasis_under: style.emphasis_under,
                    ..deco.as_deref().cloned().unwrap_or_default()
                });
                for g in &mut glyphs {
                    // 記号（前進幅の無い字形）には圏点を付けない。
                    if !g.ch.is_whitespace() && !is_yakumono(g.ch) && g.advance > 0.0 {
                        g.deco = Some(with_mark.clone());
                    }
                }
            }
        }
        if self.nested {
            self.nested_shifts = shifts;
        }
        if style.hidden {
            for g in &mut glyphs {
                g.flags.set_hidden();
            }
        }
        glyphs
    }

    /// 字体が `ch` に当てる字形の番号（`vert` などの置き換えより前の、文字表の字形）。
    /// 縦の機能が `raw` の字形ごとに変える送りとずれ。本文を上から下へ、機能を掛けたときと掛けない
    /// ときの 2 度整形した差。字形の並びが `raw` と合わないまとまり（`vert` を持たない字体など）は `None`。
    fn upright_deltas(
        &mut self,
        text: &str,
        spec: &super::native_shaper::Spec<'_>,
        upright: &[([u8; 4], u32)],
        raw: &[RawGlyph],
    ) -> Vec<Option<UprightDelta>> {
        let remaining = self.native.remaining();
        let with: Vec<([u8; 4], u32)> = spec.features.iter().chain(upright).copied().collect();
        let [with, without] = [with.as_slice(), spec.features].map(|features| {
            let spec = super::native_shaper::Spec {
                family: spec.family,
                features,
                top_to_bottom: true,
                ..*spec
            };
            self.native
                .shape_line(self.fs, text, &spec, &ShapeLevels::Detect)
        });
        // 2 度の整形の分は、章の余地から引かない。
        self.native.restore_remaining(remaining);
        let by_start = |glyphs: &[RawGlyph]| {
            let mut map: HashMap<usize, Vec<usize>> = HashMap::new();
            for (i, g) in glyphs.iter().enumerate() {
                map.entry(g.start).or_default().push(i);
            }
            map
        };
        let (main_at, with_at, without_at) = (by_start(raw), by_start(&with), by_start(&without));
        let mut out = vec![None; raw.len()];
        for (start, main) in &main_at {
            let (Some(on), Some(off)) = (with_at.get(start), without_at.get(start)) else {
                continue;
            };
            let same = |other: &[RawGlyph], at: &[usize]| {
                at.len() == main.len()
                    && main.iter().zip(at).all(|(&m, &o)| {
                        raw[m].glyph_id == other[o].glyph_id && raw[m].font_id == other[o].font_id
                    })
            };
            if !same(&with, on) || !same(&without, off) {
                continue;
            }
            for (&m, (&a, &b)) in main.iter().zip(on.iter().zip(off)) {
                let delta = UprightDelta {
                    advance: with[a].w - without[b].w,
                    x: with[a].x_offset - without[b].x_offset,
                    y: with[a].y_offset - without[b].y_offset,
                };
                if delta.advance != 0.0 || delta.x != 0.0 || delta.y != 0.0 {
                    out[m] = Some(delta);
                }
            }
        }
        out
    }

    fn cmap_glyph(&mut self, font_id: fontdb::ID, ch: char) -> Option<u16> {
        crate::fonts::cmap_glyph_of(self.fs, font_id, ch)
    }

    /// 縦組みの `“”` の字形を決める。字体が縦用の字形（`vert` による置き換え）を持てばそのまま立て、
    /// 持たなければ `〝〟`（U+301D・U+301F）の縦用の字形に替えて立て、それも無ければ `turned` を立てて
    /// 横倒しにする。字の位置の番号と `ch`（本文の字）は元の `“”` のままにする。
    fn vertical_double_quotes(&mut self, glyphs: &mut [Glyph], size: f32, style: &ShapeStyle) {
        for g in glyphs.iter_mut() {
            let substitute = match g.ch {
                '\u{201c}' => '\u{301d}',
                '\u{201d}' => '\u{301f}',
                _ => continue,
            };
            if g.glyph_id == 0 {
                continue;
            }
            let forms = self.vertical_forms(g.font_id);
            if forms.is_vertical(g.glyph_id, self.cmap_glyph(g.font_id, g.ch)) {
                // 字体の `vert` が、縦用の字形に置き換えた。
                continue;
            }
            let mut mark_style = style.clone();
            mark_style.emphasis = false;
            // 代わりの字形は、元の字形と同じ面で引く。
            if let Some(name) = self.group_face_of(style, g.font_id) {
                mark_style.family = FamilyChoice::Book {
                    name,
                    weights: (style.weight, style.weight),
                    italic: matches!(style.family, FamilyChoice::Book { italic: true, .. }),
                };
            }
            mark_style.group = None;
            let mut buf = [0u8; 4];
            let plain = self.cmap_glyph(g.font_id, substitute);
            let found = self
                .shape_run(substitute.encode_utf8(&mut buf), size, true, &mark_style, 0)
                .into_iter()
                .next()
                .filter(|f| {
                    f.glyph_id != 0
                        && f.font_id == g.font_id
                        && forms.is_vertical(f.glyph_id, plain)
                });
            match found {
                Some(f) => {
                    g.glyph_id = f.glyph_id;
                    g.flags = f.flags;
                    g.advance = f.advance;
                }
                None => g.marks.set_turned(true),
            }
        }
    }

    /// 縦組みのダッシュとリーダーを、列に沿う向きにする。
    ///
    /// ダッシュは、字体の縦用の字形を使わず、横に組んだ字形を 90 度回す。字体は 2 つ以上の
    /// ダッシュを 1 つの長い字形（合字）にまとめるが、合字には縦用の字形が無いか、有っても
    /// 送りが横の 1 字分しか無い。回せば、合字の長さのまま切れ目の無い 1 本の線になる。
    /// ほかの向きのある記号（`is_oriented_mark`）は、選ばれた字形が縦用ならそのまま立て、
    /// そうでなければ回す。回した字形には、列の中央に置く印を付ける。
    ///
    /// `text-orientation: upright` では回さない（縦用の字形への引き直しだけをする）。縦の合字の送りが字の数に足りないときだけ、
    /// 合字をやめて 1 字ずつの字形にする（前後の字と重ならないように）。
    fn vertical_lines(
        &mut self,
        glyphs: &mut Vec<Glyph>,
        text: &str,
        base_offset: usize,
        size: f32,
        style: &ShapeStyle,
    ) {
        let upright = style.text_orientation == TextOrientation::Upright;
        // 字の位置からバイトの位置を引く表。ダッシュがあるときに 1 度だけ作る。
        let mut starts: Vec<usize> = Vec::new();
        // 組み直しの字間・単語の間隔・装飾は、外側の整形が 1 度だけ足す。
        let mut mark_style = style.clone();
        mark_style.letter_spacing = 0.0;
        mark_style.word_spacing = 0.0;
        mark_style.emphasis = false;
        let mut set = Vec::with_capacity(glyphs.len());
        for mut g in std::mem::take(glyphs) {
            if g.glyph_id != 0 && is_oriented_mark(g.ch) {
                self.stand_or_turn(&mut g, size, upright);
                set.push(g);
                continue;
            }
            // 1 字だけのダッシュは、`upright` では直さない。
            if g.glyph_id == 0 || !is_dash(g.ch) || (upright && g.char_len < 2) {
                set.push(g);
                continue;
            }
            if upright && g.advance >= size * f32::from(g.char_len) * 0.9 {
                set.push(g);
                continue;
            }
            if starts.is_empty() {
                starts.extend(text.char_indices().map(|(at, _)| at));
                starts.push(text.len());
                #[cfg(test)]
                VERTICAL_MARK_WORK.with(|c| c.set(c.get() + starts.len()));
            }
            let at = |index: usize| starts[index.min(starts.len() - 1)];
            let offset = g.char_offset as usize;
            let first = offset.saturating_sub(base_offset);
            let cluster = &text[at(first)..at(first + usize::from(g.char_len))];
            #[cfg(test)]
            VERTICAL_MARK_WORK.with(|c| c.set(c.get() + usize::from(g.char_len)));
            let found: Vec<Glyph> = if upright {
                let mut each = Vec::new();
                for (i, (from, c)) in cluster.char_indices().enumerate() {
                    let one = &cluster[from..from + c.len_utf8()];
                    each.extend(self.shape_run_again(one, size, true, &mark_style, offset + i));
                }
                each
            } else {
                // 字体が横では合字にしないときは、何個かの字形になる。それぞれを回せば線はつながる。
                self.shape_run_again(cluster, size, false, &mark_style, offset)
            };
            if found.is_empty() || found.iter().any(|f| f.glyph_id == 0) {
                set.push(g);
                continue;
            }
            set.extend(found.into_iter().map(|mut f| {
                if !upright {
                    f.marks.set_turned(true);
                    f.flags.set_centred_across(true);
                }
                f
            }));
        }
        *glyphs = set;
    }

    /// 面の `vert`・`vrt2` の置き換え。面ごとに 1 度だけ読む。
    fn vertical_forms(&mut self, id: fontdb::ID) -> Arc<VerticalForms> {
        let fs = &mut *self.fs;
        self.vertical_forms
            .entry(id)
            .or_insert_with(|| Arc::new(crate::fonts::vertical_forms_of(fs, id)))
            .clone()
    }

    /// 向きのある記号（`is_oriented_mark`）を立てるか回すかを決める。字体に縦用の字形があるかでは
    /// なく、選ばれた字形が縦用か（`vert` の置き換えの結果か）で見る。欧文の区間では、字体の `locl`
    /// が `…` を欧文用の横の字形に替え、その字形には `vert` が掛からない。
    fn stand_or_turn(&mut self, g: &mut Glyph, size: f32, upright: bool) {
        let forms = self.vertical_forms(g.font_id);
        let plain = self.cmap_glyph(g.font_id, g.ch);
        let vertical = forms.is_vertical(g.glyph_id, plain);
        if rotate_in_vertical(g.ch) {
            // もともと回す字（`⋯`・`＝`）は、縦用の字形を回すと横に戻るので、横の字形を回す。
            if vertical {
                if let Some(plain) = plain {
                    g.glyph_id = plain;
                }
            }
            g.marks.set_turned(true);
            g.flags.set_centred_across(true);
        } else if !vertical {
            // 欧文用に替わった字形なら、字体の字の縦用の字形を使う。
            match plain.and_then(|plain| forms.substitute(plain)) {
                Some(found) => {
                    g.glyph_id = found;
                    if let Some(advance) = crate::fonts::advance_of(self.fs, g.font_id, found) {
                        g.advance = advance * size;
                    }
                }
                None if !upright => {
                    g.marks.set_turned(true);
                    g.flags.set_centred_across(true);
                }
                None => {}
            }
        }
    }

    /// 整形した字を、向きを変えて引き直す。同じ字の 2 度の整形が、整形の余地を 2 重に引かない。
    fn shape_run_again(
        &mut self,
        text: &str,
        size: f32,
        vertical: bool,
        style: &ShapeStyle,
        base_offset: usize,
    ) -> Vec<Glyph> {
        let before = self.native.remaining();
        let glyphs = self.shape_run(text, size, vertical, style, base_offset);
        self.native.restore_remaining(before);
        glyphs
    }

    /// 整形した字を、同じ指定で組み直し、塗りを付ける。
    pub(super) fn shape_again(
        &mut self,
        text: &str,
        size: f32,
        vertical: bool,
        style: &RunStyle,
        base_offset: usize,
    ) -> Vec<Glyph> {
        let mut glyphs = self.shape_run_again(text, size, vertical, &style.shape, base_offset);
        paint(&mut glyphs, style);
        glyphs
    }

    /// Shape a 縦中横 run, shrinking the font if it exceeds the cell.
    pub(super) fn shape_tcy(
        &mut self,
        text: &str,
        size: f32,
        style: &RunStyle,
        base_offset: usize,
    ) -> Item {
        let before = self.native.remaining();
        let mut glyphs = self.shape(text, size, false, style, base_offset);
        let total: f32 = glyphs.iter().map(|g| g.advance).sum();
        if let Some(fitted) = tcy_fitted_size(size, total) {
            // 組み直すときは、1 度目の結果を使わないので、1 度目が引いた余地を戻して、2 度目だけを数える
            // （同じ字の 2 度の整形が余地を 2 重に引かない）。
            self.native.restore_remaining(before);
            glyphs = self.shape(text, fitted, false, style, base_offset);
        }
        Item::Tcy { glyphs, cell: size }
    }
}

/// 字形が持つ装飾。
type Deco = Option<Arc<GlyphDeco>>;

/// `text` のバイト位置（末尾を含む）ごとの、その位置より前に始まる字の数と、全体の字の数。
fn char_positions(text: &str) -> (Vec<u32>, usize) {
    let mut positions = Vec::with_capacity(text.len() + 1);
    let mut count = 0u32;
    for c in text.chars() {
        positions.push(count);
        count += 1;
        positions.extend(std::iter::repeat_n(count, c.len_utf8() - 1));
    }
    positions.push(count);
    (positions, count as usize)
}

/// 整形した字形に塗りを付ける。同じ装飾を分け合う字形は、塗った後も 1 つの `GlyphDeco` を分け合う。
fn paint(glyphs: &mut [Glyph], style: &RunStyle) {
    let paint = &style.paint;
    // 直近に塗った装飾（塗る前と塗った後）の 2 件。区間の装飾は圏点の有無の 2 通りで、空白の字形を
    // はさんで入れ替わる。
    let mut recent: [Option<(Deco, Deco)>; 2] = [None, None];
    let mut effects = PaintedEffects::default();
    for g in glyphs {
        g.color = paint.color;
        g.z_index = paint.z_index;
        effects.apply(&mut g.effects, g.font_size, paint);
        let same = |(from, _): &(Deco, Deco)| {
            from.as_ref().map(Arc::as_ptr) == g.deco.as_ref().map(Arc::as_ptr)
        };
        g.deco = match recent.iter().flatten().find(|entry| same(entry)) {
            Some((_, to)) => to.clone(),
            None => {
                let to = painted_deco(g.deco.as_deref(), style);
                recent.swap(0, 1);
                recent[0] = Some((g.deco.take(), to.clone()));
                to
            }
        };
    }
}

/// 線と塗りの印を字形の装飾に足す。同じ装飾と大きさの字は、1 つの割り当てを分け合う。
#[derive(Default)]
struct PaintedEffects {
    /// 直近に作った（足す前、字の大きさのビット、足した後）。
    recent: Option<(Option<Arc<DisplayEffects>>, u32, Arc<DisplayEffects>)>,
}

impl PaintedEffects {
    fn apply(&mut self, effects: &mut Option<Arc<DisplayEffects>>, size: f32, paint: &PaintStyle) {
        if paint.stroke.is_none() && !paint.own_fill && paint.faded == 0 {
            return;
        }
        let size_bits = size.to_bits();
        if let Some((from, bits, to)) = &self.recent {
            if *bits == size_bits
                && from.as_ref().map(Arc::as_ptr) == effects.as_ref().map(Arc::as_ptr)
            {
                *effects = Some(to.clone());
                return;
            }
        }
        let mut made = effects.as_deref().cloned().unwrap_or_default();
        made.paint_faded = paint.faded;
        if paint.own_fill {
            made.paint_marks |= PaintMarks::OWN_FILL;
        }
        if let Some((mut stroke, current)) = paint.stroke {
            // 1 em を超える線は、字が読めなくなるだけなので切る。
            stroke.width = stroke.width.min(size);
            made.stroke = Some(stroke);
            if current {
                made.paint_marks |= PaintMarks::CURRENT_STROKE;
            }
        }
        let made = Arc::new(made);
        self.recent = Some((effects.take(), size_bits, made.clone()));
        *effects = Some(made);
    }
}

/// 整形が決めた装飾（圏点と基準線のずれ）に、塗りの装飾を足す。
fn painted_deco(shaped: Option<&GlyphDeco>, style: &RunStyle) -> Option<Arc<GlyphDeco>> {
    let paint = &style.paint;
    let mut deco = shaped.cloned().unwrap_or_default();
    deco.link = paint.link.clone();
    deco.link_plain = paint.link_plain && paint.link.is_some();
    deco.underline = paint.underline;
    deco.overline = paint.overline;
    deco.line_through = paint.line_through;
    deco.background = paint.background;
    deco.decoration_style = paint.decoration_style;
    deco.decoration_color = paint.decoration_color;
    deco.decoration_thickness = paint.decoration_thickness;
    // 下線もリンクも無い字は、位置と側を持たない（縦書きの上線の側も、下線のある字だけが見る）。
    deco.underline_place = if paint.underline || paint.link.is_some() {
        paint.underline_place
    } else {
        Default::default()
    };
    let lined = paint.underline || paint.overline || paint.line_through || paint.link.is_some();
    deco.text_color = (lined && paint.color != paint.text_color).then_some(paint.text_color);
    if let Some(mark) = &mut deco.emphasis {
        // 圏点は、下線・背景・リンクを持たない。
        mark.color = style.shape.emphasis_color.unwrap_or(paint.text_color);
        mark.z_index = paint.z_index;
        // 圏点は `text-emphasis-color` で塗る。線は字と同じ指定で付く。
        let lined = PaintStyle {
            own_fill: false,
            ..paint.clone()
        };
        PaintedEffects::default().apply(&mut mark.effects, mark.font_size, &lined);
        let of_mark = GlyphDeco {
            decoration_style: paint.decoration_style,
            decoration_color: paint.decoration_color,
            decoration_thickness: paint.decoration_thickness,
            baseline_shift: style.shape.baseline_shift,
            ..GlyphDeco::default()
        };
        mark.deco = (!of_mark.is_default()).then(|| Arc::new(of_mark));
    }
    (!deco.is_default()).then(|| Arc::new(deco))
}

/// 縦中横が 1 マスに収まらないときに縮めて組み直す大きさ。縮めるほどの幅でない、または求めた大きさが
/// 0・無限・非数になる（字形の幅が無限になる字体）ときは `None` で、組み直さない。大きさ 0 や無限の
/// ままでは、字形の寸法も位置も意味を持たなくなるので、通常の数のときだけ組み直す。
fn tcy_fitted_size(size: f32, total: f32) -> Option<f32> {
    // 非数との比べは偽になるので、`total` が非数でも組み直さない。
    let fitted = (total > size).then_some(size * size / total)?;
    fitted.is_normal().then_some(fitted)
}

/// ダッシュ（U+2012〜U+2015）。2 倍・3 倍の長さのダッシュ（U+2E3A・U+2E3B）は、UAX #50 の `R` で
/// もとから横倒しになる。
pub(super) fn is_dash(c: char) -> bool {
    matches!(c, '\u{2012}'..='\u{2015}')
}

/// ダッシュのほかの、向きのある記号。リーダー（`‥…⋯`）、ダッシュの代わりに並べる罫線（`─━`）、
/// 全角の `＝`、UAX #50 の `Tr`（縦用の字形が無ければ回す字。括弧、`〜～`、`ー`、`：；` など）。
fn is_oriented_mark(c: char) -> bool {
    matches!(
        c,
        '\u{2025}'
            | '\u{2026}'
            | '\u{22ef}'
            | '\u{2500}'
            | '\u{2501}'
            | '\u{2329}'..='\u{232a}'
            | '\u{3008}'..='\u{3011}'
            | '\u{3014}'..='\u{301f}'
            | '\u{3030}'
            | '\u{30a0}'
            | '\u{30fc}'
            | '\u{fe59}'..='\u{fe5e}'
            | '\u{ff08}'..='\u{ff09}'
            | '\u{ff1a}'..='\u{ff1b}'
            | '\u{ff1d}'
            | '\u{ff3b}'
            | '\u{ff3d}'
            | '\u{ff3f}'
            | '\u{ff5b}'..='\u{ff60}'
            | '\u{ffe3}'
    )
}

#[cfg(test)]
thread_local! {
    /// 縦組みのダッシュと省略記号を直すのに、調べた字の数。長さに比例することを確かめる。
    pub(crate) static VERTICAL_MARK_WORK: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// JIS X 4051 の約物か。圏点（傍点）は約物には付けない。
///
/// 約物の分類のうち、始め括弧類・終わり括弧類・ハイフン類・区切り約物・中点類・句点類・読点類と、
/// 分離禁止の字（ダッシュ・三点リーダー・二点リーダー）を約物とする。全角の字のほか、欧文の
/// 同じ働きの字（`( ) [ ] { } " ' - , . : ; ! ?` など）も含める。
/// 前置・後置の省略記号（`¥`・`％`・`°` など）、長音符（`ー`）、繰り返し記号（`々`・`ゝ`）は、
/// 約物ではなく文字として扱うので含めない。
pub(super) fn is_yakumono(c: char) -> bool {
    matches!(
        c,
        // 始め括弧類
        '(' | '[' | '{' | '‘' | '“' | '（' | '［' | '｛' | '〔' | '〈' | '《' | '「' | '『' | '【'
            | '〖' | '〘' | '〝' | '｟' | '«' | '‹'
            // 終わり括弧類
            | ')' | ']' | '}' | '’' | '”' | '）' | '］' | '｝' | '〕' | '〉' | '》' | '」' | '』'
            | '】' | '〗' | '〙' | '〟' | '｠' | '»' | '›'
            // 引用符（上下で同じ字）
            | '"' | '\''
            // ハイフン類
            | '-' | '‐' | '‑' | '‒' | '–' | '゠' | '〜' | '～'
            // 区切り約物
            | '!' | '?' | '！' | '？' | '‼' | '⁇' | '⁈' | '⁉'
            // 中点類
            | '・' | '･' | ':' | ';' | '：' | '；'
            // 句点類
            | '。' | '．' | '｡' | '.'
            // 読点類
            | '、' | '，' | '､' | ','
            // 分離禁止の字（ダッシュ・リーダー）
            | '—' | '―' | '…' | '‥'
    )
}

// このスレッドで整形を呼んだ回数。
#[cfg(test)]
thread_local! {
    pub(crate) static SHAPE_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// `rest` の先頭のまとまりが、前進幅 0 の字形を 0 のまま置くか。まとまりに前進幅のある字形がある
/// （記号は親の字に重ねる）か、最初の字が結合文字（NSM）か書式の字（BN）。
fn keeps_zero_advance(text: &str, rest: &[RawGlyph]) -> bool {
    let Some(start) = rest.first().map(|g| g.start) else {
        return false;
    };
    rest.iter()
        .take_while(|g| g.start == start)
        .any(|g| g.w > 0.0)
        || text
            .get(start..)
            .and_then(|tail| tail.chars().next())
            .is_some_and(|c| {
                matches!(
                    unicode_bidi::bidi_class(c),
                    unicode_bidi::BidiClass::NSM | unicode_bidi::BidiClass::BN
                )
            })
}

/// 横の送りを詰める機能。縦の区間には掛けない。
const HORIZONTAL_FEATURES: [&str; 4] = ["palt", "halt", "chws", "pwid"];

#[cfg(test)]
thread_local! {
    /// 分けて整形した所の約物を詰めるために見た字形の数の合計（テストだけ）。
    pub(crate) static TIGHTEN_VISITED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// 本が、その向きで約物を詰める字体の機能を指定したか。
pub(super) fn narrowed_by_font(style: &ShapeStyle, vertical: bool) -> bool {
    let narrowing: &[&str] = if vertical {
        &["vpal", "vhal", "vchw"]
    } else {
        &HORIZONTAL_FEATURES
    };
    style
        .font_features
        .iter()
        .any(|(tag, value)| *value != 0 && narrowing.contains(&tag.as_str()))
}

/// 縦の送りと上下のずれを変える機能。横向きの整形には掛けない。
const VERTICAL_FEATURES: [&str; 4] = ["vpal", "vhal", "vkrn", "vchw"];

/// 縦の機能が、立てる字 1 つに足す差（画素、y は上が正）。
#[derive(Clone, Copy)]
struct UprightDelta {
    advance: f32,
    x: f32,
    y: f32,
}

/// 立てる字の差を画面の位置に足す。記号は親の字と同じだけ動かす。`stand_upright_offsets` は記号を
/// 親の字の縦の送りの分だけ右へ移すが、親の字の幅は縦の送りの差では変わらないので、その分は戻す。
fn shift_upright(glyphs: &mut [Glyph], shifts: &HashMap<(u32, fontdb::ID, u16), UprightDelta>) {
    if shifts.is_empty() {
        return;
    }
    // 直前の親の字のまとまりと、その字の差。
    let mut base: (u32, Option<UprightDelta>) = (u32::MAX, None);
    for g in glyphs {
        if g.rotated_in_vertical() {
            continue;
        }
        let (right, up) = if g.advance > 0.0 {
            let delta = shifts.get(&(g.char_offset, g.font_id, g.glyph_id)).copied();
            base = (g.char_offset, delta);
            delta.map_or((0.0, 0.0), |d| (d.x, d.y))
        } else if base.0 == g.char_offset {
            base.1.map_or((0.0, 0.0), |d| (d.x - d.advance, d.y))
        } else {
            (0.0, 0.0)
        };
        let [x, y] = offset_units(right, -up);
        g.offset = [g.offset[0].saturating_add(x), g.offset[1].saturating_add(y)];
    }
}

/// 画素のずれを、`Glyph::offset` の 1/64 画素にする。範囲（±511 画素ほど）の外は端に丸める。
fn offset_units(x: f32, y: f32) -> [i16; 2] {
    // `as` は範囲の外を端の値にする。
    [(x * 64.0).round() as i16, (y * 64.0).round() as i16]
}

/// 縦組みで立てる字のずれを、画面の向きに直す。整形は横に並べた行として返すので、立てる字のずれ
/// （`palt` などが横の送りと組で返す分）は縦の字には使わない。記号は親の字の下でなく親の字の上に重ねる
/// ので、親の字の後ろから測ったずれを、親の字の前進幅の分だけ上と右へ移す。親の字のずれは使わないので、
/// その分は記号からも引く。横倒しの字は、描くときに回すのでそのまま。
fn stand_upright_offsets(glyphs: &mut [Glyph]) {
    // 直前の親の字のまとまり、前進幅、整形が返したずれ。
    let mut base = (u32::MAX, 0.0, [0, 0]);
    for g in glyphs {
        if g.advance > 0.0 {
            base = (g.char_offset, g.advance, g.offset);
            if !g.rotated_in_vertical() {
                g.offset = [0, 0];
            }
        } else if base.0 == g.char_offset && !g.rotated_in_vertical() {
            let [right, up] = offset_units(base.1, -base.1);
            let [x, y] = base.2;
            g.offset = [
                g.offset[0].saturating_sub(x).saturating_add(right),
                g.offset[1].saturating_sub(y).saturating_add(up),
            ];
        }
    }
}

#[cfg(test)]
mod upright_mark_tests {
    use super::{stand_upright_offsets, Glyph};

    fn glyph(ch: char, char_offset: u32, advance: f32) -> Glyph {
        Glyph {
            font_id: fontdb::ID::dummy(),
            glyph_id: 1,
            font_size: 20.0,
            weight: fontdb::Weight(400),
            flags: crate::fonts::GlyphFlags::empty(),
            advance,
            color: [0, 0, 0, 255],
            deco: None,
            char_offset,
            char_len: 1,
            ch,
            marks: Default::default(),
            level: 0,
            wrap: crate::layout::word_joins::WordWrap::Normal,
            offset: [-64, 0],
            effects: None,
            z_index: 0,
        }
    }

    /// 縦組みで立てる字はずれを使わず、記号は親の字の前進幅の分だけ上と右へ移して親の字のずれを引く。
    /// 横倒しの字と、別の字の前進幅の無い字形はそのまま。
    #[test]
    fn a_mark_of_an_upright_glyph_moves_back_over_its_base() {
        let mut glyphs = [
            glyph('あ', 0, 20.0),
            glyph('あ', 0, 0.0),
            glyph('a', 1, 10.0),
            glyph('a', 1, 0.0),
            glyph('\u{200d}', 2, 0.0),
        ];
        glyphs[1].offset = [-64 * 3, 32];
        stand_upright_offsets(&mut glyphs);
        let offsets = glyphs.map(|g| g.offset);
        assert_eq!(
            offsets,
            [
                [0, 0],
                [-64 * 2 + 20 * 64, 32 - 20 * 64],
                [-64, 0],
                [-64, 0],
                [-64, 0]
            ]
        );
    }

    /// 字体の詰めの機能で組の片方がもう狭い所は、重ねて詰めない。
    #[test]
    fn punctuation_that_the_font_already_narrowed_is_not_narrowed_again() {
        let advances = |by_font| {
            let mut glyphs = [glyph('」', 0, 20.0), glyph('「', 1, 10.0)];
            crate::layout::tighten_yakumono(&mut glyphs, by_font, |_| true);
            glyphs.map(|g| g.advance)
        };
        assert_eq!(advances(false), [10.0, 10.0]);
        assert_eq!(advances(true), [20.0, 10.0]);
    }

    /// 式を縮めるときは、描く位置のずれも同じ倍率にする。
    #[test]
    fn scaling_a_glyph_scales_its_offset() {
        let mut g = glyph('a', 0, 10.0);
        g.offset = [-64, 32];
        g.scale(0.5);
        assert_eq!((g.font_size, g.advance, g.offset), (10.0, 5.0, [-32, 16]));
    }
}

#[cfg(test)]
mod tcy_fitted_size_tests {
    use super::tcy_fitted_size;

    #[test]
    fn a_width_that_fits_is_not_shaped_again() {
        assert_eq!(tcy_fitted_size(20.0, 20.0), None);
        assert_eq!(tcy_fitted_size(20.0, 10.0), None);
        assert_eq!(tcy_fitted_size(20.0, f32::NAN), None);
    }

    #[test]
    fn a_wide_run_is_shrunk_into_the_cell() {
        assert_eq!(tcy_fitted_size(20.0, 40.0), Some(10.0));
    }

    #[test]
    fn a_width_that_gives_a_size_of_zero_is_not_shaped_again() {
        // 幅が無限なら縮めた大きさは 0 になり、0 では組めない。
        assert_eq!(tcy_fitted_size(21.0, f32::INFINITY), None);
        assert_eq!(tcy_fitted_size(1e-30, 1.0), None);
    }
}

/// 前の字と同じ字体で組む字（空白、結合文字、異体字セレクタ、見えない書式の字）。
fn follows_previous(c: char) -> bool {
    use unicode_script::UnicodeScript as _;
    c.is_whitespace()
        || c.script() == unicode_script::Script::Inherited
        || crate::speech::is_default_ignorable(c)
}

/// `latin_font_family` で組む「欧文」の字。ラテン・ギリシャ・キリルの字と ASCII の数字・記号は
/// いつも欧文。ほかの共通の字（記号・約物・通貨など）は、East Asian Width が狭い・中立なら欧文、
/// あいまいなら言語が漢字の地域を持たないとき（`cjk` が偽）だけ欧文、広い・全角なら和文。
/// 全角の英数字の区画とローマ数字の記号は和文。
fn is_latin_setting_char(c: char, cjk: bool) -> bool {
    use east_asian_width::{width, Width};
    use unicode_script::{Script, UnicodeScript as _};
    if c.is_ascii() {
        return c.is_ascii_graphic();
    }
    if matches!(u32::from(c), 0x2160..=0x218f | 0xff00..=0xffef) {
        return false;
    }
    match c.script() {
        Script::Latin | Script::Greek | Script::Cyrillic => true,
        Script::Common => match width(c) {
            Width::Narrow => true,
            Width::Ambiguous => !cjk,
            Width::Wide => false,
        },
        _ => false,
    }
}

#[cfg(test)]
mod latin_char_tests {
    use super::{follows_previous, is_latin_setting_char};

    #[test]
    fn what_counts_as_latin_text() {
        for c in ['a', 'Z', '0', '!', '~', 'é', 'α', 'Я'] {
            assert!(is_latin_setting_char(c, true), "{c:?}");
        }
        for c in ['あ', '漢', '。', '、', 'Ａ', '１', 'Ⅰ', '・', '｡', '☕'] {
            assert!(!is_latin_setting_char(c, false), "{c:?}");
        }
        // 狭い・中立の共通の字は、言語に依らず欧文。
        for c in ['£', '¥', '©', '«', '»', '„', '‚', '‹', '›'] {
            assert!(is_latin_setting_char(c, true), "{c:?}");
        }
        for c in [
            '“', '”', '‘', '’', '—', '―', '‥', '…', '–', '•', '†', '°', '±', '×', '€', '¿', '¡',
        ] {
            assert!(!is_latin_setting_char(c, true), "{c:?}");
            assert!(is_latin_setting_char(c, false), "{c:?}");
        }
        for c in [
            ' ',
            '\u{3000}',
            '\u{301}',
            '\u{e0100}',
            '\u{200d}',
            '\u{200b}',
            '\u{2060}',
            '\u{ad}',
            '\u{200e}',
            '\u{2066}',
        ] {
            assert!(follows_previous(c), "{c:?}");
        }
    }
}

#[cfg(test)]
mod char_position_tests {
    #[test]
    fn a_byte_position_gives_the_number_of_characters_that_start_before_it() {
        let text = "aあ𠀋b";
        let (positions, count) = super::char_positions(text);
        assert_eq!(count, 4);
        assert_eq!(positions.len(), text.len() + 1);
        for (byte, &number) in positions.iter().enumerate() {
            let before = text.char_indices().filter(|&(at, _)| at < byte).count();
            assert_eq!(number as usize, before, "{byte}");
        }
    }
}

#[cfg(test)]
mod chapter_measure_tests {
    use super::*;

    /// 前の章が量りの上限を使い切っても、次の章の答えは変わらない。
    #[test]
    fn a_new_chapter_starts_with_the_whole_measure_budget() {
        let mut fs = FontSystem::new();
        fs.db_mut()
            .load_font_data(include_bytes!("../../tests/fonts/HayateTestCff.otf").to_vec());
        let id = fs.db().faces().last().unwrap().id;
        let data = include_bytes!("../../tests/fonts/HayateTestCff.otf");
        let glyph = swash::FontRef::from_index(data, 0)
            .unwrap()
            .charmap()
            .map('A');
        let mut shaper = Shaper::new(&mut fs);
        let first = shaper.glyph_ink(id, glyph);
        assert!(first.is_some());
        shaper.forget_measures();
        shaper.cff_meter.spend_all();
        assert!(!shaper.bounds_spent);
        assert_eq!(shaper.glyph_ink(id, glyph), None);
        // 上限で量れなかった数式の字は、知らせる。
        assert!(shaper.bounds_spent);
        shaper.forget_measures();
        assert_eq!(shaper.glyph_ink(id, glyph), first);
    }
}
