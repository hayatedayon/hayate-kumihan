//! 整形。属性 1 つの文字列を、行（`\r`・`\n` の区切り）ごとに、向きの規則（UAX #9）で区間に分け、
//! 語に分け、字体の候補の順に整形して、画面の左から右の順の字形にする。右から左・タブを含む。
//!
//! 手順:
//! 0. 文字列を `\r`・`\n` で行に分ける（`\r\n`・`\n\r` は 1 つの行末）。行ごとに `unicode_bidi` で段落の向きと
//!    文字ごとの水準を決め（`adjust_levels`、行末の空白などを段落の水準に戻す L1）、水準が同じ続きを
//!    区間にして、次の 1〜3 を区間ごとに行う。行の向きと区間の向きが違う区間は、語の並びを逆にする。
//!    行が右から左なら、語の中の字形を逆にする。区間は L2 の規則で並べ替え、行が右から左なら逆の順に
//!    出す。タブは空白として整形し、前進幅を「空白の前進幅 × タブ幅（8）」の区切りまで伸ばす。
//! 1. 語に分ける。`unicode_linebreak::linebreaks` の切れ目ごとに語を作り、末尾の空白は 1 文字ずつ
//!    空白の語にする。切れ目が ASCII 約物 2 つの間のときは、その 2 文字を整形して合字か文脈による
//!    代替が起きるなら切らない（探りの整形）。
//! 2. 語ごとに、語に出てくる文字種（Common・Inherited・Latin・Unknown を除く）を集め、候補の順の
//!    最初の面で整形する。字形番号 0 の字は、次の候補で整形し直して差し替える。
//! 3. 字形の前進幅は `x_advance / units_per_em` に字の大きさを掛けた値。面が斜体でなく指定が
//!    斜体なら `FAKE_ITALIC` を足す。字形の終わりは、次の字形の始まり。
//!
//! 呼ぶ側が段を渡す道（`ShapeLevels`）もある。このときは 0 で段を決めず、渡された段が同じ続きを
//! 区間にする。順を `Logical` にすると、画面の順ではなく論理順で返す: 字形のまとまり（同じ字の範囲を持つ
//! 字形）の順は字の位置の増える順で、まとまりの中の字形の順は整形が返した順のまま（行を割った後に、
//! 呼ぶ側が `bidi::reorder_line` で並べ直す）。
//!
//! 字形の番号が 16 ビットに収まらない字体（壊れた字体）の字形は、無いものとして扱い、次の候補で組む。
//! 整形の結果は、cosmic-text で整形していたときの結果と同じ（`shaper_golden` の控えと突き合わせる）。
//! 右から左の整形のうち、harfrust 0.5.2（cosmic-text が使っていた版）と 0.16.2 とで出力が違う
//! 場合（同じ cluster の字形の順と、対の字間調整が付く字形）は、HarfBuzz の今の出力と同じ 0.16.2 に従う。

use super::bidi::{may_reorder, reorder_line, reset_trailing};
use crate::font_order::Request;
use crate::fonts::{Face, FontSystem, GlyphFlags};
use fontdb::{Family, Stretch, Style, Weight, ID};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use unicode_script::{Script, UnicodeScript};

/// 探りの整形をした回数（テストで、探りの道を通ったことを確かめる）。
#[cfg(test)]
pub(super) static PROBES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// 整形した字形 1 つ（行の中の位置は、バイトで数える）。
#[derive(Clone, Debug)]
pub(super) struct RawGlyph {
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) font_id: ID,
    pub(super) glyph_id: u16,
    pub(super) font_weight: Weight,
    pub(super) cache_key_flags: GlyphFlags,
    pub(super) font_size: f32,
    /// 字形の前進幅（画素）。`x_advance / units_per_em` に字の大きさを掛けた値。
    pub(super) w: f32,
    /// 描く位置のずれ（画素）。右と上が正。前進幅が 0 の字形（記号）は、まとまりの後ろの位置からのずれ。
    pub(super) x_offset: f32,
    pub(super) y_offset: f32,
    /// この字形を整形した区間の段。
    pub(super) span_level: SpanLevel,
}

/// 整形した区間の段（UAX #9 の embedding level）。行を割る前の値で、L1 を掛けていないので、行の並べ直しには
/// 使えない（`reorder_line` に渡せない型にしてある）。並べ直しは、行ごとの `BlockLevels::line_levels` を字形の
/// `start` で引いた段で行う。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct SpanLevel(unicode_bidi::Level);

impl SpanLevel {
    /// 右から左の区間の字形か（当たり判定の前と後ろを決めるのに使う）。
    #[cfg_attr(not(test), expect(dead_code, reason = "行を割った後の並べ直しで使う"))]
    pub(super) fn is_rtl(self) -> bool {
        self.0.is_rtl()
    }
}

/// `shape_line` が返す字形の順。段を渡すときに選ぶ。
#[derive(Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(test), expect(dead_code, reason = "行を割った後の並べ直しで使う"))]
pub(super) enum ShapeOrder {
    /// 段を渡さないときと同じ順（行ごとに並べ直す。右から左の行は、左右が鏡に映った順になる）。
    /// `base` は段落の段。段を渡さない道と一緒に無くなる。
    LegacyVisual { base: unicode_bidi::Level },
    /// 論理順。字形のまとまり（同じ字の範囲を持つ字形）の順が、字の位置の増える順。まとまりの中は、
    /// どの向きの区間でも、前進幅のある字形の後ろに記号が並び、記号のずれはまとまりの後ろのペンの位置から
    /// 測ってある（`marks_after_base`）。並べ直す側がまとまりの中を逆にすると、記号がずれの分だけ外れるので、
    /// 逆にしない。
    /// タブは区切りまで伸ばさず、空白の幅で返す（伸ばす量は見た目の位置で決まるので、並べ直した側が
    /// 伸ばす）。
    Logical,
}

/// 文字列の段を誰が決めるか。
pub(super) enum ShapeLevels<'a> {
    /// 整形器が行ごとに決め、画面の左から右の順に並べる。
    Detect,
    /// 呼ぶ側が、右から左の字も向きの制御も無いと確かめてある。段は全部 0 で、字は調べ直さない。
    #[cfg_attr(not(test), expect(dead_code, reason = "行を割った後の並べ直しで使う"))]
    Ltr,
    /// 呼ぶ側が決めた段。
    #[cfg_attr(not(test), expect(dead_code, reason = "行を割った後の並べ直しで使う"))]
    Given {
        /// `shape_line` に渡す文字列のバイトごとの段。行の終わりの空白を戻す（L1）かは、呼ぶ側が決める。
        levels: &'a [unicode_bidi::Level],
        order: ShapeOrder,
    },
}

/// 整形した字形と、em に対する前進幅（タブの前進幅を伸ばすために覚える）。
#[derive(Clone, Debug)]
struct Sg {
    glyph: RawGlyph,
    x_advance: f32,
}

/// 同じ水準の字の続きを整形した区間。
struct Span {
    level: unicode_bidi::Level,
    /// 区間の字形。語ごとに確保せず、1 本に続けて持つ。
    glyphs: Vec<Sg>,
    /// 語ごとの `glyphs` の範囲。並びが語の順。
    words: Vec<std::ops::Range<usize>>,
}

impl Span {
    /// 段を渡さないときの順にする下ごしらえ。行が右から左なら語の中の字形を逆にし、行と向きが違う
    /// 区間は語の並びを逆にする。
    fn mirror_for_line(&mut self, line_rtl: bool) {
        if line_rtl {
            for word in &self.words {
                reverse_clusters(&mut self.glyphs[word.clone()]);
            }
        }
        if line_rtl != self.level.is_rtl() {
            self.words.reverse();
        }
    }
}

/// まとまりの順を逆にする。まとまりの中の順（親の字の後ろに記号）は保つ。
fn reverse_clusters(glyphs: &mut [Sg]) {
    glyphs.reverse();
    for cluster in glyphs.chunk_by_mut(|a, b| a.glyph.start == b.glyph.start) {
        cluster.reverse();
    }
}

/// まとまりの先頭に並ぶ前進幅 0 の字形（親の字より前に返る記号）を、親の字のすぐ後ろへ移す。ずれは、
/// 整形が置くつもりだった位置から、親の字の後ろの位置へ測り直す。親の字より後ろの字形は、順もずれも
/// 整形のまま。最初の前進幅つきの字形が無いか、字の無い字形のまとまりは、そのまま。
fn marks_after_base(glyphs: &mut [Sg], size: f32) {
    for cluster in glyphs.chunk_by_mut(|a, b| a.glyph.start == b.glyph.start) {
        let Some(base) = cluster.iter().position(|sg| sg.x_advance > 0.0) else {
            continue;
        };
        if base == 0 || cluster[base].glyph.glyph_id == 0 {
            continue;
        }
        let advance = size * cluster[base].x_advance;
        for sg in &mut cluster[..base] {
            sg.glyph.x_offset -= advance;
        }
        cluster[..=base].rotate_right(1);
    }
}

/// 区間の語の字形を、見た目の順（語の並びの順）のまま `out` に足す。
fn push_visual(span: &Span, size: f32, out: &mut Vec<RawGlyph>) {
    for word in &span.words {
        for sg in &span.glyphs[word.clone()] {
            let mut glyph = sg.glyph.clone();
            glyph.w = size.mul_add(sg.x_advance, 0.0);
            out.push(glyph);
        }
    }
}

/// 語の字形を、まとまりの順が字の位置の増える順になるように足す。
fn push_logical(glyphs: &[Sg], rtl: bool, size: f32, out: &mut Vec<RawGlyph>) {
    let mut push = |sg: &Sg| {
        let mut glyph = sg.glyph.clone();
        glyph.w = size.mul_add(sg.x_advance, 0.0);
        out.push(glyph);
    };
    if rtl {
        for cluster in glyphs.chunk_by(|a, b| a.glyph.start == b.glyph.start).rev() {
            cluster.iter().for_each(&mut push);
        }
    } else {
        glyphs.iter().for_each(push);
    }
}

/// 字を受け持つ並びの面と、その面に頼む太さ。
type Picked<'a> = Option<(&'a Member, Weight)>;

/// `font-family` の名前の順に引く面の並び。字ごとに、先にある面から引き、並びに無い字は
/// `tail` の家族の代わりの字体の道で引く。
pub(super) struct GroupFaces {
    /// 並びの元の指定。同じ指定には同じ並びを返すために持つ。
    pub(super) list: super::FamilyList,
    pub(super) weight: u16,
    pub(super) italic: bool,
    /// 幅があいまいな字を和文の字として扱うか（欧文の字体の設定に効く）。
    pub(super) cjk: bool,
    pub(super) members: Box<[Member]>,
    /// 並びの先で、代わりの字体を引く家族。
    pub(super) tail: super::FamilyChoice,
    /// 太字の無い本の面を後に回したとき、その面を引く太さ。
    pub(super) deferred: Option<u16>,
    /// `members` の字体の番号と並びの番号の組。字体の番号の順。
    pub(super) by_id: Box<[(ID, u32)]>,
    /// 面が多い並びだけが持つ、字から面を引く表。
    pub(super) owners: Option<Owners>,
}

/// 並びの面 1 つ。
pub(super) struct Member {
    pub(super) id: ID,
    pub(super) cover: Cover,
    /// 本の字体の面なら、宣言の傾き。システムや利用者の字体は `None`。
    pub(super) italic: Option<bool>,
}

/// 面が受け持つ字。
pub(super) enum Cover {
    All,
    /// 組の中の番号の面の `unicode-range`。
    Range(Arc<crate::chapter_fonts::FaceGroup>, usize),
    /// 欧文の字体の設定が受け持つ字。
    Latin {
        cjk: bool,
    },
}

impl Member {
    pub(super) fn covers(&self, c: char) -> bool {
        match &self.cover {
            Cover::All => true,
            Cover::Range(group, at) => group.faces[*at].covers(c),
            Cover::Latin { cjk } => super::shaper::is_latin_setting_char(c, *cjk),
        }
    }
}

impl GroupFaces {
    fn member(&self, id: ID) -> Option<&Member> {
        let at = self.by_id.partition_point(|&(found, _)| found < id);
        let &(found, member) = self.by_id.get(at)?;
        (found == id).then(|| &self.members[member as usize])
    }

    /// 面の並びから、引くための表を作る。
    pub(super) fn index(members: &[Member]) -> (Box<[(ID, u32)]>, Option<Owners>) {
        let mut by_id: Vec<(ID, u32)> = members.iter().map(|m| m.id).zip(0..).collect();
        by_id.sort_unstable();
        by_id.dedup_by_key(|&mut (id, _)| id);
        let owners = (members.len() > SCANNED_MEMBERS).then(|| Owners::new(members));
        (by_id.into(), owners)
    }
}

/// この数までの並びは、語ごとに先頭から全部の面を見る。
const SCANNED_MEMBERS: usize = 16;

/// 字から、受け持つ面の番号を引く表。面の数に比例する手間を語ごとに掛けないために持つ。
pub(super) struct Owners {
    /// 範囲と面の番号。範囲の始まりの順。
    ranges: Box<[(u32, u32, u32)]>,
    /// `ranges` の終わりの最大を、2 分木の形で持つ。根は 1 番。
    ends: Box<[u32]>,
    /// 範囲を持たない面の番号（どの字で引くかは面に聞く）。
    others: Box<[u32]>,
}

impl Owners {
    fn new(members: &[Member]) -> Self {
        let (mut ranges, mut others) = (Vec::new(), Vec::new());
        for (member, at) in members.iter().zip(0u32..) {
            match &member.cover {
                Cover::Range(group, face) => {
                    let declared = &group.faces[*face].ranges;
                    if declared.is_empty() {
                        others.push(at);
                    }
                    ranges.extend(declared.iter().map(|&(lo, hi)| (lo, hi, at)));
                }
                Cover::All | Cover::Latin { .. } => others.push(at),
            }
        }
        Self::from_ranges(ranges, others)
    }

    fn from_ranges(mut ranges: Vec<(u32, u32, u32)>, others: Vec<u32>) -> Self {
        ranges.sort_unstable();
        let leaves = ranges.len().next_power_of_two();
        let mut ends = vec![0; leaves * 2];
        for (at, &(_, hi, _)) in ranges.iter().enumerate() {
            ends[leaves + at] = hi;
        }
        for node in (1..leaves).rev() {
            ends[node] = ends[node * 2].max(ends[node * 2 + 1]);
        }
        Self {
            ranges: ranges.into(),
            ends: ends.into(),
            others: others.into(),
        }
    }

    /// `run` の字を受け持ちうる面の番号を、並びの順で重ねずに `found` に入れる。
    fn find(&self, run: &str, found: &mut Vec<u32>) {
        found.clear();
        found.extend_from_slice(&self.others);
        for c in run.chars() {
            let c = u32::from(c);
            let starting = self.ranges.partition_point(|&(lo, ..)| lo <= c);
            self.ending_after(1, 0, self.ends.len() / 2, starting, c, found);
        }
        found.sort_unstable();
        found.dedup();
    }

    /// `node` の下（`from` から `len` 個）の、始まりの順で `limit` より前の範囲のうち、終わりが
    /// `c` 以上のものの面を足す。
    fn ending_after(
        &self,
        node: usize,
        from: usize,
        len: usize,
        limit: usize,
        c: u32,
        found: &mut Vec<u32>,
    ) {
        if from >= limit || self.ends[node] < c {
            return;
        }
        if len == 1 {
            if let Some(&(_, _, member)) = self.ranges.get(from) {
                found.push(member);
            }
            return;
        }
        let half = len / 2;
        self.ending_after(node * 2, from, half, limit, c, found);
        self.ending_after(node * 2 + 1, from + half, half, limit, c, found);
    }
}

/// 整形の指定。
#[derive(Clone, Copy)]
pub(super) struct Spec<'a> {
    /// 名前の順の面の並び。字ごとに、受け持つ面を順に引く。
    pub(super) group: Option<&'a Arc<GroupFaces>>,
    /// 引く本の字体の面を宣言した `@font-face` の傾き。本の字体の面は、字体の中身でなくこの値で
    /// 斜体を合成するか決める。
    pub(super) declared_italic: Option<bool>,
    /// 字の大きさ（画素）。
    pub(super) size: f32,
    pub(super) family: Family<'a>,
    /// 等幅の道を通る。
    pub(super) monospace: bool,
    /// 漢字・かな・ハングルを、表の前に明朝で引く。
    pub(super) mincho: bool,
    pub(super) weight: Weight,
    /// 指定の太さ。並びの本の面は、面ごとの太さをこれから決める。
    pub(super) asked: Weight,
    pub(super) stretch: Stretch,
    pub(super) style: Style,
    /// 字体の機能（4 文字の名前と値）。
    pub(super) features: &'a [([u8; 4], u32)],
    /// 本の字体の印（総当たりで選ばない家族）。
    pub(super) extra_forbidden: &'a [&'a str],
    /// 漢字の代わりの字体を選ぶ地域。
    pub(super) han: crate::font_order::HanForm,
    /// `han` を、本・要素・設定の言語が決めたか（OS の言語や既定の日本で決まったのではないか）。
    /// 決まっているときだけ、欧文と共用の約物（“ ” … — など）だけの語も漢字の表で引く。
    pub(super) han_decided: bool,
    /// 呼び出しの止める印。立ったら、残りの語は整形しない（途中の結果は呼んだ側が捨てる）。
    pub(super) stop: Option<&'a super::RunShared>,
    /// 上から下へ整形し、前進幅を縦の送りにする。字体の縦の機能の値を読むためだけに使う。
    pub(super) top_to_bottom: bool,
}

/// 並びの面 `member` で引く指定。本の面は、面が持つ太さと宣言の傾きを使う。
fn member_spec<'a>(fs: &mut FontSystem, spec: &Spec<'a>, member: &Member) -> Spec<'a> {
    let weight = member_weight(fs, spec, member);
    member_weighted(spec, member, weight)
}

/// 並びの面 `member` を引く太さ。
fn member_weight(fs: &mut FontSystem, spec: &Spec<'_>, member: &Member) -> Weight {
    match member.italic {
        Some(_) => Weight(fs.book_weight(member.id, spec.asked.0)),
        None => spec.asked,
    }
}

/// 太さを決めた後の、並びの面を引く指定。
fn member_weighted<'a>(spec: &Spec<'a>, member: &Member, weight: Weight) -> Spec<'a> {
    Spec {
        weight,
        declared_italic: member.italic,
        ..*spec
    }
}

/// 並びの次の面と、その面を引く太さを返す。最後の値は、読み込めない面があったか。
/// 並びの無い指定の道に命令を足さないように、呼ぶ側に取り込ませない。
#[inline(never)]
fn next_member<'m>(
    fs: &mut FontSystem,
    listed: &mut impl Iterator<Item = &'m Member>,
    run: &str,
    spec: &Spec<'_>,
) -> (Option<&'m Member>, Option<Arc<Face>>, Weight, bool) {
    let mut lost = false;
    for member in listed {
        if spec.stop.is_some_and(super::RunShared::cancelled) {
            break;
        }
        // 受け持つ字が無い面は、引かない（後でほどく面はほどかない）。
        if !run.chars().any(|c| member.covers(c)) {
            continue;
        }
        // 太さを読むのも面をほどくので、引く面だけ。
        let weight = member_weight(fs, spec, member);
        if let Some(face) = fs.face(member.id, weight.0) {
            return (Some(member), Some(face), weight, lost);
        }
        lost = true;
    }
    (None, None, spec.weight, lost)
}

/// 1 つの語が作ってよい字形の数（語の字数に比例する上限）。字体が 1 字に何百もの字形を作らせても
/// （細工された字体）、これを超えた結果は作ってから捨てて、次の字体に回す。ふつうの字体は 1 字に
/// 8 字形も作らない。
fn word_glyph_limit(chars: usize) -> usize {
    chars.saturating_mul(8).saturating_add(32)
}

/// 字形が多すぎる整形をこの回数した字体は、その章では以後使わない（その字体の字は無いものとして
/// 次の字体に回す）。1 回の整形が最大 65,536 字形まで作るので、細工された字体で同じ時間を使い続けない
/// ための数。
const BLOWUP_LIMIT: u8 = 4;

/// 整形の状態。章ごとに 1 つ作る（読み込んだ面は `FontSystem` が覚える）。ここに持つものは、その章を
/// 組むあいだだけ生きるので、章の結果は、章の中身と設定と字体だけで決まる。
pub(super) struct NativeShaper {
    /// いまの章が、これから増やしてよい字形の数。章の中の全部の整形（本文・ルビ・縦中横・見出し・印など）で、
    /// 語ごとに「字形の数 - 字数」を引いていく。初めは章の字数に比例した値（`limit_to_chapter`）で、
    /// ふつうの字体は字数より字形を増やさないので、ふつうの本はこれに当たらない。表示項目は 1 つに多くの字形を持つので、
    /// 項目の数とは比べない。
    remaining: usize,
    /// 余地の初めの値（知らせに書く）。
    allowance: usize,
    /// 章の余地に当たって、字形を増やす字体の結果を捨てたか。本文は切らない。
    limit_hit: bool,
    /// 引いた本の字体の面を読めなかった（[`NativeShaper::take_broken_face`]）。
    broken_face: bool,
    /// 字体（面の ID。太さは数えない）ごとの、字形が多すぎた整形の回数。
    blowups: HashMap<ID, u8>,
    /// 整形して、全部の字が無いと確かめた組（`Blank`）。多くて `BLANK_LIMIT` 個。
    blanks: HashSet<Blank>,
    recent_blanks: RecentBlanks,
    /// `blanks` に出てくる機能の並びと、その番号。多くて `BLANK_LIMIT` 個。
    feature_lists: HashMap<Vec<([u8; 4], u32)>, usize>,
    /// 飛ばすかを調べた手数（テスト用）。
    #[cfg(test)]
    work: BlankWork,
    /// この章の整形の覚え。
    cache: ShapeCache,
    /// この章の、1 字の語の結果の表。
    singles: Singles,
    /// 前の語の字形を受けた入れ物（中身は空）。覚えから答えるときに使い回す。
    spare: Vec<Sg>,
    /// 語の整形で使い回す入れ物（中身は語ごとに作り直す）。
    scripts: Vec<Script>,
    tried: Vec<ID>,
    /// 面の多い並びで、語の字を受け持ちうる面の番号を入れる入れ物。
    owned: Vec<u32>,
    swap: Swap,
    features: Vec<harfrust::Feature>,
}

