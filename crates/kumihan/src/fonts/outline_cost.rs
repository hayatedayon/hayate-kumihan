//! 字形の輪郭をたどる手間を、たどる前に調べる。
//!
//! 合成の字形や CFF の部分手続きは、同じ物を何度も呼べるので、たどる手間は字体の大きさに比例しない。
//! 描く側と同じ版の読み手（`skrifa` が使う `read-fonts`）で、部品の数と点の数、解く字節を上限まで
//! 数え、超える字形はたどらない。CFF の命令を解くのは描くのと同じ解き手で、描く結果は変わらない。

use std::cell::Cell;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::OnceLock;

use skrifa::raw::ps::cff::blend::BlendState;
use skrifa::raw::ps::cff::fd_select::FdSelect;
use skrifa::raw::ps::cff::index::Index;
use skrifa::raw::ps::cff::{dict, CffFontRef};
use skrifa::raw::ps::cs::{self, CharstringContext, CharstringKind, CommandSink};
use skrifa::raw::ps::error::Error;
use skrifa::raw::tables::glyf::Glyph;
use skrifa::raw::types::{F2Dot14, Fixed, GlyphId};
use skrifa::raw::{FontData, FontRead as _, FontReadWithArgs as _, FontRef, TableProvider as _};

use super::GlyphError;

/// 1 字形の解く字節（CFF・CFF2）。部分手続きは呼ぶたびに数え、辞書の読みと準備の分も入る。
pub(super) const MAX_BYTES: u32 = 65_536;
/// 1 字形の点の数（TrueType）。
pub(super) const MAX_POINTS: u32 = 65_536;
/// 1 字形の部品の呼び出しの数（合成の TrueType と `VARC`）。
pub(super) const MAX_EDGES: u32 = 2_048;
/// `skrifa` が合成を追う深さ。これより深い所は、`skrifa` が読むのをやめる。
const MAX_DEPTH: u32 = 32;
/// 字形ごとの決まった準備（表の見出しと索引の読み）の分。
const PREPARE: u32 = 64;
/// 辞書（Top・Font・Private）1 つの大きさの上限。
const MAX_DICT: usize = 4_096;
/// 覚えずにその場で数える合成の字形の、部品の呼び出しの数。これより多い物は覚える。
const SMALL_EDGES: u32 = 64;
/// 覚える答えの数。入りきらない字形は量り直す。
const MAX_REMEMBERED: usize = 65_536;

/// たどる手間。1 つの絵を何層かの字形で描くときは、層の分を足して比べる。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Cost {
    bytes: u32,
    points: u32,
    edges: u32,
}

impl Cost {
    fn within(self) -> bool {
        self.bytes <= MAX_BYTES && self.points <= MAX_POINTS && self.edges <= MAX_EDGES
    }

    /// `other` を足した手間。上限を超えるなら `None`。
    pub(super) fn add(self, other: Self) -> Option<Self> {
        let sum = Self {
            bytes: self.bytes.saturating_add(other.bytes),
            points: self.points.saturating_add(other.points),
            edges: self.edges.saturating_add(other.edges),
        };
        sum.within().then_some(sum)
    }
}

/// 字形ごとの答え。(面, 字形, 太さ) で覚える。
#[derive(Default)]
pub(super) struct Costs {
    known: HashMap<(fontdb::ID, u16, u16), Result<Cost, GlyphError>>,
    /// 量った回数。
    #[cfg(test)]
    pub(super) measured: usize,
}

/// 量る字形の面と、量る条件。
#[derive(Clone, Copy)]
struct Face<'a> {
    id: fontdb::ID,
    data: &'a [u8],
    index: u32,
    weight: u16,
    /// 描くときに軸の値を作る面。
    swash: swash::FontRef<'a>,
    /// OS の字体。量らずに描く。
    trusted: bool,
    /// 字ごとに読み直さないための、面ごとの控え。
    prep: &'a OnceLock<Prep>,
}

/// 1 つの面の字形を、たどる前に調べる口。
pub(super) struct Gate<'a> {
    costs: &'a mut Costs,
    face: Face<'a>,
    stopped: &'a dyn Fn() -> bool,
}

