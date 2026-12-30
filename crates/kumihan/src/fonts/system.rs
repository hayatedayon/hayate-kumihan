//! 字体の一覧（`fontdb::Database`）と、読み込んだ面。
//!
//! システムの字体は、一覧には面の名前とファイルの場所だけを持ち、面の中身は組むときに読み込む。
//! ファイルを読み込む（メモリに写す）場所は、`map_font_file` の 1 つだけ。字形の描画も、
//! SVG の中の文字の字体も、この関数が写したものを共有する。

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::Arc;

use fontdb::{Database, Source, ID};

/// 面の中身。ファイルから写したものも、バイト列のものも、同じ型で持つ。
pub(crate) type FontBytes = Arc<dyn AsRef<[u8]> + Send + Sync>;

/// ファイルをメモリに写す（システムの字体のファイルを読む、このクレートで唯一の場所）。
///
/// 字体のファイルは、利用者の機械の中の、信頼してよい入力で、本の中のものではない。
/// 写したままのメモリを読むので、ほかのプロセスが同じファイルを書き換えると、読む値が変わる
/// （字体が壊れて見えるだけで、解析は範囲を調べて読むので落ちない）。写している間にファイルが
/// 縮められると、写した範囲の外を読んだときに、プロセスが SIGBUS で終わりうる。字体のフォルダは
/// 信頼できるものだけにする前提で、この関数は縮みを防がない。
#[allow(unsafe_code)]
pub(crate) fn map_font_file(path: &std::path::Path) -> std::io::Result<FontBytes> {
    let file = std::fs::File::open(path)?;
    // SAFETY: 写すのは、システムの字体のファイル（利用者の機械の、本の外のもの）だけ。
    // 写した領域は、読むだけで、書かない。
    let mmap = unsafe { memmap2::Mmap::map(&file) }?;
    Ok(Arc::new(mmap))
}

/// 読み込んだ面。
pub(crate) struct Font {
    data: FontBytes,
    index: u32,
    /// 可変の字体の `wght` 軸の範囲（軸が無ければ `None`）。
    weight_axis: Option<(f32, f32)>,
    /// 初めて読むときにほどく本の面の、字体が持つ太さと傾き（[`FontSystem::traits`]）。
    traits: Option<(u16, bool)>,
}

/// 太さと、傾いた面か。
fn traits_of(info: &fontdb::FaceInfo) -> (u16, bool) {
    (info.weight.0, info.style != fontdb::Style::Normal)
}

impl Font {
    /// 字体のファイルの中身（集まりのときは、集まり全体）。
    pub(crate) fn data(&self) -> &[u8] {
        (*self.data).as_ref()
    }

    /// 同じ中身を指す、持ち回せる参照。
    pub(crate) fn shared(&self) -> FontBytes {
        Arc::clone(&self.data)
    }

    /// 太さの軸の範囲。
    pub(crate) fn weight_axis(&self) -> Option<(f32, f32)> {
        self.weight_axis
    }

    /// 字体の集まりの中の、この面の番号。
    pub(crate) fn index(&self) -> u32 {
        self.index
    }
}

/// 整形に使う面（太さの軸を、指定の太さに合わせたもの）。
pub(crate) struct Face {
    pub(crate) id: ID,
    pub(crate) font: harfrust::Font,
    pub(crate) units_per_em: f32,
    pub(crate) italic_or_oblique: bool,
    /// 本の字体の面。
    pub(crate) book: bool,
    /// 作った整形計画（文字種・向き・言語・機能ごと）。覚える数に上限がある（`PLAN_LIMIT`）。
    plans: std::sync::Mutex<Vec<Arc<harfrust::ShapePlan>>>,
}

/// 面ごとに覚える整形計画の数の上限。超えたら、いちばん古いものを捨てる。
const PLAN_LIMIT: usize = 16;

