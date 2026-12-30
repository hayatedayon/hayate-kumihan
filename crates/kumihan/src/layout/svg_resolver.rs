//! `svg` の字の字体を選ぶ。usvg の既定と違い、面に無い字の代わりは、書いた並びの家族、地域の家族、
//! 本文の家族の順に探し、本の字体は名指しされたときだけ使う。

use resvg::usvg::fontdb::{Database, Family, Query, Source, Stretch, Style, Weight, ID};
use resvg::usvg::{Font, FontData, FontFamily, FontKey, FontResolver};
use std::collections::hash_map::RandomState;
use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasher as _, Hash as _, Hasher as _};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

/// 代わりの面の答えを覚える数の上限。超えたら空にする。1 件は鍵 24 バイトと値で 32〜40 バイトほど、
/// 表の空きを入れて 件数 × 席の大きさ ÷ 詰まり具合（7/8 まで）で、多くて 300 KiB ほど。
const MAX_ANSWERS: usize = 4096;
/// 総当たりの順を覚える、斜体と太さの組の上限。超えたら空にする。1 組は面の数 × 8 バイトほど。
const MAX_ORDERS: usize = 16;

/// 同じ一覧の解析で使い回す覚え。
#[derive(Default)]
struct Memo {
    /// 字体の指定と字ごとの、代わりの面。`None` はどの面にも無い。
    answers: HashMap<(u64, char, u64), Option<ID>>,
    /// 斜体と太さごとの、総当たりの順。
    orders: HashMap<(Style, u16), Arc<[ID]>>,
    /// ファイルのままの面の写し。同じファイルの面は 1 つを分け合う。
    copies: HashMap<PathBuf, Arc<Vec<u8>>>,
    /// `copies` の合計の大きさ。
    copied: usize,
}

/// 覚えておくファイルの写しの、数と合計の大きさの上限。超えるファイルは、解析のたびに写す。
const MAX_COPIES: usize = 16;
const MAX_COPIED_BYTES: usize = 64 * 1024 * 1024;

/// 一覧の面と、その番号（解析に渡す鍵）。
#[derive(Default)]
struct Faces {
    ids: Vec<ID>,
    keys: HashMap<ID, FontKey>,
}

impl Faces {
    fn of(db: &Database) -> Arc<Self> {
        let ids: Vec<ID> = db.faces().map(|face| face.id).collect();
        let keys = (0..)
            .map(FontKey)
            .zip(&ids)
            .map(|(k, &id)| (id, k))
            .collect();
        Arc::new(Self { ids, keys })
    }
}

/// 本の `@font-face` の family で引く面。一覧の順（先に引く面が先）。
pub(super) struct NamedFace {
    /// 小文字の family。
    pub(super) family: String,
    pub(super) weight: u16,
    pub(super) weight_max: u16,
    pub(super) italic: bool,
    pub(super) id: ID,
    /// 頭の面にするときの面。先に引く面の範囲の字を持たないので、その字は代わりとして引き直す。
    pub(super) primary: ID,
    /// 面の `unicode-range`。空はすべての字。
    pub(super) ranges: Arc<[(u32, u32)]>,
}

impl NamedFace {
    fn covers(&self, c: char) -> bool {
        self.ranges.is_empty() || super::svg_ranged::contains(&self.ranges, u32::from(c))
    }
}

/// 代わりの字体を探すための、字体の一覧に添える情報。
#[derive(Default)]
pub(super) struct Fallback {
    /// 並びの家族の次に引く家族。中国語・韓国語の本の地域の家族、本文の家族の順。
    pub(super) order: Vec<String>,
    /// 本の字体の面。総当たりでは選ばない。
    pub(super) book: HashSet<ID>,
    /// 本の字体の、`@font-face` の family で引く面。
    pub(super) named: Vec<NamedFace>,
    /// 本の字体の内部の名前を `svg` に書く形にした物から、その family。
    pub(super) written: HashMap<String, String>,
    /// 字体の指定を見分ける値を作る種。
    seed: RandomState,
    memo: Mutex<Memo>,
    /// この一覧の面の番号。初めの解析で作る。
    faces: OnceLock<Arc<Faces>>,
    /// 面の字の表を読んだ回数。
    #[cfg(test)]
    reads: std::sync::atomic::AtomicUsize,
}