/// 面を整形して、字が無い字形（番号 0）が字ごとに 1 つだけ出たときの条件。
///
/// 面がどの字も持たないときの整形は、番号 0 の字形の並びを入力にするので、面・太さ・文字種・字数・
/// 機能が同じなら結果の形も同じになる。同じ条件の次の語は、整形せずに次の面へ回せる。
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Blank {
    id: ID,
    weight: u16,
    script: Script,
    chars: usize,
    /// 機能の並びの番号（`NativeShaper::feature_lists`）。
    features: usize,
}

/// 直前に `blanks` を引いた結果。同じ組の語が続くので、語ごとに表を引き直さない。表に足したら空にする。
#[derive(Default)]
struct RecentBlanks {
    /// 機能の並びと、その番号（`feature_lists` に無ければ `None`）。
    features: Option<(FeatureList, Option<usize>)>,
    /// 組と、`blanks` にあったか。字数と文字種で置き場を分ける。
    answers: [Option<(Blank, bool)>; 4 * BLANK_MAX_CHARS],
}

/// 整形を飛ばせるかを調べる語の字数の上限。
const BLANK_MAX_CHARS: usize = 4;
/// 覚える組の数の上限。超えたら覚えず、覚えていない組の語は整形する。要素ごとに機能や太さが違う本でも、
/// 語ごとに調べる組の数が本の大きさに比例して増えないようにする。
const BLANK_LIMIT: usize = 32;
/// 整形を飛ばせるかを調べる語の、機能の指定の数の上限。指定の並びを引く手数が長くならないようにする。
const BLANK_MAX_FEATURES: usize = 16;

/// 整形を飛ばすかを調べた手数。
#[cfg(test)]
#[derive(Default)]
struct BlankWork {
    /// 面の cmap を引いた回数（`lacks_all` を呼んだ回数）。
    cmap: std::cell::Cell<usize>,
}

/// 合成・結合・代わりの字形が起きない字だけの短い語なら、整形が決める文字種と字数を返す。
///
/// かな・漢字・ハングルの音節・全角の形と、和文の句読点と括弧に限る。結合文字、異体字セレクタ、
/// ゼロ幅の字、空白、ハングルの字母は、cmap に無くても字形が出ることがあるので含めない。
///
/// 範囲の中の未割り当ての符号位置（文字種が Unknown）も含めない。整形器は Common・Inherited・Unknown を
/// 飛ばして最初の字の文字種を選ぶので、ここで返す文字種は整形器の決め方と同じでなければならない。
/// 違うと、別の文字種の整形で確かめた組を使ってしまう。
fn plain_run(run: &str) -> Option<(Script, usize)> {
    let mut script = Script::Common;
    let mut chars = 0;
    for c in run.chars() {
        let plain = matches!(
            c,
            '\u{3001}'..='\u{3002}'
                | '\u{3005}'..='\u{3011}'
                | '\u{3041}'..='\u{3096}'
                | '\u{30a1}'..='\u{30fa}'
                | '\u{30fc}'
                | '\u{3400}'..='\u{4dbf}'
                | '\u{4e00}'..='\u{9fff}'
                | '\u{ac00}'..='\u{d7a3}'
                | '\u{f900}'..='\u{faff}'
                | '\u{ff01}'..='\u{ff60}'
                | '\u{20000}'..='\u{3ffff}'
        );
        chars += 1;
        if !plain || chars > BLANK_MAX_CHARS {
            return None;
        }
        let own = script_of(c);
        if own == Script::Unknown {
            return None;
        }
        if script == Script::Common {
            script = own;
        }
    }
    (chars > 0).then_some((script, chars))
}

/// 面の cmap に、`run` の字も、その正準分解の字も 1 つも無いか。整形は、字が無いときに分解した字で
/// 組むことがあるので、分解した先も見る。
fn lacks_all(face: &Face, run: &str) -> bool {
    let shaper = harfrust::ShaperFont::new(&face.font);
    let has = |c: char| {
        shaper
            .nominal_glyph(c as u32)
            .is_some_and(|glyph| glyph.to_u32() != 0)
    };
    run.chars().all(|c| {
        let mut found = has(c);
        unicode_normalization::char::decompose_canonical(c, |part| found |= has(part));
        !found
    })
}

/// 面の cmap に `c` の字があるか。
fn has_char(font: &harfrust::ShaperFont<'_, '_>, c: char) -> bool {
    font.nominal_glyph(c as u32)
        .is_some_and(|glyph| glyph.to_u32() != 0)
}

/// 整形が 1 字を分解して組み、記号を置けなかったまとまりの始まり（バイト位置）と、その字。次の 3 つが
/// そろうもの: 1 字が、字と前進幅 0 の字形に分かれた。面の cmap に、その字が無い。本の文が分解した形
/// （`α` と U+0301）で書いてあるときは、正準合成した字で見る。記号のずれが 0（面が記号の位置を
/// 持っていない）。こういうまとまりは、合成済みの字を持つ後ろの面があれば、そちらで組む。
fn decomposed_clusters(face: &Face, line: &str, glyphs: &[Sg]) -> Vec<(usize, char)> {
    let unplaced = |sg: &Sg| {
        sg.x_advance == 0.0
            && sg.glyph.glyph_id != 0
            && sg.glyph.x_offset == 0.0
            && sg.glyph.y_offset == 0.0
    };
    // ふつうの本は、ここで終わる。
    if !glyphs.iter().any(unplaced) {
        return Vec::new();
    }
    let font = harfrust::ShaperFont::new(&face.font);
    glyphs
        .chunk_by(|a, b| a.glyph.start == b.glyph.start)
        .filter(|cluster| {
            cluster.len() > 1
                && cluster.iter().any(unplaced)
                && cluster.iter().all(|sg| sg.glyph.glyph_id != 0)
        })
        .filter_map(|cluster| {
            let glyph = &cluster[0].glyph;
            let mut chars = line.get(glyph.start..glyph.end)?.chars();
            let first = chars.next()?;
            let c = chars.try_fold(first, unicode_normalization::char::compose)?;
            let mut parts = 0;
            unicode_normalization::char::decompose_canonical(c, |_| parts += 1);
            (parts > 1 && !has_char(&font, c)).then_some((glyph.start, c))
        })
        .collect()
}

impl NativeShaper {
    pub(super) fn new(limit: usize) -> Self {
        Self {
            remaining: limit,
            allowance: limit,
            limit_hit: false,
            broken_face: false,
            blowups: HashMap::new(),
            blanks: HashSet::new(),
            recent_blanks: RecentBlanks::default(),
            feature_lists: HashMap::new(),
            #[cfg(test)]
            work: BlankWork::default(),
            cache: ShapeCache::default(),
            singles: Singles::default(),
            spare: Vec::new(),
            scripts: Vec::new(),
            tried: Vec::new(),
            owned: Vec::new(),
            swap: Swap::default(),
            features: Vec::new(),
        }
    }

    /// 字形を増やす余地を、章の字数に比例した大きさまで狭める。
    ///
    /// ふつうの字体は字数より字形を増やさない（アラビア文字の合字の前後でも字数の 3 割に届かない）ので、
    /// 字数の 3 倍に下限 `CHAPTER_ALLOWANCE_FLOOR` を足した値は、ふつうの本にとって十分に広い。
    /// 広げる側は `new` に渡した上限（`max_display_items`）で止まる。
    pub(super) fn limit_to_chapter(&mut self, chapter_chars: usize) {
        let allowance = chapter_chars
            .saturating_mul(CHAPTER_ALLOWANCE_PER_CHAR)
            .saturating_add(CHAPTER_ALLOWANCE_FLOOR);
        self.remaining = self.remaining.min(allowance);
        self.allowance = self.remaining;
        self.singles.off = chapter_chars < SINGLE_MIN_CHARS;
    }

    /// 次の章を組み始める。1 字の語の表の、枠を捨てた回数を数え直す（覚えた字はそのまま使う）。
    pub(super) fn start_chapter(&mut self) {
        self.singles.evictions = 0;
    }

    /// 章の余地の初めの値。
    pub(super) fn allowance(&self) -> usize {
        self.allowance
    }

    /// いまの余地の残り。
    pub(super) fn remaining(&self) -> usize {
        self.remaining
    }

    /// 余地の残りを、前に取った値に戻す。結果を使わない整形が引いた分を、数えないために使う。
    pub(super) fn restore_remaining(&mut self, remaining: usize) {
        self.remaining = remaining;
    }

    /// この字体を、この章ではもう使わないか。
    fn is_stopped(&self, id: ID) -> bool {
        self.blowups.get(&id).is_some_and(|&n| n >= BLOWUP_LIMIT)
    }

    /// `run` を `face` で整形しなくても、字が無いと分かるか。
    fn is_blank(
        &mut self,
        face: &Face,
        run: &str,
        plain: (Script, usize),
        spec: &Spec<'_>,
    ) -> bool {
        !self.is_stopped(face.id) && self.known_blank(face.id, plain, spec) && self.lacks(face, run)
    }

    /// この面と語の条件の組が `blanks` にあるか。
    fn known_blank(&mut self, id: ID, (script, chars): (Script, usize), spec: &Spec<'_>) -> bool {
        let recent = &mut self.recent_blanks;
        let features = match &recent.features {
            Some((features, number)) if features[..] == *spec.features => *number,
            _ => {
                let number = self.feature_lists.get(spec.features).copied();
                recent.features = Some((spec.features.into(), number));
                number
            }
        };
        let Some(features) = features else {
            return false;
        };
        let key = Blank {
            id,
            weight: spec.weight.0,
            script,
            chars,
            features,
        };
        let slot = (chars.saturating_sub(1) + BLANK_MAX_CHARS * (script as usize % 4))
            % recent.answers.len();
        match recent.answers[slot] {
            Some((last, found)) if last == key => found,
            _ => {
                let found = self.blanks.contains(&key);
                recent.answers[slot] = Some((key, found));
                found
            }
        }
    }

    fn lacks(&self, face: &Face, run: &str) -> bool {
        #[cfg(test)]
        self.work.cmap.set(self.work.cmap.get() + 1);
        lacks_all(face, run)
    }

    /// 整形の結果が「字ごとに無い字形が 1 つ」だったら、次から飛ばせるように覚える。
    fn remember_blank(
        &mut self,
        face: &Face,
        run: &str,
        plain: (Script, usize),
        spec: &Spec<'_>,
        (glyphs, missing): (usize, usize),
    ) {
        let (script, chars) = plain;
        // 字のある面では、番号 0 でない字形が出るので、cmap は引かない。
        if self.blanks.len() < BLANK_LIMIT
            && glyphs == chars
            && missing == chars
            && self.lacks(face, run)
        {
            let features = match self.feature_lists.get(spec.features) {
                Some(&number) => number,
                None => {
                    let number = self.feature_lists.len();
                    self.feature_lists.insert(spec.features.to_vec(), number);
                    number
                }
            };
            self.recent_blanks = RecentBlanks::default();
            self.blanks.insert(Blank {
                id: face.id,
                weight: spec.weight.0,
                script,
                chars,
                features,
            });
        }
    }

    /// 字形が多すぎて捨てた整形を数える。
    ///
    /// `by_budget` は、語ごとの上限でなく、章の残りで決まった上限を超えたとき。その章は、字形を増やす
    /// 余地を使い切ったので、切ったと知らせる。
    fn note_blowup(&mut self, id: ID, blew: bool, by_budget: bool) {
        if blew {
            if by_budget {
                self.limit_hit = true;
            }
            let n = self.blowups.entry(id).or_insert(0);
            *n = n.saturating_add(1);
            // 面を使わなくなると、候補を辿った結果が変わるので、1 字の語の表は捨てる。
            if *n == BLOWUP_LIMIT {
                self.singles.clear();
            }
        }
    }

    /// 字形の数の上限に当たって字形を切ったかを返し、控えを下ろす。
    pub(super) fn note_broken_face(&mut self) {
        self.broken_face = true;
    }

    /// 前に取り出してから、本の字体の面を読めなかったか。
    pub(super) fn take_broken_face(&mut self) -> bool {
        std::mem::take(&mut self.broken_face)
    }

    pub(super) fn take_limit_hit(&mut self) -> bool {
        std::mem::take(&mut self.limit_hit)
    }
}

impl NativeShaper {
    /// 文字列を整形する。`\r`・`\n` で行に分け、字形の位置は文字列の中のバイトで返す。
    ///
    /// `direction` が `Detect` なら、行ごとに段を決め、画面の左から右の順に並べる。`Given` なら、渡された
    /// 段で区間を分けて区間の向きを整形器に渡し（記号の鏡映しは整形器がする）、`order` の順で返す。
    pub(super) fn shape_line(
        &mut self,
        fs: &mut FontSystem,
        text: &str,
        spec: &Spec<'_>,
        direction: &ShapeLevels<'_>,
    ) -> Vec<RawGlyph> {
        if let ShapeLevels::Given { levels, .. } = direction {
            debug_assert_eq!(levels.len(), text.len(), "段はバイトごと");
        }
        let mut out = Vec::new();
        let mut start = 0;
        while start <= text.len() {
            let rest = &text[start..];
            let (end, ending) = match rest.find(['\r', '\n']) {
                Some(i) => {
                    let after = &rest[i..];
                    let ending = if after.starts_with("\r\n") || after.starts_with("\n\r") {
                        2
                    } else {
                        1
                    };
                    (start + i, ending)
                }
                None => (text.len(), 0),
            };
            let line = &text[start..end];
            let before = out.len();
            let part = match *direction {
                ShapeLevels::Detect => ShapeLevels::Detect,
                ShapeLevels::Ltr => ShapeLevels::Ltr,
                ShapeLevels::Given { levels, order } => ShapeLevels::Given {
                    levels: &levels[start..end],
                    order,
                },
            };
            self.shape_one_line(fs, line, spec, &part, &mut out);
            for glyph in &mut out[before..] {
                glyph.start += start;
                glyph.end += start;
            }
            if ending == 0 {
                break;
            }
            start = end + ending;
        }
        out
    }

    /// 1 行（改行を含まない）を整形して、`shape_line` の順で `out` へ足す。`direction` の `levels` は、
    /// この行のもの。
    fn shape_one_line(
        &mut self,
        fs: &mut FontSystem,
        line: &str,
        spec: &Spec<'_>,
        direction: &ShapeLevels<'_>,
        out: &mut Vec<RawGlyph>,
    ) {
        let mut spans: Vec<Span> = Vec::new();
        let mut rtl = false;
        let logical = matches!(
            direction,
            ShapeLevels::Ltr
                | ShapeLevels::Given {
                    order: ShapeOrder::Logical,
                    ..
                }
        );
        let ltr = unicode_bidi::Level::ltr();
        if let ShapeLevels::Given { levels, order } = *direction {
            if let ShapeOrder::LegacyVisual { base } = order {
                rtl = base.is_rtl();
            }
            let mut start = 0;
            for (i, c) in line.char_indices() {
                let end = i + c.len_utf8();
                if end == line.len() || levels[end] != levels[start] {
                    spans.push(self.shape_span(fs, line, start..end, levels[start], spec));
                    start = end;
                }
            }
            if !logical {
                for span in &mut spans {
                    span.mirror_for_line(rtl);
                }
            }
        } else if matches!(direction, ShapeLevels::Ltr) {
            debug_assert!(!line.chars().any(may_reorder), "Ltr に右から左の字がある");
            if !line.is_empty() {
                spans.push(self.shape_span(fs, line, 0..line.len(), ltr, spec));
            }
        } else if !line.is_empty() && line.chars().all(is_left_to_right_only) {
            // 右から左の字も、向きの制御も無い行は、段落の向きも文字ごとの水準も全部左から右で、
            // 1 つの区間になる（向きの規則を引かない）。
            spans.push(self.shape_span(fs, line, 0..line.len(), unicode_bidi::Level::ltr(), spec));
        } else {
            let bidi = unicode_bidi::BidiInfo::new(line, None);
            rtl = bidi.paragraphs.first().is_some_and(|p| p.level.is_rtl());
            for para_info in &bidi.paragraphs {
                let line_rtl = para_info.level.is_rtl();
                let line_range = para_info.range.clone();
                let levels = adjust_levels(&unicode_bidi::Paragraph::new(&bidi, para_info));
                let mut start = line_range.start;
                let mut run_level = levels[start];
                for (i, &new_level) in levels
                    .iter()
                    .enumerate()
                    .take(line_range.end)
                    .skip(start + 1)
                {
                    if new_level != run_level {
                        let mut span = self.shape_span(fs, line, start..i, run_level, spec);
                        span.mirror_for_line(line_rtl);
                        spans.push(span);
                        start = i;
                        run_level = new_level;
                    }
                }
                let mut span = self.shape_span(fs, line, start..line_range.end, run_level, spec);
                span.mirror_for_line(line_rtl);
                spans.push(span);
            }
        }
        // タブは空白として整形してあるので、前進幅は空白と同じ。区切りまで伸ばす。段を渡した論理順では
        // 見た目の位置が決まらないので、伸ばさない（全部左から右の `Ltr` は、論理順が見た目の順）。
        let stretch_tabs = !logical || matches!(direction, ShapeLevels::Ltr);
        let mut x = 0.0f32;
        if stretch_tabs {
            for span in &mut spans {
                for word in &span.words {
                    for sg in &mut span.glyphs[word.clone()] {
                        if line.get(sg.glyph.start..sg.glyph.end) == Some("\t") {
                            let tab_x_advance = f32::from(TAB_WIDTH) * sg.x_advance;
                            let tab_stop = ((x / tab_x_advance).floor() + 1.0) * tab_x_advance;
                            sg.x_advance = tab_stop - x;
                        }
                        x += sg.x_advance;
                    }
                }
            }
        }
        if logical {
            // 区間と語は文字列の順にある。右から左の語の字形は後ろの字から並ぶので、まとまりの順だけを
            // 逆にする。
            for span in &spans {
                for word in &span.words {
                    let glyphs = &span.glyphs[word.clone()];
                    push_logical(glyphs, span.level.is_rtl(), spec.size, out);
                }
            }
            return;
        }
        // 区間が 1 つなら、並べ替えるものが無い。
        if let [span] = spans.as_slice() {
            push_visual(span, spec.size, out);
            return;
        }
        // 区間（空でないもの）を L2 の規則で並べ替え、行が右から左なら逆の順に出す。
        let ranges: Vec<usize> = (0..spans.len())
            .filter(|&i| !spans[i].words.is_empty())
            .collect();
        let levels: Vec<unicode_bidi::Level> = ranges.iter().map(|&i| spans[i].level).collect();
        let mut order = reorder_line(&levels);
        if rtl {
            order.reverse();
        }
        for position in order {
            push_visual(&spans[ranges[position]], spec.size, out);
        }
    }

    /// 同じ水準の区間を、語に分けて整形する。
    fn shape_span(
        &mut self,
        fs: &mut FontSystem,
        line: &str,
        span_range: std::ops::Range<usize>,
        level: unicode_bidi::Level,
        spec: &Spec<'_>,
    ) -> Span {
        let span = &line[span_range.clone()];
        let mut glyphs: Vec<Sg> = Vec::new();
        let mut words = Vec::new();
        let mut start_word = 0;
        self.singles.new_section();
        for (end_lb, _) in unicode_linebreak::linebreaks(span) {
            if spec.stop.is_some_and(super::RunShared::cancelled) {
                break;
            }
            if end_lb > 0
                && end_lb < span.len()
                && self.probe_keeps_together(fs, span, end_lb, spec)
            {
                continue;
            }
            let mut start_lb = end_lb;
            for (i, c) in span[start_word..end_lb].char_indices().rev() {
                if c.is_whitespace() {
                    start_lb = start_word + i;
                } else {
                    break;
                }
            }
            if start_word < start_lb {
                let range = span_range.start + start_word..span_range.start + start_lb;
                let word = self.shape_word(fs, line, range, level.is_rtl(), spec);
                self.add_word(word, &mut glyphs, &mut words);
            }
            if start_lb < end_lb {
                for (i, c) in span[start_lb..end_lb].char_indices() {
                    let from = span_range.start + start_lb + i;
                    let range = from..from + c.len_utf8();
                    let word = self.shape_word(fs, line, range, level.is_rtl(), spec);
                    self.add_word(word, &mut glyphs, &mut words);
                }
            }
            start_word = end_lb;
        }
        for word in &words {
            let word = &mut glyphs[word.clone()];
            for sg in word.iter_mut() {
                sg.glyph.span_level = SpanLevel(level);
            }
            marks_after_base(word, spec.size);
        }
        Span {
            level,
            glyphs,
            words,
        }
    }

    /// 後の面の整形の入れ物を、次の整形に回す。
    fn recycle(&mut self, mut fallback: Vec<Sg>, missing: Vec<usize>) {
        fallback.clear();
        self.swap.fallback = fallback;
        self.swap.spare_missing = missing;
    }

    /// 整形した語を区間の末尾に足し、空いた入れ物を次の語の整形に回す。
    fn add_word(
        &mut self,
        mut word: Vec<Sg>,
        glyphs: &mut Vec<Sg>,
        words: &mut Vec<std::ops::Range<usize>>,
    ) {
        let from = glyphs.len();
        glyphs.append(&mut word);
        words.push(from..glyphs.len());
        self.spare = word;
    }