impl Face {
    /// 文字種・向き・言語・機能に合う整形計画。無ければ作って覚える。
    pub(crate) fn plan(
        &self,
        direction: harfrust::Direction,
        script: Option<harfrust::Script>,
        language: Option<&harfrust::Language>,
        features: &[harfrust::Feature],
    ) -> Arc<harfrust::ShapePlan> {
        let key = harfrust::ShapePlanKey::new(&self.font, script, direction)
            .language(language)
            .features(features);
        let mut plans = self
            .plans
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(plan) = plans.iter().find(|plan| key.matches(plan)) {
            return Arc::clone(plan);
        }
        let plan = Arc::new(harfrust::ShapePlan::new(
            &self.font, direction, script, language, features,
        ));
        if plans.len() >= PLAN_LIMIT {
            plans.remove(0);
        }
        plans.push(Arc::clone(&plan));
        plan
    }

    #[cfg(test)]
    pub(crate) fn plan_count(&self) -> usize {
        self.plans.lock().map_or(0, |plans| plans.len())
    }
}

/// 面の番号と太さだけを鍵にする表。鍵は字体の一覧が振る番号で、本や利用者の値は入らないので、
/// 衝突させにくい重いハッシュは要らない。語ごとに引く。
type IdMap<K, V> = HashMap<K, V, BuildHasherDefault<IdHasher>>;

#[derive(Default)]
struct IdHasher(u64);

impl Hasher for IdHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.write_u64(u64::from(b));
        }
    }

    fn write_u16(&mut self, n: u16) {
        self.write_u64(u64::from(n));
    }

    fn write_u32(&mut self, n: u32) {
        self.write_u64(u64::from(n));
    }

    fn write_u64(&mut self, n: u64) {
        self.0 = (self.0.rotate_left(5) ^ n).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
}

/// 整形に使う面を覚える数の上限。超えたら覚えを捨てて、また作る。
const FACE_LIMIT: usize = 512;

/// 字体の一覧と、漢字の代わりの字体を選ぶ地域と、読み込んだ面。
pub(crate) struct FontSystem {
    /// 漢字の代わりの字体を選ぶ地域（OS の言語の主な言語から決め、決まらなければ日本）。作業用の
    /// `FontSystem` を作り直すときは、この地域を渡す。
    han: crate::font_order::HanForm,
    /// 代わりの字体の表を引く OS。動いている OS（`Os::HOST`）で、試験だけが替える。
    os: crate::font_order::Os,
    db: Database,
    fonts: IdMap<ID, Option<Arc<Font>>>,
    faces: IdMap<(ID, u16), Option<Arc<Face>>>,
    /// OS の数学用の字体の引きの答え（`layout/shaper.rs`）。字体を足し引きしたら捨てる。
    pub(crate) math_system: Option<Option<(Arc<str>, crate::layout::MathMetrics)>>,
    /// 代わりの字体の探し方で、指定ごとに覚える面の並べ方。
    pub(crate) matches: crate::font_order::MatchCache,
    /// 面が決まった字を持つか（`svg` の字の家族を引く問い）。字は数十通りなので、面の数の数十倍まで。
    probes: std::collections::HashMap<(ID, char), bool>,
    /// 本の字体の面が持つ太さと、可変の字体の `wght` 軸の範囲。
    book_weights: IdMap<ID, Option<BookWeight>>,
}

/// 字体が持つ太さと、可変の字体の `wght` 軸の範囲。
type BookWeight = (u16, Option<(u16, u16)>);

impl FontSystem {
    pub(crate) fn new_with_locale_and_db(locale: String, db: Database) -> Self {
        let han = crate::font_order::HanForm::of_language(&locale)
            .unwrap_or(crate::font_order::HanForm::DEFAULT);
        Self::new_with_han_and_db(han, db)
    }

    /// 地域を決めて作る（作業用の `FontSystem`、字体を外したあとの作り直し）。
    pub(crate) fn new_with_han_and_db(han: crate::font_order::HanForm, db: Database) -> Self {
        Self {
            han,
            os: crate::font_order::Os::HOST,
            db,
            fonts: IdMap::default(),
            faces: IdMap::default(),
            math_system: None,
            matches: crate::font_order::MatchCache::default(),
            probes: std::collections::HashMap::new(),
            book_weights: IdMap::default(),
        }
    }

