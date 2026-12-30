//! CFF の字形の囲みを、解く手間の上限つきで量る。
//!
//! 字形の命令は部分手続きを何度も呼べるので、解く手間は字体の大きさに比例しない。命令を解くのは
//! `read-fonts` で、ここは部分手続きを引く口で、読む字節を呼ばれた回数ぶん数え、上限を超えたら止める。
//! 辞書の長さと字形ごとの準備も数え、長い辞書の字体は量らない。

use std::cell::Cell;
use std::collections::HashMap;

use read_fonts::model::Error;
use read_fonts::ps::cff::index::Index;
use read_fonts::ps::cff::{dict, CffFontRef, Subfont};
use read_fonts::ps::charstring::{
    self, CharstringContext, CharstringKind, ControlBoundsSink, NopFilterSink, TransformSink,
};
use read_fonts::types::{GlyphId, Tag};
use read_fonts::{FontRead as _, FontRef};

/// 1 つの字形を量るときに読む字節の上限。部分手続きは、呼ぶたびに数える。
const MAX_GLYPH_BYTES: u32 = 65_536;
/// 1 章で量るときに読む字節の上限。超えた後は、その章の残りの字形を量らない。普通の数式の章には
/// 余裕がある。
pub(crate) const MAX_CHAPTER_BYTES: u32 = 1_048_576;
#[cfg(test)]
thread_local!(pub(crate) static CHAPTER_LIMIT: Cell<u32> = const { Cell::new(MAX_CHAPTER_BYTES) });
/// 字形ごとの決まった準備（表の見出しと索引の読み）の分。
const PREPARE: u32 = 64;
/// 辞書（Top・Font・Private）1 つの大きさの上限。`read-fonts` は長さを問わず端から端まで読む。
/// 本物は数百字節。
const MAX_DICT: usize = 4_096;

/// 量った結果。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Measured {
    /// 制御点を含む囲みの左端・下端・右端・上端。字体の単位で、上が正。
    Box([f32; 4]),
    /// 描く物が無い。
    Empty,
    /// 読む字節が上限を超える。
    TooMuch,
    /// 数えられる形でない（`CFF ` の表が無い、表が壊れている）。
    Unreadable,
    /// 途中で止める印が立った。
    Stopped,
}

/// 1 章の量り。結果は字形ごとに覚え、章の終わりに捨てる。
#[derive(Default)]
pub(crate) struct CffMeter {
    used: u32,
    subfonts: HashMap<(fontdb::ID, u16), Option<Subfont>>,
    /// 覚える数は、字形ごとの準備を数えるので章の上限で止まる。
    measured: HashMap<(fontdb::ID, u16), Measured>,
    /// 上限で量れない答えを返した。
    over: bool,
}

fn chapter_limit() -> u32 {
    #[cfg(test)]
    return CHAPTER_LIMIT.with(Cell::get);
    #[cfg(not(test))]
    MAX_CHAPTER_BYTES
}

impl CffMeter {
    /// 面 `id`（中身は `data` の `index` 番目、1em は `units`）の字形の囲み。
    pub(crate) fn measure(
        &mut self,
        id: fontdb::ID,
        data: &[u8],
        index: u32,
        units: u16,
        glyph: u16,
        stopped: &dyn Fn() -> bool,
    ) -> Measured {
        if let Some(&found) = self.measured.get(&(id, glyph)) {
            self.over |= found == Measured::TooMuch;
            return found;
        }
        if stopped() {
            return Measured::Stopped;
        }
        let left = chapter_limit().saturating_sub(self.used);
        if left == 0 {
            self.over = true;
            return Measured::TooMuch;
        }
        let limit = MAX_GLYPH_BYTES.min(left);
        let table = FontRef::from_index(data, index)
            .ok()
            .and_then(|font| font.table_data(Tag::new(b"CFF ")));
        let (found, used) = match table {
            Some(table) => {
                let subfonts = &mut self.subfonts;
                let table = table.as_bytes();
                measure_table(
                    table,
                    units,
                    glyph,
                    limit,
                    stopped,
                    |fd, top, cff| match subfonts.entry((id, fd)) {
                        std::collections::hash_map::Entry::Occupied(entry) => (*entry.get(), 0),
                        std::collections::hash_map::Entry::Vacant(entry) => {
                            let (subfont, read) = read_subfont(table, top, fd, cff);
                            (*entry.insert(subfont), read)
                        }
                    },
                )
            }
            None => (Measured::Unreadable, PREPARE),
        };
        // 章の残りで足りなかった字形の後は、何も量らない。
        self.used = if found == Measured::TooMuch && limit < MAX_GLYPH_BYTES {
            chapter_limit()
        } else {
            self.used.saturating_add(used)
        };
        self.over |= found == Measured::TooMuch;
        if found != Measured::Stopped {
            self.measured.insert((id, glyph), found);
        }
        found
    }