impl<'a> Gate<'a> {
    pub(super) fn new(
        costs: &'a mut Costs,
        font: &'a super::RenderFont,
        id: fontdb::ID,
        weight: u16,
        stopped: &'a dyn Fn() -> bool,
    ) -> Self {
        let face = Face {
            id,
            data: font.font.data(),
            index: font.index,
            weight,
            swash: font.font_ref(),
            trusted: font.trusted,
            prep: &font.prep,
        };
        Self {
            costs,
            face,
            stopped,
        }
    }

    /// [`Costs::of`]。
    pub(super) fn glyph(&mut self, glyph: u16) -> Result<Cost, GlyphError> {
        self.costs.of(&self.face, glyph, self.stopped)
    }

    pub(super) fn stopped(&self) -> bool {
        (self.stopped)()
    }
}

impl Costs {
    /// 字形 `glyph` をたどる手間。上限を超える字形は `TooLarge`、表を読めず数えられない字形は
    /// `Failed`、`stopped` が立ったら `Cancelled`（覚えない）。
    fn of(
        &mut self,
        face: &Face<'_>,
        glyph: u16,
        stopped: &dyn Fn() -> bool,
    ) -> Result<Cost, GlyphError> {
        if face.trusted {
            return if stopped() {
                Err(GlyphError::Cancelled)
            } else {
                Ok(Cost::default())
            };
        }
        let prep = face.prep.get_or_init(|| Prep::new(face));
        // 単純な `glyf` の字形は点の数が上限を超えず、部品の少ない合成の字形は数え直すほうが
        // 覚えを引くより安いので、どちらも覚えない。
        if let Prep::Glyf(glyf) = prep {
            if let Some(cost) = glyf.quick(face.data, glyph) {
                return if stopped() {
                    Err(GlyphError::Cancelled)
                } else {
                    Ok(cost)
                };
            }
        }
        let key = (face.id, glyph, face.weight);
        if let Some(found) = self.known.get(&key) {
            return *found;
        }
        #[cfg(test)]
        {
            self.measured += 1;
        }
        let found = measure(face, prep, glyph, stopped);
        if found != Err(GlyphError::Cancelled) && self.known.len() < MAX_REMEMBERED {
            self.known.insert(key, found);
        }
        found
    }
}

/// 面ごとの控え。表の場所と、CFF の辞書の読みを 1 度で済ませる。`skrifa` が輪郭を取る表の順で
/// 作る。
pub(super) enum Prep {
    Glyf(SimpleGlyf),
    Cff(CffPrep),
    /// `VARC`、`CFF2`、ほか。字ごとに表を読む。
    Other,
}

impl Prep {
    fn new(face: &Face<'_>) -> Self {
        let Ok(font) = FontRef::from_index(face.data, face.index) else {
            return Self::Other;
        };
        match kind(&font) {
            Some(Kind::Glyf(..)) => SimpleGlyf::new(&font).map_or(Self::Other, Self::Glyf),
            Some(Kind::Cff(cff, data)) => {
                CffPrep::new(face.data, &font, &cff, data).map_or(Self::Other, Self::Cff)
            }
            _ => Self::Other,
        }
    }
}

/// 表 `tag` の、字体の中の場所。
fn table_range(font: &FontRef<'_>, tag: &[u8; 4]) -> Option<Range<usize>> {
    let record = font
        .table_directory()
        .table_records()
        .iter()
        .find(|record| record.tag() == skrifa::Tag::new(tag))?;
    let start = record.offset() as usize;
    Some(start..start.checked_add(record.length() as usize)?)
}

/// `glyf` の表と `loca` の表の、字体の中の場所。
pub(super) struct SimpleGlyf {
    loca: Range<usize>,
    glyf: Range<usize>,
    long: bool,
}

impl SimpleGlyf {
    fn new(font: &FontRef<'_>) -> Option<Self> {
        Some(Self {
            loca: table_range(font, b"loca")?,
            glyf: table_range(font, b"glyf")?,
            long: font.head().ok()?.index_to_loc_format() == 1,
        })
    }

    /// 覚えに置かない字形の手間。上限を超える字形、部品の多い合成の字形、読めない字形は
    /// `None`。
    fn quick(&self, data: &[u8], glyph: u16) -> Option<Cost> {
        if let Some(points) = self.points(data, glyph) {
            return Some(Cost {
                points,
                ..Cost::default()
            });
        }
        let mut cost = Cost::default();
        self.parts(data, glyph, 0, &mut cost)?;
        cost.within().then_some(cost)
    }