    /// この機械のシステムの字体を読み込んだ字体の一覧（試験用）。
    #[cfg(test)]
    pub(crate) fn new() -> Self {
        let (locale, db) = system_locale_and_db();
        Self::new_with_locale_and_db(locale, db)
    }

    /// 代わりの字体の表を、動いている OS のものでなく `os` のものにする（試験用）。どの OS で動かしても、
    /// 同じ表で整形した控えと比べるために使う。
    #[cfg(test)]
    pub(crate) fn with_os(mut self, os: crate::font_order::Os) -> Self {
        self.os = os;
        self
    }

    /// 読み込んだ面と、代わりの字体の並べ方を手放す。どちらも、次に使うときに作り直す。
    /// 返り値は、手放した物を落とす所を呼び出し側が選ぶためのもの。
    pub(crate) fn release(&mut self) -> impl Sized {
        (
            std::mem::take(&mut self.fonts),
            std::mem::take(&mut self.faces),
            std::mem::take(&mut self.matches),
            std::mem::take(&mut self.probes),
            std::mem::take(&mut self.book_weights),
        )
    }

    pub(crate) fn db(&self) -> &Database {
        &self.db
    }

    pub(crate) fn db_mut(&mut self) -> &mut Database {
        // 面が増えたり減ったりすると、覚えた並べ方は古くなる。
        self.matches.clear();
        self.math_system = None;
        self.probes.clear();
        self.book_weights.clear();
        &mut self.db
    }

    /// `word` を組む字体の候補を、使う順に返す（`font_order::candidates` と同じで、指定ごとの並べ方を覚える）。
    pub(crate) fn candidates(
        &mut self,
        extra_forbidden: &[&str],
        han: crate::font_order::HanForm,
        request: &crate::font_order::Request<'_>,
        scripts: &[unicode_script::Script],
        word: &str,
    ) -> crate::font_order::Order {
        crate::font_order::candidates_cached(
            &mut self.matches,
            &self.db,
            self.os,
            extra_forbidden,
            han,
            request,
            scripts,
            word,
        )
    }

    /// 面が決まった字 `c` を持つか。同じ問いは、字体の一覧が変わるまで 1 度だけ読む。
    pub(crate) fn probe_has(&mut self, id: ID, c: char) -> bool {
        let db = &self.db;
        *self
            .probes
            .entry((id, c))
            .or_insert_with(|| crate::fonts::face_has_char(db, id, c))
    }

    #[cfg(test)]
    pub(crate) fn probe_count(&self) -> usize {
        self.probes.len()
    }

    /// 代わりの字体と明朝の表を引く OS。
    pub(crate) fn os(&self) -> crate::font_order::Os {
        self.os
    }

    /// 漢字の代わりの字体を選ぶ地域。
    pub(crate) fn han(&self) -> crate::font_order::HanForm {
        self.han
    }

    #[cfg(test)]
    pub(crate) fn face_count(&self) -> usize {
        self.faces.len()
    }

    /// 面を読み込む。一覧に無い面、ファイルを読めない面、字体として読めない面は `None`。
    /// 一度読み込んだ面は、同じものを返す（読み込めなかった結果も覚える）。
    pub(crate) fn get_font(&mut self, id: ID) -> Option<Arc<Font>> {
        let info = self.db.face(id)?;
        if let Some(found) = self.fonts.get(&id) {
            return found.clone();
        }
        let index = info.index;
        let read_late = crate::fonts::is_read_late(info);
        let data: Option<FontBytes> = match &info.source {
            Source::Binary(data) => Some(Arc::clone(data)),
            Source::SharedFile(_, data) => Some(Arc::clone(data)),
            Source::File(path) => map_font_file(path).ok(),
        };
        let font = data.and_then(|data| {
            // 字体として読めないものは、候補から外す。
            use skrifa::MetadataProvider as _;
            let font = skrifa::FontRef::from_index((*data).as_ref(), index).ok()?;
            let weight_axis = font
                .axes()
                .iter()
                .find(|axis| axis.tag() == skrifa::raw::types::Tag::new(b"wght"))
                .map(|axis| (axis.min_value(), axis.max_value()));
            // すぐほどく面と同じ読み方で、太さと傾きを読む。
            let traits = read_late
                .then(|| {
                    let mut scratch = Database::new();
                    let ids = scratch.load_font_source(Source::Binary(Arc::clone(&data)));
                    scratch.face(*ids.first()?).map(traits_of)
                })
                .flatten();
            Some(Arc::new(Font {
                data,
                index,
                weight_axis,
                traits,
            }))
        });
        self.fonts.insert(id, font.clone());
        font
    }
}