    /// 約物 2 つの間の切れ目で、その 2 文字が合字になるか、文脈によって別の字形になるか。
    fn probe_keeps_together(
        &mut self,
        fs: &mut FontSystem,
        line: &str,
        at: usize,
        spec: &Spec<'_>,
    ) -> bool {
        let (Some(c1), Some(c2)) = (line[..at].chars().last(), line[at..].chars().next()) else {
            return false;
        };
        if !(c1.is_ascii_punctuation() && c2.is_ascii_punctuation()) {
            return false;
        }
        #[cfg(test)]
        PROBES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let probe = format!("{c1}{c2}");
        // 並びの面は、字ごとに受け持ち字体に字がある最初の面。2 字の面が違えば、合字にならない。
        let mut owner = |c: char| {
            spec.group.and_then(|group| {
                group.members.iter().position(|member| {
                    if !member.covers(c) {
                        return false;
                    }
                    let weight = member_weight(fs, spec, member).0;
                    fs.face(member.id, weight)
                        .is_some_and(|face| has_char(&harfrust::ShaperFont::new(&face.font), c))
                })
            })
        };
        let first = owner(c1);
        if first != owner(c2) {
            return false;
        }
        let member = spec.group.zip(first).and_then(|(group, at)| {
            let member = &group.members[at];
            let spec = member_spec(fs, spec, member);
            fs.face(member.id, spec.weight.0)
                .map(|face| (member.id, face, spec))
        });
        let found = member.or_else(|| {
            let candidates = self.candidates(fs, spec, &[], &probe);
            // 並びの面は、受け持たない字には使わない。
            let listed = |id| spec.group.is_some_and(|group| group.member(id).is_some());
            let found = candidates.groups().find_map(|group| {
                group
                    .iter()
                    .filter(|&&id| !listed(id))
                    .find_map(|&id| fs.face(id, spec.weight.0).map(|face| (id, face, *spec)))
            });
            found
        });
        let Some((id, face, spec)) = found else {
            return false;
        };
        let spec = &spec;
        // 本文の整形と同じに、もう使わない面と、字形の上限（語ごとと章の残り）を守る。使えない面なら、
        // 合字にならないものとして切る。
        let chars = probe.chars().count();
        let allowed = word_glyph_limit(chars).min(chars.saturating_add(self.remaining));
        let by_budget = allowed < word_glyph_limit(chars);
        let part = Run {
            line: &probe,
            start: 0,
            end: probe.len(),
            rtl: false,
            context: None,
        };
        let (glyphs, _, outcome) = shape_face(
            &face,
            part,
            spec,
            &features_of(spec),
            (self.is_stopped(id), allowed),
            None,
        );
        self.note_blowup(id, outcome == Outcome::TooMany, by_budget);
        if outcome != Outcome::Shaped {
            return false;
        }
        if glyphs.len() < probe.chars().count() {
            return true;
        }
        if glyphs.len() == probe.chars().count() {
            let shaper = harfrust::ShaperFont::new(&face.font);
            for (sg, c) in glyphs.iter().zip(probe.chars()) {
                let standard = shaper
                    .nominal_glyph(c as u32)
                    .map_or(0, |id| id.to_u32() as u16);
                if sg.glyph.glyph_id != standard {
                    return true;
                }
            }
        }
        false
    }

    /// `shape_face` と同じ結果を返す。前後の文脈の無い短い語は、この章の覚えから答える。
    fn shape_remembered(
        &mut self,
        face: &Face,
        part: Run<'_>,
        spec: &Spec<'_>,
        features: &[harfrust::Feature],
        (stopped, allowed): (bool, usize),
    ) -> (Vec<Sg>, Vec<usize>, Outcome) {
        let run = &part.line[part.start..part.end];
        let cache = &mut self.cache;
        #[cfg(test)]
        let stopped_here = stopped || cache.off;
        #[cfg(not(test))]
        let stopped_here = stopped;
        if stopped_here
            || part.context.is_some()
            || run.len() > CACHE_MAX_RUN
            || spec.features.len() > CACHE_MAX_FEATURES
        {
            return shape_face(face, part, spec, features, (stopped, allowed), None);
        }
        let key = cache.key(face.id, part.rtl, spec, run);
        if let Some(&e) = cache.entries.get(&key) {
            // 余地が覚えた字形より小さいときは、整形し直して、上限の扱いを通す。
            if let Some(units) = cache
                .units_of(e, face.id, part.rtl, spec, run)
                .filter(|units| units.len() <= allowed)
            {
                #[cfg(test)]
                {
                    cache.hits += 1;
                }
                let units = cache.units[units].iter().copied();
                let (glyphs, missing) = glyphs_of(
                    units,
                    face,
                    part.start..part.end,
                    part.rtl,
                    spec,
                    std::mem::take(&mut self.spare),
                    std::mem::take(&mut self.swap.spare_missing),
                );
                return (glyphs, missing, Outcome::Shaped);
            }
            return shape_face(face, part, spec, features, (stopped, allowed), None);
        }
        cache.scratch.clear();
        let result = shape_face(
            face,
            part,
            spec,
            features,
            (stopped, allowed),
            Some(&mut cache.scratch),
        );
        if result.2 == Outcome::Shaped {
            cache.remember(key, face.id, part.rtl, spec, run);
        }
        result
    }

    fn candidates(
        &self,
        fs: &mut FontSystem,
        spec: &Spec<'_>,
        scripts: &[Script],
        word: &str,
    ) -> crate::font_order::Order {
        fs.candidates(
            spec.extra_forbidden,
            spec.han,
            &Request {
                family: spec.family,
                weight: spec.weight,
                stretch: spec.stretch,
                style: spec.style,
                monospace: spec.monospace,
                mincho: spec.mincho,
            },
            scripts,
            word,
        )
    }

    /// 語を整形して、字形を返す。切れ目の無い長い語（`MAX_WORD_CHARS` 字を超えるもの）は、整形の前に
    /// 分ける（`split_long_word`）。
    ///
    /// harfrust は 1 回の整形で「字数 × 512」字形まで入れ物を広げてから結果を返すので、切れ目の無い
    /// 長い語を 1 回で渡すと、字形を増やす字体 1 つで確保が桁違いに大きくなる。分けたそれぞれの前後の
    /// 5 字は、harfrust の前後の文脈として渡すので、アラビア文字のつながりの形は切れ目で変わらない。
    /// 結果が変わりうるのは `MAX_WORD_CHARS` 字を超える語だけで、切れ目をまたぐ合字・字間調整・
    /// 切れ目の前後 5 字より遠くから決まる字形が、切れ目で切れるときである。
    /// `MAX_WORD_CHARS` 字以下の語は、分けずに整形するので、結果は変わらない。
    fn shape_word(
        &mut self,
        fs: &mut FontSystem,
        line: &str,
        range: std::ops::Range<usize>,
        rtl: bool,
        spec: &Spec<'_>,
    ) -> Vec<Sg> {
        let chars = line[range.clone()].chars().take(MAX_WORD_CHARS + 1).count();
        if chars <= MAX_WORD_CHARS {
            return self.shape_word_part(fs, line, range.clone(), &range, rtl, spec);
        }
        let parts = split_long_word(line, range.clone());
        let mut shaped: Vec<Vec<Sg>> = parts
            .into_iter()
            .map(|part| self.shape_word_part(fs, line, part, &range, rtl, spec))
            .collect();
        // 右から左の語の字形は、後ろの字から並ぶので、分けた部分も後ろのものから並べる。
        if rtl {
            shaped.reverse();
        }
        shaped.into_iter().flatten().collect()
    }

    /// 語（`whole`）の一部（`range`。語全体のこともある）を整形して、字形を返す。
    fn shape_word_part(
        &mut self,
        fs: &mut FontSystem,
        line: &str,
        range: std::ops::Range<usize>,
        whole: &std::ops::Range<usize>,
        rtl: bool,
        spec: &Spec<'_>,
    ) -> Vec<Sg> {
        let word_chars = line[range.clone()].chars().count();
        // 語の全体が 1 字で、その字を同じ書式でもう組んだなら、候補の面を辿らない。長い語を分けた片は、
        // 前後の字を文脈に取るので、表を通さない。
        let single = (word_chars == 1 && range == *whole && !self.singles.off)
            .then(|| line[range.clone()].chars().next())
            .flatten();
        #[cfg(test)]
        let single = single.filter(|_| !self.cache.off);
        if let Some((kept, unit)) = single.and_then(|c| self.singles.get(spec, rtl, c)) {
            #[cfg(test)]
            {
                self.cache.hits += 1;
            }
            let KeptFace {
                face,
                weight,
                italic,
            } = kept;
            // 並びの無い指定は、覚えた面も指定のとおりに引くので、写さない。
            let own;
            let spec = if spec.group.is_some() {
                own = Spec {
                    weight,
                    declared_italic: italic,
                    ..*spec
                };
                &own
            } else {
                spec
            };
            let (glyphs, _) = glyphs_of(
                std::iter::once(unit),
                &face,
                range,
                rtl,
                spec,
                std::mem::take(&mut self.spare),
                Vec::new(),
            );
            return glyphs;
        }
        // 表に持てる結果か。
        let mut simple = single.is_some();
        // 語の一部を整形するときは、語の中の前後の字を文脈として渡す。
        let context = (range != *whole).then(|| {
            let before = &line[whole.start..range.start];
            let after = &line[range.end..whole.end];
            let pre_from = before
                .char_indices()
                .rev()
                .nth(CONTEXT_CHARS - 1)
                .map_or(0, |(i, _)| i);
            let post_to = after
                .char_indices()
                .nth(CONTEXT_CHARS)
                .map_or(after.len(), |(i, _)| i);
            (&before[pre_from..], &after[..post_to])
        });
        let mut scripts = std::mem::take(&mut self.scripts);
        scripts.clear();
        for c in line[range.clone()].chars() {
            // ASCII の字は欧文か共通の文字種なので、表を引かない。
            if c.is_ascii() {
                continue;
            }
            match script_of(c) {
                Script::Common | Script::Inherited | Script::Latin | Script::Unknown => (),
                script => {
                    if !scripts.contains(&script) {
                        scripts.push(script);
                    }
                }
            }
        }
        if scripts.is_empty() {
            // 約物や全角の記号だけの語は、文字種が空になる。漢字と同じ表で引く。欧文の字を含む語
            // （「Apple。」）は、欧文が共通の表の家族のままになるよう、地域の表を共通の表の後ろに足す。
            let word = &line[range.clone()];
            if let Some(script) = crate::font_order::punctuation_script(word, spec.han_decided) {
                if crate::font_order::has_latin_letters(word) {
                    scripts.push(crate::font_order::AFTER_COMMON);
                }
                scripts.push(script);
            }
        } else if !scripts.iter().any(|script| {
            matches!(
                script,
                Script::Han | Script::Hiragana | Script::Katakana | Script::Bopomofo
            )
        }) {
            // 欧文以外の文字種（キリル・ギリシャ・ハングル・アラビアなど）の語に付いた全角の約物
            // （「Москва。」）も、元の字の表のあと、共通の表の後ろで、地域の表から引く。元の字の家族は
            // 変えない。漢字・かな・注音を含む語は、もとから地域の表で引くので変えない。
            let word = &line[range.clone()];
            if let Some(script) = crate::font_order::may_have_punctuation(word)
                .then(|| crate::font_order::punctuation_script(word, spec.han_decided))
                .flatten()
            {
                scripts.push(crate::font_order::AFTER_COMMON);
                scripts.push(script);
            }
        }
        let candidates = self.candidates(fs, spec, &scripts, &line[range.clone()]);
        // 組（同じ家族の面）ごとに、読み込める最初の面を使う。候補には同じ面が何度か出るので、
        // 1 度整形した面は飛ばす（同じ面で整形し直しても、結果は同じ）。
        self.scripts = scripts;
        let mut tried = std::mem::take(&mut self.tried);
        tried.clear();
        let mut features = std::mem::take(&mut self.features);
        features.clear();
        features.extend(spec.features.iter().map(feature));
        let broken = std::cell::Cell::new(false);
        // 並びの面を先に引き、そのあとに候補の並び。並びの面は候補の側では引かない（範囲の外の字を
        // 持っていても、並びの範囲に従う）。
        let members = spec.group.map(|group| &**group);
        let mut owned = std::mem::take(&mut self.owned);
        let narrowed = members
            .and_then(|group| group.owners.as_ref())
            .map(|owners| owners.find(&line[range.clone()], &mut owned))
            .is_some();
        let mut at = 0;
        let mut listed = std::iter::from_fn(|| {
            let next = if narrowed {
                *owned.get(at)? as usize
            } else {
                at
            };
            at += 1;
            members?.members.get(next)
        });
        let mut groups = candidates.groups();
        let run = &line[range.clone()];
        // 引いた面が並びの面なら、その面と太さ。候補の面の道には値を増やさないので、ここで渡す。
        let picked = std::cell::Cell::new(None::<(&Member, Weight)>);
        let mut next_face = || {
            if members.is_some() {
                let (member, face, weight, lost) = next_member(fs, &mut listed, run, spec);
                if lost {
                    broken.set(true);
                }
                if let (Some(member), Some(face)) = (member, face) {
                    picked.set(Some((member, weight)));
                    return Some((member.id, face));
                }
                picked.set(None);
            }
            loop {
                let found = groups.next()?.iter().find_map(|&id| {
                    if members.is_some_and(|members| members.member(id).is_some()) {
                        return None;
                    }
                    let face = fs.face(id, spec.weight.0);
                    if face.is_none() && fs.db().face(id).is_some_and(crate::fonts::is_book_face) {
                        broken.set(true);
                    }
                    face.map(|face| (id, face))
                });
                let Some((id, face)) = found else {
                    continue;
                };
                if !tried.contains(&id) {
                    tried.push(id);
                    return Some((id, face));
                }
            }
        };
        let allowed = word_glyph_limit(word_chars).min(word_chars.saturating_add(self.remaining));
        let by_budget = allowed < word_glyph_limit(word_chars);
        let part = Run {
            line,
            start: range.start,
            end: range.end,
            rtl,
            context,
        };
        // 面がどの字も持たないと分かる語は、整形を飛ばす。前後の文脈を渡す語と右から左の語は飛ばさない。
        let plain = (!rtl && context.is_none())
            .then(|| plain_run(run))
            .flatten()
            .filter(|&(_, chars)| chars <= allowed && spec.features.len() <= BLANK_MAX_FEATURES);
        // 使えない面（字形が多すぎる面）は、その面が無かったものとして飛ばし、使える最初の面で組む。
        // どの面も使えないときだけ、使えなかった最初の面の「字が無い」結果を返す。
        let mut unusable: Option<(Vec<Sg>, Vec<usize>)> = None;
        let mut first: Option<(Vec<Sg>, Vec<usize>)> = None;
        // 整形を飛ばした最初の面。その字形が結果に残るときだけ、あとで整形する。
        let mut skipped: Option<(Arc<Face>, Picked<'_>)> = None;
        // `first` を整形した面。
        let mut first_face: Option<Arc<Face>> = None;
        // 面が受け持たないまとまりは、字が無いものと同じに扱う。
        let outside = |member: Option<&Member>, start: usize| {
            member.is_some_and(|member| {
                line[start..]
                    .chars()
                    .next()
                    .is_some_and(|c| !member.covers(c))
            })
        };
        while let Some((id, face)) = next_face() {
            let own;
            let (member, spec) = match picked.get() {
                Some((member, weight)) => {
                    own = member_weighted(spec, member, weight);
                    (Some(member), &own)
                }
                None => (None, spec),
            };
            if plain.is_some_and(|plain| self.is_blank(&face, run, plain, spec)) {
                let spare = (
                    std::mem::take(&mut self.spare),
                    std::mem::take(&mut self.swap.spare_missing),
                );
                first = Some(all_missing(&face, run, range.start, rtl, spec, spare));
                skipped = Some((face, picked.get()));
                break;
            }
            let (glyphs, missing, outcome) =
                self.shape_remembered(&face, part, spec, &features, (self.is_stopped(id), allowed));
            self.note_blowup(id, outcome == Outcome::TooMany, by_budget);
            simple &= outcome == Outcome::Shaped && glyphs.len() <= 1;
            if outcome == Outcome::Shaped {
                if let Some(plain) = plain {
                    self.remember_blank(&face, run, plain, spec, (glyphs.len(), missing.len()));
                }
                let mut missing = missing;
                if member.is_some() {
                    missing.extend(
                        glyphs
                            .iter()
                            .map(|sg| sg.glyph.start)
                            .filter(|&start| outside(member, start)),
                    );
                }
                first = Some((glyphs, missing));
                first_face = Some(face);
                break;
            }
            unusable.get_or_insert((glyphs, missing));
        }
        // 最初の面の字形の並びは、そのまま結果にする。
        let (mut out, missing) = first.or(unusable).unwrap_or_default();
        self.swap.missing.reset(range.clone(), &missing);
        self.swap.spare_missing = missing;
        // 分解して組み、記号を置けなかったまとまり。合成済みの字を持つ後ろの面があれば差し替え、
        // どの面にも無ければ、分解した結果のまま残す。
        let mut split: std::collections::BTreeMap<usize, char> = first_face
            .as_deref()
            .map(|face| decomposed_clusters(face, line, &out))
            .unwrap_or_default()
            .into_iter()
            .collect();
        // 分けて組んだまとまりの字の種類。面ごとの cmap の引き直しを、字の種類の数で済ませる。
        let mut wanted: std::collections::BTreeSet<char> = split.values().copied().collect();
        while !self.swap.missing.is_empty() || !split.is_empty() {
            let Some((id, face)) = next_face() else {
                break;
            };
            let own;
            let (member, spec) = match picked.get() {
                Some((member, weight)) => {
                    own = member_weighted(spec, member, weight);
                    (Some(member), &own)
                }
                None => (None, spec),
            };
            if plain.is_some_and(|plain| self.is_blank(&face, run, plain, spec)) {
                continue;
            }
            // 分解したまとまりだけが残るときは、どれかの字を持つ面だけを整形する。
            if self.swap.missing.is_empty() && {
                let font = harfrust::ShaperFont::new(&face.font);
                !wanted.iter().any(|&c| has_char(&font, c))
            } {
                continue;
            }
            // 語の結果の入れ物とは別の入れ物で受ける。
            if self.spare.capacity() == 0 {
                self.spare = std::mem::take(&mut self.swap.fallback);
            }
            let (mut fallback, fb_missing, outcome) =
                self.shape_remembered(&face, part, spec, &features, (self.is_stopped(id), allowed));
            self.note_blowup(id, outcome == Outcome::TooMany, by_budget);
            simple &= outcome == Outcome::Shaped && fallback.len() <= 1;
            if outcome != Outcome::Shaped {
                self.recycle(fallback, fb_missing);
                continue;
            }
            if let Some(plain) = plain {
                self.remember_blank(&face, run, plain, spec, (fallback.len(), fb_missing.len()));
            }
            // かな・漢字などの短い語で、全部の字が無く、この面に全部あるときは、字形の並びがそのまま
            // 結果になる（下の差し替えと同じ）。
            if plain.is_some_and(|(_, chars)| {
                !fallback.is_empty()
                    && fb_missing.is_empty()
                    && self.swap.missing.len() == chars
                    && out.len() == chars
                    && member.is_none_or(|member| run.chars().all(|c| member.covers(c)))
            }) {
                self.swap.fallback = std::mem::replace(&mut out, fallback);
                self.swap.spare_missing = fb_missing;
                break;
            }
            let mut fb_missing = fb_missing;
            if member.is_some() {
                fb_missing.extend(
                    fallback
                        .iter()
                        .map(|sg| sg.glyph.start)
                        .filter(|&start| outside(member, start)),
                );
            }
            // 右から左の語では後ろの字が先に来る。あとで 2 分探索するので並べる。
            fb_missing.sort_unstable();
            // 前の面が複数の字を 1 つのまとまりにした所は、この面のまとまりがちょうど埋めるときだけ
            // まとめて差し替える。埋まらなければ、そのまとまりは差し替えない。
            // 1 字より広いまとまりが無ければ、埋め方を調べる物は無い。
            let spans_more = |sg: &Sg| {
                let (start, end) = (sg.glyph.start, sg.glyph.end);
                self.swap.missing.contains(start) && line[start..end].chars().nth(1).is_some()
            };
            let wide = if out.iter().any(spans_more) {
                wide_clusters(&out, &self.swap.missing, &fallback, &fb_missing)
            } else {
                Wide::default()
            };
            for &(start, end) in &wide.unfilled {
                self.swap.missing.remove(start);
                if let Err(at) = fb_missing.binary_search(&start) {
                    fb_missing.insert(at, start);
                }
                debug_assert!(start < end);
            }
            for &(start, end) in &wide.filled {
                for sg in &fallback {
                    if (start..end).contains(&sg.glyph.start) {
                        self.swap.missing.insert(sg.glyph.start);
                    }
                }
            }
            let fb_split: std::collections::BTreeMap<usize, char> =
                decomposed_clusters(&face, line, &fallback)
                    .into_iter()
                    .collect();
            // 無かった cluster を、この面の字形に差し替える。差し替える cluster（始まり、終わり、字形）を
            // 集め、`out` を前から 1 回だけ走査して差し替える（長さに比例する手数で終わる）。
            self.swap.arena.clear();
            self.swap.groups.clear();
            let mut taken = fallback.drain(..).peekable();
            while let Some(first_glyph) = taken.next() {
                let start = first_glyph.glyph.start;
                let end = first_glyph.glyph.end;
                let fills =
                    self.swap.missing.contains(start) && fb_missing.binary_search(&start).is_err();
                let composes = split.contains_key(&start)
                    && fb_missing.binary_search(&start).is_err()
                    && !fb_split.contains_key(&start);
                if !fills && !composes {
                    continue;
                }
                for gone in start..end {
                    self.swap.missing.remove(gone);
                }
                if let Some(&c) = fb_split.get(&start).filter(|_| fills) {
                    split.insert(start, c);
                } else {
                    split.remove(&start);
                }
                let from = self.swap.arena.len();
                self.swap.arena.push(first_glyph);
                while let Some(next) = taken.peek() {
                    if next.glyph.start >= start && next.glyph.end <= end {
                        self.swap.arena.extend(taken.next());
                    } else {
                        break;
                    }
                }
                self.swap
                    .groups
                    .push((start, end, from..self.swap.arena.len()));
            }
            drop(taken);
            self.recycle(fallback, fb_missing);
            if self.swap.groups.is_empty() {
                continue;
            }
            let Swap {
                arena,
                groups,
                order,
                emitted,
                next,
                ..
            } = &mut self.swap;
            merge_wide(groups, arena, &wide.filled);
            // 置けた字は、後ろの面で探さない。
            wanted.clear();
            wanted.extend(split.values().copied());
            order.clear();
            order.extend(0..groups.len());
            order.sort_unstable_by_key(|&g| (groups[g].0, g));
            emitted.clear();
            emitted.resize(groups.len(), false);
            next.clear();
            next.reserve(out.len());
            for sg in out.drain(..) {
                // `sg` を覆う cluster（始まりが `sg` の始まり以下で、いちばん後ろのもの）。
                let at = order.partition_point(|&g| groups[g].0 <= sg.glyph.start);
                let covering = at
                    .checked_sub(1)
                    .map(|k| order[k])
                    .filter(|&g| sg.glyph.end <= groups[g].1);
                match covering {
                    Some(g) => {
                        if !emitted[g] {
                            emitted[g] = true;
                            next.extend_from_slice(&arena[groups[g].2.clone()]);
                        }
                    }
                    None => next.push(sg),
                }
            }
            for (group, _) in groups
                .iter()
                .zip(emitted.iter())
                .filter(|(_, done)| !**done)
            {
                next.extend_from_slice(&arena[group.2.clone()]);
            }
            std::mem::swap(&mut out, next);
        }
        #[cfg(test)]
        let skipped_id = skipped.as_ref().map(|(face, _)| face.id);
        // 飛ばした面の「字が無い」字形が残るときは、その面で整形した字形（送り幅を持つ）に差し替える。
        if let Some((face, picked)) = skipped {
            let own;
            let spec = match picked {
                Some((member, weight)) => {
                    own = member_weighted(spec, member, weight);
                    &own
                }
                None => spec,
            };
            let left = |sg: &Sg| sg.glyph.font_id == face.id && sg.glyph.glyph_id == 0;
            if out.iter().any(left) {
                let (real, _, _) =
                    self.shape_remembered(&face, part, spec, &features, (false, allowed));
                for sg in out.iter_mut().filter(|sg| left(sg)) {
                    if let Some(found) = real.iter().find(|r| r.glyph.start == sg.glyph.start) {
                        sg.glyph = found.glyph.clone();
                        sg.x_advance = found.x_advance;
                    }
                }
            }
        }
        // 読めない面を通った語は、次の章も同じ道を通って知らせる。
        simple &= !broken.get();
        #[cfg(test)]
        if let Some(members) = members {
            assert_covered_once(&out);
            let head = first_face.as_deref().map(|face| face.id);
            assert_ranges_kept(&out, members, line, head.or(skipped_id));
        }
        self.broken_face |= broken.get();
        self.owned = owned;
        self.tried = tried;
        self.features = features;
        if let Some(c) = single.filter(|_| simple && self.swap.missing.is_empty()) {
            if let [sg] = out.as_slice() {
                let id = sg.glyph.font_id;
                let found = (sg.glyph.glyph_id != 0)
                    .then(|| self.cache.single(id, rtl, spec, run))
                    .flatten();
                if let Some(unit) = found {
                    if let Some(slot) = self.singles.slot_for(spec, rtl) {
                        let used = match members.and_then(|members| members.member(id)) {
                            Some(member) => member_spec(fs, spec, member),
                            None => *spec,
                        };
                        if let Some(face) = fs.face(id, used.weight.0) {
                            let kept = KeptFace {
                                face,
                                weight: used.weight,
                                italic: used.declared_italic,
                            };
                            self.singles.store(slot, c, kept, unit);
                        }
                    }
                }
            }
        }
        self.remaining = self
            .remaining
            .saturating_sub(out.len().saturating_sub(word_chars));
        out
    }
}

/// 章が字形を増やせる余地の、章の字数に掛ける倍率。
const CHAPTER_ALLOWANCE_PER_CHAR: usize = 3;
/// 章が字形を増やせる余地の下限。小さい章でも、合字や結合の多い短い文を組める。
const CHAPTER_ALLOWANCE_FLOOR: usize = 65_536;

/// 整形に 1 度に渡す語の字数の目安。これを超える語は分けてから整形する。
const MAX_WORD_CHARS: usize = 1024;

/// 分ける位置を探す範囲の終わり（語の始めからの字数）。ここまでに安全な位置が無いときは、この字数で
/// 分ける。結合文字だけが続く入力でも、整形に渡す語は、この字数を超えない。
const MAX_WORD_FORCED: usize = MAX_WORD_CHARS * 2;

/// 分けたときに前後の文脈として渡す字数（harfrust が見る字数に合わせる）。
const CONTEXT_CHARS: usize = 5;

/// 前の字と切り離せない字か。結合文字（一般カテゴリ M。間隔のある結合文字も含む）、タイ・ラオの
/// SARA AM（`U+0E33`・`U+0EB3`。声調記号との並びが入れ替わる）、絵文字の肌色、異体字セレクタ、
/// ゼロ幅の結合子・非結合子、タグ文字、ハングルの中声と終声。
fn glues_to_previous(c: char) -> bool {
    use unicode_properties::{GeneralCategoryGroup, UnicodeGeneralCategory};
    matches!(
        c,
        '\u{200c}'
            | '\u{200d}'
            | '\u{0e33}'
            | '\u{0eb3}'
            | '\u{1f3fb}'..='\u{1f3ff}'
            | '\u{fe00}'..='\u{fe0f}'
            | '\u{e0100}'..='\u{e01ef}'
            | '\u{e0020}'..='\u{e007f}'
            | '\u{1160}'..='\u{11ff}'
    ) || c.general_category_group() == GeneralCategoryGroup::Mark
        || c.script() == Script::Inherited
        || unicode_bidi::bidi_class(c) == unicode_bidi::BidiClass::NSM
}

/// 後ろの字と切り離せない字か（ゼロ幅の結合子・非結合子と、ヴィラーマのような結合クラス 9 の字。
/// ヴィラーマの後ろの子音は、結合子音や脚の字になる）。
fn glues_to_next(c: char) -> bool {
    c == '\u{200d}'
        || c == '\u{200c}'
        || unicode_normalization::char::canonical_combining_class(c) == 9
}

/// 地域を表す字（2 つで 1 つの旗になる）か。
fn is_regional_indicator(c: char) -> bool {
    matches!(c, '\u{1f1e6}'..='\u{1f1ff}')
}

/// 隣の字とつながって形が決まる文字種（アラビア文字など）か。
fn joins_neighbors(c: char) -> bool {
    matches!(
        c.script(),
        Script::Arabic
            | Script::Syriac
            | Script::Mongolian
            | Script::Nko
            | Script::Phags_Pa
            | Script::Mandaic
    )
}

/// 長い語（`MAX_WORD_CHARS` 字を超えるもの）を、整形に渡す部分に分ける。各部分は `MAX_WORD_CHARS` 字
/// 以上 `MAX_WORD_FORCED` 字以下（最後の部分は短くてもよい）で、次の順で切る位置を選ぶ。
///
/// 1. `glues_to_previous` の字の前でも、`glues_to_next` の字の後ろでも、旗の対の間でもなく、空白のあと、
///    またはつながる文字種の字どうしの間でない位置
/// 2. 1 の前半だけを満たす位置（つながる文字種の中。前後の文脈を渡すので、形は保たれる）
/// 3. どちらも無いときは、`MAX_WORD_FORCED` 字の位置（結合文字だけが続く入力でも、整形に渡す語が
///    無限に伸びない）
///
/// 切る位置は `char` の境で、サロゲートの組にあたる字は 1 つの `char` なので分けない。
fn split_long_word(line: &str, range: std::ops::Range<usize>) -> Vec<std::ops::Range<usize>> {
    let mut parts = Vec::new();
    let mut start = range.start;
    while line[start..range.end]
        .chars()
        .take(MAX_WORD_CHARS + 1)
        .count()
        > MAX_WORD_CHARS
    {
        let mut strict: Option<usize> = None;
        let mut loose: Option<usize> = None;
        let mut forced = range.end;
        let mut prev: Option<char> = None;
        // 前の字までに続いた地域を表す字の数（旗は 2 つで 1 組なので、奇数のときは対の間）。
        let mut flags = 0usize;
        for (n, (i, c)) in line[start..range.end].char_indices().enumerate() {
            let at = start + i;
            if n >= MAX_WORD_FORCED {
                forced = at;
                break;
            }
            if n >= MAX_WORD_CHARS {
                if let Some(p) = prev {
                    let inside_flag = is_regional_indicator(c) && flags % 2 == 1;
                    if !glues_to_previous(c) && !glues_to_next(p) && !inside_flag {
                        loose.get_or_insert(at);
                        if p.is_whitespace() || !(joins_neighbors(p) && joins_neighbors(c)) {
                            strict = Some(at);
                            break;
                        }
                    }
                }
            }
            flags = if is_regional_indicator(c) {
                flags + 1
            } else {
                0
            };
            prev = Some(c);
        }
        let cut = strict.or(loose).unwrap_or(forced);
        parts.push(start..cut);
        start = cut;
    }
    parts.push(start..range.end);
    parts
}

/// タブの幅（空白の何個分か）。
const TAB_WIDTH: u16 = 8;

/// 向きの規則（UAX #9）で、右から左にも、向きの制御にも、段落の区切りにも当たらない文字か。
/// 行がこの文字だけなら、段落の向きも文字ごとの水準も、全部左から右になる。
fn is_left_to_right_only(c: char) -> bool {
    // 改行のほかの段落の区切りは、`BidiInfo` が段落に分けるので、速い道へ入れない。
    !may_reorder(c) && !matches!(c, '\u{1c}'..='\u{1e}' | '\u{85}' | '\u{2029}')
}

/// 文字ごとの水準のうち、行の終わりの空白などを段落の水準に戻す（UAX #9 の L1）。
/// 行末の空白などを段落の水準に戻す（段落の区切りの表明は置かない）。
fn adjust_levels(para: &unicode_bidi::Paragraph<'_, '_>) -> Vec<unicode_bidi::Level> {
    let mut levels = para.info.levels.clone();
    reset_trailing(
        para.info.text,
        |i, _| para.info.original_classes[i],
        para.para.level,
        &mut levels,
    );
    levels
}

/// 無い字の差し替えで、語をまたいで使い回す入れ物。
#[derive(Default)]
struct Swap {
    /// 後の面の整形を受ける字形の入れ物。
    fallback: Vec<Sg>,
    /// 整形の結果の「字が無い」位置を受ける入れ物。
    spare_missing: Vec<usize>,
    missing: Marks,
    /// 差し替えるまとまりの字形を、続けて持つ。
    arena: Vec<Sg>,
    /// まとまりの始まり、終わり、`arena` の中の字形。
    groups: Vec<(usize, usize, std::ops::Range<usize>)>,
    order: Vec<usize>,
    emitted: Vec<bool>,
    /// 差し替えた結果を組む入れ物。
    next: Vec<Sg>,
}

/// 語の中の、まだ字の無い位置（行の中のバイト位置）の集まり。
#[derive(Default)]
struct Marks {
    base: usize,
    on: Vec<bool>,
    count: usize,
}

impl Marks {
    fn reset(&mut self, range: std::ops::Range<usize>, marked: &[usize]) {
        self.on.clear();
        self.count = 0;
        if marked.is_empty() {
            return;
        }
        self.base = range.start;
        self.on.resize(range.len(), false);
        for &at in marked {
            self.insert(at);
        }
    }