    /// 合成の字形の部品を足す。
    fn parts(&self, data: &[u8], glyph: u16, depth: u32, cost: &mut Cost) -> Option<()> {
        let glyph = self.data(data, glyph)?;
        if depth > MAX_DEPTH {
            return None;
        }
        let u16_at = |at: usize| Some(u16::from_be_bytes(glyph.get(at..at + 2)?.try_into().ok()?));
        let mut at = 10;
        loop {
            let flags = u16_at(at)?;
            let part = u16_at(at + 2)?;
            // 引数（語か字節の 2 つ）と、拡大の値の分を進む。
            at += 4 + if flags & 0x0001 != 0 { 4 } else { 2 };
            at += match flags {
                f if f & 0x0008 != 0 => 2,
                f if f & 0x0040 != 0 => 4,
                f if f & 0x0080 != 0 => 8,
                _ => 0,
            };
            if at > glyph.len() {
                return None;
            }
            cost.edges += 1;
            if cost.edges > SMALL_EDGES {
                return None;
            }
            match self.points(data, part) {
                Some(points) => cost.points = cost.points.saturating_add(points),
                None => self.parts(data, part, depth + 1, cost)?,
            }
            if flags & 0x0020 == 0 {
                return Some(());
            }
        }
    }

    /// 合成の字形の手間。
    fn composite(&self, data: &[u8], glyph: u32, cost: &mut Cost) -> Result<(), GlyphError> {
        let table = |range: &Range<usize>| data.get(range.clone()).map(FontData::new);
        let (Some(loca), Some(glyf)) = (table(&self.loca), table(&self.glyf)) else {
            return Err(GlyphError::Failed);
        };
        let loca = skrifa::raw::tables::loca::Loca::read_with_args(loca, &self.long);
        let glyf = skrifa::raw::tables::glyf::Glyf::read(glyf);
        match (loca, glyf) {
            (Ok(loca), Ok(glyf)) => glyf_cost(&loca, &glyf, glyph, cost),
            _ => Err(GlyphError::Failed),
        }
    }

    /// 単純な字形か空の字形の点の数。合成の字形と読めない字形は `None`。
    fn points(&self, data: &[u8], glyph: u16) -> Option<u32> {
        let glyph = self.data(data, glyph)?;
        if glyph.is_empty() {
            return Some(0);
        }
        let u16_at = |at: usize| Some(u16::from_be_bytes(glyph.get(at..at + 2)?.try_into().ok()?));
        let contours = usize::try_from(u16_at(0)? as i16).ok()?;
        match contours {
            0 => Some(0),
            n => Some(u32::from(u16_at(8 + 2 * n)?) + 1),
        }
    }

    /// 字形の字節。空の字形は空。
    fn data<'a>(&self, data: &'a [u8], glyph: u16) -> Option<&'a [u8]> {
        let u16_at = |data: &[u8], at: usize| {
            Some(u16::from_be_bytes(data.get(at..at + 2)?.try_into().ok()?))
        };
        let loca = data.get(self.loca.clone())?;
        let glyph = usize::from(glyph);
        let (start, end) = if self.long {
            let at = |i: usize| {
                let bytes = loca.get(4 * i..4 * i + 4)?;
                Some(u32::from_be_bytes(bytes.try_into().ok()?) as usize)
            };
            (at(glyph)?, at(glyph + 1)?)
        } else {
            let at = |i: usize| Some(usize::from(u16_at(loca, 2 * i)?) * 2);
            (at(glyph)?, at(glyph + 1)?)
        };
        if start == end {
            return Some(&[]);
        }
        data.get(self.glyf.clone())?.get(start..end)
    }
}

/// `skrifa` が輪郭を取る表。
enum Kind<'a> {
    Varc(skrifa::raw::tables::varc::Varc<'a>, Option<Box<Kind<'a>>>),
    Glyf(
        skrifa::raw::tables::loca::Loca<'a>,
        skrifa::raw::tables::glyf::Glyf<'a>,
    ),
    Cff(CffFontRef<'a>, &'a [u8]),
}