impl FontSystem {
    /// 面の太さと、傾いた面か。字体の中身が持つ値で、宣言の値ではない。初めて読むときにほどく面は、
    /// ここでほどく。読めない面は `None`。
    /// 本の字体の面 `id` を引く太さ。可変の字体は要求を軸の範囲に収め、ほかは面が持つ太さ。
    pub(crate) fn book_weight(&mut self, id: ID, requested: u16) -> u16 {
        let found = match self.book_weights.get(&id) {
            Some(found) => *found,
            None => {
                let axis = crate::fonts::weight_axis_of(self, id);
                let range = axis.map(|(lo, hi)| (lo.ceil() as u16, hi.floor() as u16));
                let found = self.traits(id).map(|traits| (traits.0, range));
                self.book_weights.insert(id, found);
                found
            }
        };
        match found {
            Some((_, Some((lo, hi)))) if lo <= hi => requested.clamp(lo, hi),
            Some((face_weight, _)) => face_weight,
            None => requested,
        }
    }

    pub(crate) fn traits(&mut self, id: ID) -> Option<(u16, bool)> {
        let info = self.db.face(id)?;
        if !crate::fonts::is_read_late(info) {
            return Some(traits_of(info));
        }
        self.get_font(id)?.traits
    }

    /// 整形に使う面。読み込めない面は `None`（候補から飛ばす）。読み込んだ面は覚える。
    pub(crate) fn face(&mut self, id: ID, weight: u16) -> Option<Arc<Face>> {
        let font = self.get_font(id)?;
        // 太さの軸の無い面は、太さによらず 1 つ。軸のある面は、軸の範囲に収めた太さごとに 1 つ。
        // （太さの数 × 面の数だけ面を作らないため。）
        let weight = match font.weight_axis() {
            None => 0,
            Some((low, high)) => {
                let (low, high) = (low.ceil() as u16, high.floor() as u16);
                if low <= high {
                    weight.clamp(low, high)
                } else {
                    weight
                }
            }
        };
        if let Some(face) = self.faces.get(&(id, weight)) {
            return face.clone();
        }
        if self.faces.len() >= FACE_LIMIT {
            // 持ち出された面（`Arc`）はそのまま使える。数が増え続けないように、覚えを捨てる。
            self.faces.clear();
        }
        let italic_or_oblique = self.traits(id)?.1;
        let book = self.db.face(id).is_some_and(crate::fonts::is_book_face);
        let face = harfrust::Font::new(font.shared(), font.index()).map(|font| {
            let font = font
                .instance_builder()
                .variations([("wght", f32::from(weight))])
                .build();
            let units_per_em = f32::from(font.units_per_em());
            Arc::new(Face {
                id,
                font,
                units_per_em,
                italic_or_oblique,
                book,
                plans: std::sync::Mutex::new(Vec::new()),
            })
        });
        self.faces.insert((id, weight), face.clone());
        face
    }
}

/// この機械のシステムの字体を読み込んだ一覧と、この機械のロケール。起動で 1 度だけ呼ぶ
/// （機械の字体の数によっては、時間がかかる）。
///
/// ロケールは、機械が返す並びを先頭から見て、漢字の字体を決められる最初のもの。どれも決められなければ
/// 最初のもの（無ければ `en-US`）。表示が英語で 2 番目が日本語の機械でも、日本語になる。
#[cfg(not(test))]
pub(crate) fn system_locale_and_db() -> (String, Database) {
    scan_system_locale_and_db()
}

/// テストでは、システムの字体の一覧を一度だけ作り、写しを返す。`Engine::new()` を何度も呼ぶテストが、
/// そのたびに字体のファイルを読み直さないようにする。テストの間に、機械の字体は変わらない。
#[cfg(test)]
pub(crate) fn system_locale_and_db() -> (String, Database) {
    static SCANNED: std::sync::OnceLock<(String, Database)> = std::sync::OnceLock::new();
    SCANNED.get_or_init(scan_system_locale_and_db).clone()
}

