//! 字体の一覧（`fontdb::Database`）と、読み込んだ面。
//!
//! システムの字体は、一覧には面の名前とファイルの場所だけを持ち、面の中身は組むときに読み込む。
//! ファイルを読み込む（メモリに写す）場所は、`map_font_file` の 1 つだけ。字形の描画も、
//! SVG の中の文字の字体も、この関数が写したものを共有する。

use std::collections::HashMap;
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

/// 整形に使う面を覚える数の上限。超えたら覚えを捨てて、また作る。
const FACE_LIMIT: usize = 512;

/// 字体の一覧と、ロケールと、読み込んだ面。
pub(crate) struct FontSystem {
    locale: String,
    /// 代わりの字体の表を引く OS。動いている OS（`Os::HOST`）で、試験だけが替える。
    os: crate::font_order::Os,
    db: Database,
    fonts: HashMap<ID, Option<Arc<Font>>>,
    faces: HashMap<(ID, u16), Option<Arc<Face>>>,
    /// 代わりの字体の探し方で、指定ごとに覚える面の並べ方。
    pub(crate) matches: crate::font_order::MatchCache,
}

impl FontSystem {
    pub(crate) fn new_with_locale_and_db(locale: String, db: Database) -> Self {
        Self {
            locale,
            os: crate::font_order::Os::HOST,
            db,
            fonts: HashMap::new(),
            faces: HashMap::new(),
            matches: crate::font_order::MatchCache::default(),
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

    pub(crate) fn db(&self) -> &Database {
        &self.db
    }

    pub(crate) fn db_mut(&mut self) -> &mut Database {
        // 面が増えたり減ったりすると、覚えた並べ方は古くなる。
        self.matches.clear();
        &mut self.db
    }

    /// `word` を組む字体の候補を、使う順に返す（`font_order::candidates` と同じで、指定ごとの並べ方を覚える）。
    pub(crate) fn candidates(
        &mut self,
        extra_forbidden: &[&str],
        request: &crate::font_order::Request<'_>,
        scripts: &[unicode_script::Script],
        word: &str,
    ) -> crate::font_order::Order {
        crate::font_order::candidates_cached(
            &mut self.matches,
            &self.db,
            self.os,
            extra_forbidden,
            &self.locale,
            request,
            scripts,
            word,
        )
    }

    pub(crate) fn locale(&self) -> &str {
        &self.locale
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
            Some(Arc::new(Font {
                data,
                index,
                weight_axis,
            }))
        });
        self.fonts.insert(id, font.clone());
        font
    }
}

impl FontSystem {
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
        let italic_or_oblique = {
            let info = self.db.face(id)?;
            info.style == fontdb::Style::Italic || info.style == fontdb::Style::Oblique
        };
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
                plans: std::sync::Mutex::new(Vec::new()),
            })
        });
        self.faces.insert((id, weight), face.clone());
        face
    }
}

/// この機械のシステムの字体を読み込んだ一覧と、この機械のロケール。起動で 1 度だけ呼ぶ
/// （機械の字体の数によっては、時間がかかる）。
pub(crate) fn system_locale_and_db() -> (String, Database) {
    let locale = sys_locale::get_locale().unwrap_or_else(|| "en-US".to_string());
    let mut db = Database::new();
    db.load_system_fonts();
    // 総称の家族が指す字体の名前。
    db.set_monospace_family("Noto Sans Mono");
    db.set_sans_serif_family("Open Sans");
    db.set_serif_family("DejaVu Serif");
    (locale, db)
}