/// `skrifa` の `OutlineGlyphCollection::new` と同じ順（`VARC`、`glyf`、`CFF2`、`CFF `）。
fn kind<'a>(font: &FontRef<'a>) -> Option<Kind<'a>> {
    let base = || {
        if let (Ok(loca), Ok(glyf)) = (font.loca(None), font.glyf()) {
            return Some(Kind::Glyf(loca, glyf));
        }
        if let Some(data) = font.table_data(skrifa::Tag::new(b"CFF2")) {
            let data = data.as_bytes();
            if let Ok(cff) = CffFontRef::new_cff2(data, None) {
                return Some(Kind::Cff(cff, data));
            }
        }
        let data = font.table_data(skrifa::Tag::new(b"CFF "))?.as_bytes();
        let cff = CffFontRef::new_cff(data, 0, None).ok()?;
        Some(Kind::Cff(cff, data))
    };
    match font.varc() {
        Ok(varc) => Some(Kind::Varc(varc, base().map(Box::new))),
        Err(_) => base(),
    }
}

fn measure(
    face: &Face<'_>,
    prep: &Prep,
    glyph: u16,
    stopped: &dyn Fn() -> bool,
) -> Result<Cost, GlyphError> {
    if stopped() {
        return Err(GlyphError::Cancelled);
    }
    let mut cost = Cost::default();
    match prep {
        Prep::Glyf(glyf) => {
            glyf.composite(face.data, u32::from(glyph), &mut cost)?;
            return Ok(cost);
        }
        Prep::Cff(cff) => {
            cff.cost(face.data, u32::from(glyph), &mut cost, stopped)?;
            return Ok(cost);
        }
        Prep::Other => {}
    }
    let Ok(font) = FontRef::from_index(face.data, face.index) else {
        return Err(GlyphError::Failed);
    };
    // 輪郭の表が無い字体（色のビットマップだけなど）は、たどる物が無い。
    let Some(kind) = kind(&font) else {
        return Ok(Cost::default());
    };
    add_glyph(face, &kind, u32::from(glyph), &mut cost, stopped)?;
    Ok(cost)
}

fn add_glyph(
    face: &Face<'_>,
    kind: &Kind<'_>,
    glyph: u32,
    cost: &mut Cost,
    stopped: &dyn Fn() -> bool,
) -> Result<(), GlyphError> {
    match kind {
        Kind::Glyf(loca, glyf) => glyf_cost(loca, glyf, glyph, cost),
        Kind::Cff(cff, data) => cff_cost(face, cff, data, glyph, cost, stopped),
        Kind::Varc(varc, base) => {
            let mut walk = Varc {
                face,
                varc,
                base: base.as_deref(),
                path: Vec::new(),
            };
            walk.add(glyph, cost, stopped)
        }
    }
}

fn glyf_cost(
    loca: &skrifa::raw::tables::loca::Loca<'_>,
    glyf: &skrifa::raw::tables::glyf::Glyf<'_>,
    glyph: u32,
    cost: &mut Cost,
) -> Result<(), GlyphError> {
    let mut left = vec![(GlyphId::new(glyph), 0)];
    while let Some((glyph, depth)) = left.pop() {
        match loca.get_glyf(glyph, glyf) {
            Ok(None) => {}
            Ok(Some(Glyph::Simple(simple))) => {
                cost.points = cost.points.saturating_add(simple.num_points() as u32);
            }
            Ok(Some(Glyph::Composite(composite))) if depth <= MAX_DEPTH => {
                for component in composite.components() {
                    cost.edges += 1;
                    if !cost.within() {
                        return Err(GlyphError::TooLarge);
                    }
                    left.push((component.glyph.into(), depth + 1));
                }
            }
            // 深すぎる合成と読めない字形は、`skrifa` もそこで読むのをやめる。
            Ok(Some(Glyph::Composite(_))) | Err(_) => {}
        }
        if !cost.within() {
            return Err(GlyphError::TooLarge);
        }
    }
    Ok(())
}

/// `VARC` の部品をたどる。`skrifa` と同じく、覆いの中の字形で、辿っている途中でない物は
/// その部品へ進み、ほかは下の表の輪郭を描く。部品の条件は見ず、全部を数える。
struct Varc<'a, 'b> {
    face: &'b Face<'b>,
    varc: &'b skrifa::raw::tables::varc::Varc<'a>,
    base: Option<&'b Kind<'a>>,
    path: Vec<u32>,
}