impl Fallback {
    pub(super) fn new(order: Vec<String>, book: HashSet<ID>) -> Self {
        Self {
            order,
            book,
            ..Self::default()
        }
    }

    /// 覚え。面を読む間は持たない（章を並べて組むときに待たせないため）。
    fn memo(&self) -> MutexGuard<'_, Memo> {
        self.memo.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn has(&self, db: &Database, id: ID, c: char) -> bool {
        #[cfg(test)]
        self.reads
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        db.with_face_data(id, |data, index| {
            use skrifa::MetadataProvider as _;
            skrifa::FontRef::from_index(data, index)
                .is_ok_and(|font| font.charmap().map(c).is_some())
        })
        .unwrap_or(false)
    }

    /// 本の字体を除いた面を、斜体と太さの近い順に並べたもの。
    fn rest(&self, db: &Database, style: Style, weight: u16) -> Arc<[ID]> {
        if let Some(rest) = self.memo().orders.get(&(style, weight)) {
            return Arc::clone(rest);
        }
        let mut rest: Vec<_> = db
            .faces()
            .filter(|face| !self.book.contains(&face.id))
            .map(|face| {
                let distance = (face.style != style, face.weight.0.abs_diff(weight));
                (distance, face.id)
            })
            .collect();
        rest.sort_by_key(|&(distance, _)| distance);
        let rest: Arc<[ID]> = rest.into_iter().map(|(_, id)| id).collect();
        let mut memo = self.memo();
        if memo.orders.len() >= MAX_ORDERS {
            memo.orders.clear();
        }
        memo.orders.insert((style, weight), Arc::clone(&rest));
        rest
    }
}

/// 解析 1 回分の字体の選び方。鍵は面の並びの番号。
pub(super) struct SvgResolver<'a> {
    /// 本の字体を `@font-face` の family で引くか。章に書いた `svg` だけで、`img` が指す絵では引かない。
    book_names: bool,
    /// `text` に書かれた字。本の字体があるときだけ集める。
    text: HashSet<char>,
    db: Arc<Database>,
    faces: Arc<Faces>,
    fallback: Option<&'a Fallback>,
}

impl<'a> SvgResolver<'a> {
    pub(super) fn new(db: Arc<Database>, fallback: Option<&'a Fallback>) -> Self {
        let faces = match fallback {
            Some(fallback) => Arc::clone(fallback.faces.get_or_init(|| Faces::of(&db))),
            None => Faces::of(&db),
        };
        Self {
            book_names: false,
            text: HashSet::new(),
            db,
            faces,
            fallback,
        }
    }

    pub(super) fn with_book_names(mut self, book_names: bool) -> Self {
        self.book_names = book_names;
        self
    }

    pub(super) fn with_text_of(mut self, document: &resvg::usvg::roxmltree::Document<'_>) -> Self {
        if self
            .fallback
            .is_none_or(|fallback| fallback.named.is_empty())
        {
            return self;
        }
        let written = document.descendants().filter(|node| {
            node.is_text() && node.ancestors().any(|up| up.tag_name().name() == "text")
        });
        for node in written {
            let text = node.text().unwrap_or_default().trim();
            self.text.extend(text.chars());
        }
        self
    }