fn scan_system_locale_and_db() -> (String, Database) {
    let locales: Vec<String> = sys_locale::get_locales().collect();
    let locale = choose_locale(&locales);
    let mut db = Database::new();
    db.load_system_fonts();
    // 総称の家族が指す字体の名前。OS の候補がどれも入っていないときは、この名前のままになる。
    db.set_monospace_family("Noto Sans Mono");
    db.set_sans_serif_family("Open Sans");
    db.set_serif_family("DejaVu Serif");
    super::resolve_generic_families(&mut db, crate::font_order::Os::HOST);
    (locale, db)
}

/// 機械が返したロケールの並びから、使う 1 つを選ぶ。先頭から見て、漢字の字体を決められる最初のもの。
/// どれも決められなければ最初のもの（無ければ `en-US`）。
fn choose_locale(locales: &[String]) -> String {
    locales
        .iter()
        .find(|locale| crate::font_order::HanForm::of_language(locale).is_some())
        .or_else(|| locales.first())
        .cloned()
        .unwrap_or_else(|| "en-US".to_string())
}

#[cfg(test)]
mod probe_tests {
    use super::*;

    #[test]
    fn a_probe_answer_is_not_kept_after_the_font_list_changes() {
        let mut system =
            FontSystem::new_with_han_and_db(crate::font_order::HanForm::Ja, Database::new());
        system
            .db_mut()
            .load_font_data(include_bytes!("../../tests/fonts/HayateTestLigatures.ttf").to_vec());
        let id = system.db().faces().next().unwrap().id;
        assert!(system.probe_has(id, 'f'));
        system.db_mut().remove_face(id);
        assert!(!system.probe_has(id, 'f'));
    }
}

#[cfg(test)]
mod locale_tests {
    use super::*;
    use crate::font_order::HanForm;

    fn pick(locales: &[&str]) -> String {
        choose_locale(&locales.iter().map(|s| (*s).to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn the_first_locale_that_tells_a_han_form_is_chosen() {
        assert_eq!(pick(&["ja-JP", "en-US"]), "ja-JP");
        // 表示が英語で 2 番目が日本語の機械は、日本語になる。
        assert_eq!(pick(&["en", "ja-JP"]), "ja-JP");
        assert_eq!(pick(&["en-US", "zh-Hant-TW", "ja"]), "zh-Hant-TW");
        // どれも決められなければ最初のもの。無ければ `en-US`。
        assert_eq!(pick(&["fr-FR", "en-US"]), "fr-FR");
        assert_eq!(pick(&[]), "en-US");
    }

    #[test]
    fn a_font_system_made_with_a_han_form_keeps_it() {
        for han in [
            crate::font_order::HanForm::Ja,
            crate::font_order::HanForm::Ko,
            crate::font_order::HanForm::Sc,
            crate::font_order::HanForm::Tc,
            crate::font_order::HanForm::Hk,
        ] {
            let system = FontSystem::new_with_han_and_db(han, Database::new());
            assert_eq!(system.han(), han);
        }
    }

    #[test]
    fn the_font_system_takes_the_han_form_of_the_main_part_of_the_language() {
        let form = |locale: &str| {
            FontSystem::new_with_locale_and_db(locale.to_string(), Database::new()).han()
        };
        assert_eq!(form("ja"), HanForm::Ja);
        assert_eq!(form("ja-JP"), HanForm::Ja);
        assert_eq!(form("ko-KR"), HanForm::Ko);
        assert_eq!(form("zh-Hant-TW"), HanForm::Tc);
        assert_eq!(form("zh-HK"), HanForm::Hk);
        assert_eq!(form("zh-CN"), HanForm::Sc);
        // 言語が決まらないときは日本語。
        assert_eq!(form("en-US"), HanForm::Ja);
        assert_eq!(form(""), HanForm::Ja);
        assert_eq!(form("C"), HanForm::Ja);
    }
}