impl Varc<'_, '_> {
    fn add(
        &mut self,
        glyph: u32,
        cost: &mut Cost,
        stopped: &dyn Fn() -> bool,
    ) -> Result<(), GlyphError> {
        let index = self
            .varc
            .coverage()
            .ok()
            .and_then(|coverage| coverage.get(GlyphId::new(glyph)));
        let Some(index) = index else {
            return self.base(glyph, cost, stopped);
        };
        let Ok(components) = self.varc.glyph(index.into()) else {
            return Err(GlyphError::Failed);
        };
        if self.path.len() > MAX_DEPTH as usize {
            return Ok(());
        }
        self.path.push(glyph);
        for component in components.components() {
            let Ok(component) = component else {
                break;
            };
            cost.edges += 1;
            if !cost.within() {
                return Err(GlyphError::TooLarge);
            }
            let part = component.gid().to_u32();
            if part != glyph && !self.path.contains(&part) {
                self.add(part, cost, stopped)?;
            } else {
                self.base(part, cost, stopped)?;
            }
        }
        self.path.pop();
        Ok(())
    }

    fn base(
        &self,
        glyph: u32,
        cost: &mut Cost,
        stopped: &dyn Fn() -> bool,
    ) -> Result<(), GlyphError> {
        match self.base {
            Some(base) => add_glyph(self.face, base, glyph, cost, stopped),
            None => Ok(()),
        }
    }
}

/// 輪郭を捨てる受け手。
struct Nowhere;

impl CommandSink for Nowhere {
    fn move_to(&mut self, _: Fixed, _: Fixed) {}
    fn line_to(&mut self, _: Fixed, _: Fixed) {}
    fn curve_to(&mut self, _: Fixed, _: Fixed, _: Fixed, _: Fixed, _: Fixed, _: Fixed) {}
    fn close(&mut self) {}
}

/// 部分手続きを引くたびに、その長さを数える。
struct Counting<'a> {
    inner: (&'a [u8], &'a Index<'a>, &'a Index<'a>, &'a Index<'a>),
    glyphs: u32,
    used: Cell<u32>,
    limit: u32,
    over: Cell<bool>,
    halted: Cell<bool>,
    stopped: &'a dyn Fn() -> bool,
}

impl Counting<'_> {
    fn charge(&self, bytes: usize) -> Result<(), Error> {
        if (self.stopped)() {
            self.halted.set(true);
            return Err(Error::InvalidFontFormat);
        }
        // 空の部分手続きの呼び出しも数える。
        let bytes = u32::try_from(bytes.max(1)).unwrap_or(u32::MAX);
        let used = self.used.get().saturating_add(bytes);
        self.used.set(used);
        if used > self.limit {
            self.over.set(true);
            return Err(Error::InvalidFontFormat);
        }
        Ok(())
    }
}

impl CharstringContext for Counting<'_> {
    fn kind(&self) -> CharstringKind {
        CharstringKind::Type2
    }

    fn seac_components(&self, base_code: i32, accent_code: i32) -> Result<[&[u8]; 2], Error> {
        // 部品は文字集合の表を頭から探して引く。
        self.charge(self.glyphs as usize)?;
        let parts = self.inner.seac_components(base_code, accent_code)?;
        self.charge(parts[0].len())?;
        self.charge(parts[1].len())?;
        Ok(parts)
    }

    fn global_subr(&self, index: i32) -> Result<&[u8], Error> {
        let subr = self.inner.global_subr(index)?;
        self.charge(subr.len())?;
        Ok(subr)
    }

    fn subr(&self, index: i32) -> Result<&[u8], Error> {
        let subr = self.inner.subr(index)?;
        self.charge(subr.len())?;
        Ok(subr)
    }
}

/// 読む辞書（Top・Font・Private）の字節。長すぎる辞書があれば `None`。
fn dictionaries(data: &[u8], cff2: bool, fd: u16) -> Option<u32> {
    let top = if cff2 {
        skrifa::raw::tables::cff2::Cff2::read(data.into())
            .ok()?
            .top_dict_data()
    } else {
        skrifa::raw::tables::cff::Cff::read(data.into())
            .ok()?
            .top_dicts()
            .get(0)
            .ok()?
    };
    if top.len() > MAX_DICT {
        return None;
    }
    // どの辞書のどの項目が使われるかは読み手が決めるので、書いてある範囲の全部の最大で確かめる。
    let mut fonts = None;
    let mut private = 0;
    for entry in dict::entries(top, None).flatten() {
        match entry {
            dict::Entry::FdArrayOffset(at) => fonts = Some(at),
            dict::Entry::PrivateDictRange(range) => private = private.max(range.len()),
            _ => {}
        }
    }
    let mut read = top.len();
    if let Some(at) = fonts {
        let font = data
            .get(at..)
            .and_then(|data| Index::new(data, cff2).ok())
            .and_then(|fonts| fonts.get(fd.into()).ok())?;
        if font.len() > MAX_DICT {
            return None;
        }
        read += font.len();
        private = dict::entries(font, None)
            .flatten()
            .filter_map(|entry| match entry {
                dict::Entry::PrivateDictRange(range) => Some(range.len()),
                _ => None,
            })
            .fold(private, usize::max);
    }
    (private <= MAX_DICT).then_some((read + private) as u32)
}