    /// 本の家族の頭の面。書かれた字を受け持つ面のうち、空白を範囲に持つ最初の面。どの面も字を
    /// 受け持たなければ無い（面を読まない）。
    fn book_primary<'f>(&self, book: &[&'f NamedFace]) -> Option<&'f NamedFace> {
        // 字ごとの受け持ちの面（宣言の順で最初に字を持つ面）を、1 度の並びにしてから引く。
        let mut owned = super::svg_ranged::Taken::default();
        let mut table: Vec<(u32, u32, usize)> = Vec::new();
        for (at, face) in book.iter().enumerate() {
            let left = owned.take(&face.ranges);
            table.extend(left.into_iter().map(|(lo, hi)| (lo, hi, at)));
        }
        table.sort_unstable();
        let mut taken = vec![false; book.len()];
        for &c in &self.text {
            let c = u32::from(c);
            let found = table.get(table.partition_point(|&(_, hi, _)| hi < c));
            if let Some(&(_, _, at)) = found.filter(|&&(lo, ..)| lo <= c) {
                taken[at] = true;
            }
        }
        let taken = || {
            book.iter()
                .zip(&taken)
                .filter_map(|(face, &taken)| taken.then_some(*face))
        };
        taken()
            .find(|face| face.covers(' '))
            .or_else(|| taken().next())
    }

    /// `family` が本の `@font-face` の family なら、太さと傾きの合う面。本文と同じく、家族の中で
    /// 傾き、太さの順に選び、同じ指定の面を宣言の順に並べる。
    fn book_faces<'f>(&'f self, family: &FontFamily, font: &Font) -> Vec<&'f NamedFace> {
        let (Some(fallback), FontFamily::Named(name)) = (self.fallback, family) else {
            return Vec::new();
        };
        let lower = name.to_ascii_lowercase();
        // 本文の家族を継いだ字は、内部の名前で来る。
        let name = fallback.written.get(&lower).unwrap_or(&lower);
        if !self.book_names && !fallback.written.contains_key(&lower) {
            return Vec::new();
        }
        let italic = Style::from(font.style()) != Style::Normal;
        let rank = |face: &NamedFace| {
            u32::from(face.italic != italic) * 1_000_000
                + crate::font_order::css_weight_rank(font.weight(), face.weight, face.weight_max)
        };
        let named = || fallback.named.iter().filter(|face| face.family == *name);
        let Some(best) = named().min_by_key(|face| rank(face)) else {
            return Vec::new();
        };
        named()
            .filter(|face| {
                (face.italic, face.weight, face.weight_max)
                    == (best.italic, best.weight, best.weight_max)
            })
            .collect()
    }

    fn key(&self, id: ID) -> Option<FontKey> {
        self.faces.keys.get(&id).copied()
    }

    fn query(&self, families: &[Family<'_>], font: &Font) -> Option<ID> {
        self.db.query(&Query {
            families,
            weight: Weight(font.weight()),
            stretch: Stretch::from(font.stretch()),
            style: Style::from(font.style()),
        })
    }

    /// `c` を持つ、まだ使っていない面。並びの家族、地域と本文の家族、残りの順に探す。
    fn search(&self, fallback: &Fallback, c: char, font: &Font, used: &[FontKey]) -> Option<ID> {
        let usable = |id: &ID| {
            self.key(*id)
                .is_some_and(|key| !used.contains(&key) && fallback.has(&self.db, *id, c))
        };
        for family in font.families() {
            let book = self.book_faces(family, font);
            let found = if book.is_empty() {
                self.query(&[family_of(family)], font).filter(usable)
            } else {
                // 範囲に無い面は、読まない（後でほどく面はほどかない）。
                book.iter()
                    .filter(|face| face.covers(c))
                    .map(|face| face.id)
                    .find(usable)
            };
            if found.is_some() {
                return found;
            }
        }
        for name in &fallback.order {
            if let Some(id) = self.query(&[Family::Name(name)], font).filter(usable) {
                return Some(id);
            }
        }
        let rest = fallback.rest(&self.db, Style::from(font.style()), font.weight());
        rest.iter().copied().find(usable)
    }
}