    fn contains(&self, at: usize) -> bool {
        at.checked_sub(self.base)
            .and_then(|at| self.on.get(at))
            .is_some_and(|&on| on)
    }

    fn insert(&mut self, at: usize) {
        if let Some(on) = at.checked_sub(self.base).and_then(|at| self.on.get_mut(at)) {
            self.count += usize::from(!*on);
            *on = true;
        }
    }

    fn remove(&mut self, at: usize) {
        if let Some(on) = at.checked_sub(self.base).and_then(|at| self.on.get_mut(at)) {
            self.count -= usize::from(*on);
            *on = false;
        }
    }

    fn len(&self) -> usize {
        self.count
    }

    fn is_empty(&self) -> bool {
        self.count == 0
    }
}

/// 前の面の複数の字のまとまりのうち、差し替える物（`filled`）と差し替えられない物。
#[derive(Default)]
struct Wide {
    filled: Vec<(usize, usize)>,
    unfilled: Vec<(usize, usize)>,
}

fn wide_clusters(out: &[Sg], missing: &Marks, fallback: &[Sg], fb_missing: &[usize]) -> Wide {
    let mut wide = Wide::default();
    let mut ends: Option<HashMap<usize, usize, foldhash::fast::RandomState>> = None;
    for sg in out {
        let (start, end) = (sg.glyph.start, sg.glyph.end);
        if !missing.contains(start) {
            continue;
        }
        let ends = ends.get_or_insert_with(|| {
            fallback
                .iter()
                .map(|sg| (sg.glyph.start, sg.glyph.end))
                .collect()
        });
        // 同じ始まりで同じかそれより広いまとまりは、そのまま差し替えられる。
        let Some(&first) = ends.get(&start).filter(|&&first| first < end) else {
            continue;
        };
        let mut at = first;
        let mut fits = fb_missing.binary_search(&start).is_err();
        while fits && at < end {
            match ends.get(&at) {
                Some(&next) if fb_missing.binary_search(&at).is_err() && next > at => at = next,
                _ => fits = false,
            }
        }
        let list = if fits && at == end {
            &mut wide.filled
        } else {
            &mut wide.unfilled
        };
        if list.last() != Some(&(start, end)) {
            list.push((start, end));
        }
    }
    wide
}

/// `wide` のまとまりを埋める、この面のまとまりを 1 つにまとめる。
fn merge_wide(
    groups: &mut Vec<(usize, usize, std::ops::Range<usize>)>,
    arena: &mut Vec<Sg>,
    wide: &[(usize, usize)],
) {
    for &(start, end) in wide {
        let from = arena.len();
        groups.retain(|(at, _, glyphs)| {
            let inside = *at >= start && *at < end;
            if inside {
                arena.extend_from_within(glyphs.clone());
            }
            !inside
        });
        groups.push((start, end, from..arena.len()));
    }
}

/// 後の面に差し替えた 1 字のまとまりは、その面の範囲の字。どの面にも無い字は、頭の面の字形が残る。
#[cfg(test)]
fn assert_ranges_kept(out: &[Sg], members: &GroupFaces, line: &str, head: Option<ID>) {
    for sg in out {
        let (start, end, id) = (sg.glyph.start, sg.glyph.end, sg.glyph.font_id);
        let mut chars = line[start..end].chars();
        let (Some(c), None) = (chars.next(), chars.next()) else {
            continue;
        };
        if sg.glyph.glyph_id != 0 && head.is_some_and(|head| head != id) {
            if let Some(member) = members.member(id) {
                assert!(member.covers(c), "{c:?} is outside the range of its face");
            }
        }
    }
}

/// どの字も、ちょうど 1 つのまとまりが受け持つ。
#[cfg(test)]
fn assert_covered_once(out: &[Sg]) {
    let mut clusters: Vec<(usize, usize)> = out
        .iter()
        .map(|sg| (sg.glyph.start, sg.glyph.end))
        .collect();
    clusters.sort_unstable();
    clusters.dedup();
    assert!(
        clusters.windows(2).all(|pair| pair[0].1 <= pair[1].0),
        "{clusters:?}"
    );
}

/// `line[start_run..end_run]` を `face` で整形する。字形番号 0 の字の位置（行の中のバイト）も返す。
#[cfg(test)]
fn shape_with_face(
    face: &Face,
    line: &str,
    start_run: usize,
    end_run: usize,
    rtl: bool,
    spec: &Spec<'_>,
) -> (Vec<Sg>, Vec<usize>) {
    let part = Run {
        line,
        start: start_run,
        end: end_run,
        rtl,
        context: None,
    };
    let (glyphs, missing, _) = shape_face(
        face,
        part,
        spec,
        &features_of(spec),
        (
            false,
            word_glyph_limit(line[start_run..end_run].chars().count()),
        ),
        None,
    );
    (glyphs, missing)
}

/// 面に整形させる、行の中の範囲。
#[derive(Clone, Copy)]
struct Run<'a> {
    line: &'a str,
    start: usize,
    end: usize,
    rtl: bool,
    /// 長い語を分けたときの、前後の文脈。
    context: Option<(&'a str, &'a str)>,
}

/// 面の整形の結果の種類。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Outcome {
    /// 整形できた。
    Shaped,
    /// この章では、もう使わない面だった（字は無いものとして返す）。
    Stopped,
    /// 字形が上限より多くなったので、結果を捨てた（字は無いものとして返す）。
    TooMany,
}

/// `c.script()` と同じ答え。和文の字の大半を占める仮名と漢字は、表を引かずに答える。
fn script_of(c: char) -> Script {
    match c {
        '\u{3001}'..='\u{3003}' | '\u{300C}'..='\u{300F}' => Script::Common,
        '\u{3041}'..='\u{3096}' => Script::Hiragana,
        '\u{30A1}'..='\u{30FA}' => Script::Katakana,
        '\u{4E00}'..='\u{9FFF}' => Script::Han,
        _ => c.script(),
    }
}

/// 覚える語の長さ（バイト）の上限。日本語は 1 字ずつ、欧文は改行できる位置ごとの語が入る。
const CACHE_MAX_RUN: usize = 32;
/// 1 章で覚える語の数、語の字（バイト）の合計、字形の合計の上限。どれかに当たったら足さない
/// （よく出る語は章の早いうちに入る）。覚えのメモリは、これで 1 章あたり 1 MB より小さい。
const CACHE_MAX_ENTRIES: usize = 3584;
const CACHE_MAX_TEXT: usize = 32 * 1024;
const CACHE_MAX_GLYPHS: usize = 8 * 1024;
/// 覚える語の機能の指定の並びの、種類と長さの上限。
const CACHE_MAX_FEATURE_LISTS: usize = 8;
const CACHE_MAX_FEATURES: usize = 16;

/// 機能の指定の並び。
type FeatureList = Box<[([u8; 4], u32)]>;

/// 同じ章で同じ語を同じ面に整形させた結果の覚え。鍵が同じなら整形器の出力は同じで、位置と字の
/// 大きさは当たったときに付ける。
#[derive(Default)]
struct ShapeCache {
    /// 鍵の hash ごとに 1 件。hash が重なった語は覚えない。
    entries: HashMap<u64, Remembered, foldhash::fast::RandomState>,
    /// 鍵の hash を作る。鍵は本の字なので、種を持つ。
    hasher: foldhash::fast::RandomState,
    /// 覚えた語の字と字形を、続けて持つ。
    text: String,
    units: Vec<Unit>,
    /// 覚えた語の機能の指定の並び。
    features: Vec<FeatureList>,
    /// 覚える前の字形を受ける入れ物。
    scratch: Vec<Unit>,
    /// 覚えから答えた回数。
    #[cfg(test)]
    hits: usize,
    /// 覚えを使わない（出力を比べる試験用）。
    #[cfg(test)]
    off: bool,
}

/// 覚えの 1 件。鍵の欄と、字と字形の置き場所。
#[derive(Clone, Copy)]
struct Remembered {
    face: ID,
    weight: u16,
    rtl: bool,
    top_to_bottom: bool,
    features: u8,
    run_at: u32,
    run_len: u8,
    units_at: u32,
    units_len: u16,
}

impl ShapeCache {
    fn key(&self, face: ID, rtl: bool, spec: &Spec<'_>, run: &str) -> u64 {
        use std::hash::{BuildHasher, Hash, Hasher};
        let mut h = self.hasher.build_hasher();
        (face, spec.weight.0, rtl, spec.top_to_bottom, run).hash(&mut h);
        spec.features.hash(&mut h);
        h.finish()
    }

    /// `e` が同じ鍵の欄を持つとき、覚えた字形の置き場所。
    fn units_of(
        &self,
        e: Remembered,
        face: ID,
        rtl: bool,
        spec: &Spec<'_>,
        run: &str,
    ) -> Option<std::ops::Range<usize>> {
        let text = e.run_at as usize..e.run_at as usize + usize::from(e.run_len);
        (e.face == face
            && e.weight == spec.weight.0
            && e.rtl == rtl
            && e.top_to_bottom == spec.top_to_bottom
            && self.text[text] == *run
            && *self.features[usize::from(e.features)] == *spec.features)
            .then(|| e.units_at as usize..e.units_at as usize + usize::from(e.units_len))
    }

    /// 覚えが、この語を字形 1 つと覚えているときの、その字形。
    fn single(&self, face: ID, rtl: bool, spec: &Spec<'_>, run: &str) -> Option<Unit> {
        let e = *self.entries.get(&self.key(face, rtl, spec, run))?;
        let units = self.units_of(e, face, rtl, spec, run)?;
        (units.len() == 1).then(|| self.units[units.start])
    }

    /// `scratch` に受けた字形を、上限の内なら覚える。整形に失敗した（字形が無い）語は覚えない。
    fn remember(&mut self, key: u64, face: ID, rtl: bool, spec: &Spec<'_>, run: &str) {
        let glyphs = self.scratch.len();
        if glyphs == 0
            || self.entries.len() >= CACHE_MAX_ENTRIES
            || self.text.len() + run.len() > CACHE_MAX_TEXT
            || self.units.len() + glyphs > CACHE_MAX_GLYPHS
        {
            return;
        }
        let features = match self.features.iter().position(|f| **f == *spec.features) {
            Some(at) => at,
            None if self.features.len() < CACHE_MAX_FEATURE_LISTS => {
                self.features.push(spec.features.into());
                self.features.len() - 1
            }
            None => return,
        };
        self.entries.insert(
            key,
            Remembered {
                face,
                weight: spec.weight.0,
                rtl,
                top_to_bottom: spec.top_to_bottom,
                features: features as u8,
                run_at: self.text.len() as u32,
                run_len: run.len() as u8,
                units_at: self.units.len() as u32,
                units_len: glyphs as u16,
            },
        );
        self.text.push_str(run);
        self.units.extend_from_slice(&self.scratch);
    }
}

/// 1 字の語の表が持つ、書式の枠の数。
const SINGLE_SLOTS: usize = 4;
/// 全部の枠を合わせた、字の数の上限。表は字が増えるたびに広がり、これで 1 章あたり 256 KB より小さい。
const SINGLE_ENTRIES: usize = 4096;
/// 1 つの枠が持つ面の数の上限。
const SINGLE_FACES: usize = 255;
/// 1 章で枠を捨てる回数の上限。枠の数より多くの書式が語ごとに替わる章では、捨てては作るだけで表が
/// 効かないので、この回数の後は新しい書式の枠を作らない（今ある枠は使い続ける）。
pub(super) const SINGLE_EVICTIONS: u32 = 16;
/// これより字の少ない章では、表を持たない。同じ字がくり返し出ないうちに章が終わり、表の確保が増える
/// だけになる。章の字数は `limit_to_chapter` で受け取るので、呼ばない使い方では表を持つ。
const SINGLE_MIN_CHARS: usize = 1024;