/// 描くとき（`scaler`）と同じ軸の値。
fn coords(face: &Face<'_>) -> Vec<F2Dot14> {
    let wght = swash::Tag::from_be_bytes(*b"wght");
    let variations = face.swash.variations();
    let Some(axis) = variations.find_by_tag(wght) else {
        return Vec::new();
    };
    let value = f32::from(face.weight)
        .max(axis.min_value())
        .min(axis.max_value());
    variations
        .normalized_coords([(wght, value)])
        .map(F2Dot14::from_bits)
        .collect()
}

fn cff_cost(
    face: &Face<'_>,
    cff: &CffFontRef<'_>,
    data: &[u8],
    glyph: u32,
    cost: &mut Cost,
    stopped: &dyn Fn() -> bool,
) -> Result<(), GlyphError> {
    let cff2 = cff.version() == 2;
    let glyph_id = GlyphId::new(glyph);
    let Ok(charstring) = cff.charstrings().get(glyph as usize) else {
        // 無い字形は、描く側も読めない。
        return Ok(());
    };
    let fd = cff.subfont_index(glyph_id).unwrap_or(0);
    let Some(dicts) = dictionaries(data, cff2, fd) else {
        return Err(GlyphError::TooLarge);
    };
    let before = cost.bytes.saturating_add(PREPARE).saturating_add(dicts);
    if before > MAX_BYTES {
        return Err(GlyphError::TooLarge);
    }
    let coords = if cff2 { coords(face) } else { Vec::new() };
    let Ok(subfont) = cff.subfont(fd, &coords) else {
        return Err(GlyphError::Failed);
    };
    let local = match subfont.subrs_offset() as usize {
        0 => Index::Empty,
        at => match data.get(at..).and_then(|data| Index::new(data, cff2).ok()) {
            Some(local) => local,
            None => return Err(GlyphError::Failed),
        },
    };
    let blend = match cff.var_store() {
        Some(store) => match BlendState::new(store.clone(), &coords, subfont.vs_index()) {
            Ok(blend) => Some(blend),
            Err(_) => return Err(GlyphError::Failed),
        },
        None => None,
    };
    Program {
        data,
        charstrings: cff.charstrings(),
        global: cff.global_subrs(),
        local: &local,
        glyphs: cff.num_glyphs(),
    }
    .count(charstring, blend, before, cost, stopped)
}

/// 1 字形を解くのに要る索引。
struct Program<'a> {
    data: &'a [u8],
    charstrings: &'a Index<'a>,
    global: &'a Index<'a>,
    local: &'a Index<'a>,
    glyphs: u32,
}

impl Program<'_> {
    /// `charstring` を解いて、`before` に続けて字節を数える。
    fn count<'a>(
        &'a self,
        charstring: &[u8],
        blend: Option<BlendState<'a>>,
        before: u32,
        cost: &mut Cost,
        stopped: &'a dyn Fn() -> bool,
    ) -> Result<(), GlyphError> {
        let context = Counting {
            inner: (self.data, self.charstrings, self.global, self.local),
            glyphs: self.glyphs,
            used: Cell::new(before),
            limit: MAX_BYTES,
            over: Cell::new(false),
            halted: Cell::new(false),
            stopped,
        };
        if context.charge(charstring.len()).is_ok() {
            // 解けない命令は、描く側も同じ所で失敗する。手間は数えた分で収まる。
            let _ = cs::evaluate(&context, blend, charstring, &mut Nowhere);
        }
        if context.halted.get() {
            return Err(GlyphError::Cancelled);
        }
        if context.over.get() {
            return Err(GlyphError::TooLarge);
        }
        cost.bytes = context.used.get();
        Ok(())
    }
}