    /// 前に聞いた後で、上限で量れない答えがあったか。
    pub(crate) fn take_over(&mut self) -> bool {
        std::mem::take(&mut self.over)
    }

    /// [`CffMeter::measure`] の右端・下端・上端。箱が無いか、整数の幅を超えるときは `None`。
    pub(crate) fn right_bottom_top(
        &mut self,
        id: fontdb::ID,
        data: &[u8],
        index: u32,
        units: u16,
        glyph: u16,
        stopped: &dyn Fn() -> bool,
    ) -> Option<[i16; 3]> {
        let Measured::Box(found) = self.measure(id, data, index, units, glyph, stopped) else {
            return None;
        };
        let whole =
            |v: f32| (v >= f32::from(i16::MIN) && v <= f32::from(i16::MAX)).then_some(v as i16);
        let [left, bottom, right, top] = found;
        whole(left)?;
        Some([whole(right)?, whole(bottom)?, whole(top)?])
    }
}

#[cfg(test)]
impl CffMeter {
    /// 章の上限を使い切った形にする。
    pub(crate) fn spend_all(&mut self) {
        self.used = MAX_CHAPTER_BYTES;
    }
}

/// 部分手続きを引くたびに、その長さを数える。
struct Counting<'a> {
    inner: (&'a [u8], &'a Index<'a>, &'a Index<'a>, &'a Index<'a>),
    glyphs: usize,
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
            return Err(Error::LimitExceeded);
        }
        // 空の部分手続きの呼び出しも数える。
        let bytes = u32::try_from(bytes.max(1)).unwrap_or(u32::MAX);
        let used = self.used.get().saturating_add(bytes);
        self.used.set(used.min(self.limit));
        if used > self.limit {
            self.over.set(true);
            return Err(Error::LimitExceeded);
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
        self.charge(self.glyphs)?;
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

/// 面の `fd` 番の辞書を読む。2 つ目は読む辞書の字節。長すぎる辞書は読まない。
fn read_subfont(table: &[u8], top: &[u8], fd: u16, cff: &CffFontRef<'_>) -> (Option<Subfont>, u32) {
    // どの辞書のどの項目が使われるかは読み手が決めるので、書いてある範囲の全部の最大で確かめる。
    let private = |data: &[u8]| {
        dict::entries(data, None)
            .filter_map(|entry| match entry {
                Ok(dict::Entry::PrivateDictRange(range)) => Some(range.len()),
                _ => None,
            })
            .max()
            .unwrap_or(0)
    };
    let fonts = dict::entries(top, None)
        .filter_map(|entry| match entry {
            Ok(dict::Entry::FdArrayOffset(at)) => table
                .get(at..)
                .and_then(|data| Index::new(data, false).ok()),
            _ => None,
        })
        .last();
    let font = match &fonts {
        Some(fonts) => match fonts.get(fd.into()) {
            Some(font) if font.len() <= MAX_DICT => Some(font),
            _ => return (None, 0),
        },
        None => None,
    };
    let read = font.map_or(0, <[u8]>::len);
    let private = private(top).max(font.map_or(0, private));
    if private > MAX_DICT {
        return (None, read as u32);
    }
    (cff.subfont(fd, &[]).ok(), (read + private) as u32)
}

/// `CFF ` の表の字形を量り、結果と読んだ字節を返す。字節には辞書の長さと準備の分も入る。
fn measure_table(
    table: &[u8],
    units: u16,
    glyph: u16,
    limit: u32,
    stopped: &dyn Fn() -> bool,
    subfont: impl FnOnce(u16, &[u8], &CffFontRef<'_>) -> (Option<Subfont>, u32),
) -> (Measured, u32) {
    let top = read_fonts::tables::cff::Cff::read(table.into())
        .ok()
        .and_then(|cff| cff.top_dicts().get(0))
        .filter(|top| top.len() <= MAX_DICT);
    let Some(top) = top else {
        return (Measured::Unreadable, PREPARE);
    };
    let mut prepared = PREPARE + top.len() as u32;
    let gid = GlyphId::new(u32::from(glyph));
    let Ok(cff) = CffFontRef::new_cff(table, 0, Some(i32::from(units))) else {
        return (Measured::Unreadable, prepared);
    };
    let Some(fd) = cff.subfont_index(gid) else {
        return (Measured::Unreadable, prepared);
    };
    let (subfont, read) = subfont(fd, top, &cff);
    prepared += read;
    let Some(subfont) = subfont else {
        return (Measured::Unreadable, prepared);
    };
    let local = match subfont.subrs_offset() as usize {
        0 => Some(Index::Empty),
        at => table
            .get(at..)
            .and_then(|data| Index::new(data, false).ok()),
    };
    let charstrings = cff.charstrings().clone();
    let (Some(local), Some(charstring)) = (local, charstrings.get(glyph.into())) else {
        return (Measured::Unreadable, prepared);
    };
    let context = Counting {
        inner: (table, &charstrings, cff.global_subrs(), &local),
        glyphs: charstrings.count() as usize,
        used: Cell::new(prepared.min(limit)),
        limit,
        over: Cell::new(prepared > limit),
        halted: Cell::new(false),
        stopped,
    };
    if context.over.get() || context.charge(charstring.len()).is_err() {
        let found = if context.halted.get() {
            Measured::Stopped
        } else {
            Measured::TooMuch
        };
        return (found, context.used.get());
    }
    let mut bounds = ControlBoundsSink::new();
    let result = {
        let mut filter = NopFilterSink::new(&mut bounds);
        let mut sink = TransformSink::new(&mut filter, cff.transform(&subfont, None));
        charstring::evaluate(&context, None, charstring, &mut sink).map(|_| ())
    };
    let found = match result {
        _ if context.halted.get() => Measured::Stopped,
        _ if context.over.get() => Measured::TooMuch,
        Err(Error::LimitExceeded) => Measured::TooMuch,
        Err(_) => Measured::Unreadable,
        Ok(()) => bounds.bounding_box().map_or(Measured::Empty, |b| {
            Measured::Box([b.x_min, b.y_min, b.x_max, b.y_max].map(|v| v.to_f32()))
        }),
    };
    (found, context.used.get())
}

#[cfg(test)]
mod tests {
    use super::*;

    const CFF: &[u8] = include_bytes!("../../tests/fonts/HayateTestCff.otf");

    fn never() -> bool {
        false
    }

    fn id(n: usize) -> fontdb::ID {
        let mut db = fontdb::Database::new();
        for _ in 0..=n {
            db.load_font_data(CFF.to_vec());
        }
        let found = db.faces().nth(n).unwrap().id;
        found
    }

    fn index(items: &[Vec<u8>]) -> Vec<u8> {
        let mut out = u16::try_from(items.len()).unwrap().to_be_bytes().to_vec();
        if items.is_empty() {
            return out;
        }
        out.push(4);
        let mut at = 1u32;
        out.extend(at.to_be_bytes());
        for item in items {
            at += item.len() as u32;
            out.extend(at.to_be_bytes());
        }
        out.extend(items.concat());
        out
    }

    /// Top DICT の整数。長さが値に依らない形で書く。
    fn number(v: usize) -> Vec<u8> {
        let mut out = vec![29];
        out.extend((v as i32).to_be_bytes());
        out
    }

    /// 字形と全体の部分手続きだけを持つ `CFF ` の表。
    fn table(glyphs: &[Vec<u8>], subrs: &[Vec<u8>]) -> Vec<u8> {
        let header = [1, 0, 4, 4];
        let name = index(&[b"t".to_vec()]);
        let strings = index(&[]);
        let subrs = index(subrs);
        let dict = |charstrings: usize, private: usize| {
            [
                number(charstrings),
                vec![17],
                number(0),
                number(private),
                vec![18],
            ]
            .concat()
        };
        let top = index(&[dict(0, 0)]).len();
        let charstrings = header.len() + name.len() + top + strings.len() + subrs.len();
        let glyphs = index(glyphs);
        let top = index(&[dict(charstrings, charstrings + glyphs.len())]);
        [header.to_vec(), name, top, strings, subrs, glyphs].concat()
    }

    fn measure(table: &[u8], glyph: u16, limit: u32) -> (Measured, u32) {
        measure_table(table, 1000, glyph, limit, &never, |fd, top, cff| {
            read_subfont(table, top, fd, cff)
        })
    }

    /// 全体の部分手続き `n` を呼ぶ。番号は 107 を引いて書く。
    fn call(n: usize) -> [u8; 2] {
        [(139 + n - 107) as u8, 29]
    }

    #[test]
    fn a_glyph_of_the_test_font_has_the_box_of_its_outline() {
        use skrifa::instance::{LocationRef, Size};
        use skrifa::outline::{DrawSettings, OutlinePen};
        use skrifa::MetadataProvider as _;
        #[derive(Default)]
        struct Points(Vec<(f32, f32)>);
        impl OutlinePen for Points {
            fn move_to(&mut self, x: f32, y: f32) {
                self.0.push((x, y));
            }
            fn line_to(&mut self, x: f32, y: f32) {
                self.0.push((x, y));
            }
            fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
                self.0.extend([(cx, cy), (x, y)]);
            }
            fn curve_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) {
                self.0.extend([(a, b), (c, d), (x, y)]);
            }
            fn close(&mut self) {}
        }
        let font = skrifa::FontRef::new(CFF).unwrap();
        let outlines = font.outline_glyphs();
        let units = font
            .metrics(Size::unscaled(), LocationRef::default())
            .units_per_em;
        let face = id(0);
        let mut meter = CffMeter::default();
        let (mut boxes, mut empty) = (0, 0);
        for (glyph, outline) in outlines.iter() {
            let glyph = u16::try_from(glyph.to_u32()).unwrap();
            let mut points = Points::default();
            let settings = DrawSettings::unhinted(Size::unscaled(), LocationRef::default());
            outline.draw(settings, &mut points).unwrap();
            match meter.measure(face, CFF, 0, units, glyph, &never) {
                Measured::Box([x_min, y_min, x_max, y_max]) => {
                    boxes += 1;
                    let fold = |pick: fn(f32, f32) -> f32, of: fn(&(f32, f32)) -> f32| {
                        points.0.iter().map(of).reduce(pick).unwrap()
                    };
                    let want = [
                        fold(f32::min, |p| p.0),
                        fold(f32::min, |p| p.1),
                        fold(f32::max, |p| p.0),
                        fold(f32::max, |p| p.1),
                    ];
                    for (got, want) in [x_min, y_min, x_max, y_max].into_iter().zip(want) {
                        assert!((got - want).abs() <= 1.0, "{glyph}: {got} {want}");
                    }
                }
                Measured::Empty => {
                    empty += 1;
                    assert!(points.0.is_empty(), "{glyph}");
                }
                other => panic!("{glyph}: {other:?}"),
            }
        }
        assert!(boxes > 10 && empty > 0, "{boxes} {empty}");
    }

    #[test]
    fn repeated_subroutines_stop_at_the_limit() {
        // 9 段。どの段も次の段を 40 回呼ぶ。全部を解くと 40 の 9 乗回になる。
        let mut subrs: Vec<Vec<u8>> = (1..9)
            .map(|next| [call(next).repeat(40), vec![11]].concat())
            .collect();
        subrs.push(vec![11]);
        let table = table(&[[call(0).to_vec(), vec![14]].concat()], &subrs);
        let (found, used) = measure(&table, 0, MAX_GLYPH_BYTES);
        assert_eq!((found, used), (Measured::TooMuch, MAX_GLYPH_BYTES));
    }

    #[test]
    fn long_runs_of_numbers_are_counted() {
        // 数だけを並べて stack を空ける部分手続き（hstem）を、何度も呼ぶ。
        let subr = [vec![139; 40], vec![1, 11]].concat();
        let glyph = [call(0).repeat(2000), vec![14]].concat();
        let table = table(&[glyph], std::slice::from_ref(&subr));
        assert_eq!(measure(&table, 0, MAX_GLYPH_BYTES).0, Measured::TooMuch);
        let (found, used) = measure(&table, 0, 200_000);
        assert_eq!(found, Measured::Empty);
        // 準備と辞書の分は、`endchar` だけの同じ形の表で量る（本体の 1 字節を引く）。
        let other = measure(&self::table(&[vec![14]], &[subr]), 0, 200_000).1 - 1;
        assert_eq!(used, other + 2000 * 42 + 4001);
    }

    /// `CFF ` の表だけを持つ sfnt。
    fn sfnt(table: &[u8]) -> Vec<u8> {
        let mut out = b"OTTO".to_vec();
        out.extend([0, 1, 0, 16, 0, 0, 0, 0]);
        out.extend(b"CFF ");
        out.extend([0; 4]);
        out.extend(28u32.to_be_bytes());
        out.extend((table.len() as u32).to_be_bytes());
        out.extend(table);
        out
    }

    #[test]
    fn the_chapter_total_stops_the_later_glyphs_the_same_way_every_time() {
        let long = [[139, 139, 1].repeat(20_000), vec![14]].concat();
        let glyphs: Vec<Vec<u8>> = (0..100).map(|_| long.clone()).collect();
        let data = sfnt(&table(&glyphs, &[]));
        let face = id(0);
        let ask = |meter: &mut CffMeter, glyph| meter.measure(face, &data, 0, 1000, glyph, &never);
        let run = || {
            let mut meter = CffMeter::default();
            let answers: Vec<_> = (0..100).map(|glyph| ask(&mut meter, glyph)).collect();
            // 覚えた答えは、上限に達した後も変わらない。
            assert_eq!(ask(&mut meter, 0), Measured::Empty);
            answers
        };
        let answers = run();
        assert_eq!(answers, run());
        // 60,001 字節の字形は 17 個まで。
        assert_eq!(
            answers.iter().filter(|&&a| a == Measured::Empty).count(),
            17
        );
        assert!(answers[17..].iter().all(|&a| a == Measured::TooMuch));
    }

    #[test]
    fn a_glyph_is_counted_once_and_nothing_is_read_after_the_chapter_limit() {
        let long = [[139, 139, 1].repeat(20_000), vec![14]].concat();
        let glyphs: Vec<Vec<u8>> = (0..100).map(|_| long.clone()).collect();
        let data = sfnt(&table(&glyphs, &[]));
        let face = id(0);
        let mut meter = CffMeter::default();
        let mut ask = |glyph| {
            let found = meter.measure(face, &data, 0, 1000, glyph, &never);
            (found, meter.used, meter.measured.len())
        };
        let first = ask(0);
        assert_eq!(ask(0), first);
        let spent = (1..=17).map(&mut ask).last().unwrap();
        assert_eq!((spent.0, spent.1), (Measured::TooMuch, MAX_CHAPTER_BYTES));
        for glyph in 18..100 {
            assert_eq!(ask(glyph), spent);
        }
    }

    #[test]
    fn stopping_and_broken_tables_are_answered() {
        let table = table(&[[call(0).to_vec(), vec![14]].concat()], &[vec![11]]);
        let stop = || true;
        let got = measure_table(&table, 1000, 0, MAX_GLYPH_BYTES, &stop, |fd, top, cff| {
            read_subfont(&table, top, fd, cff)
        });
        assert_eq!(got.0, Measured::Stopped);
        assert_eq!(measure(&table, 1, MAX_GLYPH_BYTES).0, Measured::Unreadable);
        assert_eq!(measure(b"xx", 0, MAX_GLYPH_BYTES).0, Measured::Unreadable);
        let mut meter = CffMeter::default();
        assert_eq!(
            meter.measure(id(0), b"xx", 0, 1000, 0, &never),
            Measured::Unreadable
        );
    }

    /// Private DICT が `private` 字節の表。`fds` が 0 でなければ CID の形にし、どの FD も同じ範囲を指す。
    fn table_with(glyphs: &[Vec<u8>], private: usize, fds: usize) -> Vec<u8> {
        let header = [1, 0, 4, 4];
        let name = index(&[b"t".to_vec()]);
        let empty = index(&[]);
        let count = glyphs.len();
        let glyphs = index(glyphs);
        let dict = [0x8b, 20].repeat(private / 2);
        let range = |at: usize| [number(dict.len()), number(at), vec![18]].concat();
        let top = |charstrings: usize, select: usize, array: usize, at: usize| {
            let mut top = [number(charstrings), vec![17]].concat();
            if fds == 0 {
                top.extend(range(at));
            } else {
                let ros = [number(0), number(0), number(0), vec![12, 30]].concat();
                let rest = [number(array), vec![12, 36], number(select), vec![12, 37]].concat();
                top = [ros, top, rest].concat();
            }
            index(&[top])
        };
        let charstrings = header.len() + name.len() + top(0, 0, 0, 0).len() + 2 * empty.len();
        let select = charstrings + glyphs.len();
        let selected: Vec<u8> = (0..count).map(|g| (g % fds.max(1)) as u8).collect();
        let selected = [vec![0], selected].concat();
        let array = select + selected.len();
        let font_dicts = |at: usize| index(&vec![range(at); fds]);
        let at = array + if fds == 0 { 0 } else { font_dicts(0).len() };
        let mut table = [
            header.to_vec(),
            name,
            top(charstrings, select, array, at),
            empty.clone(),
            empty,
            glyphs,
        ]
        .concat();
        if fds > 0 {
            table.extend(selected);
            table.extend(font_dicts(at));
        } else {
            table.resize(at, 0);
        }
        table.extend(dict);
        table
    }

    #[test]
    fn a_long_private_dict_is_not_read() {
        for fds in [0, 3] {
            let glyphs = vec![vec![14]; 4];
            let found = |private| measure(&table_with(&glyphs, private, fds), 1, 65_536).0;
            assert_eq!(found(4_096), Measured::Empty, "{fds}");
            assert_eq!(found(4_098), Measured::Unreadable, "{fds}");
        }
    }

    /// 読み手が Top DICT の Private を使う書き方でも、長ければ読まない。
    #[test]
    fn a_long_private_dict_of_the_top_dict_is_not_read_past_a_second_font_array() {
        let found = |private: usize| {
            let header = [1, 0, 4, 4];
            let name = index(&[b"t".to_vec()]);
            let empty = index(&[]);
            let glyphs = index(&[vec![14], vec![14]]);
            let long = [0x8b, 20].repeat(private / 2);
            let range = |len: usize, at: usize| [number(len), number(at), vec![18]].concat();
            let top = |charstrings: usize, array: usize, at: usize| {
                index(&[[
                    number(charstrings),
                    vec![17],
                    range(long.len(), at),
                    number(array),
                    vec![12, 36],
                    number(1 << 20),
                    vec![12, 36],
                ]
                .concat()])
            };
            let charstrings = header.len() + name.len() + top(0, 0, 0).len() + 2 * empty.len();
            let array = charstrings + glyphs.len();
            let at = array + index(&[range(0, 0)]).len();
            let table = [
                header.to_vec(),
                name,
                top(charstrings, array, at),
                empty.clone(),
                empty,
                glyphs,
                index(&[range(0, at)]),
                long,
            ]
            .concat();
            measure(&table, 1, 65_536).0
        };
        assert_eq!(found(4_096), Measured::Empty);
        assert_eq!(found(4_098), Measured::Unreadable);
    }

    /// 辞書の長さと字形ごとの準備は、量れない字形でも章の合計に入る。
    #[test]
    fn dictionaries_and_preparation_count_toward_the_chapter() {
        let glyphs = vec![vec![14]; 4];
        for fds in [0, 3] {
            let font = sfnt(&table_with(&glyphs, 4_000, fds));
            let mut meter = CffMeter::default();
            meter.measure(id(0), &font, 0, 1000, 1, &never);
            assert!(meter.used >= 4_000 + PREPARE, "{fds} {}", meter.used);
        }
        let mut meter = CffMeter::default();
        meter.measure(id(0), &sfnt(&[1, 0, 4, 4]), 0, 1000, 1, &never);
        assert!(meter.used >= PREPARE, "{}", meter.used);
    }

    /// seac は文字集合の表を引くので、字形の数も数える。
    #[test]
    fn a_seac_glyph_counts_the_glyphs_of_the_font() {
        let code = 139 + 65;
        let mut glyphs = vec![vec![139, 139, code, code, 14]; 300];
        // 部品の字形（'A'）は描く物が無い。
        glyphs[34] = vec![14];
        let table = table_with(&glyphs, 0, 0);
        assert_eq!(measure(&table, 1, 65_536).0, Measured::Empty);
        assert_eq!(measure(&table, 1, 250).0, Measured::TooMuch);
    }
}