#[cfg(test)]
thread_local! {
    /// このスレッドで、1 字の語の表の枠を捨てた回数。
    pub(super) static SINGLE_EVICTED: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// 1 字の語の結果の表。仮名や漢字は 1 字ずつの語になるので、同じ書式で同じ字をもう 1 度組むときは、
/// 候補の面を辿らず、字だけで引く。
///
/// 持つのは、候補を辿るあいだに試した面がどれも字形を 1 つ以下で返し、結果が字形 1 つで、その字が
/// ある語だけ。そういう語の結果は、章の残りの余地にも、字形が多すぎた回数にもよらない。面を使わなく
/// なったときは、全部捨てる。
#[derive(Default)]
struct Singles {
    slots: Vec<Slot>,
    /// 全部の枠の字の数。
    total: usize,
    /// いまの区間の書式で引いた結果（右から左か、枠の番号。枠が無ければ `None`）。区間の中では
    /// 書式が変わらないので、語ごとに書式を比べない（右から左かは語ごとに違いうる）。
    current: Option<(bool, Option<usize>)>,
    /// 区間の頭で枠を引くたびに進める。いちばん長く使っていない枠を捨てるのに使う。
    clock: u64,
    /// この章で枠を捨てた回数。章の頭（`NativeShaper::start_chapter`）で 0 に戻す。
    evictions: u32,
    /// 短い章では覚えない。
    off: bool,
}

/// 表が覚える面と、その面で引いた太さと宣言の傾き。
#[derive(Clone)]
struct KeptFace {
    face: Arc<Face>,
    weight: Weight,
    italic: Option<bool>,
}

/// 書式 1 つ分の表。
struct Slot {
    format: Format,
    chars: HashMap<char, Single, foldhash::fast::RandomState>,
    faces: Vec<KeptFace>,
    /// 最後に使ったときの `clock`。
    used: u64,
}

/// 1 字の語の結果を変える、字のほかの全部。字の大きさと斜体の見せかけは、引いた後で字形に付ける。
struct Format {
    /// 面の組。同じ組は同じ物なので、番地で比べる。
    group: Option<Arc<GroupFaces>>,
    /// 家族の名前。総称の家族は `generic` に持つ。
    name: String,
    generic: Option<Family<'static>>,
    monospace: bool,
    mincho: bool,
    weight: Weight,
    stretch: Stretch,
    style: Style,
    features: FeatureList,
    extra_forbidden: Vec<String>,
    han: crate::font_order::HanForm,
    han_decided: bool,
    top_to_bottom: bool,
    rtl: bool,
}

/// 字 1 つの結果。面は枠の `faces` の番号で持つ。
#[derive(Clone, Copy)]
struct Single {
    face: u8,
    glyph: u16,
    advance: i32,
    x_offset: i32,
    y_offset: i32,
}

fn generic(family: Family<'_>) -> Option<Family<'static>> {
    match family {
        Family::Name(_) => None,
        Family::Serif => Some(Family::Serif),
        Family::SansSerif => Some(Family::SansSerif),
        Family::Cursive => Some(Family::Cursive),
        Family::Fantasy => Some(Family::Fantasy),
        Family::Monospace => Some(Family::Monospace),
    }
}

impl Format {
    fn of(spec: &Spec<'_>, rtl: bool) -> Self {
        Self {
            group: spec.group.cloned(),
            name: match spec.family {
                Family::Name(name) => name.to_owned(),
                _ => String::new(),
            },
            generic: generic(spec.family),
            monospace: spec.monospace,
            mincho: spec.mincho,
            weight: spec.weight,
            stretch: spec.stretch,
            style: spec.style,
            features: spec.features.into(),
            extra_forbidden: spec
                .extra_forbidden
                .iter()
                .map(|&family| family.to_owned())
                .collect(),
            han: spec.han,
            han_decided: spec.han_decided,
            top_to_bottom: spec.top_to_bottom,
            rtl,
        }
    }

    fn is(&self, spec: &Spec<'_>, rtl: bool) -> bool {
        self.weight == spec.weight
            && self.group.as_ref().map(Arc::as_ptr) == spec.group.map(Arc::as_ptr)
            && self.rtl == rtl
            && self.top_to_bottom == spec.top_to_bottom
            && self.style == spec.style
            && self.stretch == spec.stretch
            && self.monospace == spec.monospace
            && self.mincho == spec.mincho
            && self.han == spec.han
            && self.han_decided == spec.han_decided
            && match spec.family {
                Family::Name(name) => self.generic.is_none() && self.name == name,
                family => self.generic == generic(family),
            }
            && *self.features == *spec.features
            && self
                .extra_forbidden
                .iter()
                .map(String::as_str)
                .eq(spec.extra_forbidden.iter().copied())
    }
}

impl Singles {
    /// 書式の違う区間に移る前に呼ぶ。
    fn new_section(&mut self) {
        self.current = None;
    }

    /// `spec` は、前の `new_section` の後で同じでなければならない。
    fn find(&mut self, spec: &Spec<'_>, rtl: bool) -> Option<usize> {
        if let Some((of, at)) = self.current {
            if of == rtl {
                debug_assert!(at.is_none_or(|at| self.slots[at].format.is(spec, rtl)));
                return at;
            }
        }
        let at = self.slots.iter().position(|slot| slot.format.is(spec, rtl));
        if let Some(at) = at {
            self.touch(at);
        }
        self.current = Some((rtl, at));
        at
    }

    fn touch(&mut self, at: usize) {
        self.clock += 1;
        self.slots[at].used = self.clock;
    }

    fn get(&mut self, spec: &Spec<'_>, rtl: bool, c: char) -> Option<(KeptFace, Unit)> {
        let at = self.find(spec, rtl)?;
        let slot = &self.slots[at];
        let single = *slot.chars.get(&c)?;
        let unit = Unit {
            cluster: 0,
            glyph: single.glyph,
            advance: single.advance,
            x_offset: single.x_offset,
            y_offset: single.y_offset,
        };
        Some((slot.faces[usize::from(single.face)].clone(), unit))
    }

    /// この書式の字を覚える枠。無ければ作り、枠が足りなければ、いちばん長く使っていない枠を捨てる。
    /// 覚えられないときは `None`。
    fn slot_for(&mut self, spec: &Spec<'_>, rtl: bool) -> Option<usize> {
        if self.off {
            return None;
        }
        if let Some(at) = self.find(spec, rtl) {
            return (self.total < SINGLE_ENTRIES).then_some(at);
        }
        let at = if self.slots.len() < SINGLE_SLOTS {
            if self.total >= SINGLE_ENTRIES {
                return None;
            }
            self.slots.push(Slot {
                format: Format::of(spec, rtl),
                chars: HashMap::default(),
                faces: Vec::new(),
                used: 0,
            });
            self.slots.len() - 1
        } else {
            if self.evictions >= SINGLE_EVICTIONS {
                return None;
            }
            self.evict_oldest(Format::of(spec, rtl))
        };
        self.touch(at);
        self.current = Some((rtl, Some(at)));
        (self.total < SINGLE_ENTRIES).then_some(at)
    }

    /// `slot_for` が返した枠に覚える。
    fn store(&mut self, at: usize, c: char, face: KeptFace, unit: Unit) {
        let slot = &mut self.slots[at];
        let same = |kept: &KeptFace| {
            kept.face.id == face.face.id && kept.weight == face.weight && kept.italic == face.italic
        };
        let face = match slot.faces.iter().position(same) {
            Some(at) => at,
            None if slot.faces.len() < SINGLE_FACES => {
                slot.faces.push(face);
                slot.faces.len() - 1
            }
            None => return,
        };
        let single = Single {
            face: face as u8,
            glyph: unit.glyph,
            advance: unit.advance,
            x_offset: unit.x_offset,
            y_offset: unit.y_offset,
        };
        if slot.chars.insert(c, single).is_none() {
            self.total += 1;
        }
    }

    /// いちばん長く使っていない枠を `format` の枠にして、その番号を返す。表の入れ物は使い回す。
    // 捨てる回数を、測るときに呼び出しの数で数えられるようにする。
    #[inline(never)]
    fn evict_oldest(&mut self, format: Format) -> usize {
        self.evictions += 1;
        #[cfg(test)]
        SINGLE_EVICTED.set(SINGLE_EVICTED.get() + 1);
        let mut at = 0;
        for (i, slot) in self.slots.iter().enumerate() {
            if slot.used < self.slots[at].used {
                at = i;
            }
        }
        let slot = &mut self.slots[at];
        self.total -= slot.chars.len();
        slot.chars.clear();
        slot.faces.clear();
        slot.format = format;
        at
    }

    fn clear(&mut self) {
        self.slots.clear();
        self.total = 0;
        self.current = None;
    }
}

/// 整形器が出した字形 1 つ。長さは字体の単位で、字の大きさを持たない。
#[derive(Clone, Copy)]
struct Unit {
    /// まとまりの番号（語の頭からのバイト位置）。
    cluster: u32,
    glyph: u16,
    /// 前進幅。上から下へ整形した語では縦の送り（下へ向かって正）。
    advance: i32,
    x_offset: i32,
    y_offset: i32,
}

/// 整形器の字形から、行の中の位置と字の大きさを付けた字形と、字が無い位置を作る。
fn glyphs_of(
    units: impl ExactSizeIterator<Item = Unit>,
    face: &Face,
    run: std::ops::Range<usize>,
    rtl: bool,
    spec: &Spec<'_>,
    mut glyphs: Vec<Sg>,
    mut missing: Vec<usize>,
) -> (Vec<Sg>, Vec<usize>) {
    let (start_run, end_run) = (run.start, run.end);
    let slanted = match spec.declared_italic {
        Some(declared) if face.book => declared,
        _ => face.italic_or_oblique,
    };
    let fake_italic = !slanted && (spec.style == Style::Italic || spec.style == Style::Oblique);
    let flags = if fake_italic {
        GlyphFlags::FAKE_ITALIC
    } else {
        GlyphFlags::empty()
    };
    missing.clear();
    glyphs.clear();
    glyphs.reserve(units.len());
    for unit in units {
        let start = start_run + unit.cluster as usize;
        let glyph_id = unit.glyph;
        if glyph_id == 0 {
            missing.push(start);
        }
        glyphs.push(Sg {
            glyph: RawGlyph {
                start,
                end: end_run,
                font_id: face.id,
                glyph_id,
                font_weight: spec.weight,
                cache_key_flags: flags,
                font_size: spec.size,
                w: 0.0,
                x_offset: spec.size * unit.x_offset as f32 / face.units_per_em,
                y_offset: spec.size * unit.y_offset as f32 / face.units_per_em,
                span_level: SpanLevel(unicode_bidi::Level::ltr()),
            },
            x_advance: unit.advance as f32 / face.units_per_em,
        });
    }
    // 字形の終わりは、次の字形の始まり（右から左では、前の字形の始まり）。
    if rtl && !spec.top_to_bottom {
        for i in 1..glyphs.len() {
            let next_start = glyphs[i - 1].glyph.start;
            let next_end = glyphs[i - 1].glyph.end;
            let prev = &mut glyphs[i].glyph;
            prev.end = if prev.start == next_start {
                next_end
            } else {
                next_start
            };
        }
    } else {
        for i in (1..glyphs.len()).rev() {
            let next_start = glyphs[i].glyph.start;
            let next_end = glyphs[i].glyph.end;
            let prev = &mut glyphs[i - 1].glyph;
            prev.end = if prev.start == next_start {
                next_end
            } else {
                next_start
            };
        }
    }
    (glyphs, missing)
}

/// `shape_with_face` に、この字体をもう使わないか（`stopped`）と、字形の数の上限（`allowed`）を渡し、
/// 結果の種類（3 つ目）も返す。使えなかった面（`Stopped`・`TooMany`）の字は、無いものとして返す。
fn shape_face(
    face: &Face,
    part: Run<'_>,
    spec: &Spec<'_>,
    features: &[harfrust::Feature],
    (stopped, allowed): (bool, usize),
    mut kept: Option<&mut Vec<Unit>>,
) -> (Vec<Sg>, Vec<usize>, Outcome) {
    let Run {
        line,
        start: start_run,
        end: end_run,
        rtl,
        context,
    } = part;
    let run = &line[start_run..end_run];
    if stopped {
        let (glyphs, missing) = all_missing(face, run, start_run, rtl, spec, Default::default());
        return (glyphs, missing, Outcome::Stopped);
    }
    let mut buffer = BUFFER.with(|b| b.take()).unwrap_or_default();
    buffer.set_direction(if spec.top_to_bottom {
        harfrust::Direction::TopToBottom
    } else if rtl {
        harfrust::Direction::RightToLeft
    } else {
        harfrust::Direction::LeftToRight
    });
    if run.contains('\t') {
        buffer.push_str(&run.replace('\t', " "));
    } else {
        buffer.push_str(run);
    }
    if let Some((pre, post)) = context {
        buffer.set_pre_context(pre);
        buffer.set_post_context(post);
    }
    buffer.guess_segment_properties();
    let plan = face.plan(
        buffer.direction(),
        buffer.script(),
        buffer.language(),
        features,
    );
    let shaper = harfrust::ShaperFont::new(&face.font);
    if harfrust::shape(
        &shaper,
        &mut buffer,
        harfrust::ShapeOptions::new()
            .features(features)
            .plan(Some(&plan)),
    )
    .is_err()
    {
        return (Vec::new(), Vec::new(), Outcome::Shaped);
    }
    let infos = buffer.glyph_infos();
    let positions = buffer.glyph_positions();
    // 字形が語の字数に比べて多すぎる（細工された字体）か、入れ物が確保に失敗したときは、この面では
    // この語の字を無いものとして、次の面に回す。
    if infos.len() > allowed || !buffer.allocation_successful() {
        buffer.clear();
        let (glyphs, missing) = all_missing(face, run, start_run, rtl, spec, Default::default());
        return (glyphs, missing, Outcome::TooMany);
    }
    let (glyphs, missing) = glyphs_of(
        infos
            .iter()
            .zip(positions.iter())
            .map(|(info, position)| Unit {
                cluster: info.cluster,
                // 字形の番号が 16 ビットに収まらない字体（壊れた字体）の字形は、無いものとして扱う。
                glyph: u16::try_from(info.glyph_id).unwrap_or(0),
                advance: if spec.top_to_bottom {
                    -position.y_advance
                } else {
                    position.x_advance
                },
                x_offset: position.x_offset,
                y_offset: position.y_offset,
            })
            .inspect(|&unit| {
                if let Some(kept) = kept.as_deref_mut() {
                    kept.push(unit);
                }
            }),
        face,
        start_run..end_run,
        rtl,
        spec,
        Vec::new(),
        Vec::new(),
    );
    // 次の語で使い回す。大きくなりすぎた入れ物は持ち続けない。入れ物の容量は `harfrust` から読めないが、
    // 容量は、入れた字の数と出た字形の数の大きいほうより小さくならないので、その大きいほうで決める
    // （字形が少ない結果でも、長い語を入れた入れ物は、大きいまま残る）。
    if infos.len().max(run.chars().count()) <= BUFFER_KEEP_GLYPHS {
        let mut buffer = buffer;
        buffer.clear();
        BUFFER.with(|b| b.set(Some(buffer)));
    }
    (glyphs, missing, Outcome::Shaped)
}

/// 指定の機能を、語の全体に掛ける形にする。
fn feature(&(tag, value): &([u8; 4], u32)) -> harfrust::Feature {
    harfrust::Feature::new(harfrust::Tag::new(&tag), value, 0..usize::MAX)
}

fn features_of(spec: &Spec<'_>) -> Vec<harfrust::Feature> {
    spec.features.iter().map(feature).collect()
}

/// 面がこの語を整形できないときの結果: 字ごとに字形 0（無い字形）を 1 つ。次の面で整形し直される。
/// 字形の範囲は字ごとに分け、ふつうの整形と同じ並び（右から左は、後ろの字から）にする。
fn all_missing(
    face: &Face,
    run: &str,
    start_run: usize,
    rtl: bool,
    spec: &Spec<'_>,
    (mut glyphs, mut missing): (Vec<Sg>, Vec<usize>),
) -> (Vec<Sg>, Vec<usize>) {
    glyphs.clear();
    missing.clear();
    for (i, c) in run.char_indices() {
        let start = start_run + i;
        missing.push(start);
        glyphs.push(Sg {
            glyph: RawGlyph {
                start,
                end: start + c.len_utf8(),
                font_id: face.id,
                glyph_id: 0,
                font_weight: spec.weight,
                cache_key_flags: GlyphFlags::empty(),
                font_size: spec.size,
                w: 0.0,
                x_offset: 0.0,
                y_offset: 0.0,
                span_level: SpanLevel(unicode_bidi::Level::ltr()),
            },
            x_advance: 0.0,
        });
    }
    if rtl {
        glyphs.reverse();
    }
    (glyphs, missing)
}

/// 使い回す入れ物に残す容量（字の数と字形の数の大きいほう）の上限。
const BUFFER_KEEP_GLYPHS: usize = 4096;

thread_local! {
    /// この実行の流れで使い回す、整形の入れ物（1 つだけ持つ）。
    static BUFFER: std::cell::Cell<Option<harfrust::Buffer>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
mod tests {
    use super::super::shaper::Shaper;
    use super::super::{FamilyChoice, RunStyle};
    use super::ShapeLevels;
    use crate::fonts::FontSystem;

    const BROKEN: &[u8] = include_bytes!("../../tests/regress/glyph-id-over-u16.ttf");

    fn fonts_with_broken_font() -> (FontSystem, String) {
        let mut db = fontdb::Database::new();
        crate::test_faces::install(&mut db);
        db.load_font_data(include_bytes!("../../tests/fonts/HayateTestSerif.ttf").to_vec());
        db.set_serif_family("HayateTestSerif");
        let before = db.len();
        db.load_font_data(BROKEN.to_vec());
        assert_eq!(db.len(), before + 1, "the font loads");
        let family = db
            .faces()
            .last()
            .and_then(|face| face.families.first().map(|(name, _)| name.clone()))
            .expect("a family");
        (crate::fonts::new_font_system("ja".to_string(), db), family)
    }

    const BOMB: &[u8] = include_bytes!("../../tests/fonts/HayateTestBomb.ttf");

    /// 1 字（あ）を 65,536 字形にする字体を足した字体の一覧。字体の家族名も返す。
    fn fonts_with_bomb() -> (FontSystem, String) {
        let mut db = fontdb::Database::new();
        crate::test_faces::install(&mut db);
        db.load_font_data(include_bytes!("../../tests/fonts/HayateTestSerif.ttf").to_vec());
        db.set_serif_family("HayateTestSerif");
        db.load_font_data(BOMB.to_vec());
        let family = db
            .faces()
            .last()
            .and_then(|face| face.families.first().map(|(name, _)| name.clone()))
            .expect("a family");
        (crate::fonts::new_font_system("ja".to_string(), db), family)
    }

    /// 字ごとの結果（字の位置・字数・字・字形・字体）。
    fn record(glyphs: &[super::super::Glyph]) -> Vec<(u32, u16, char, u16, fontdb::ID)> {
        glyphs
            .iter()
            .map(|g| (g.char_offset, g.char_len, g.ch, g.glyph_id, g.font_id))
            .collect()
    }

    /// タイ・ラオ・デーヴァナーガリー・クメール・ビルマの最小の字を持つテスト用の字体（`HayateTestIndic.ttf`）。
    fn fonts_with_indic() -> (FontSystem, String) {
        let mut db = fontdb::Database::new();
        crate::test_faces::install(&mut db);
        db.load_font_data(include_bytes!("../../tests/fonts/HayateTestSerif.ttf").to_vec());
        db.set_serif_family("HayateTestSerif");
        db.load_font_data(include_bytes!("../../tests/fonts/HayateTestIndic.ttf").to_vec());
        let family = db
            .faces()
            .last()
            .and_then(|face| face.families.first().map(|(name, _)| name.clone()))
            .expect("a family");
        (crate::fonts::new_font_system("ja".to_string(), db), family)
    }

    /// 字形の番号・字の位置・字数。
    fn gcl(glyphs: &[super::super::Glyph]) -> Vec<(u16, u32, u16)> {
        glyphs
            .iter()
            .map(|g| (g.glyph_id, g.char_offset, g.char_len))
            .collect()
    }

    /// 並べ替え・SARA AM の分解・結合子音・脚の字が起きる短い語の、字形の番号と cluster（字の位置と
    /// 字数）。値は、cosmic-text で整形していた前の実装の出力（字の位置と前進幅も
    /// 同じだった）と同じで、見本の字体は `HayateTestIndic.ttf`。
    /// 速い道に入れる字は、全部の符号位置で、左から右の段落でも向きが変わらない種類の字と同じ。
    #[test]
    fn the_quick_answer_for_the_script_is_the_answer_of_the_table_for_every_character() {
        use unicode_script::UnicodeScript;
        for c in (0..=u32::from(char::MAX)).filter_map(char::from_u32) {
            assert_eq!(super::script_of(c), c.script(), "U+{:04X}", u32::from(c));
        }
    }

    #[test]
    fn the_fast_path_takes_the_characters_of_the_left_to_right_classes() {
        use unicode_bidi::BidiClass::{BN, CS, EN, ES, ET, L, NSM, ON, S, WS};
        // `\r`・`\n` は、速い道を見る前に行に分ける。
        for c in (0..=u32::from(char::MAX))
            .filter_map(char::from_u32)
            .filter(|c| !matches!(c, '\r' | '\n'))
        {
            assert_eq!(
                super::is_left_to_right_only(c),
                matches!(
                    unicode_bidi::bidi_class(c),
                    L | EN | ES | ET | CS | NSM | BN | WS | ON | S
                ),
                "U+{:04X}",
                u32::from(c)
            );
        }
    }

    #[test]
    fn the_scripts_that_reorder_decompose_or_join_shape_as_they_did_before() {
        let (mut fs, family) = fonts_with_indic();
        let mut shaper = Shaper::new(&mut fs);
        let style = style(&family);
        #[allow(clippy::type_complexity)]
        let cases: &[(&str, &[(u16, u32, u16)])] = &[
            ("\u{e01}", &[(3, 0, 1)]),
            (
                "\u{e01}\u{e48}\u{e33}",
                &[(3, 0, 3), (10, 0, 3), (9, 0, 3), (5, 0, 3)],
            ),
            ("\u{e01}\u{e33}", &[(3, 0, 2), (10, 0, 2), (5, 0, 2)]),
            ("\u{e01}\u{e34}\u{e48}", &[(3, 0, 3), (7, 0, 3), (9, 0, 3)]),
            ("\u{e40}\u{e01}", &[(8, 0, 1), (3, 1, 1)]),
            ("\u{e01}\u{e4d}", &[(3, 0, 2), (10, 0, 2)]),
            (
                "\u{e01}\u{e01}\u{e48}\u{e33}\u{e01}\u{e01}",
                &[
                    (3, 0, 1),
                    (3, 1, 3),
                    (10, 1, 3),
                    (9, 1, 3),
                    (5, 1, 3),
                    (3, 4, 1),
                    (3, 5, 1),
                ],
            ),
            (
                "\u{e01}\u{e32}\u{e01}\u{e33}",
                &[(3, 0, 1), (5, 1, 1), (3, 2, 2), (10, 2, 2), (5, 2, 2)],
            ),
            (
                "\u{e02}\u{e40}\u{e01}\u{e48}",
                &[(4, 0, 1), (8, 1, 1), (3, 2, 2), (9, 2, 2)],
            ),
            ("\u{e81}", &[(11, 0, 1)]),
            (
                "\u{e81}\u{ec9}\u{eb3}",
                &[(11, 0, 3), (16, 0, 3), (15, 0, 3), (12, 0, 3)],
            ),
            ("\u{e81}\u{eb3}", &[(11, 0, 2), (16, 0, 2), (12, 0, 2)]),
            (
                "\u{e81}\u{eb4}\u{ec9}",
                &[(11, 0, 3), (14, 0, 3), (15, 0, 3)],
            ),
            (
                "\u{e81}\u{ecd}\u{eb2}",
                &[(11, 0, 2), (16, 0, 2), (12, 2, 1)],
            ),
            (
                "\u{e81}\u{e81}\u{ec9}\u{eb3}\u{e81}",
                &[
                    (11, 0, 1),
                    (11, 1, 3),
                    (16, 1, 3),
                    (15, 1, 3),
                    (12, 1, 3),
                    (11, 4, 1),
                ],
            ),
            ("\u{915}", &[(17, 0, 1)]),
            ("\u{915}\u{94d}\u{937}", &[(42, 0, 3)]),
            ("\u{915}\u{94d}", &[(17, 0, 2), (23, 0, 2)]),
            ("\u{930}\u{94d}\u{915}", &[(17, 0, 3), (44, 0, 3)]),
            ("\u{915}\u{93f}", &[(22, 0, 2), (17, 0, 2)]),
            (
                "\u{915}\u{93c}\u{93f}",
                &[(22, 0, 3), (17, 0, 3), (24, 0, 3)],
            ),
            ("\u{915}\u{94d}\u{937}\u{93f}", &[(22, 0, 4), (42, 0, 4)]),
            (
                "\u{930}\u{94d}\u{915}\u{93f}",
                &[(22, 0, 4), (17, 0, 4), (44, 0, 4)],
            ),
            ("\u{915}\u{94d}\u{915}", &[(43, 0, 2), (17, 2, 1)]),
            (
                "\u{915}\u{94d}\u{200d}\u{937}",
                &[(43, 0, 3), (1, 0, 3), (18, 3, 1)],
            ),
            (
                "\u{915}\u{94d}\u{200c}\u{937}",
                &[(17, 0, 2), (23, 0, 2), (1, 2, 1), (18, 3, 1)],
            ),
            ("\u{915}\u{902}", &[(17, 0, 2), (25, 0, 2)]),
            (
                "\u{915}\u{93e}\u{915}\u{93f}",
                &[(17, 0, 2), (21, 0, 2), (22, 2, 2), (17, 2, 2)],
            ),
            ("\u{1780}", &[(26, 0, 1)]),
            ("\u{1780}\u{17d2}\u{179a}", &[(45, 0, 3), (26, 0, 3)]),
            ("\u{17c1}\u{1780}", &[(29, 0, 1), (26, 1, 1)]),
            (
                "\u{1780}\u{17d2}\u{179a}\u{17c1}",
                &[(29, 0, 4), (45, 0, 4), (26, 0, 4)],
            ),
            (
                "\u{1780}\u{17b6}\u{17c6}",
                &[(26, 0, 3), (30, 0, 3), (31, 0, 3)],
            ),
            (
                "\u{1780}\u{17d2}\u{1780}",
                &[(26, 0, 2), (28, 0, 2), (26, 2, 1)],
            ),
            (
                "\u{1004}\u{103a}\u{1039}\u{1000}",
                &[(32, 0, 4), (46, 0, 4)],
            ),
            ("\u{1000}\u{103c}", &[(37, 0, 2), (32, 0, 2)]),
            (
                "\u{1000}\u{103b}\u{103c}\u{102d}\u{1031}",
                &[(37, 0, 5), (32, 0, 5), (36, 0, 5), (38, 0, 5), (39, 0, 5)],
            ),
            ("\u{1031}\u{1000}", &[(39, 0, 1), (32, 1, 1)]),
            ("\u{1000}\u{103a}", &[(32, 0, 2), (34, 0, 2)]),
            (
                "\u{1000}\u{1039}\u{1000}",
                &[(32, 0, 2), (35, 0, 2), (32, 2, 1)],
            ),
        ];
        for (word, expected) in cases {
            let got = gcl(&shaper.shape(word, 18.0, false, &style, 0));
            assert_eq!(&got, expected, "{word:?}");
        }
    }

    /// 長い語を分けても、分け目の前後が短い語と同じ並びになる。同じ音節を 1,100 回並べた語（3,300 字から
    /// 5,500 字）の字形は、音節 1 つの字形（字の位置を音節の長さずつずらしたもの）の繰り返しと同じ。
    /// 分け目が音節の中に入ると（声調記号と SARA AM の並びが入れ替わるなど）、これが崩れる。
    #[test]
    fn a_long_word_of_one_syllable_is_cut_between_syllables() {
        let (mut fs, family) = fonts_with_indic();
        let mut shaper = Shaper::new(&mut fs);
        let style = style(&family);
        let syllables = [
            "\u{e01}\u{e48}\u{e33}",
            "\u{e01}\u{e33}",
            "\u{e81}\u{ec9}\u{eb3}",
            "\u{915}\u{93f}",
            "\u{915}\u{94d}\u{937}\u{93f}",
            "\u{930}\u{94d}\u{915}\u{93f}",
            "\u{915}\u{94d}\u{200d}\u{937}",
            "\u{1780}\u{17d2}\u{179a}\u{17c1}",
            "\u{1004}\u{103a}\u{1039}\u{1000}",
            "\u{1000}\u{103b}\u{103c}\u{102d}\u{1031}",
        ];
        for syllable in syllables {
            let one = gcl(&shaper.shape(syllable, 18.0, false, &style, 0));
            let len = syllable.chars().count() as u32;
            let times = 1_100u32;
            let word = syllable.repeat(times as usize);
            assert!(word.chars().count() > super::MAX_WORD_CHARS);
            let got = gcl(&shaper.shape(&word, 18.0, false, &style, 0));
            let want: Vec<(u16, u32, u16)> = (0..times)
                .flat_map(|k| one.iter().map(move |&(g, o, n)| (g, o + k * len, n)))
                .collect();
            assert_eq!(got.len(), want.len(), "{syllable:?}");
            assert!(got == want, "{syllable:?}: the glyphs change at a cut");
        }
    }

    /// 使い回す入れ物は、短い語のあとは残り、1 度に大きな語（字の数が上限を超える）を渡されたあとは、
    /// 字形が少なくても残さない。長い語は、整形の前に分けるので、`NativeShaper` を通すと残る。
    #[test]
    fn the_buffer_kept_for_the_next_word_is_dropped_after_a_big_run() {
        let (mut fs, ids) = crate::test_faces::font_system("ja");
        let kept = || {
            let buffer = super::BUFFER.with(|b| b.take());
            let kept = buffer.is_some();
            super::BUFFER.with(|b| b.set(buffer));
            kept
        };
        let spec = spec_for("DejaVu Sans");
        let face = fs.face(ids[0], 400).expect("読める");
        super::BUFFER.with(|b| b.set(None));
        let short = "abc";
        super::shape_with_face(&face, short, 0, short.len(), false, &spec);
        assert!(kept(), "a short run keeps the buffer");
        let big = "a".repeat(super::BUFFER_KEEP_GLYPHS + 1);
        super::shape_with_face(&face, &big, 0, big.len(), false, &spec);
        assert!(!kept(), "a big run drops the buffer");
        // 長い語は分けて渡すので、入れ物は大きくならず、残る。
        let mut shaper = super::NativeShaper::new(usize::MAX);
        shaper.shape_line(&mut fs, &big, &spec, &ShapeLevels::Detect);
        assert!(kept(), "the parts of a long word are small");
    }

    /// 長い語は、字の境で、続きの字を持つ部分に分ける: 全部をもれなく重ならずに覆い、どの部分も
    /// `MAX_WORD_FORCED` 字を超えず、最後以外は `MAX_WORD_CHARS` 字以上になる。
    fn assert_split_covers(text: &str) -> Vec<std::ops::Range<usize>> {
        let parts = super::split_long_word(text, 0..text.len());
        assert_eq!(parts.first().map(|p| p.start), Some(0));
        assert_eq!(parts.last().map(|p| p.end), Some(text.len()));
        for pair in parts.windows(2) {
            assert_eq!(pair[0].end, pair[1].start);
        }
        for (i, part) in parts.iter().enumerate() {
            let n = text[part.clone()].chars().count();
            assert!(n <= super::MAX_WORD_FORCED, "{n} chars");
            if i + 1 < parts.len() {
                assert!(n >= super::MAX_WORD_CHARS, "{n} chars");
            }
        }
        parts
    }

    /// 切る位置は、間隔のある結合文字・SARA AM・絵文字の肌色の前でも、ヴィラーマ（結合クラス 9）の後ろでも、
    /// 旗の対の間でもない。1,024 字目（添字 1,024）の位置を、それぞれの字で塞いで確かめる。
    #[test]
    fn a_cut_is_not_made_inside_a_syllable_a_flag_or_an_emoji_sequence() {
        let cut_at = |text: &str| {
            let parts = assert_split_covers(text);
            text[..parts[0].end].chars().count()
        };
        let filler = |n: usize| "a".repeat(n);
        // 添字 1,024 の字が、塞ぐ字なら、1 つ後ろで切る。
        for blocked in ['\u{e33}', '\u{eb3}', '\u{93e}', '\u{1f3fd}', '\u{301}'] {
            let text = format!("{}{blocked}{}", filler(1_024), filler(100));
            assert_eq!(cut_at(&text), 1_025, "{blocked:?}");
        }
        // 添字 1,023 の字がヴィラーマ・ゼロ幅の結合子なら、添字 1,024 の前では切らない。
        for glue in ['\u{94d}', '\u{17d2}', '\u{1039}', '\u{200d}', '\u{200c}'] {
            let text = format!("{}{glue}\u{937}{}", filler(1_023), filler(100));
            assert_eq!(cut_at(&text), 1_025, "{glue:?}");
        }
        // 旗は、先頭から数えて 2 つ 1 組。添字 1,024 が 2 つ目の字なら、その前では切らない。
        let flag = '\u{1f1e6}';
        let text = format!(
            "{}{}{}",
            filler(1_023),
            flag.to_string().repeat(300),
            filler(10)
        );
        assert_eq!(cut_at(&text), 1_025);
        // 旗だけが長く続く語でも、対の境で切れる（切る位置は偶数個の旗のあと）。
        let flags = flag.to_string().repeat(5_000);
        for part in assert_split_covers(&flags) {
            assert_eq!(flags[part.clone()].chars().count() % 2, 0);
        }
        // 結合文字だけが続く語は、結合文字の前を避けつつ、`MAX_WORD_FORCED` 字を超えない。
        let marks = format!("a{}", "\u{93e}".repeat(10_000));
        assert_split_covers(&marks);
    }

    #[test]
    fn a_long_word_is_split_where_no_sequence_is_broken() {
        // ふつうの字だけの語は、目安の字数で切る。
        let plain = "a".repeat(5000);
        let parts = assert_split_covers(&plain);
        assert_eq!(parts.len(), 5);
        assert_eq!(parts[0].len(), super::MAX_WORD_CHARS);
        // 結合文字だけが続く語でも、無限に伸びず、強制の字数で切る。
        let marks = format!("a{}", "\u{301}".repeat(10_000));
        let parts = assert_split_covers(&marks);
        assert!(parts.len() >= 5, "{}", parts.len());
        // 結合文字・異体字セレクタ・ゼロ幅の結合子の前後では切らない（切れる位置が先にあるとき）。
        let mut seq = String::new();
        for _ in 0..700 {
            seq.push_str("\u{1f468}\u{200d}\u{1f469}\u{fe0f}e\u{301}");
        }
        for part in assert_split_covers(&seq) {
            let next = seq[part.end..].chars().next();
            let last = seq[..part.end].chars().last();
            if let Some(c) = next {
                assert!(
                    !super::glues_to_previous(c) && last != Some('\u{200d}'),
                    "cut before {c:?}"
                );
            }
        }
        // 切れる位置が目安の字数のところにあれば、そこで切る。
        let spaced = format!("{} {}", "b".repeat(1500), "c".repeat(1500));
        let parts = assert_split_covers(&spaced);
        assert_eq!(parts[0].end, super::MAX_WORD_CHARS);
        // アラビア文字の長い語は、つながりの外（空白のあと）があればそこで、無ければ文字の間で切る。
        let arabic = format!("{} {}", "\u{628}".repeat(1100), "\u{628}".repeat(1100));
        let parts = assert_split_covers(&arabic);
        assert_eq!(arabic[parts[0].clone()].chars().count(), 1100);
        assert_split_covers(&"\u{628}".repeat(5000));
    }

    /// 長い語（目安の字数を超える）を整形しても、字を落としたり重ねたりせず、位置の順に並ぶ
    /// （右から左の語は、後ろの字から）。目安の字数以下の語は分けないので、結果が変わらない。
    #[test]
    fn a_long_word_keeps_every_character_in_order_across_the_cuts() {
        let (mut fs, _) = crate::test_faces::font_system("ja");
        let spec = spec_for("DejaVu Sans");
        for n in [
            super::MAX_WORD_CHARS - 1,
            super::MAX_WORD_CHARS,
            super::MAX_WORD_CHARS + 1,
            3000,
            5000,
        ] {
            let text = "ab!".repeat(n / 3 + 1)[..n].to_string();
            let mut shaper = super::NativeShaper::new(usize::MAX);
            let glyphs = shaper.shape_line(&mut fs, &text, &spec, &ShapeLevels::Detect);
            let starts: Vec<usize> = glyphs.iter().map(|g| g.start).collect();
            assert_eq!(starts, (0..n).collect::<Vec<_>>(), "{n} chars");
        }
        // 右から左（アラビア文字）。
        for n in [super::MAX_WORD_CHARS + 1, 3000] {
            let text = "\u{627}\u{628}\u{62c}".repeat(n / 3 + 1);
            let text: String = text.chars().take(n).collect();
            let mut shaper = super::NativeShaper::new(usize::MAX);
            let glyphs = shaper.shape_line(&mut fs, &text, &spec, &ShapeLevels::Detect);
            let mut covered: Vec<usize> = glyphs.iter().map(|g| g.start).collect();
            covered.sort_unstable();
            covered.dedup();
            let expected: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
            assert_eq!(covered, expected, "{n} arabic chars");
        }
    }

    /// 字形を増やしすぎる字体の結果を捨てて次の字体で組んだ結果は、その字体が無かったときと同じで、
    /// 同じ字に字形が 2 つ出ることも、順が入れ替わることも、字体に無い字形が残ることもない。
    /// 語が 2 字以上のとき（促音・括弧・読点・欧文・結合文字・右から左）も、字ごとに範囲を分けて返す。
    #[test]
    fn a_word_the_limit_rejects_is_shaped_by_the_next_face_as_if_the_face_were_not_there() {
        let (mut fs, bomb) = fonts_with_bomb();
        // 入っていない家族が、本文の明朝でなく、表で組まれるようにする。
        crate::test_faces::remove_mincho(fs.db_mut());
        let words = [
            "あっ",
            "あっー",
            "「あ」",
            "あ、",
            "abc あ",
            "あabc",
            "e\u{301}あ",
            "\u{5d0}\u{5d1}あ",
            "\u{628}あ\u{628}",
            "\u{200f}\u{64b}あ",
            "ああああああ",
        ];
        for vertical in [false, true] {
            // 字形を増やしすぎる整形を 4 回して、字体が止められたあとの道も通す。
            let mut shaper = Shaper::new(&mut fs);
            for _ in 0..6 {
                shaper.shape("あ", 18.0, vertical, &style(&bomb), 0);
            }
            for round in 0..2 {
                for word in words {
                    let got = shaper.shape(word, 18.0, vertical, &style(&bomb), 0);
                    let expected = shaper.shape(word, 18.0, vertical, &style("NoSuchFamily"), 0);
                    assert_eq!(
                        record(&got),
                        record(&expected),
                        "{word:?} (vertical {vertical}, round {round})"
                    );
                    // 左から右の語（結合文字を含まないもの）は、字の位置が増える順に並び、同じ字が 2 度出ない。
                    if word.chars().all(|c| {
                        !matches!(
                            c,
                            '\u{5d0}'..='\u{5d1}' | '\u{628}' | '\u{200f}' | '\u{301}'
                        )
                    }) {
                        let offsets: Vec<u32> = got.iter().map(|g| g.char_offset).collect();
                        assert!(
                            offsets.windows(2).all(|w| w[0] < w[1]),
                            "{word:?} {offsets:?}"
                        );
                    }
                }
            }
        }
    }

    /// 字形を増やしすぎた回数は、章を組むあいだだけ（`Shaper` ごとに）数え、字体ごとに数える。
    /// 太さの違う面も、同じ字体として数える。別の `Shaper` に持ち越さない。
    #[test]
    fn the_count_of_rejected_words_belongs_to_one_shaper_and_one_font() {
        let (mut fs, bomb) = fonts_with_bomb();
        let fresh_style = style(&bomb);
        let alone = {
            let mut shaper = Shaper::new(&mut fs);
            record(&shaper.shape("あ", 18.0, false, &fresh_style, 0))
        };
        // 同じ `Shaper` では、4 回捨てたあと、字体を使わない（結果は同じだが、整形しない）。
        for weight in [100u16, 400, 700, 900, 400, 400] {
            let mut shaper = Shaper::new(&mut fs);
            let mut weighted = style(&bomb);
            std::sync::Arc::make_mut(&mut weighted.shape).weight = weight;
            shaper.shape("あ", 18.0, false, &weighted, 0);
        }
        // 別の `Shaper` は、前の `Shaper` の数を知らず、同じ結果になる。
        let mut shaper = Shaper::new(&mut fs);
        assert_eq!(
            record(&shaper.shape("あ", 18.0, false, &fresh_style, 0)),
            alone
        );
    }

    fn style(family: &str) -> RunStyle {
        let mut style = RunStyle::from_computed(
            &crate::css::ComputedStyle::default(),
            &crate::LayoutSettings::default(),
            &Default::default(),
        );
        std::sync::Arc::make_mut(&mut style.shape).family = FamilyChoice::Name(family.into());
        style
    }

    const TEXT: &str = "吾輩は猫である😀ABC abc 0123";

    /// fuzz が見つけた字体。GSUB が壊れていて、字形の番号が 65535 を超える。cosmic-text で整形して
    /// いたときは、`expect("failed to cast glyph ID")` で落ちていた。今は、その字を「字形が無い」と
    /// して次の面で組み、落ちない。製品の道（`Shaper::shape`）で確かめる。
    #[test]
    fn a_glyph_number_that_does_not_fit_16_bits_is_a_missing_glyph() {
        let (mut fs, family) = fonts_with_broken_font();
        let mut shaper = Shaper::new(&mut fs);
        let glyphs = shaper.shape(TEXT, 18.0, false, &style(&family), 0);
        assert!(glyphs.len() >= TEXT.chars().count() - 1);
        drop(shaper);
        // 字形の番号が 16 ビットに収まらない字は「無い字形」として次の面に回り、
        // どの字にも番号 0 の字形は残らない。無い字（絵文字）は U+FFFD の字形になる。
        let from_next_face = glyphs
            .iter()
            .filter(|g| {
                fs.db()
                    .face(g.font_id)
                    .is_some_and(|f| f.families.iter().all(|(n, _)| *n != family))
            })
            .count();
        assert!(from_next_face > 0, "no glyph came from the next face");
        for glyph in &glyphs {
            assert!(
                glyph.ch.is_whitespace() || glyph.glyph_id != 0,
                "{:?} has no glyph",
                glyph.ch
            );
        }
        let mut shaper = Shaper::new(&mut fs);
        // 縦組みでも、改行や右から左を混ぜても、落ちない。
        for (text, vertical) in [
            (TEXT, true),
            ("abc\nأ\tب 日本", false),
            ("\u{200f}\u{64b}あ", false),
        ] {
            let glyphs = shaper.shape(text, 18.0, vertical, &style(&family), 0);
            assert!(!glyphs.is_empty(), "{text:?}");
        }
    }

    /// 右から左の語 `U+064B U+00AD U+0301` は、3 つとも同じ cluster にまとまる（HarfBuzz 12.3.2 に
    /// 語だけを渡した結果と同じで、harfrust 0.5.2 は cluster が 0 と 2 に割れていた）。割れていると、
    /// 字体の候補の先頭が `U+00AD U+0301` だけ持つとき、語の中で字体が混ざる。同じ cluster の字形は、
    /// 同じ面から出る。
    #[test]
    fn marks_and_a_soft_hyphen_in_a_right_to_left_word_share_one_cluster() {
        let (mut fs, _) = crate::test_faces::font_system("ja");
        let id = fs
            .db()
            .faces()
            .find(|f| f.families.iter().any(|(n, _)| n == "Noto Sans Arabic"))
            .map(|f| f.id)
            .expect("アラビア文字の面");
        let face = fs.face(id, 400).expect("読める");
        let spec = super::Spec {
            group: None,
            declared_italic: None,
            size: 18.0,
            family: fontdb::Family::Name("Noto Sans Arabic"),
            monospace: false,
            mincho: false,
            weight: fontdb::Weight(400),
            asked: fontdb::Weight(400),
            stretch: fontdb::Stretch::Normal,
            style: fontdb::Style::Normal,
            features: &[],
            extra_forbidden: &[],
            han: crate::font_order::HanForm::DEFAULT,
            han_decided: false,
            stop: None,
            top_to_bottom: false,
        };
        let word = "\u{64b}\u{ad}\u{301}";
        let (glyphs, missing) = super::shape_with_face(&face, word, 0, word.len(), true, &spec);
        let ids: Vec<u16> = glyphs.iter().map(|g| g.glyph.glyph_id).collect();
        // HarfBuzz の並び: 字形 1（U+00AD）、169（U+064B）、0（U+0301。この字体には無い）。
        assert_eq!(ids, vec![1, 169, 0]);
        assert!(glyphs
            .iter()
            .all(|g| g.glyph.start == 0 && g.glyph.end == word.len()));
        assert_eq!(missing, vec![0]);
    }

    /// 面ごとの整形計画の覚えは、同じ条件なら同じ計画を返し、条件がいくら増えても上限を超えない。
    #[test]
    fn the_plans_a_face_remembers_are_shared_and_limited() {
        let (mut fs, _) = crate::test_faces::font_system("ja");
        let id = fs.db().faces().next().expect("面がある").id;
        let face = fs.face(id, 400).expect("読める");
        let dir = harfrust::Direction::LeftToRight;
        let first = face.plan(dir, None, None, &[]);
        assert!(std::sync::Arc::ptr_eq(
            &first,
            &face.plan(dir, None, None, &[])
        ));
        for value in 0..100u32 {
            let features = [harfrust::Feature::new(
                harfrust::Tag::new(b"ss01"),
                value,
                0..usize::MAX,
            )];
            face.plan(dir, None, None, &features);
        }
        assert!(face.plan_count() <= 16, "{}", face.plan_count());
    }

    fn spec_for(family: &str) -> super::Spec<'_> {
        super::Spec {
            group: None,
            declared_italic: None,
            size: 18.0,
            family: fontdb::Family::Name(family),
            monospace: false,
            mincho: false,
            weight: fontdb::Weight(400),
            asked: fontdb::Weight(400),
            stretch: fontdb::Stretch::Normal,
            style: fontdb::Style::Normal,
            features: &[],
            extra_forbidden: &[],
            han: crate::font_order::HanForm::DEFAULT,
            han_decided: false,
            stop: None,
            top_to_bottom: false,
        }
    }

    /// 指定の面がどの字も持たない語は、2 回目から整形を飛ばす。飛ばしても、結果は毎回整形した場合と同じ。
    /// どの面にも無い字の「無い字形」は、飛ばした面の送り幅を持つ。
    #[test]
    fn skipping_a_face_without_the_characters_changes_nothing() {
        let mut db = fontdb::Database::new();
        db.load_font_data(include_bytes!("../../tests/fonts/HayateTestSerif.ttf").to_vec());
        db.set_serif_family("HayateTestSerif");
        db.load_font_data(include_bytes!("../../tests/fonts/rtl/HayateTestArabic.ttf").to_vec());
        let family = db
            .faces()
            .last()
            .map(|face| face.families[0].0.clone())
            .expect("a face");
        let mut fs = crate::fonts::new_font_system("ja".to_string(), db);
        let spec = spec_for(&family);
        let mut warm = super::NativeShaper::new(usize::MAX);
        // 2 つ目は、どの面にも無い漢字。3 つ目は、分解した形の字があるので飛ばさない語。
        for text in ["あいう", "\u{3400}", "か\u{3099}", "あ\u{3400}"] {
            let shape = |shaper: &mut super::NativeShaper, fs: &mut FontSystem| {
                format!(
                    "{:?}",
                    shaper.shape_line(fs, text, &spec, &ShapeLevels::Detect)
                )
            };
            let first = shape(&mut super::NativeShaper::new(usize::MAX), &mut fs);
            shape(&mut warm, &mut fs);
            assert_eq!(shape(&mut warm, &mut fs), first, "{text:?}");
        }
        assert!(!warm.blanks.is_empty());
    }

    /// 字を持たない面に「無い字形」の決まり（合字）があっても、飛ばした結果は毎回整形した結果と同じ。
    /// 整形の文字種が違う語（未割り当ての符号位置と漢字の繰り返し記号など）の覚えを取り違えない。
    #[test]
    fn skipping_a_face_with_rules_for_the_missing_glyph_changes_nothing() {
        let mut db = fontdb::Database::new();
        db.load_font_data(include_bytes!("../../tests/fonts/HayateTestSerif.ttf").to_vec());
        db.set_serif_family("HayateTestSerif");
        db.load_font_data(include_bytes!("../../tests/fonts/HayateTestNotdef.ttf").to_vec());
        let mut fs = crate::fonts::new_font_system("ja".to_string(), db);
        let spec = spec_for("HayateTestNotdef");
        // U+FA6E は未割り当て、U+3400 はどちらの面にも無い漢字。
        let texts = [
            "\u{fa6e}。",
            "\u{fa6e}々",
            "々",
            "。",
            "\u{3400}",
            "\u{3400}。",
            "\u{3400}々",
        ];
        let mut warm = super::NativeShaper::new(usize::MAX);
        for text in texts.iter().chain(&texts) {
            let fresh = super::NativeShaper::new(usize::MAX).shape_line(
                &mut fs,
                text,
                &spec,
                &ShapeLevels::Detect,
            );
            let kept = warm.shape_line(&mut fs, text, &spec, &ShapeLevels::Detect);
            assert_eq!(format!("{kept:?}"), format!("{fresh:?}"), "{text:?}");
        }
        assert!(!warm.blanks.is_empty());
    }

    /// 可変フォントの太さが違う指定を交互に組んでも、覚えた組は太さごとに分かれ、結果は毎回整形した
    /// 場合と同じ。
    #[test]
    fn a_remembered_face_is_kept_apart_by_weight() {
        let mut db = fontdb::Database::new();
        db.load_font_data(include_bytes!("../../tests/fonts/HayateTestSerif.ttf").to_vec());
        db.set_serif_family("HayateTestSerif");
        db.load_font_data(include_bytes!("../../tests/fonts/HayateTestVariable.ttf").to_vec());
        let mut fs = crate::fonts::new_font_system("ja".to_string(), db);
        let mut warm = super::NativeShaper::new(usize::MAX);
        for weight in [400, 900, 400, 900] {
            let spec = super::Spec {
                group: None,
                weight: fontdb::Weight(weight),
                ..spec_for("HayateTestVariable")
            };
            // U+3400 はどちらの面にも無く、「え」は後ろの面にある。
            for text in ["\u{3400}", "え"] {
                let fresh = super::NativeShaper::new(usize::MAX).shape_line(
                    &mut fs,
                    text,
                    &spec,
                    &ShapeLevels::Detect,
                );
                let kept = warm.shape_line(&mut fs, text, &spec, &ShapeLevels::Detect);
                assert_eq!(
                    format!("{kept:?}"),
                    format!("{fresh:?}"),
                    "{weight} {text:?}"
                );
            }
        }
        // 太さ 2 つそれぞれに、U+3400 は 2 面、「え」は前の面の組。
        assert_eq!(warm.blanks.len(), 6);
    }

    /// 欧文の家族が先頭の、和文を組む字体の一覧と、その家族名。
    fn fonts_with_a_face_without_japanese() -> (FontSystem, String) {
        let mut db = fontdb::Database::new();
        db.load_font_data(include_bytes!("../../tests/fonts/HayateTestSerif.ttf").to_vec());
        db.set_serif_family("HayateTestSerif");
        db.load_font_data(include_bytes!("../../tests/fonts/rtl/HayateTestArabic.ttf").to_vec());
        let family = db
            .faces()
            .last()
            .map(|face| face.families[0].0.clone())
            .expect("a face");
        (crate::fonts::new_font_system("ja".to_string(), db), family)
    }

    /// 指定の面に字が無い和文では、覚えた組は 1 つで、cmap を引くのは語ごとに 1 回まで。字のある面の
    /// ために cmap を引くことはない。
    #[test]
    fn a_face_with_the_characters_is_never_checked_against_its_cmap() {
        let (mut fs, family) = fonts_with_a_face_without_japanese();
        let text = "あいうえお".repeat(40);
        let mut shaper = super::NativeShaper::new(usize::MAX);
        shaper.shape_line(
            &mut fs,
            &text,
            &spec_for("HayateTestSerif"),
            &ShapeLevels::Detect,
        );
        assert!(shaper.blanks.is_empty());
        assert_eq!(shaper.work.cmap.get(), 0);
        shaper.shape_line(&mut fs, &text, &spec_for(&family), &ShapeLevels::Detect);
        assert_eq!(shaper.blanks.len(), 1);
        assert_eq!(shaper.work.cmap.get(), text.chars().count());
    }

    /// 無いと答えた後で覚えた組も、次に引くと在ると答える。
    #[test]
    fn a_face_learned_after_a_miss_is_found() {
        let (mut fs, family) = fonts_with_a_face_without_japanese();
        let spec = spec_for(&family);
        let mut shaper = super::NativeShaper::new(usize::MAX);
        // 2 語目は、機能の並びを覚えた後で、文字種の違う組を覚える。
        for (count, text) in [(1, "あ"), (2, "ア")] {
            shaper.shape_line(&mut fs, text, &spec, &ShapeLevels::Detect);
            let learned: Vec<super::Blank> = shaper.blanks.iter().copied().collect();
            assert_eq!(learned.len(), count);
            for key in learned {
                assert!(shaper.known_blank(key.id, (key.script, key.chars), &spec));
            }
        }
    }

    /// 要素ごとに機能の指定が違う本でも、覚える組と機能の並びは上限までで、本の大きさで増えない。
    #[test]
    fn many_different_feature_lists_do_not_make_each_word_slower() {
        let (mut fs, family) = fonts_with_a_face_without_japanese();
        let mut shaper = super::NativeShaper::new(usize::MAX);
        let words = 600;
        for i in 0..words {
            // 4 文字の名前を語ごとに変えた指定。
            let name = [b'z', b'a' + (i % 26) as u8, b'a' + (i / 26) as u8, b'a'];
            let features = [(name, 1)];
            let spec = super::Spec {
                group: None,
                features: &features,
                ..spec_for(&family)
            };
            shaper.shape_line(&mut fs, "あ", &spec, &ShapeLevels::Detect);
        }
        assert_eq!(shaper.blanks.len(), super::BLANK_LIMIT);
        assert!(shaper.feature_lists.len() <= super::BLANK_LIMIT);
        // 1 語で cmap を引く面は 2 つまで。
        assert!(shaper.work.cmap.get() <= words * 2);

        // 指定の数が多い語は、覚えることも比べることもしない。
        let features = [(*b"zzzz", 1); super::BLANK_MAX_FEATURES + 1];
        let spec = super::Spec {
            group: None,
            features: &features,
            ..spec_for(&family)
        };
        let mut shaper = super::NativeShaper::new(usize::MAX);
        shaper.shape_line(&mut fs, "ああああ", &spec, &ShapeLevels::Detect);
        assert!(shaper.blanks.is_empty());
        assert_eq!(shaper.work.cmap.get(), 0);
    }

    /// 欧文と共用の約物だけの語（`…`）を引く表は、`han_decided` で変わる。同じ字体の一覧・同じ整形の状態で、
    /// 旗の立つ区間と立たない区間を続けて整形しても、それぞれの結果は、新しい状態で整形したものと同じ
    /// （並びの覚えの鍵は文字種の並びで、旗ごとに別の並びになる）。どちらの順でも確かめる。
    #[test]
    fn the_decided_flag_gives_the_same_result_in_either_order() {
        use crate::font_order::{HanForm, Os};
        let shape = |fs: &mut FontSystem, shaper: &mut super::NativeShaper, decided: bool| {
            let spec = super::Spec {
                group: None,
                han: HanForm::Ko,
                han_decided: decided,
                stop: None,
                ..spec_for("Noto Sans Arabic")
            };
            let ids: Vec<fontdb::ID> = shaper
                .shape_line(fs, "…", &spec, &ShapeLevels::Detect)
                .iter()
                .map(|g| g.font_id)
                .collect();
            ids.iter()
                .map(|id| fs.db().face(*id).expect("面がある").families[0].0.clone())
                .collect::<Vec<String>>()
        };
        let fresh = |decided: bool| {
            let mut fs = crate::layout::book_language_tests::font_system(Os::Unix, "en-US");
            shape(&mut fs, &mut super::NativeShaper::new(usize::MAX), decided)
        };
        let (want_decided, want_undecided) = (fresh(true), fresh(false));
        assert_eq!(want_decided, vec!["Noto Sans CJK KR".to_string()]);
        assert_ne!(want_decided, want_undecided);
        for order in [[true, false, true, false], [false, true, false, true]] {
            let mut fs = crate::layout::book_language_tests::font_system(Os::Unix, "en-US");
            let mut shaper = super::NativeShaper::new(usize::MAX);
            for decided in order {
                let got = shape(&mut fs, &mut shaper, decided);
                let want = if decided {
                    &want_decided
                } else {
                    &want_undecided
                };
                assert_eq!(&got, want, "{order:?} {decided}");
            }
        }
    }

    /// 空白の無い長い語の字が、指定の面に無くて次の面で組まれるときも、手数は長さに比例する。
    /// 字ごとに「無い字形」の一覧と字形の列を探し直す作りでは、4 万字で何十秒もかかる。
    #[test]
    fn a_long_word_that_falls_to_the_next_face_is_shaped_in_time_for_its_length() {
        let (mut fs, _) = crate::test_faces::font_system("ja");
        crate::test_scaling::assert_not_quadratic("次の面で組む長い語", 5_000, |n| {
            let text = "\u{628}".repeat(n);
            let started = crate::test_scaling::Stopwatch::start();
            let glyphs = super::NativeShaper::new(usize::MAX).shape_line(
                &mut fs,
                &text,
                &spec_for("DejaVu Sans"),
                &ShapeLevels::Detect,
            );
            let took = started.elapsed();
            assert!(glyphs.len() >= n, "{}", glyphs.len());
            // 字形はアラビア文字の面から出る（指定の面には無い）。
            assert!(glyphs.iter().all(|g| g.glyph_id != 0));
            took
        });
    }

    /// 並びの面のうち、合字を調べる面は、字を受け持ち字体に字がある面。並びに無い 2 字は、並びの面の
    /// 字体で調べない。
    #[test]
    fn the_pair_probe_asks_the_face_that_draws_the_characters() {
        use super::{Cover, GroupFaces, Member};
        use crate::chapter_fonts::{FaceGroup, GroupFace};
        let mut db = fontdb::Database::new();
        db.load_font_data(include_bytes!("../../tests/fonts/HayateTestLigatures.ttf").to_vec());
        db.load_font_data(include_bytes!("../../tests/fonts/HayateTestBang.ttf").to_vec());
        let faces: Vec<_> = db
            .faces()
            .map(|face| (face.id, face.families[0].0.clone()))
            .collect();
        let [(without, _), (bang, family)] = &faces[..] else {
            panic!("two faces");
        };
        let elsewhere = std::sync::Arc::new(FaceGroup {
            faces: vec![GroupFace {
                actual: String::new(),
                ranges: Box::new([(0x3042, 0x3042)]),
            }],
        });
        let mut fs = crate::fonts::new_font_system("ja".to_string(), db);
        let mut probe = |covers: Vec<(fontdb::ID, Cover)>| {
            let members: Box<[Member]> = covers
                .into_iter()
                .map(|(id, cover)| Member {
                    id,
                    cover,
                    italic: None,
                })
                .collect();
            let (by_id, owners) = GroupFaces::index(&members);
            let group = std::sync::Arc::new(GroupFaces {
                list: std::sync::Arc::from([]),
                weight: 400,
                italic: false,
                cjk: false,
                members,
                tail: crate::layout::FamilyChoice::Body,
                deferred: None,
                by_id,
                owners,
            });
            let spec = super::Spec {
                group: Some(&group),
                ..spec_for(family)
            };
            let mut shaper = super::NativeShaper::new(usize::MAX);
            assert!(!shaper.probe_keeps_together(&mut fs, "!!", 1, &spec));
            shaper.blowups.get(bang).copied()
        };
        // 範囲には入るが字体に字の無い面が先にあれば、字のある次の面で調べる。
        assert_eq!(
            probe(vec![(*without, Cover::All), (*bang, Cover::All)]),
            Some(1)
        );
        // 2 字とも並びに無ければ、並びの面の字体で調べない。
        assert_eq!(probe(vec![(*bang, Cover::Range(elsewhere, 0))]), None);
    }

    /// 約物 2 つの間の切れ目を調べる整形も、字形が多すぎる面は「合字にならない」ものとして切り、章の
    /// 中で使わなくなった面（4 回で止まる）では、もう整形しない。
    #[test]
    fn the_probe_between_two_punctuation_marks_follows_the_limits_of_a_chapter() {
        let mut db = fontdb::Database::new();
        db.load_font_data(include_bytes!("../../tests/fonts/HayateTestSerif.ttf").to_vec());
        db.load_font_data(include_bytes!("../../tests/fonts/HayateTestBang.ttf").to_vec());
        let (id, family) = db
            .faces()
            .last()
            .map(|face| (face.id, face.families[0].0.clone()))
            .expect("a face");
        let mut fs = crate::fonts::new_font_system("ja".to_string(), db);
        let spec = spec_for(&family);
        let mut shaper = super::NativeShaper::new(usize::MAX);
        // `!` は 256 字形になるので、2 字の約物の整形は語ごとの上限（48）を超える。切る側に倒れる。
        for _ in 0..10 {
            assert!(!shaper.probe_keeps_together(&mut fs, "!!", 1, &spec));
        }
        assert_eq!(shaper.blowups.get(&id), Some(&super::BLOWUP_LIMIT));
        assert!(
            !shaper.take_limit_hit(),
            "語ごとの上限では、章の知らせは立たない"
        );
        // 章の残りが足りないときは、章が上限に当たったと知らせる。
        let mut shaper = super::NativeShaper::new(0);
        assert!(!shaper.probe_keeps_together(&mut fs, "!!", 1, &spec));
        assert!(shaper.take_limit_hit());
    }

    /// 字形を増やす余地は、章の字数に比例し、下限と、広げる側の上限の内に収まる。
    #[test]
    fn the_allowance_of_a_chapter_follows_its_size() {
        let mut shaper = super::NativeShaper::new(2_000_000);
        shaper.limit_to_chapter(0);
        assert_eq!(shaper.remaining, super::CHAPTER_ALLOWANCE_FLOOR);
        let mut shaper = super::NativeShaper::new(2_000_000);
        shaper.limit_to_chapter(100_000);
        assert_eq!(
            shaper.remaining,
            super::CHAPTER_ALLOWANCE_FLOOR + 3 * 100_000
        );
        let mut shaper = super::NativeShaper::new(2_000_000);
        shaper.limit_to_chapter(usize::MAX);
        assert_eq!(shaper.remaining, 2_000_000);
        // 上限が章の余地より小さいときは、上限を広げない。
        let mut shaper = super::NativeShaper::new(500);
        shaper.limit_to_chapter(100_000);
        assert_eq!(shaper.remaining, 500);
    }

    /// 章の中で字数より増やしてよい字形の数（章の予算）に当たると、その字体の結果を捨て、当たったことを
    /// 知らせる。字形を増やさない語は、予算が 0 でも組める。
    #[test]
    fn the_glyph_budget_of_a_chapter_is_spent_by_the_glyphs_beyond_the_characters() {
        let (mut fs, _) = crate::test_faces::font_system("ja");
        // アラビア文字の面は 1 字に 2 字形を作る（字数より増える）。
        let arabic = "\u{628}".repeat(10);
        let mut shaper = super::NativeShaper::new(0);
        let glyphs = shaper.shape_line(
            &mut fs,
            "ab cd ef",
            &spec_for("DejaVu Sans"),
            &ShapeLevels::Detect,
        );
        assert_eq!(glyphs.len(), 8);
        assert!(!shaper.take_limit_hit());
        let glyphs = shaper.shape_line(
            &mut fs,
            &arabic,
            &spec_for("DejaVu Sans"),
            &ShapeLevels::Detect,
        );
        assert!(glyphs.iter().all(|g| g.glyph_id == 0), "字形は増やせない");
        assert!(shaper.take_limit_hit());
        assert!(!shaper.take_limit_hit());
        // 予算が足りれば、そのまま組み、予算を使った分だけ減る。
        let mut shaper = super::NativeShaper::new(1000);
        let glyphs = shaper.shape_line(
            &mut fs,
            &arabic,
            &spec_for("DejaVu Sans"),
            &ShapeLevels::Detect,
        );
        assert!(glyphs.len() > arabic.chars().count());
        assert!(glyphs.iter().all(|g| g.glyph_id != 0));
        assert!(!shaper.take_limit_hit());
        assert_eq!(shaper.remaining, 1000 - (glyphs.len() - 10));
    }

    /// 太さの軸の無い面は、太さを変えても同じ面を返す。軸のある面は、軸の範囲に収めた太さごとに 1 つ。
    /// どちらも、覚える面の数に上限がある。
    #[test]
    fn the_faces_a_font_system_remembers_do_not_grow_with_the_weights() {
        let (mut fs, ids) = crate::test_faces::font_system("ja");
        let id = ids[0];
        let first = fs.face(id, 400).expect("読める");
        for weight in 1..=1000u16 {
            let face = fs.face(id, weight).expect("読める");
            assert!(std::sync::Arc::ptr_eq(&first, &face), "{weight}");
        }
        assert_eq!(fs.face_count(), 1);
        // 軸のある面（100〜900）を 1 つずつの太さで頼むと、覚える数が上限（512）を超えない。
        let mut db = fontdb::Database::new();
        db.load_font_data(include_bytes!("../../tests/fonts/HayateTestVariable.ttf").to_vec());
        let id = db.faces().next().expect("面がある").id;
        let mut fs = crate::fonts::new_font_system("ja".to_string(), db);
        for weight in 100..=900u16 {
            fs.face(id, weight).expect("読める");
        }
        assert!(fs.face_count() > 1, "{}", fs.face_count());
        assert!(fs.face_count() <= 512, "{}", fs.face_count());
    }

    /// 異体字セレクタ（`cmap` の形式 14）の組は、基底の字の字形でなく、組の字形になる。
    /// `HayateTestIvs.ttf` は U+543E と U+E0100 に、U+8F29 の字形を与える。
    #[test]
    fn an_ideographic_variation_sequence_takes_the_glyph_of_its_pair() {
        let mut db = fontdb::Database::new();
        db.load_font_data(include_bytes!("../../tests/fonts/HayateTestIvs.ttf").to_vec());
        let id = db.faces().next().expect("面がある").id;
        let mut fs = crate::fonts::new_font_system("ja".to_string(), db);
        let base = crate::fonts::cmap_glyph_of(&mut fs, id, '\u{543e}').expect("読める");
        let pair = crate::fonts::cmap_glyph_of(&mut fs, id, '\u{8f29}').expect("読める");
        assert_ne!(base, pair);
        assert!(base != 0 && pair != 0);
        let spec = spec_for("HayateTestIvs");
        let mut shaper = super::NativeShaper::new(usize::MAX);
        let plain = shaper.shape_line(&mut fs, "\u{543e}", &spec, &ShapeLevels::Detect);
        assert_eq!(
            plain.iter().map(|g| g.glyph_id).collect::<Vec<_>>(),
            vec![base]
        );
        let varied = shaper.shape_line(&mut fs, "\u{543e}\u{e0100}", &spec, &ShapeLevels::Detect);
        let ids: Vec<u16> = varied.iter().map(|g| g.glyph_id).collect();
        assert_eq!(ids, vec![pair], "{ids:?}");
        // 異体字セレクタは、基底の字と同じ cluster にまとまり、字形の位置は 2 文字分を覆う。
        assert_eq!(varied[0].start, 0);
        assert_eq!(varied[0].end, "\u{543e}\u{e0100}".len());
    }

    /// 右から左の語の、今の正しい値（HarfBuzz 12.3.2 に同じ字体・同じ語・同じ向きを渡した結果）。
    /// 並びは HarfBuzz の出力のまま（字形番号、cluster、前進幅（字体の単位））。harfrust 0.5.2 は、
    /// 同じ cluster の字形の順と、対の字間調整が付く字形が、ここと違っていた。
    #[test]
    fn right_to_left_words_shape_as_harfbuzz_shapes_them() {
        // (字体の家族, 語, 字形の並び: (字形番号, cluster, 前進幅))
        type Case = (&'static str, &'static str, &'static [(u16, usize, i32)]);
        let cases: &[Case] = &[
            (
                "Noto Sans Arabic",
                "\u{200f}\u{64b}",
                &[(1, 0, 0), (169, 0, 0)],
            ),
            (
                "Noto Sans Arabic",
                "\u{64b}\u{200f}",
                &[(1, 2, 0), (169, 0, 0)],
            ),
            (
                "Noto Sans Arabic",
                "\u{628}\u{64b}",
                &[(169, 0, 0), (157, 0, 0), (9, 0, 993)],
            ),
            (
                "Noto Sans Arabic",
                "\u{628}\u{64b}\u{64b}",
                &[(169, 0, 0), (169, 0, 0), (157, 0, 0), (9, 0, 993)],
            ),
            (
                "Noto Sans Arabic",
                "\u{628}\u{639}\u{200f}",
                &[(1, 4, 0), (38, 2, 531), (157, 0, 0), (13, 0, 269)],
            ),
            (
                "Noto Sans Arabic",
                "\u{64b}\u{ad}",
                &[(1, 2, 0), (169, 0, 0)],
            ),
            (
                "Noto Sans Hebrew",
                "\u{5d0}\u{5d1}",
                &[(4, 2, 572), (1, 0, 632)],
            ),
            (
                "Noto Sans Hebrew",
                "\u{5d0}\u{5d1}\u{200f}",
                &[(43, 4, 0), (4, 2, 572), (1, 0, 632)],
            ),
            (
                "Noto Sans Hebrew",
                "\u{200f}\u{5d0}",
                &[(1, 3, 632), (43, 0, 0)],
            ),
        ];
        let (mut fs, _) = crate::test_faces::font_system("ja");
        for &(family, text, expected) in cases {
            let id = fs
                .db()
                .faces()
                .find(|f| f.families.iter().any(|(n, _)| n == family))
                .map(|f| f.id)
                .expect("面がある");
            let face = fs.face(id, 400).expect("読める");
            let spec = spec_for(family);
            let (glyphs, _) = super::shape_with_face(&face, text, 0, text.len(), true, &spec);
            let got: Vec<(u16, usize, i32)> = glyphs
                .iter()
                .map(|g| {
                    (
                        g.glyph.glyph_id,
                        g.glyph.start,
                        (g.x_advance * face.units_per_em).round() as i32,
                    )
                })
                .collect();
            assert_eq!(got, expected, "{family} {text:?}");
        }
    }

    /// 記号を親の字の後ろへ移しても、どの字形を描く位置も整形の出力と同じになる。整形の出力の位置は
    /// 「それより前の字形の前進幅の和にずれを足したもの」。
    #[test]
    fn moving_marks_after_their_bases_keeps_every_glyph_where_harfbuzz_put_it() {
        let (mut fs, _) = crate::test_faces::font_system("ja");
        for (family, text) in [
            (
                "Noto Sans Hebrew",
                "\u{5e9}\u{5c1}\u{5b8}\u{5dc}\u{5b4}\u{5de}\u{5b7}",
            ),
            ("Noto Sans Arabic", "\u{645}\u{64e}\u{62f}\u{651}\u{64e}"),
        ] {
            let id = fs
                .db()
                .faces()
                .find(|f| f.families.iter().any(|(n, _)| n == family))
                .map(|f| f.id)
                .expect("面がある");
            let face = fs.face(id, 400).expect("読める");
            let spec = spec_for(family);
            let (mut glyphs, _) = super::shape_with_face(&face, text, 0, text.len(), true, &spec);
            let positions = |glyphs: &[super::Sg]| {
                let mut pen = 0.0;
                let mut at: Vec<(u16, i32)> = glyphs
                    .iter()
                    .map(|sg| {
                        let x = pen + sg.glyph.x_offset;
                        pen += spec.size * sg.x_advance;
                        (sg.glyph.glyph_id, (x * 64.0).round() as i32)
                    })
                    .collect();
                at.sort_unstable();
                at
            };
            let shaped = positions(&glyphs);
            let order: Vec<u16> = glyphs.iter().map(|sg| sg.glyph.glyph_id).collect();
            super::marks_after_base(&mut glyphs, spec.size);
            assert_ne!(
                glyphs
                    .iter()
                    .map(|sg| sg.glyph.glyph_id)
                    .collect::<Vec<_>>(),
                order,
                "{text:?}: 記号が親の字より前に返っていない"
            );
            assert_eq!(positions(&glyphs), shaped, "{text:?}");
        }
    }

    /// アラビア文字の長い語を分けても、つながりの形（語頭・語中・語末）は、分けずに整形したときと同じ
    /// 字形番号になる（切れ目の前後 5 字を文脈として渡す）。切れ目をまたぐ合字ができない並びで確かめる。
    #[test]
    fn the_joining_forms_of_a_long_arabic_word_do_not_change_at_the_cuts() {
        let (mut fs, _) = crate::test_faces::font_system("ja");
        let family = "Noto Sans Arabic";
        let id = fs
            .db()
            .faces()
            .find(|f| f.families.iter().any(|(n, _)| n == family))
            .map(|f| f.id)
            .expect("面がある");
        let face = fs.face(id, 400).expect("読める");
        let spec = spec_for(family);
        // 前と後ろでつながる字（ب）と、後ろにつながらない字（ا）をまぜて、切れ目が語の中ほどに来るようにする。
        let text: String = "\u{628}\u{628}\u{62c}\u{627}".repeat(900);
        assert!(text.chars().count() > super::MAX_WORD_CHARS);
        let (whole, _) = super::shape_with_face(&face, &text, 0, text.len(), true, &spec);
        let whole: Vec<(u16, usize)> = whole
            .iter()
            .map(|g| (g.glyph.glyph_id, g.glyph.start))
            .collect();
        let mut shaper = super::NativeShaper::new(usize::MAX);
        let parts = shaper.shape_line(&mut fs, &text, &spec, &ShapeLevels::Detect);
        let mut split: Vec<(u16, usize)> = parts.iter().map(|g| (g.glyph_id, g.start)).collect();
        // 分けた結果は、行の並び（左から右）で返るので、整形の並び（右から左）に直す。
        split.reverse();
        assert_eq!(split, whole);
    }

    /// 覚えを使う整形と使わない整形を並べて、語の列を整形し、結果・余地・上限の知らせが毎回同じことを
    /// 確かめる。覚えから答えた回数を返す。
    fn assert_cache_changes_nothing(
        fs: &mut FontSystem,
        specs: &[super::Spec<'_>],
        texts: &[&str],
        limit: usize,
    ) -> usize {
        let mut kept = super::NativeShaper::new(limit);
        let mut plain = super::NativeShaper::new(limit);
        plain.cache.off = true;
        for round in 0..3 {
            for (i, spec) in specs.iter().enumerate() {
                for text in texts {
                    let a = kept.shape_line(fs, text, spec, &ShapeLevels::Detect);
                    let b = plain.shape_line(fs, text, spec, &ShapeLevels::Detect);
                    let at = format!("{text:?} spec {i} round {round}");
                    assert_eq!(format!("{a:?}"), format!("{b:?}"), "{at}");
                    assert_eq!(kept.remaining(), plain.remaining(), "{at}");
                    assert_eq!(kept.take_limit_hit(), plain.take_limit_hit(), "{at}");
                }
            }
        }
        assert_eq!(plain.cache.hits, 0);
        kept.cache.hits
    }

    /// 同じ語を覚えから答えても、整形し直したときと結果が同じ。字の大きさ・斜体・縦組み・機能の指定が
    /// 違う指定を混ぜ、右から左の語と、どの面にも無い字も通す。
    #[test]
    fn a_word_answered_from_the_cache_shapes_as_it_did() {
        let mut db = fontdb::Database::new();
        db.load_font_data(include_bytes!("../../tests/fonts/HayateTestSerif.ttf").to_vec());
        db.set_serif_family("HayateTestSerif");
        db.load_font_data(include_bytes!("../../tests/fonts/rtl/HayateTestArabic.ttf").to_vec());
        db.load_font_data(include_bytes!("../../tests/fonts/HayateTestLigatures.ttf").to_vec());
        let mut fs = crate::fonts::new_font_system("ja".to_string(), db);
        let off: &[([u8; 4], u32)] = &[(*b"liga", 0)];
        let mut specs = Vec::new();
        for family in ["HayateTestSerif", "HayateTestLigatures"] {
            let base = spec_for(family);
            specs.push(base);
            let mut s = spec_for(family);
            s.size = 31.0;
            specs.push(s);
            let mut s = spec_for(family);
            s.style = fontdb::Style::Italic;
            specs.push(s);
            let mut s = spec_for(family);
            s.top_to_bottom = true;
            specs.push(s);
            let mut s = spec_for(family);
            s.features = off;
            specs.push(s);
            let mut s = spec_for(family);
            s.weight = fontdb::Weight(700);
            specs.push(s);
        }
        let texts = [
            "あ",
            "。",
            "「",
            "fi ffi fi ",
            "abc abc abc",
            "\u{627}\u{644}\u{644}\u{647} \u{627}\u{644}\u{644}\u{647}",
            "か\u{3099}",
            "\u{3400}",
        ];
        assert!(assert_cache_changes_nothing(&mut fs, &specs, &texts, usize::MAX) > 0);
    }

    /// 章の余地が尽きかけているときも、覚えの有無で結果が変わらない。1 字を多くの字形にする字体を使い、
    /// 覚えた字形より余地が小さくなるところを通す。
    #[test]
    fn the_cache_does_not_get_past_the_glyph_allowance() {
        let (mut fs, family) = fonts_with_bomb();
        let specs = [spec_for(&family)];
        let texts = ["あ", "い", "ああ", "あ", "abc"];
        for limit in [0, 1, 2, 5, 40, 70_000, 200_000] {
            assert_cache_changes_nothing(&mut fs, &specs, &texts, limit);
        }
        let (mut fs, family) = fonts_with_indic();
        let specs = [spec_for(&family)];
        let texts = ["\u{915}\u{93f}", "\u{915}\u{94d}\u{937}", "\u{e01}\u{e33}"];
        for limit in [0, 1, 2, 3, 5, 100] {
            assert_cache_changes_nothing(&mut fs, &specs, &texts, limit);
        }
    }

    /// 1 字の語の表を使っても使わなくても、結果が同じ。仮名・漢字・約物・欧文・右から左の字に、異体字の
    /// 選択子・結合文字・タブ・どの面にも無い字を混ぜた行を、くじで作る。枠の数より多い書式を行き来する。
    #[test]
    fn lines_drawn_by_lot_shape_the_same_with_the_table_of_single_characters() {
        let mut db = fontdb::Database::new();
        db.load_font_data(include_bytes!("../../tests/fonts/HayateTestSerif.ttf").to_vec());
        db.set_serif_family("HayateTestSerif");
        db.load_font_data(include_bytes!("../../tests/fonts/rtl/HayateTestArabic.ttf").to_vec());
        db.load_font_data(include_bytes!("../../tests/fonts/HayateTestLigatures.ttf").to_vec());
        let mut fs = crate::fonts::new_font_system("ja".to_string(), db);
        let upright: &[([u8; 4], u32)] = &[(*b"vert", 1), (*b"vrt2", 1)];
        let mut specs = Vec::new();
        for family in ["HayateTestSerif", "HayateTestLigatures"] {
            specs.push(spec_for(family));
            let mut s = spec_for(family);
            s.size = 9.0;
            s.style = fontdb::Style::Italic;
            specs.push(s);
            let mut s = spec_for(family);
            s.top_to_bottom = true;
            s.features = upright;
            specs.push(s);
            let mut s = spec_for(family);
            s.weight = fontdb::Weight(700);
            s.mincho = true;
            specs.push(s);
        }
        let pool: Vec<&str> = [
            "あ",
            "い",
            "う",
            "漢",
            "字",
            "。",
            "、",
            "「",
            "」",
            "（",
            "a",
            "f",
            "i",
            " ",
            "1",
            "12",
            "\t",
            "\u{FE00}",
            "\u{E0100}",
            "\u{3099}",
            "\u{301}",
            "\u{E000}",
            "\u{10FFFD}",
            "\u{627}",
            "\u{644}",
            "\u{3400}",
            "―",
            "…",
            "！？",
        ]
        .into();
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut lot = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        let lines: Vec<String> = (0..60)
            .map(|_| (0..1 + lot(30)).map(|_| pool[lot(pool.len())]).collect())
            .collect();
        let texts: Vec<&str> = lines.iter().map(String::as_str).collect();
        for limit in [usize::MAX, 0] {
            assert!(assert_cache_changes_nothing(&mut fs, &specs, &texts, limit) > 0);
        }
    }

    /// 表の字の数は、捨てた枠の分を引いて数え、枠の数は上限を超えない。
    #[test]
    fn the_table_of_single_characters_counts_what_it_holds() {
        let (mut fs, ids) = crate::test_faces::font_system("ja");
        assert!(fs.face(ids[0], 400).is_some());
        let mut shaper = super::NativeShaper::new(usize::MAX);
        let held = |shaper: &super::NativeShaper| {
            let chars: usize = shaper.singles.slots.iter().map(|s| s.chars.len()).sum();
            assert_eq!(shaper.singles.total, chars);
            assert!(shaper.singles.slots.len() <= super::SINGLE_SLOTS);
            chars
        };
        for weight in [100, 200, 300, 400, 500, 600] {
            let mut spec = spec_for("DejaVu Sans");
            spec.weight = fontdb::Weight(weight);
            shaper.shape_line(&mut fs, "a b c", &spec, &ShapeLevels::Detect);
            assert!(held(&shaper) > 0);
        }
        assert_eq!(shaper.singles.slots.len(), super::SINGLE_SLOTS);

        let face = fs.face(ids[0], 400).expect("a face");
        let unit = super::Unit {
            cluster: 0,
            glyph: 1,
            advance: 1,
            x_offset: 0,
            y_offset: 0,
        };
        let spec = spec_for("DejaVu Sans");
        shaper.singles.new_section();
        for c in (0x4E00..)
            .filter_map(char::from_u32)
            .take(2 * super::SINGLE_ENTRIES)
        {
            if let Some(at) = shaper.singles.slot_for(&spec, false) {
                let kept = super::KeptFace {
                    face: face.clone(),
                    weight: spec.weight,
                    italic: None,
                };
                shaper.singles.store(at, c, kept, unit);
            }
        }
        assert_eq!(held(&shaper), super::SINGLE_ENTRIES);
    }

    /// 枠が足りないときは、いちばん長く使っていない枠を捨て、捨てる回数は上限で止まる。
    #[test]
    fn the_table_of_single_characters_evicts_the_slot_unused_the_longest() {
        let (mut fs, _) = crate::test_faces::font_system("ja");
        let mut shaper = super::NativeShaper::new(usize::MAX);
        let shape = |shaper: &mut super::NativeShaper, fs: &mut _, weight| {
            let mut spec = spec_for("DejaVu Sans");
            spec.weight = fontdb::Weight(weight);
            shaper.shape_line(fs, "a", &spec, &ShapeLevels::Detect);
        };
        let weights = |shaper: &super::NativeShaper| {
            let mut weights: Vec<u16> = shaper
                .singles
                .slots
                .iter()
                .map(|slot| slot.format.weight.0)
                .collect();
            weights.sort_unstable();
            weights
        };
        // 400 は間で使い続けるので、後から出た書式に押し出されない。
        for weight in [400, 100, 200, 300, 400, 500, 400, 600] {
            shape(&mut shaper, &mut fs, weight);
        }
        assert_eq!(weights(&shaper), [300, 400, 500, 600]);
        assert_eq!(shaper.singles.evictions, 2);

        for turn in 0..10 {
            for weight in [100, 200, 300, 500, 600, 700, 800] {
                shape(&mut shaper, &mut fs, weight + turn);
            }
        }
        assert_eq!(shaper.singles.evictions, super::SINGLE_EVICTIONS);
        assert_eq!(shaper.singles.slots.len(), super::SINGLE_SLOTS);
        let chars: usize = shaper.singles.slots.iter().map(|s| s.chars.len()).sum();
        assert_eq!(shaper.singles.total, chars);

        // 上限に達した章の後でも、次の章では新しい書式の枠を作れる。覚えた字は残る。
        shape(&mut shaper, &mut fs, 900);
        assert!(!weights(&shaper).contains(&900));
        shaper.start_chapter();
        assert_eq!(shaper.singles.total, chars);
        shape(&mut shaper, &mut fs, 900);
        assert!(weights(&shaper).contains(&900));
        assert_eq!(shaper.singles.evictions, 1);
    }

    /// 短い章では表を持たない。
    #[test]
    fn a_short_chapter_keeps_no_table_of_single_characters() {
        let (mut fs, _) = crate::test_faces::font_system("ja");
        for (chars, held) in [
            (super::SINGLE_MIN_CHARS - 1, 0),
            (super::SINGLE_MIN_CHARS, 1),
        ] {
            let mut shaper = super::NativeShaper::new(usize::MAX);
            shaper.limit_to_chapter(chars);
            shaper.shape_line(&mut fs, "a", &spec_for("DejaVu Sans"), &ShapeLevels::Detect);
            assert_eq!(shaper.singles.total, held, "{chars}");
        }
    }

    /// 面を使わなくなったときは、表を捨てる。
    #[test]
    fn the_table_of_single_characters_is_dropped_when_a_face_is_stopped() {
        let (mut fs, bomb) = fonts_with_bomb();
        let good = spec_for("HayateTestSerif");
        let bad = spec_for(&bomb);
        let mut shaper = super::NativeShaper::new(usize::MAX);
        shaper.shape_line(&mut fs, "あ", &good, &ShapeLevels::Detect);
        assert_eq!(shaper.singles.total, 1);
        // 結果を捨てた語は表に入らないので、同じ字を組むたびに数える。
        for _ in 0..super::BLOWUP_LIMIT {
            shaper.shape_line(&mut fs, "あ", &bad, &ShapeLevels::Detect);
        }
        assert!(shaper.blowups.values().any(|&n| n >= super::BLOWUP_LIMIT));
        assert_eq!(shaper.singles.total, 0);
    }

    /// 覚える量は章ごとの上限で止まり、超えた語は毎回整形する。
    #[test]
    fn the_cache_stops_growing_at_its_limits() {
        let (mut fs, ids) = crate::test_faces::font_system("ja");
        let spec = spec_for("DejaVu Sans");
        assert!(fs.face(ids[0], 400).is_some());
        let mut shaper = super::NativeShaper::new(usize::MAX);
        for i in 0..super::CACHE_MAX_ENTRIES + 500 {
            shaper.shape_line(&mut fs, &format!("w{i:05}"), &spec, &ShapeLevels::Detect);
        }
        let cache = &shaper.cache;
        assert!(cache.entries.len() <= super::CACHE_MAX_ENTRIES);
        assert!(cache.text.len() <= super::CACHE_MAX_TEXT);
        assert!(cache.units.len() <= super::CACHE_MAX_GLYPHS);
        assert!(cache.entries.len() > 1_000, "{}", cache.entries.len());
    }
}

#[cfg(test)]
mod owners_tests {
    use super::Owners;

    #[test]
    fn the_table_finds_the_same_faces_as_a_scan() {
        let mut seed = 0x2545_f491u32;
        let mut next = |limit: u32| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed % limit
        };
        for round in 0..200 {
            let faces = 1 + next(40);
            let ranges: Vec<(u32, u32, u32)> = (0..next(120))
                .map(|_| {
                    let lo = 0x41 + next(64);
                    (lo, lo + next(8), next(faces))
                })
                .collect();
            let others: Vec<u32> = (0..faces).filter(|at| at % 11 == round % 11).collect();
            let table = Owners::from_ranges(ranges.clone(), others.clone());
            let run: String = (0..next(4) + 1)
                .filter_map(|_| char::from_u32(0x41 + next(80)))
                .collect();
            let mut want = others;
            for c in run.chars().map(u32::from) {
                let held = ranges.iter().filter(|(lo, hi, _)| (*lo..=*hi).contains(&c));
                want.extend(held.map(|&(.., at)| at));
            }
            want.sort_unstable();
            want.dedup();
            let mut found = Vec::new();
            table.find(&run, &mut found);
            assert_eq!(found, want, "{run:?} {ranges:?}");
        }
    }
}