/// `CFF ` の表の控え。上の辞書が指す場所と、Font DICT ごとの読み。
pub(super) struct CffPrep {
    table: Range<usize>,
    charstrings: usize,
    fd_select: Option<usize>,
    fds: Vec<OnceLock<Result<Fd, GlyphError>>>,
}

#[derive(Clone, Copy)]
struct Fd {
    /// 字ごとの準備と辞書の字節。
    before: u32,
    /// 局所の部分手続きの索引の場所。無ければ 0。
    local: usize,
}

impl CffPrep {
    fn new(
        font_data: &[u8],
        font: &FontRef<'_>,
        cff: &CffFontRef<'_>,
        data: &[u8],
    ) -> Option<Self> {
        let table = table_range(font, b"CFF ")?;
        if font_data.get(table.clone())? != data {
            return None;
        }
        let top = skrifa::raw::tables::cff::Cff::read(data.into())
            .ok()?
            .top_dicts()
            .get(0)
            .ok()?;
        // 読み手（`CffFontRef`）と同じく、同じ項目は後の物を使う。
        let (mut charstrings, mut fd_select) = (None, None);
        for entry in dict::entries(top, None).filter_map(|entry| entry.ok()) {
            match entry {
                dict::Entry::CharstringsOffset(at) => charstrings = Some(at),
                dict::Entry::FdSelectOffset(at) => fd_select = Some(at),
                _ => {}
            }
        }
        let charstrings = charstrings?;
        let fd_select = fd_select.filter(|&at| {
            cff.is_cid()
                && data
                    .get(at..)
                    .is_some_and(|data| FdSelect::read(data.into()).is_ok())
        });
        let index = Index::new(data.get(charstrings..)?, false).ok()?;
        if index.count() != cff.num_glyphs() {
            return None;
        }
        Some(Self {
            table,
            charstrings,
            fd_select,
            fds: (0..cff.num_subfonts().max(1))
                .map(|_| OnceLock::new())
                .collect(),
        })
    }

    fn fd(data: &[u8], fd: u16) -> Result<Fd, GlyphError> {
        let Some(dicts) = dictionaries(data, false, fd) else {
            return Err(GlyphError::TooLarge);
        };
        let before = PREPARE.saturating_add(dicts);
        if before > MAX_BYTES {
            return Err(GlyphError::TooLarge);
        }
        let subfont = CffFontRef::new_cff(data, 0, None)
            .and_then(|cff| cff.subfont(fd, &[]))
            .map_err(|_| GlyphError::Failed)?;
        Ok(Fd {
            before,
            local: subfont.subrs_offset() as usize,
        })
    }

    fn cost(
        &self,
        font: &[u8],
        glyph: u32,
        cost: &mut Cost,
        stopped: &dyn Fn() -> bool,
    ) -> Result<(), GlyphError> {
        let failed = GlyphError::Failed;
        let data = font.get(self.table.clone()).ok_or(failed)?;
        let charstrings = data
            .get(self.charstrings..)
            .and_then(|data| Index::new(data, false).ok())
            .ok_or(failed)?;
        let Ok(charstring) = charstrings.get(glyph as usize) else {
            return Ok(());
        };
        let fd = self
            .fd_select
            .and_then(|at| FdSelect::read(data.get(at..)?.into()).ok())
            .and_then(|fds| fds.font_index(GlyphId::new(glyph)))
            .unwrap_or(0);
        let prepared = match self.fds.get(usize::from(fd)) {
            Some(cell) => *cell.get_or_init(|| Self::fd(data, fd)),
            None => Self::fd(data, fd),
        }?;
        let local = match prepared.local {
            0 => Index::Empty,
            at => data
                .get(at..)
                .and_then(|data| Index::new(data, false).ok())
                .ok_or(failed)?,
        };
        let global: Index<'_> = skrifa::raw::tables::cff::Cff::read(data.into())
            .map_err(|_| failed)?
            .global_subrs()
            .into();
        Program {
            data,
            charstrings: &charstrings,
            global: &global,
            local: &local,
            glyphs: charstrings.count(),
        }
        .count(charstring, None, prepared.before, cost, stopped)
    }
}

#[cfg(test)]
#[path = "outline_cost_tests.rs"]
mod tests;