fn family_of(family: &FontFamily) -> Family<'_> {
    match family {
        FontFamily::Serif => Family::Serif,
        FontFamily::SansSerif => Family::SansSerif,
        FontFamily::Cursive => Family::Cursive,
        FontFamily::Fantasy => Family::Fantasy,
        FontFamily::Monospace => Family::Monospace,
        FontFamily::Named(name) => Family::Name(name),
    }
}

impl FontResolver for SvgResolver<'_> {
    fn select_font(&self, font: &Font) -> Option<FontKey> {
        for family in font.families() {
            let book = self.book_faces(family, font);
            // 本の家族は、同じ名前のシステムの字体を隠す。
            let found = if book.is_empty() {
                self.query(&[family_of(family)], font)
            } else {
                self.book_primary(&book).map(|face| face.primary)
            };
            if let Some(id) = found {
                return self.key(id);
            }
        }
        self.key(self.query(&[Family::Serif], font)?)
    }

    fn select_fallback(&self, c: char, font: &Font, used: &[FontKey]) -> Option<FontKey> {
        let fallback = self.fallback?;
        used.first()?;
        // 答えは、字体の指定と字と、もう使った面だけで決まる（絵を描く順によらない）。
        let mut ids = fallback.seed.build_hasher();
        ids.write_usize(used.len());
        used.iter().for_each(|key| key.0.hash(&mut ids));
        let memo_key = (fallback.seed.hash_one(font), c, ids.finish());
        let known = fallback.memo().answers.get(&memo_key).copied();
        if let Some(known) = known {
            return self.key(known?);
        }
        let found = self.search(fallback, c, font, used);
        let mut memo = fallback.memo();
        if memo.answers.len() >= MAX_ANSWERS {
            memo.answers.clear();
        }
        memo.answers.insert(memo_key, found);
        drop(memo);
        self.key(found?)
    }

    fn load(&self, key: FontKey) -> Option<FontData> {
        let id = *self.faces.ids.get(usize::try_from(key.0).ok()?)?;
        match self.db.face_source(id)? {
            (Source::Binary(data), index) | (Source::SharedFile(_, data), index) => {
                Some(FontData { data, index })
            }
            (Source::File(path), index) => {
                // 絵ごとに面を丸ごと写さないように、写しは上限まで一覧と同じ間だけ持つ。
                let memo = self.fallback.map(|fallback| fallback.memo());
                if let Some(data) = memo.as_ref().and_then(|memo| memo.copies.get(&path)) {
                    let data = Arc::clone(data);
                    return Some(FontData { data, index });
                }
                drop(memo);
                let data = self
                    .db
                    .with_face_data(id, |data, _| Arc::new(data.to_vec()))?;
                if let Some(fallback) = self.fallback {
                    let mut memo = fallback.memo();
                    if memo.copies.len() < MAX_COPIES
                        && memo.copied + data.len() <= MAX_COPIED_BYTES
                        && !memo.copies.contains_key(&path)
                    {
                        memo.copied += data.len();
                        memo.copies.insert(path, Arc::clone(&data));
                    }
                }
                Some(FontData { data, index })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::font_order::{HanForm, Os};
    use crate::layout::shaper::Shaper;
    use crate::layout::{FamilyChoice, RunStyle};

    /// その字を持たない字体で書いた「AB」を、`order` と本の字体の指定で描いた画素。
    fn drawn(families: &str, order: &[&str], book: &[&str]) -> Vec<u8> {
        let mut db = Database::new();
        for bytes in [
            &include_bytes!("../../tests/fonts/HayateTestCff.otf")[..],
            include_bytes!("../../tests/fonts/HayateTestSerif.ttf"),
            include_bytes!("../../tests/fonts/HayateTestLigatures.ttf"),
        ] {
            db.load_font_data(bytes.to_vec());
        }
        let book = db
            .faces()
            .filter(|face| book.contains(&face.families[0].0.as_str()))
            .map(|face| face.id)
            .collect();
        let order = order.iter().map(|name| name.to_string()).collect();
        let fallback = Fallback::new(order, book);
        let resolver = SvgResolver::new(Arc::new(db), Some(&fallback));
        let markup = format!(
            "<svg xmlns='http://www.w3.org/2000/svg' width='30' height='20'>\
             <text x='2' y='16' font-size='16' font-family='{families}'>AB</text></svg>"
        );
        let options = resvg::usvg::Options::default();
        let resolvers = resvg::usvg::Resolvers {
            font: &resolver,
            image_href: resvg::usvg::ImageHrefResolver::default(),
        };
        let document = resvg::usvg::roxmltree::Document::parse(&markup).unwrap();
        let tree = resvg::usvg::Tree::from_xmltree(&document, &options, &resolvers).unwrap();
        let mut pixmap = resvg::tiny_skia::Pixmap::new(30, 20).unwrap();
        resvg::render(&tree, Default::default(), &mut pixmap.as_mut());
        pixmap.data().to_vec()
    }

    #[test]
    fn a_missing_letter_takes_the_written_families_then_the_given_order() {
        let cff = drawn("HayateTestCff", &[], &[]);
        let serif = drawn("HayateTestSerif", &[], &[]);
        assert!(cff != serif);
        let latin = "HayateTestLigatures";
        // 何も指定が無ければ、一覧の先の面。
        assert!(drawn(latin, &[], &[]) == cff);
        assert!(drawn(latin, &["HayateTestSerif"], &[]) == serif);
        assert!(
            drawn(
                &format!("{latin}, HayateTestSerif"),
                &["HayateTestCff"],
                &[]
            ) == serif
        );
        // 本の字体は、名指しされたときだけ使う。
        assert!(drawn(latin, &[], &["HayateTestCff"]) == serif);
        assert!(drawn(latin, &["HayateTestCff"], &["HayateTestCff"]) == cff);
    }

    #[test]
    fn the_kanji_family_follows_the_generic_family_and_the_region() {
        let kanji = |family: FamilyChoice, mincho: bool, han: HanForm| {
            let mut fs = crate::layout::book_language_tests::font_system(Os::Unix, "ja");
            let mut run = RunStyle::from_computed(
                &crate::css::ComputedStyle::default(),
                &crate::LayoutSettings::default(),
                &Default::default(),
            );
            let shape = std::sync::Arc::make_mut(&mut run.shape);
            shape.family = family;
            shape.mincho = Some(mincho);
            Shaper::new(&mut fs)
                .with_han(Some(han))
                .with_body_family("")
                .svg_script_family(shape, '漢')
                .map(|(_, name)| name)
        };
        for (family, mincho, han, expected) in [
            (
                FamilyChoice::SansSerif,
                false,
                HanForm::Ja,
                "Noto Sans CJK JP",
            ),
            (
                FamilyChoice::SansSerif,
                false,
                HanForm::Sc,
                "Noto Sans CJK SC",
            ),
            (FamilyChoice::Serif, true, HanForm::Ja, "Noto Serif CJK JP"),
            (
                FamilyChoice::SansSerif,
                false,
                HanForm::Ko,
                "Noto Sans CJK KR",
            ),
            (FamilyChoice::Monospace, false, HanForm::Ja, "Courier New"),
        ] {
            assert_eq!(kanji(family, mincho, han).as_deref(), Some(expected));
        }
    }

    #[test]
    fn drawings_that_start_with_different_letters_read_the_faces_once() {
        let mut fs = crate::layout::book_language_tests::font_system(Os::Unix, "ja");
        let mut run = RunStyle::from_computed(
            &crate::css::ComputedStyle::default(),
            &crate::LayoutSettings::default(),
            &Default::default(),
        );
        let shape = std::sync::Arc::make_mut(&mut run.shape);
        let mut shaper = Shaper::new(&mut fs).with_body_family("");
        let ask = |shaper: &mut Shaper<'_>, shape: &crate::layout::ShapeStyle, at: u32| {
            let letter = char::from_u32('а' as u32 + at % 32).unwrap();
            let uses = crate::layout::SvgUses::of(&format!("<svg><text>{letter}</text></svg>"));
            for &probe in uses.probes.iter().filter(|&&c| c != '\0') {
                shaper.svg_script_family(shape, probe);
            }
        };
        ask(&mut shaper, shape, 0);
        let once = shaper.svg_reads();
        assert!(once.0 > 0);
        for at in 1..200 {
            ask(&mut shaper, shape, at);
        }
        assert_eq!(shaper.svg_reads(), once);
        // 太さの違う問いは、覚える数の上限で止まる。
        for weight in 1..=1000 {
            for italic in [false, true] {
                (shape.weight, shape.italic) = (weight, italic);
                ask(&mut shaper, shape, 0);
            }
        }
        assert!(shaper.svg_reads().1 <= 1_024, "{}", shaper.svg_reads().1);
    }

    #[test]
    fn a_fallback_does_not_depend_on_what_was_asked_first() {
        let asked = |order: [usize; 2]| {
            let fallback = Fallback::default();
            let resolver = SvgResolver::new(Arc::new(two_faces()), Some(&fallback));
            let font = font();
            let used = [[FontKey(0)], [FontKey(1)]];
            let mut found = [None; 2];
            for at in order {
                found[at] = resolver.select_fallback('A', &font, &used[at]);
            }
            found
        };
        let forward = asked([0, 1]);
        assert_eq!(forward, [Some(FontKey(1)), Some(FontKey(0))]);
        assert_eq!(asked([1, 0]), forward);
    }

    #[test]
    fn drawings_give_the_same_pixels_in_either_order() {
        let markup = |families: &str, text: &str| {
            format!(
                "<svg xmlns='http://www.w3.org/2000/svg' width='60' height='20'>\
                 <text x='2' y='16' font-size='16' font-family='{families}'>{text}</text></svg>"
            )
        };
        let drawings = [
            markup("HayateTestLigatures", "AB"),
            markup("HayateTestCff", "AB"),
        ];
        let draw = |order: [usize; 2]| {
            let fallback = Fallback::new(vec!["HayateTestSerif".into()], HashSet::new());
            let mut db = two_faces();
            db.load_font_data(include_bytes!("../../tests/fonts/HayateTestLigatures.ttf").to_vec());
            let db = Arc::new(db);
            let mut pixels = [Vec::new(), Vec::new()];
            for at in order {
                let resolver = SvgResolver::new(Arc::clone(&db), Some(&fallback));
                let resolvers = resvg::usvg::Resolvers {
                    font: &resolver,
                    image_href: resvg::usvg::ImageHrefResolver::default(),
                };
                let document = resvg::usvg::roxmltree::Document::parse(&drawings[at]).unwrap();
                let options = resvg::usvg::Options::default();
                let tree = resvg::usvg::Tree::from_xmltree(&document, &options, &resolvers);
                let mut pixmap = resvg::tiny_skia::Pixmap::new(60, 20).unwrap();
                resvg::render(&tree.unwrap(), Default::default(), &mut pixmap.as_mut());
                pixels[at] = pixmap.data().to_vec();
            }
            pixels
        };
        assert!(draw([0, 1]) == draw([1, 0]));
    }

    /// `HayateTestCff` と `HayateTestSerif` の一覧。
    fn two_faces() -> Database {
        let mut db = Database::new();
        for bytes in [
            &include_bytes!("../../tests/fonts/HayateTestCff.otf")[..],
            include_bytes!("../../tests/fonts/HayateTestSerif.ttf"),
        ] {
            db.load_font_data(bytes.to_vec());
        }
        db
    }

    fn font() -> Font {
        let markup = "<svg xmlns='http://www.w3.org/2000/svg' width='30' height='20'>\
                      <text x='2' y='16' font-family='HayateTestCff'>A</text></svg>";
        let db = two_faces();
        let resolver = Seen(SvgResolver::new(Arc::new(db), None), Mutex::default());
        let resolvers = resvg::usvg::Resolvers {
            font: &resolver,
            image_href: resvg::usvg::ImageHrefResolver::default(),
        };
        let document = resvg::usvg::roxmltree::Document::parse(markup).unwrap();
        let options = resvg::usvg::Options::default();
        resvg::usvg::Tree::from_xmltree(&document, &options, &resolvers).unwrap();
        let font = resolver.1.lock().unwrap().take();
        font.unwrap()
    }

    /// 解析が渡す字体の指定を取り出す。
    struct Seen<'a>(SvgResolver<'a>, Mutex<Option<Font>>);

    impl FontResolver for Seen<'_> {
        fn select_font(&self, font: &Font) -> Option<FontKey> {
            *self.1.lock().unwrap() = Some(font.clone());
            self.0.select_font(font)
        }

        fn select_fallback(&self, c: char, font: &Font, used: &[FontKey]) -> Option<FontKey> {
            self.0.select_fallback(c, font, used)
        }

        fn load(&self, key: FontKey) -> Option<FontData> {
            self.0.load(key)
        }
    }

    #[test]
    fn a_letter_no_face_has_is_searched_once() {
        let fallback = Fallback::default();
        let resolver = SvgResolver::new(Arc::new(two_faces()), Some(&fallback));
        let font = font();
        let used = [resolver.select_font(&font).unwrap()];
        let reads = || fallback.reads.load(std::sync::atomic::Ordering::Relaxed);
        for _ in 0..100 {
            assert_eq!(resolver.select_fallback('\u{e000}', &font, &used), None);
        }
        // 読むのは、まだ使っていない面の数まで。
        assert!(reads() <= 1, "{}", reads());
        // 使った面は返さない。
        for _ in 0..100 {
            let found = resolver.select_fallback('A', &font, &used);
            assert!(found.is_some_and(|key| key != used[0]));
        }
        assert!(reads() <= 3, "{}", reads());
    }

    #[test]
    fn a_face_of_the_asked_slant_and_weight_is_tried_first() {
        let mut db = two_faces();
        let mut info = db.faces().nth(1).unwrap().clone();
        info.weight = Weight(700);
        db.push_face_info(info);
        let bold = db.faces().nth(2).unwrap().id;
        let regular = db.faces().next().unwrap().id;
        let fallback = Fallback::default();
        assert_eq!(fallback.rest(&db, Style::Normal, 700)[0], bold);
        assert_eq!(fallback.rest(&db, Style::Normal, 400)[0], regular);
    }

    #[test]
    fn a_face_left_as_a_file_is_copied_once() {
        let mut db = Database::new();
        db.load_font_file(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fonts/HayateTestCff.otf"
        ))
        .unwrap();
        let fallback = Fallback::default();
        let resolver = SvgResolver::new(Arc::new(db), Some(&fallback));
        let data = || {
            let loaded = resolver.load(FontKey(0)).unwrap();
            (*loaded.data).as_ref().as_ptr()
        };
        let first = resolver.load(FontKey(0)).unwrap();
        assert_eq!((*first.data).as_ref().as_ptr(), data());
        // 覚える量を数え、上限を超える写しは覚えない。
        assert_eq!(fallback.memo().copied, (*first.data).as_ref().len());
        let full = Fallback::default();
        full.memo().copied = MAX_COPIED_BYTES;
        let resolver = SvgResolver::new(Arc::clone(&resolver.db), Some(&full));
        assert!(resolver.load(FontKey(0)).is_some());
        assert!(full.memo().copies.is_empty());
    }
}
