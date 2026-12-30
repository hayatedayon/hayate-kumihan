//! CSS support for EPUB body text: a small cascade engine.
//!
//! Selectors: `tag`, `.class`, `#id`, `tag.class`, `*`, descendant and
//! child (`>`) combinators, comma lists. Cascade order follows CSS:
//! UA defaults < author normal < inline `style` normal < author
//! `!important` < inline `!important`, with specificity
//! (ids, classes, tags) and source order inside each tier.
//! Inherited properties: `font-size`, `font-family`, `font-weight`,
//! `font-style`, `color`, `line-height`, `text-align`, `text-indent`,
//! `text-emphasis`. `@media` / `@supports` conditions are evaluated
//! against the page size and the properties this core implements;
//! `@import` is not followed (no network).
//! `@font-face` rules are collected for the engine to load.
//!
//! Lengths: px, em, rem, %, pt, pc, in, cm, mm, q, vw, vh, unitless.

use crate::color::Color;
use crate::display::{ClipCoord, ClipPath, FilterFn, Gradient, GradientKind, Shadow};
use crate::html::ElemRef;
use crate::layout::hyphenate::WordLang;
use crate::PageSide;
use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

pub(crate) mod explain;
mod image_set;
mod read;
mod rotate;
mod table_hints;
mod valid;
mod wide;

pub(crate) use image_set::{image_url, supported_image_type};

/// スタイルシートのセレクタが要求する要素間の関係（兄弟・子孫）。
/// 組版前の XHTML 解析で不要な関係リスト構築を省くために使う。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SelectorRelations {
    pub prev_siblings: bool,
    pub next_siblings: bool,
    pub has_tree: bool,
    /// `<br>` に当たりうる指定が、兄弟の並びで相手を選ぶ。`<br>` の行を使い回せない。
    pub br_order: bool,
    /// 兄弟の中の位置（`:first-child`・`:nth-*()` など）で相手を選ぶ指定がある。
    pub positional: bool,
    /// 表の役を作りうる `display` の宣言がある。
    pub table_display: bool,
}

impl SelectorRelations {
    #[cfg_attr(
        not(test),
        allow(dead_code, reason = "全部の関係を作る読みはテストだけが使う")
    )]
    pub(crate) const fn all() -> Self {
        Self {
            prev_siblings: true,
            next_siblings: true,
            has_tree: true,
            br_order: true,
            positional: true,
            table_display: true,
        }
    }

    /// 兄弟の中の位置が違うだけの要素が、同じスタイルになると言えるか。
    pub(crate) const fn position_free(self) -> bool {
        !(self.prev_siblings || self.next_siblings || self.has_tree || self.positional)
    }

    /// 規則のセレクタ 1 つが要る関係を足す。`sets_display` は、その規則が `display` を
    /// 変えうるか。`<br>` に効く指定がほかに増えたら、ここの条件にも足す。
    fn record(&mut self, sel: &Selector, sets_display: bool) {
        record_selector_relations(sel, self);
        self.br_order |= sets_display && br_depends_on_order(sel);
    }

    /// 別のシートが要る関係を足す。欄を増やしたときに足し忘れないように分解する。
    fn merge(&mut self, other: Self) {
        let Self {
            prev_siblings,
            next_siblings,
            has_tree,
            br_order,
            positional,
            table_display,
        } = other;
        self.prev_siblings |= prev_siblings;
        self.next_siblings |= next_siblings;
        self.has_tree |= has_tree;
        self.br_order |= br_order;
        self.positional |= positional;
        self.table_display |= table_display;
    }
}

#[derive(Debug, Default, Clone)]
pub struct StyleSheet {
    rules: Vec<Rule>,
    /// 通常セレクタ（擬似要素なし）の末尾複合セレクタに基づくルール索引。
    rules_by_id: HashMap<String, Vec<usize>>,
    rules_by_class: HashMap<String, Vec<usize>>,
    rules_by_tag: HashMap<String, Vec<usize>>,
    rules_universal: Vec<usize>,
    /// 擬似要素名（`before`・`after`・`marker`・`first-line`・`first-letter` 等）ごとのルール索引。
    rules_by_pseudo: HashMap<String, Vec<usize>>,
    /// どれかの宣言の値に `lh`（`rlh`）があるか。無いシートでは、行の高さの先読みを飛ばす。
    uses_lh: bool,
    /// セレクタが参照する兄弟・子孫関係の種別。
    relations: SelectorRelations,
    pub font_faces: Vec<FontFace>,
    /// `@counter-style` definitions by name.
    pub counter_styles: HashMap<String, CounterStyle>,
    /// `@page` rules (margin/size/margin-box content).
    pub page_rules: Vec<PageRule>,
    /// `@namespace` declarations (prefix, URI).
    pub namespaces: Vec<(String, String)>,
    /// `@font-feature-values` named alternates:
    /// name -> OpenType feature settings.
    pub font_feature_values: HashMap<String, Vec<(String, u32)>>,
    /// `@property` initial values for custom properties.
    pub property_initials: HashMap<String, String>,
    /// Cascade layer names in first-declaration order
    /// (`@layer a, b;` / `@layer a {}`), for layer ordering.
    layer_order: Vec<String>,
    anon_layer_count: usize,
    /// 規則の値で名前に置き換えた `data:` の URL。
    pub(crate) data_urls: HashMap<String, Arc<str>>,
    /// 既定のスタイルシート。解析は 1 回で、本の CSS の結果はどれも同じものを指す。
    ua: Option<std::sync::Arc<StyleSheet>>,
    /// 利用者のスタイルシート。本の CSS と別に 1 回だけ解析し、照合で両方を引く。
    user: Option<std::sync::Arc<StyleSheet>>,
    /// 読みの覚え。`interned` と同じく、解析の間だけ持つ。
    read_memo: read::Memo,
    /// 解析の間だけ使う、宣言の文字列の控え。
    interned: std::collections::HashSet<std::sync::Arc<str>>,
    /// 解析の間だけ使う、入れ子の規則が使える残りの枠（バイト）。入れ子は親のセレクタを 1 つだけ
    /// 持って分け合うが、照合は子の規則ごとに親をたどるので、親を子に書き写したときの字の長さを
    /// 元の CSS の長さに比例する量までにする。
    nesting_left: usize,
    /// 規則が持つセレクタの合計（[`MAX_SELECTORS_PER_SHEET`] まで）。
    selectors_held: usize,
    /// `@font-face` だけを読んでいる（[`StyleSheet::font_faces_of`]）。
    faces_only: bool,
    /// `@font-face` の数か、`unicode-range` の範囲の数の上限で、落とした物がある。
    faces_cut: bool,
    /// 字体を読むときに、拾った `@font-face` の規則の文を控える先。
    face_rules: Option<String>,
    /// CSS を読む上限（規則の数、入れ子の枠、問い合わせの長さ）で、当たらなくした規則がある。
    left_out: bool,
    /// 本か利用者の CSS に `light-dark(` か `color-scheme` がある。無ければ、カスケードは
    /// 宣言をその 2 つのためになめない。
    scheme_words: bool,
}

/// One `@counter-style` definition.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct CounterStyle {
    pub system: String,
    pub symbols: Vec<String>,
    pub prefix: String,
    pub suffix: String,
    pub negative: String,
    pub pad: Option<(usize, String)>,
    pub range: Option<(i64, i64)>,
    pub fallback: Option<String>,
}

/// One `@page` rule.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct PageRule {
    /// Page selector as written (`:first`, `chapter`, ...),
    /// `None` for the plain `@page`.
    pub selector: Option<String>,
    /// margin-top/right/bottom/left raw values.
    pub margin: [Option<String>; 4],
    pub size: Option<String>,
    /// Margin-box content (`@top-center { content: ... }`)
    /// as (box name, raw content value).
    pub margin_boxes: Vec<(String, String)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum Position {
    #[default]
    Static,
    Relative,
    Absolute,
    Fixed,
    Sticky,
}

/// One `transform` function. Translate carries (px, %, px, %)
/// for x/y so percentage translates resolve against the box.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum TransformFn {
    Translate(f32, f32, f32, f32),
    Rotate(f32),
    Scale(f32, f32),
    Skew(f32, f32),
    Matrix([f32; 6]),
}

#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct FontFace {
    pub family: String,
    /// Raw `src` URL (first `url(...)`), unresolved.
    pub src: String,
    /// `src` の 2 つ目からの URL。前の物が読めないときに、書かれた順に試す。
    pub(crate) other_srcs: Vec<String>,
    /// `font-weight` descriptor: single weight, or the low end of a
    /// variable-font range (`font-weight: 100 900`).
    pub weight: Option<u16>,
    /// High end of a `font-weight` range descriptor, if given.
    pub weight_max: Option<u16>,
    /// `font-weight` descriptor is absent, `auto` or `normal`. A variable font then answers for
    /// the whole range of its `wght` axis (CSS Fonts 4, `auto`).
    pub weight_auto: bool,
    /// `font-style` descriptor; `None` when not declared.
    pub italic: Option<bool>,
    /// `unicode-range` descriptor as inclusive codepoint
    /// ranges; empty = all codepoints.
    pub unicode_ranges: Vec<(u32, u32)>,
    /// `font-display` descriptor (auto/block/swap/fallback/
    /// optional). This core loads embedded fonts synchronously
    /// before layout, so every value behaves as `block` with
    /// no invisible-text period; recorded for hosts.
    #[cfg_attr(
        not(test),
        allow(
            dead_code,
            reason = "only the tests read it since the module became private"
        )
    )]
    pub display: Option<String>,
    /// `font-stretch` descriptor range in percent.
    #[cfg_attr(
        not(test),
        allow(
            dead_code,
            reason = "only the tests read it since the module became private"
        )
    )]
    pub stretch: Option<(f32, f32)>,
    /// `unicode-range` の範囲を、数の上限で落とした。
    pub(crate) ranges_cut: bool,
    /// `size-adjust`、`ascent-override`、`descent-override`、`line-gap-override` の順の
    /// 割合（100% が 1）。書かれていない物と `normal` は `None`。
    /// 組版はまだ使わない。
    pub(crate) metrics: [Option<f32>; 4],
}

/// 規則の出どころ。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Origin {
    Ua,
    User,
    Book,
}

/// カスケードの段。後の段が勝つ。利用者の通常の宣言は本の下、`!important` は本の上になる。
mod tier {
    pub(super) const UA: u8 = 0;
    pub(super) const USER: u8 = 1;
    pub(super) const BOOK: u8 = 2;
    pub(super) const INLINE: u8 = 3;
    pub(super) const BOOK_IMPORTANT: u8 = 4;
    pub(super) const INLINE_IMPORTANT: u8 = 5;
    pub(super) const USER_IMPORTANT: u8 = 6;
}

#[derive(Debug, Clone)]
struct Rule {
    /// 入れ子の子の規則と `@scope` は、親のセレクタをこれと分け合う。
    selectors: Arc<[Selector]>,
    decls: Box<[Declaration]>,
    /// `decls` のどれかの値に `light-dark(` がある。
    light_dark: bool,
    order: usize,
    origin: Origin,
    /// Enclosing `@media` / `@supports` conditions (all must hold).
    /// 同じ `@media` などの中の規則は、1 つを分け合う。
    conditions: Arc<[Condition]>,
    /// Cascade layer rank (index into the sheet's layer order);
    /// `None` = unlayered, which wins over layered for normal
    /// declarations and loses for `!important` ones.
    layer: Option<usize>,
    /// Enclosing `@scope`, when any.
    scope: Option<Arc<ScopeCond>>,
}

/// 規則の宣言（プロパティ、値、`!important`、値を読んだ結果）。同じ文字列は、シートの中で 1 つを分け合う。
type Declaration = (std::sync::Arc<str>, std::sync::Arc<str>, bool, read::Read);

/// One `@scope` condition: a scoping-root selector list and an
/// optional scope-limit selector list.
#[derive(Debug, Clone)]
struct ScopeCond {
    root: Arc<[Selector]>,
    limit: Vec<Selector>,
}

/// One `@media` or `@supports` condition. Media queries are kept
/// as written and evaluated against the page box at resolve time;
/// supports queries are evaluated against the implemented
/// property set at parse time.
#[derive(Debug, Clone)]
enum Condition {
    Media(Arc<MediaQuery>),
    Supports(bool),
    /// `@container style(--name: value)`: evaluated against
    /// the inherited custom properties at resolve time.
    ContainerStyle(Arc<str>, Arc<str>),
}

impl Condition {
    /// 画面の大きさや配色が分からなくても、合わないと決まる条件でないか。
    fn may_hold(&self) -> bool {
        match self {
            Self::Media(query) => media_may_match(&query.text),
            Self::Supports(holds) => *holds,
            Self::ContainerStyle(..) => true,
        }
    }
}

/// `query`（`@media` の問い合わせの並び）に合う画面がありうるか。媒体の種類だけで決め、
/// 大きさや配色の条件は合いうるとする。
pub(crate) fn media_may_match(query: &str) -> bool {
    let query = query.trim().to_ascii_lowercase();
    query.is_empty()
        || query.split(',').any(|single| {
            let single = single.trim();
            if let Some(rest) = single.strip_prefix("not ") {
                return !matches!(rest.trim(), "screen" | "all");
            }
            let rest = single.strip_prefix("only ").unwrap_or(single).trim();
            let first = rest.split(" and ").next().unwrap_or("").trim();
            first.is_empty() || first.starts_with('(') || matches!(first, "screen" | "all")
        })
}

/// 小文字にした `@media` の問い合わせ。`id` は組版の中で答えを覚える鍵。
#[derive(Debug)]
struct MediaQuery {
    id: u64,
    text: Box<str>,
}

/// 問い合わせの `id` と、答えが依る値（画面の幅と高さと根の字の大きさ、暗い配色か）。
type MediaKey = (u64, [u32; 3], bool);

/// 組版 1 回の間の `@media` の答え。
#[derive(Debug, Default)]
pub(crate) struct MediaAnswers(RefCell<HashMap<MediaKey, bool>>);

impl MediaAnswers {
    fn answer(&self, query: &MediaQuery, ctx: &ResolveContext) -> bool {
        let key = (
            query.id,
            [ctx.page_width, ctx.page_height, ctx.root_font_size].map(f32::to_bits),
            matches!(ctx.color_scheme, crate::ColorScheme::Dark),
        );
        *self
            .0
            .borrow_mut()
            .entry(key)
            .or_insert_with(|| eval_lowercase_media(&query.text, ctx))
    }
}

/// 入れ子の子の規則の `&` が指す、親の規則のセレクタ。子は写さずに分け合い、`:is()` と同じく照らす。
#[derive(Debug)]
struct NestParent {
    selectors: Arc<[Selector]>,
    /// 並びの中でいちばん強い詳細度。
    specificity: (u32, u32, u32),
    /// 子ごとに親をたどり直さないように、1 度だけ調べて控える。
    relations: SelectorRelations,
    br_order: bool,
    /// 親を子に書き写したときの字の長さ（上からの見積もり）。枠に数える。
    len: usize,
    /// 親を子に書き写したときの括弧の入れ子の深さ。
    depth: usize,
}

impl NestParent {
    fn new(selectors: Arc<[Selector]>, len: usize, depth: usize) -> Arc<Self> {
        let mut relations = SelectorRelations::default();
        for selector in selectors.iter() {
            record_selector_relations(selector, &mut relations);
        }
        Arc::new(Self {
            specificity: selectors
                .iter()
                .map(|s| s.specificity)
                .max()
                .unwrap_or_default(),
            br_order: selectors.iter().any(br_by_order),
            relations,
            selectors,
            len,
            depth,
        })
    }
}

#[derive(Debug, Clone)]
struct Selector {
    /// Compounds left to right; each carries the combinator joining it
    /// to the previous compound (`None` for the first).
    parts: Box<[(Option<Combinator>, Compound)]>,
    specificity: (u32, u32, u32),
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Combinator {
    Descendant,
    Child,
    Adjacent,
    Sibling,
}

#[derive(Debug, Clone, Default)]
struct Compound {
    tag: Option<Box<str>>,
    id: Option<Box<str>>,
    classes: Box<[Box<str>]>,
    /// まれにしか書かれない指定。無ければ場所を取らない。
    rare: Option<Box<RareCompound>>,
}

#[derive(Debug, Clone, Default)]
struct RareCompound {
    /// Namespace selector (`ns|tag`, `*|tag`, `|tag`);
    /// `None` = no prefix written.
    namespace: Option<NsSel>,
    attrs: Vec<AttrSelector>,
    pseudos: Vec<Pseudo>,
    pseudo_element: Option<String>,
}

impl Compound {
    fn namespace(&self) -> Option<&NsSel> {
        self.rare.as_ref()?.namespace.as_ref()
    }

    fn attrs(&self) -> &[AttrSelector] {
        self.rare.as_ref().map_or(&[], |rare| &rare.attrs)
    }

    fn pseudos(&self) -> &[Pseudo] {
        self.rare.as_ref().map_or(&[], |rare| &rare.pseudos)
    }

    fn pseudo_element(&self) -> Option<&str> {
        self.rare.as_ref()?.pseudo_element.as_deref()
    }
}

#[derive(Debug, Clone)]
struct AttrSelector {
    namespace: Option<NsSel>,
    name: String,
    /// (operator, value, case-insensitive)
    op: Option<(String, String, bool)>,
}

/// A namespace selector component.
#[derive(Debug, Clone, PartialEq)]
enum NsSel {
    /// `*|` — any namespace (including none).
    Any,
    /// `|` — no namespace.
    None,
    /// `prefix|` — resolved through `@namespace`.
    Prefix(String),
}

/// Context threaded through selector matching: the sheet's
/// `@namespace` declarations and the `@scope` root position
/// (index into the ancestor path) for `:scope` / `&`.
#[derive(Clone, Copy)]
struct MatchCtx<'a> {
    namespaces: &'a [(String, String)],
    scope_index: Option<usize>,
    /// 既定のシートの規則を照らしている。
    ua: bool,
    /// [`ResolveContext::match_work`]。
    work: Option<&'a Cell<u64>>,
}

impl MatchCtx<'_> {
    fn resolve_prefix(&self, prefix: &str) -> Option<&str> {
        self.namespaces
            .iter()
            .rev()
            .find(|(p, _)| p == prefix)
            .map(|(_, uri)| uri.as_str())
    }
    fn default_namespace(&self) -> Option<&str> {
        self.resolve_prefix("")
    }
}

#[derive(Debug, Clone)]
enum Pseudo {
    FirstChild,
    LastChild,
    OnlyChild,
    FirstOfType,
    LastOfType,
    OnlyOfType,
    Nth {
        a: i32,
        b: i32,
        from_end: bool,
        of_type: bool,
        of: Option<Vec<Selector>>,
    },
    Empty,
    Root,
    Link,
    Not(Vec<Selector>),
    Is(Vec<Selector>),
    Where(Vec<Selector>),
    Has(Vec<(Option<Combinator>, Selector)>),
    Lang(String),
    Dir(String),
    /// `:scope` (and the nesting selector `&`): the scoping
    /// root element; outside `@scope`, the document root.
    Scope,
    /// 入れ子の規則の `&`。`times` は 1 つの複合セレクタに書いた回数で、詳細度に掛ける。
    Nest {
        parent: Arc<NestParent>,
        times: u32,
    },
    /// Attribute-driven state: checked/disabled/enabled/
    /// required/optional/read-only/read-write/placeholder-shown/
    /// default/indeterminate/valid/invalid/in-range/out-of-range.
    State(String),
    /// Interaction state this static core never enters
    /// (hover/focus/active/visited/target/...): parses, never matches.
    Never,
}

/// Split on `sep` at paren/bracket depth 0, respecting quotes.
fn split_top_level(s: &str, sep: char) -> Vec<String> {
    let mut parts = Vec::new();
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    let mut cur = String::new();
    let mut prev = '\0';
    for c in s.chars() {
        if let Some(q) = quote {
            cur.push(c);
            if c == q && prev != '\\' {
                quote = None;
            }
        } else if c == '"' || c == '\'' {
            quote = Some(c);
            cur.push(c);
        } else if c == '(' || c == '[' {
            depth += 1;
            cur.push(c);
        } else if c == ')' || c == ']' {
            depth -= 1;
            cur.push(c);
        } else if c == sep && depth == 0 {
            parts.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
        prev = c;
    }
    parts.push(cur);
    parts
}

/// Read a CSS identifier (with `\` escapes) from the start of `s`.
/// Returns (ident, rest).
fn read_ident(s: &str) -> Option<(String, &str)> {
    let mut out = String::new();
    let mut chars = s.char_indices().peekable();
    let mut end = 0usize;
    while let Some(&(i, c)) = chars.peek() {
        if c == '\\' {
            chars.next();
            // Hex escape: up to 6 hex digits + optional space.
            let mut hex = String::new();
            while hex.len() < 6 {
                match chars.peek() {
                    Some(&(_, h)) if h.is_ascii_hexdigit() => {
                        hex.push(h);
                        chars.next();
                    }
                    _ => break,
                }
            }
            if !hex.is_empty() {
                if let Some(&(_, ' ')) = chars.peek() {
                    chars.next();
                }
                let code = u32::from_str_radix(&hex, 16).unwrap_or(0xfffd);
                out.push(char::from_u32(code).unwrap_or('\u{fffd}'));
            } else if let Some(&(_, esc)) = chars.peek() {
                out.push(esc);
                chars.next();
            }
            end = chars.peek().map(|&(j, _)| j).unwrap_or(s.len());
            continue;
        }
        if c.is_alphanumeric() || c == '-' || c == '_' || (c as u32) >= 0x80 {
            out.push(c);
            chars.next();
            end = i + c.len_utf8();
        } else {
            break;
        }
    }
    if out.is_empty() {
        None
    } else {
        Some((out, &s[end..]))
    }
}

fn parse_nth(arg: &str) -> Option<(i32, i32, Option<String>)> {
    let lower = ascii_lower(arg.trim());
    let (expr, of) = match lower.split_once(" of ") {
        Some((e, o)) => (e.trim().to_string(), Some(o.trim().to_string())),
        None => (lower.to_string(), None),
    };
    let expr = expr.replace(' ', "");
    let (a, b) = match expr.as_str() {
        "odd" => (2, 1),
        "even" => (2, 0),
        _ => {
            if let Some(npos) = expr.find('n') {
                let a_part = &expr[..npos];
                let a: i32 = match a_part {
                    "" | "+" => 1,
                    "-" => -1,
                    _ => a_part.parse().ok()?,
                };
                let b_part = &expr[npos + 1..];
                let b: i32 = if b_part.is_empty() {
                    0
                } else {
                    b_part.parse().ok()?
                };
                (a, b)
            } else {
                (0, expr.parse().ok()?)
            }
        }
    };
    Some((a, b, of))
}

fn nth_matches(a: i32, b: i32, index: usize) -> bool {
    // index is 1-based; matches when index = a*n + b for n >= 0.
    let index = index as i32;
    if a == 0 {
        return index == b;
    }
    let diff = index - b;
    diff % a == 0 && diff / a >= 0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum TextAlign {
    #[default]
    Start,
    End,
    Center,
    Justify,
    /// 内部の値。右から左の横組みで両端揃えにするとき、最後の行を右の端（行頭側）に寄せる。
    /// CSS の値としては書けず、`layout.rs` が `Justify` から作る。
    #[doc(hidden)]
    JustifyLastEnd,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum Clear {
    #[default]
    None,
    Left,
    Right,
    Both,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum Float {
    #[default]
    None,
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum TextTransform {
    #[default]
    None,
    Uppercase,
    Lowercase,
    Capitalize,
    /// `full-width` / `-epub-fullwidth`: ASCII to fullwidth.
    FullWidth,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum WhiteSpace {
    #[default]
    Normal,
    Pre,
    PreWrap,
    Nowrap,
    PreLine,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum Display {
    #[default]
    Block,
    Inline,
    InlineBlock,
    Flex,
    InlineFlex,
    Grid,
    InlineGrid,
    Table,
    ListItem,
    /// `display: contents`: 箱を作らず、中身だけを残す。
    Contents,
    None,
    InlineTable,
    TableRowGroup,
    TableHeaderGroup,
    TableFooterGroup,
    TableRow,
    TableCell,
    TableColumnGroup,
    TableColumn,
    TableCaption,
}

impl Display {
    /// 箱の作り方が塊と同じ値。表の中の値は、組版がまだ読み分けず、塊として組む。
    pub(crate) fn is_block_like(self) -> bool {
        matches!(
            self,
            Display::Block
                | Display::TableRowGroup
                | Display::TableHeaderGroup
                | Display::TableFooterGroup
                | Display::TableRow
                | Display::TableCell
                | Display::TableColumnGroup
                | Display::TableColumn
                | Display::TableCaption
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum FlexDirection {
    #[default]
    Row,
    RowReverse,
    Column,
    ColumnReverse,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum JustifyContent {
    #[default]
    Start,
    End,
    Center,
    SpaceBetween,
    SpaceAround,
    SpaceEvenly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum AlignItems {
    #[default]
    Stretch,
    Start,
    End,
    Center,
    Baseline,
}

/// One grid track size (`grid-template-columns` / `-rows`).
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum TrackSize {
    /// Fixed px.
    Px(f32),
    /// Fraction of the remaining space (`1fr`).
    Fr(f32),
    /// Percentage of the container size.
    Percent(f32),
    /// Content-sized.
    Auto,
}

/// キーワード 1 つで決まるプロパティの値の型を作る。`parse` は小文字にして前後の空白を除いた
/// キーワードを受け取り、知っているキーワードのどれでもなければ `Other` にする。
/// `Other` は、そのプロパティの文法にはあるが組版が使わない値を持つための値。文法にない値の宣言は
/// `valid::is_valid` が入口で捨てるので、ここには届かない（前の有効な宣言が残る）。
macro_rules! css_keywords {
    ($(#[$meta:meta])* $name:ident { $($variant:ident => $keyword:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum $name {
            $(
                #[doc = concat!("`", $keyword, "`")]
                $variant,
            )+
            /// 上のどれでもない値。
            Other,
        }

        impl $name {
            /// 小文字にして前後の空白を除いたキーワードを読む。
            pub(crate) fn parse(keyword: &str) -> Self {
                match keyword {
                    $($keyword => Self::$variant,)+
                    _ => Self::Other,
                }
            }
        }
    };
}

/// `background-repeat` の 1 つの向き。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RepeatStyle {
    Repeat,
    NoRepeat,
    Space,
    Round,
}

/// `background-repeat`。横と縦の向き。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BackgroundRepeat {
    pub(crate) x: RepeatStyle,
    pub(crate) y: RepeatStyle,
}

impl BackgroundRepeat {
    pub(crate) const BOTH: Self = Self {
        x: RepeatStyle::Repeat,
        y: RepeatStyle::Repeat,
    };

    /// 小文字の 1 語か 2 語を読む。`repeat-x` と `repeat-y` は 1 語だけで書く。
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let axis = |word: &str| match word {
            "repeat" => Some(RepeatStyle::Repeat),
            "no-repeat" => Some(RepeatStyle::NoRepeat),
            "space" => Some(RepeatStyle::Space),
            "round" => Some(RepeatStyle::Round),
            _ => None,
        };
        let mut words = text.split_ascii_whitespace();
        let first = words.next()?;
        let second = words.next();
        if words.next().is_some() {
            return None;
        }
        let (x, y) = match (first, second) {
            ("repeat-x", None) => (RepeatStyle::Repeat, RepeatStyle::NoRepeat),
            ("repeat-y", None) => (RepeatStyle::NoRepeat, RepeatStyle::Repeat),
            (one, None) => (axis(one)?, axis(one)?),
            (x, Some(y)) => (axis(x)?, axis(y)?),
        };
        Some(Self { x, y })
    }
}

css_keywords! {
    /// `border-image-repeat`。
    BorderImageRepeat {
        Stretch => "stretch",
        Repeat => "repeat",
        Round => "round",
        Space => "space",
    }
}

css_keywords! {
    /// `box-sizing`。
    BoxSizing {
        ContentBox => "content-box",
        BorderBox => "border-box",
    }
}

css_keywords! {
    /// `overflow`・`overflow-x`・`overflow-y`。
    Overflow {
        Visible => "visible",
        Hidden => "hidden",
        Clip => "clip",
        Scroll => "scroll",
        Auto => "auto",
    }
}

css_keywords! {
    /// `text-overflow`。
    TextOverflow {
        Clip => "clip",
        Ellipsis => "ellipsis",
    }
}

css_keywords! {
    /// `line-break`。
    LineBreak {
        Auto => "auto",
        Loose => "loose",
        Normal => "normal",
        Strict => "strict",
        Anywhere => "anywhere",
    }
}

css_keywords! {
    /// `text-justify`。
    TextJustify {
        Auto => "auto",
        None => "none",
        InterWord => "inter-word",
        InterCharacter => "inter-character",
        Distribute => "distribute",
    }
}

css_keywords! {
    /// `overflow-wrap`（`word-wrap`）。
    OverflowWrap {
        Normal => "normal",
        BreakWord => "break-word",
        Anywhere => "anywhere",
    }
}

css_keywords! {
    /// `font-kerning`。
    FontKerning {
        Auto => "auto",
        Normal => "normal",
        None => "none",
    }
}

css_keywords! {
    /// `font-variant-position`。
    FontVariantPosition {
        Normal => "normal",
        Sub => "sub",
        Super => "super",
    }
}

css_keywords! {
    /// `unicode-bidi`。
    UnicodeBidi {
        Normal => "normal",
        Embed => "embed",
        Isolate => "isolate",
        BidiOverride => "bidi-override",
        IsolateOverride => "isolate-override",
        Plaintext => "plaintext",
    }
}

css_keywords! {
    /// `caption-side`。
    CaptionSide {
        Top => "top",
        Bottom => "bottom",
    }
}

css_keywords! {
    /// `empty-cells`。
    EmptyCells {
        Show => "show",
        Hide => "hide",
    }
}

css_keywords! {
    /// `table-layout`。
    TableLayout {
        Auto => "auto",
        Fixed => "fixed",
    }
}

css_keywords! {
    /// `list-style-position`。
    ListStylePosition {
        Outside => "outside",
        Inside => "inside",
    }
}

css_keywords! {
    /// `ruby-align`。
    RubyAlign {
        Start => "start",
        Center => "center",
        SpaceBetween => "space-between",
        SpaceAround => "space-around",
    }
}

css_keywords! {
    /// `ruby-merge`。
    RubyMerge {
        Separate => "separate",
        Merge => "merge",
        Auto => "auto",
    }
}

css_keywords! {
    /// `ruby-overhang`。
    RubyOverhang {
        Auto => "auto",
        None => "none",
    }
}

css_keywords! {
    /// `text-spacing-trim`。
    TextSpacingTrim {
        Normal => "normal",
        TrimStart => "trim-start",
        SpaceAll => "space-all",
        SpaceFirst => "space-first",
        TrimAll => "trim-all",
    }
}

css_keywords! {
    /// `text-orientation`。
    TextOrientation {
        Mixed => "mixed",
        Upright => "upright",
        Sideways => "sideways",
    }
}

css_keywords! {
    /// `text-decoration-style`。
    DecorationStyle {
        Solid => "solid",
        Double => "double",
        Dotted => "dotted",
        Dashed => "dashed",
        Wavy => "wavy",
    }
}

css_keywords! {
    /// `object-fit`。
    ObjectFit {
        Fill => "fill",
        Contain => "contain",
        Cover => "cover",
        None => "none",
        ScaleDown => "scale-down",
    }
}

css_keywords! {
    /// 枠線（`border-style`）と `outline-style` の線の種類。`auto` は `outline-style` だけが持つ。
    LineStyle {
        None => "none",
        Hidden => "hidden",
        Dotted => "dotted",
        Dashed => "dashed",
        Solid => "solid",
        Double => "double",
        Groove => "groove",
        Ridge => "ridge",
        Inset => "inset",
        Outset => "outset",
        Auto => "auto",
    }
}

/// 要素に書かれた `writing-mode`。ページ全体の向き（`WritingMode`）とは別で、
/// 要素の途中で向きを切り替えるかを決めるために持つ。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElementWritingMode {
    /// `horizontal-tb`。
    HorizontalTb,
    /// `vertical-rl`。
    VerticalRl,
    /// `vertical-lr`。
    VerticalLr,
    /// `sideways-rl`。
    SidewaysRl,
    /// `sideways-lr`。
    SidewaysLr,
    /// 以前は、知らない値のうち `vertical`・`sideways` で始まるものを持っていた。文法にない値は
    /// 宣言ごと捨てるようになったので、CSS からは作られない。
    UnknownVertical,
    /// 上のどれでもない値。
    Other,
}

impl ElementWritingMode {
    /// 小文字にして前後の空白を除いたキーワードを読む。
    pub(crate) fn parse(keyword: &str) -> Self {
        match keyword {
            "horizontal-tb" => Self::HorizontalTb,
            "vertical-rl" => Self::VerticalRl,
            "vertical-lr" => Self::VerticalLr,
            "sideways-rl" => Self::SidewaysRl,
            "sideways-lr" => Self::SidewaysLr,
            other if other.starts_with("vertical") || other.starts_with("sideways") => {
                Self::UnknownVertical
            }
            _ => Self::Other,
        }
    }

    /// 縦に流すと決まっている 4 つの値か。
    pub fn is_known_vertical(self) -> bool {
        matches!(
            self,
            Self::VerticalRl | Self::VerticalLr | Self::SidewaysRl | Self::SidewaysLr
        )
    }

    /// `vertical`・`sideways` で始まる値か（知らない値も含む）。
    pub(crate) fn is_vertical(self) -> bool {
        self.is_known_vertical() || self == Self::UnknownVertical
    }
}

/// `justify-items`・`justify-self` の値。flex の言い方（`flex-start` など）は同じ位置にまとめる。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemAlignment {
    /// `auto`。`justify-self` のときは、`justify-items` の値に従う。
    Auto,
    /// `stretch`。
    Stretch,
    /// `start`・`flex-start`・`self-start`・`left`。
    Start,
    /// `end`・`flex-end`・`self-end`・`right`。
    End,
    /// `center`。
    Center,
    /// `baseline`。
    Baseline,
    /// 上のどれでもない値。配置としては `stretch` と同じに扱う。
    Other,
}

impl ItemAlignment {
    /// 小文字にして前後の空白を除いたキーワードを読む。
    pub(crate) fn parse(keyword: &str) -> Self {
        match keyword {
            "auto" => Self::Auto,
            "stretch" => Self::Stretch,
            "start" | "flex-start" | "self-start" | "left" => Self::Start,
            "end" | "flex-end" | "self-end" | "right" => Self::End,
            "center" => Self::Center,
            "baseline" => Self::Baseline,
            _ => Self::Other,
        }
    }
}

/// `text-wrap`・`text-wrap-mode`・`text-wrap-style` を 1 つにした値。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextWrap {
    /// 既定。
    Wrap,
    /// `nowrap`。
    Nowrap,
    /// `balance`。
    Balance,
    /// `pretty`。
    Pretty,
}

impl TextWrap {
    /// 小文字にして前後の空白を除いた値を読む。キーワードを含んでいれば、その順に優先する。
    pub(crate) fn parse(value: &str) -> Self {
        if value.contains("nowrap") {
            Self::Nowrap
        } else if value.contains("balance") {
            Self::Balance
        } else if value.contains("pretty") {
            Self::Pretty
        } else {
            Self::Wrap
        }
    }
}

/// `text-autospace`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextAutospace {
    /// `normal`。
    Normal,
    /// `no-autospace` を含む値。
    NoAutospace,
    /// 上のどちらでもない値（`ideograph-alpha` など）。
    Other,
}

impl TextAutospace {
    /// 小文字にして前後の空白を除いた値を読む。
    pub(crate) fn parse(value: &str) -> Self {
        if value.contains("no-autospace") {
            Self::NoAutospace
        } else if value == "normal" {
            Self::Normal
        } else {
            Self::Other
        }
    }
}

/// `grid-auto-flow`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GridAutoFlow {
    /// `column` を含むか（含まなければ `row`）。
    pub column: bool,
    /// `dense` を含むか。
    pub dense: bool,
}

impl GridAutoFlow {
    /// 小文字にして前後の空白を除いた値を読む。
    pub(crate) fn parse(value: &str) -> Self {
        Self {
            column: value.contains("column"),
            dense: value.contains("dense"),
        }
    }
}

/// `break-before`・`break-after` が求める、次のページの左右。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageParity {
    /// 表のページ（左から右へ進む本では右、右から左へ進む本では左）。
    Recto,
    /// 裏のページ。
    Verso,
    /// 左のページ。
    Left,
    /// 右のページ。
    Right,
}

/// `mix-blend-mode`・`background-blend-mode` の値（`normal` は持たず、`None` にする）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlendKeyword {
    /// 描き方を持つ合成の名前。
    Mode(crate::display::BlendMode),
    /// 知らない名前。合成のグループを作るかの判定だけに使い、描き方は変えない。
    Other,
}

impl BlendKeyword {
    /// `normal` 以外のキーワードを読む。
    pub(crate) fn parse(keyword: &str) -> Self {
        crate::display::BlendMode::from_css(keyword).map_or(Self::Other, Self::Mode)
    }

    /// 描き方を持つ合成なら、その名前。
    pub fn mode(self) -> Option<crate::display::BlendMode> {
        match self {
            Self::Mode(mode) => Some(mode),
            Self::Other => None,
        }
    }
}

/// `background-size` の 1 辺の長さ。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SizeValue {
    /// px。
    Px(f32),
    /// 背景を置く箱に対する割合（`50%` なら 50）。
    Percent(f32),
}

impl SizeValue {
    fn parse(token: &str) -> Option<Self> {
        if let Some(pct) = token.strip_suffix('%') {
            pct.parse::<f32>().ok().map(Self::Percent)
        } else {
            token
                .trim_end_matches("px")
                .parse::<f32>()
                .ok()
                .map(Self::Px)
        }
    }

    /// `base`（箱の幅か高さ）に対する px。
    pub fn resolve(self, base: f32) -> f32 {
        match self {
            Self::Px(px) => px,
            Self::Percent(pct) => base * pct / 100.0,
        }
    }
}

/// 1 つの箱に重ねる背景の絵の上限。
pub(crate) const MAX_BACKGROUND_LAYERS: usize = 16;

/// 背景の 1 枚の絵。
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum BackgroundPicture {
    /// 絵の無い層（`none`、読めない指定）。
    None,
    /// グラデーション。
    Gradient(Box<Gradient>),
    /// `url()` に書いた参照。
    Url(String),
}

/// 重ねた背景。各欄はカンマで区切った順（先頭が一番上）で、絵の数より少ない欄は繰り返して使う。
/// 空の欄は初期値。
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Backgrounds {
    pub(crate) pictures: Vec<BackgroundPicture>,
    pub(crate) sizes: Vec<Option<BackgroundSize>>,
    pub(crate) positions: Vec<BoxPosition>,
    pub(crate) repeats: Vec<BackgroundRepeat>,
    pub(crate) clips: Vec<BackgroundBox>,
    pub(crate) origins: Vec<BackgroundBox>,
    pub(crate) blends: Vec<Option<BlendKeyword>>,
    /// 絵の並びが [`MAX_BACKGROUND_LAYERS`] より長く、後ろの層を捨てた。
    pub(crate) over: bool,
}

/// 背景を置く箱と切る箱（`background-origin`・`background-clip`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BackgroundBox {
    Border,
    Padding,
    Content,
}

impl BackgroundBox {
    /// 小文字の語を読む。`text` は字の形に切らないので、`border-box` と同じ。
    fn parse(word: &str) -> Self {
        match word {
            "padding-box" => Self::Padding,
            "content-box" => Self::Content,
            _ => Self::Border,
        }
    }
}

/// 重ねた背景の 1 層。
#[derive(Debug, Clone, Copy)]
pub(crate) struct BackgroundLayer<'a> {
    pub(crate) picture: &'a BackgroundPicture,
    pub(crate) size: Option<BackgroundSize>,
    pub(crate) position: BoxPosition,
    pub(crate) repeat: BackgroundRepeat,
    pub(crate) clip: BackgroundBox,
    pub(crate) origin: BackgroundBox,
    pub(crate) blend: Option<BlendKeyword>,
}

impl Backgrounds {
    /// 上から `at` 番目の層。
    pub(crate) fn layer(&self, at: usize) -> Option<BackgroundLayer<'_>> {
        fn nth<T: Copy>(values: &[T], at: usize) -> Option<T> {
            values.get(at % values.len().max(1)).copied()
        }
        Some(BackgroundLayer {
            picture: self.pictures.get(at)?,
            size: nth(&self.sizes, at).flatten(),
            position: nth(&self.positions, at).unwrap_or(BoxPosition::TOP_LEFT),
            repeat: nth(&self.repeats, at).unwrap_or(BackgroundRepeat::BOTH),
            clip: nth(&self.clips, at).unwrap_or(BackgroundBox::Border),
            origin: nth(&self.origins, at).unwrap_or(BackgroundBox::Padding),
            blend: nth(&self.blends, at).flatten(),
        })
    }

    /// 下に塗る色を切る箱（一番下の層の `background-clip`）。
    pub(crate) fn color_clip(&self) -> BackgroundBox {
        let lowest = self.pictures.len().max(1) - 1;
        self.clips
            .get(lowest % self.clips.len().max(1))
            .copied()
            .unwrap_or(BackgroundBox::Border)
    }

    /// `background` の 1 層を足す。
    fn push_shorthand(&mut self, layer: &str, em: f32, ctx: &ResolveContext) {
        let layer = layer.trim();
        let picture = if let Some(gradient) = parse_gradient(layer, em, ctx) {
            BackgroundPicture::Gradient(Box::new(gradient))
        } else {
            extract_url(layer).map_or(BackgroundPicture::None, BackgroundPicture::Url)
        };
        let mut repeats = Vec::new();
        // 箱の語が 1 つなら置く箱と切る箱の両方、2 つなら順に置く箱と切る箱。
        let mut boxes = Vec::new();
        // `/` の前は位置、後ろは大きさ。
        let mut position = Vec::new();
        let mut size = Vec::new();
        let mut after_slash = false;
        let mut text = false;
        for token in split_value_tokens(&spaced_slashes(layer)) {
            let t = token.to_ascii_lowercase();
            if t == "/" {
                after_slash = true;
            } else if matches!(
                &*t,
                "repeat" | "no-repeat" | "repeat-x" | "repeat-y" | "space" | "round"
            ) {
                repeats.push(t);
            } else if t == "text" {
                // `text` は切る範囲だけの値で、置く箱には使わない。
                text = true;
            } else if matches!(&*t, "border-box" | "padding-box" | "content-box") {
                boxes.push(BackgroundBox::parse(&t));
            } else if matches!(&*t, "cover" | "contain" | "auto") {
                size.push(t);
            } else if matches!(&*t, "left" | "right" | "top" | "bottom" | "center")
                || parse_percent_or_number(&t).is_some()
                || parse_length(&t, em, ctx).is_some()
            {
                if after_slash {
                    size.push(t);
                } else {
                    position.push(t);
                }
            }
        }
        self.pictures.push(picture);
        self.positions.push(
            parse_position(&position.join(" "), em, ctx, true).unwrap_or(BoxPosition::TOP_LEFT),
        );
        self.sizes
            .push((!size.is_empty()).then(|| BackgroundSize::parse(&size.join(" "))));
        self.repeats
            .push(BackgroundRepeat::parse(&repeats.join(" ")).unwrap_or(BackgroundRepeat::BOTH));
        let origin = boxes.first().copied();
        self.origins.push(origin.unwrap_or(BackgroundBox::Padding));
        let clip = boxes.get(1).copied();
        self.clips.push(if text {
            BackgroundBox::parse("text")
        } else {
            clip.or(origin).unwrap_or(BackgroundBox::Border)
        });
    }

    /// 何か書いてあれば、持っておく形にする。全部が初期値なら持たない。描く層の数は絵の並びの長さで
    /// 決まる。
    fn kept(self) -> Option<Arc<Self>> {
        let plain = self.pictures.iter().all(|p| *p == BackgroundPicture::None)
            && self.sizes.iter().all(Option::is_none)
            && self.positions.iter().all(|p| *p == BoxPosition::TOP_LEFT)
            && self.repeats.iter().all(|r| *r == BackgroundRepeat::BOTH)
            && self.clips.iter().all(|c| *c == BackgroundBox::Border)
            && self.origins.iter().all(|o| *o == BackgroundBox::Padding)
            && self.blends.iter().all(Option::is_none);
        (!plain).then(|| Arc::new(self))
    }
}

/// カンマで重ねた値を、層ごとに読む。
fn background_values<T>(v: &str, read: impl Fn(&str) -> T) -> Vec<T> {
    split_top_level(v, ',')
        .iter()
        .take(MAX_BACKGROUND_LAYERS)
        .map(|part| read(part.trim()))
        .collect()
}

/// `background-size`。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BackgroundSize {
    /// `cover`。
    Cover,
    /// `contain`。
    Contain,
    /// 長さで決める。`auto` や読めない値の辺は `None`。
    Explicit {
        /// 幅。
        width: Option<SizeValue>,
        /// 高さ。
        height: Option<SizeValue>,
    },
}

impl BackgroundSize {
    /// 値を読む。`cover`・`contain` 以外は、1 つめと 2 つめの語を長さとして読む。
    pub(crate) fn parse(value: &str) -> Self {
        match value {
            "cover" => Self::Cover,
            "contain" => Self::Contain,
            size => {
                let mut parts = size.split_whitespace();
                let first = parts.next().unwrap_or("auto");
                let second = parts.next().unwrap_or("auto");
                Self::Explicit {
                    width: SizeValue::parse(first),
                    height: SizeValue::parse(second),
                }
            }
        }
    }
}

/// `font-variant-numeric` の値を、字体の機能（タグと値）の並びにする。知らない語は読み飛ばす。
fn numeric_font_features(value: &str) -> Vec<(&'static str, u32)> {
    let mut out = Vec::new();
    for token in value.split_whitespace() {
        match token {
            "lining-nums" => out.push(("lnum", 1)),
            "oldstyle-nums" => out.push(("onum", 1)),
            "proportional-nums" => out.push(("pnum", 1)),
            "tabular-nums" => out.push(("tnum", 1)),
            "diagonal-fractions" => out.push(("frac", 1)),
            "stacked-fractions" => out.push(("afrc", 1)),
            "ordinal" => out.push(("ordn", 1)),
            "slashed-zero" => out.push(("zero", 1)),
            _ => {}
        }
    }
    out
}

/// `font-variant-ligatures` の値を、字体の機能の並びにする。知らない語は読み飛ばす。
fn ligature_font_features(value: &str) -> Vec<(&'static str, u32)> {
    let mut out = Vec::new();
    for token in value.split_whitespace() {
        match token {
            "none" => out.extend([("liga", 0), ("clig", 0), ("dlig", 0), ("hlig", 0)]),
            "common-ligatures" => out.push(("liga", 1)),
            "no-common-ligatures" => out.push(("liga", 0)),
            "discretionary-ligatures" => out.push(("dlig", 1)),
            "no-discretionary-ligatures" => out.push(("dlig", 0)),
            "historical-ligatures" => out.push(("hlig", 1)),
            "no-historical-ligatures" => out.push(("hlig", 0)),
            "contextual" => out.push(("calt", 1)),
            "no-contextual" => out.push(("calt", 0)),
            _ => {}
        }
    }
    out
}

/// `font-variant-east-asian` の値を、字体の機能の並びにする。知らない語は読み飛ばす。
fn east_asian_font_features(value: &str) -> Vec<(&'static str, u32)> {
    let mut out = Vec::new();
    for token in value.split_whitespace() {
        match token {
            "jis78" => out.push(("jp78", 1)),
            "jis83" => out.push(("jp83", 1)),
            "jis90" => out.push(("jp90", 1)),
            "jis04" => out.push(("jp04", 1)),
            "simplified" => out.push(("smpl", 1)),
            "traditional" => out.push(("trad", 1)),
            "full-width" => out.push(("fwid", 1)),
            "proportional-width" => out.push(("pwid", 1)),
            "ruby" => out.push(("ruby", 1)),
            _ => {}
        }
    }
    out
}

/// `hyphens` の値。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hyphens {
    /// どこでも切らない（soft hyphen も使わない）。
    None,
    /// 本の soft hyphen の所だけで切る。
    Manual,
    /// 自動でも切る。
    Auto,
}

/// 画像の扱い（`image-orientation` と `image-rendering`）。[`ComputedStyle`] を大きくしない
/// ように、1 バイトにまとめる。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ImageStyle(u8);

impl ImageStyle {
    const AS_STORED: u8 = 1;
    const PIXELATED: u8 = 2;

    /// `image-orientation: none`。画像を、ファイルの向きの情報を使わずに置く。
    pub fn as_stored(self) -> bool {
        self.0 & Self::AS_STORED != 0
    }

    pub(crate) fn set_as_stored(&mut self, on: bool) {
        self.set(Self::AS_STORED, on);
    }

    /// `image-rendering`。
    pub fn rendering(self) -> crate::display::ImageRendering {
        if self.0 & Self::PIXELATED != 0 {
            crate::display::ImageRendering::Pixelated
        } else {
            crate::display::ImageRendering::Auto
        }
    }

    pub(crate) fn set_rendering(&mut self, rendering: crate::display::ImageRendering) {
        self.set(
            Self::PIXELATED,
            rendering == crate::display::ImageRendering::Pixelated,
        );
    }

    fn set(&mut self, bit: u8, on: bool) {
        self.0 = (self.0 & !bit) | (u8::from(on) * bit);
    }
}

/// The `vertical-align` keywords that place a box against its line rather than shift the
/// text off the baseline. The layout uses them for the images that sit in a line.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum BoxAlign {
    #[default]
    Baseline,
    Middle,
    Top,
    Bottom,
}

/// 字の塗りと縁の線（`-webkit-text-fill-color`・`-webkit-text-stroke`・`paint-order`）。どれも継ぐ。
/// `None` の色は `currentColor`。全部が初期値なら持たない（[`ComputedStyle::text_paint`]）。
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct TextPaint {
    pub fill: Option<[u8; 4]>,
    /// 線の太さ（px）。0 は線なし。
    pub width: f32,
    pub color: Option<[u8; 4]>,
    /// `paint-order` で線が塗りより先。
    pub stroke_first: bool,
    /// `::first-line` の指定のとき、ブロックが持つ指定。中の要素が自分で書いた指定と、継いだだけの
    /// 指定を分ける。
    pub base: Option<PaintBase>,
}

/// [`TextPaint::base`]。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PaintBase {
    pub fill: Option<[u8; 4]>,
    pub width: f32,
    pub color: Option<[u8; 4]>,
    pub stroke_first: bool,
}

/// Computed `line-height` other than `normal`. A number is inherited as the factor, so each
/// element multiplies its own font size; a length or a percentage is turned into pixels on the
/// element that declares it, and those pixels are inherited.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum LineHeight {
    /// A factor of the element's own font size.
    Number(f32),
    /// Pixels.
    Px(f32),
}

impl LineHeight {
    /// Factor applied to a font of `font_size` pixels.
    pub(crate) fn ratio(self, font_size: f32) -> f32 {
        match self {
            Self::Number(n) => n,
            Self::Px(px) => px / font_size.max(f32::MIN_POSITIVE),
        }
    }

    /// 行の送りに使う倍率。0 や極端な値で、行が重なりきったりページに入らなくなったりしないように抑える。
    pub(crate) fn used_ratio(self, font_size: f32) -> f32 {
        self.ratio(font_size).clamp(0.5, 10.0)
    }
}

/// `ComputedStyle::width_given` のビット。
pub(crate) const BORDERS_GIVEN: u8 = 0b00_1111;
pub(crate) const OUTLINE_GIVEN: u8 = 0b01_0000;
pub(crate) const COLUMN_RULE_GIVEN: u8 = 0b10_0000;

fn set_given(given: &mut u8, bit: u8, on: bool) {
    if on {
        *given |= bit;
    } else {
        *given &= !bit;
    }
}

/// `font-size-adjust` が使う字体の量。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub(crate) enum AdjustMetric {
    #[default]
    ExHeight,
    CapHeight,
    ChWidth,
    IcWidth,
    IcHeight,
}

/// `font-size-adjust`: 字の大きさを掛け直して、選んだ字体の量（x の高さなど）を
/// `値 × 指定の大きさ` にそろえる。値は 1000 分の 1 単位で持つ。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SizeAdjust {
    /// `u16` を 2 バイトで持ち、型を 3 バイトに収める（`ComputedStyle` を大きくしない）。
    value: [u8; 2],
    pub(crate) metric: AdjustMetric,
}

impl SizeAdjust {
    const OFF: u16 = u16::MAX;
    const FROM_FONT: u16 = u16::MAX - 1;
    pub(crate) const NONE: Self = Self {
        value: Self::OFF.to_ne_bytes(),
        metric: AdjustMetric::ExHeight,
    };

    fn raw(self) -> u16 {
        u16::from_ne_bytes(self.value)
    }

    pub(crate) fn is_none(self) -> bool {
        self.raw() == Self::OFF
    }

    pub(crate) fn is_from_font(self) -> bool {
        self.raw() == Self::FROM_FONT
    }

    /// 数の値。`none` と `from-font` では `None`。
    pub(crate) fn number(self) -> Option<f32> {
        (self.raw() < Self::FROM_FONT).then(|| f32::from(self.raw()) * 1e-3)
    }

    /// 量が同じで、値が `number` のもの。
    pub(crate) fn with_number(self, number: f32) -> Self {
        Self {
            // 65.533 で止まる（残りは印に使う）。
            value: ((number * 1e3).round().min(f32::from(Self::FROM_FONT - 1)) as u16)
                .to_ne_bytes(),
            metric: self.metric,
        }
    }

    /// `none | [ex-height | cap-height | ch-width | ic-width | ic-height]? [from-font | <number>]`。
    pub(crate) fn parse(v: &str) -> Option<Self> {
        let mut tokens = v.split_ascii_whitespace().map(ascii_lower);
        let first = tokens.next()?;
        let metric = match &*first {
            "none" => return tokens.next().is_none().then_some(Self::NONE),
            "ex-height" => Some(AdjustMetric::ExHeight),
            "cap-height" => Some(AdjustMetric::CapHeight),
            "ch-width" => Some(AdjustMetric::ChWidth),
            "ic-width" => Some(AdjustMetric::IcWidth),
            "ic-height" => Some(AdjustMetric::IcHeight),
            _ => None,
        };
        let value = match metric {
            Some(_) => tokens.next()?,
            None => first,
        };
        if tokens.next().is_some() {
            return None;
        }
        let adjust = Self {
            value: Self::FROM_FONT.to_ne_bytes(),
            metric: metric.unwrap_or_default(),
        };
        if &*value == "from-font" {
            return Some(adjust);
        }
        let number: f32 = value.parse().ok()?;
        (number.is_finite() && number >= 0.0).then(|| adjust.with_number(number))
    }
}

/// 行の端の指定（`hanging-punctuation`、`text-indent` の `hanging`・`each-line`）と下線の置き方
/// （`text-underline-position`）を 1 バイトにまとめる。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct EdgeRules(u8);

impl EdgeRules {
    /// 行末の約物を行の外へ出す。
    pub(crate) const HANG_END: u8 = 1;
    /// 最初の行の頭の始め括弧・引用符を行の外へ出す。
    pub(crate) const HANG_FIRST: u8 = 2;
    /// `hanging-punctuation` が決めるビット。
    pub(crate) const HANG: u8 = Self::HANG_END | Self::HANG_FIRST;
    /// 字下げする行と、しない行を入れ替える。
    pub(crate) const INDENT_HANGING: u8 = 4;
    /// 強制改行の後の行も字下げする。
    pub(crate) const INDENT_EACH_LINE: u8 = 8;
    /// `text_indent` が行の長さの割合。行を組むときに解く。
    pub(crate) const INDENT_PERCENT: u8 = 16;
    /// `text-underline-position: under`。長さを字のベースラインでなく箱の下の端から測る。
    pub(crate) const UNDER: u8 = 32;
    /// 縦書きの側線を字の左に置く（`text-underline-position: left`）。
    pub(crate) const UNDER_LEFT: u8 = 64;
    /// `text-underline-position: right`・`under` と書いた。`auto` の言語ごとの側を使わない。
    pub(crate) const UNDER_SET: u8 = 128;
    /// `text-underline-position` が決めるビット。
    pub(crate) const POSITION: u8 = Self::UNDER | Self::UNDER_LEFT | Self::UNDER_SET;

    /// `text-indent` が決めるビット。
    pub(crate) const INDENT: u8 =
        Self::INDENT_HANGING | Self::INDENT_EACH_LINE | Self::INDENT_PERCENT;

    pub(crate) fn has(self, rule: u8) -> bool {
        self.0 & rule != 0
    }

    pub(crate) fn set(&mut self, rule: u8, on: bool) {
        self.0 = if on { self.0 | rule } else { self.0 & !rule };
    }

    /// 下線の置き方のビット。
    pub(crate) fn position(self) -> u8 {
        self.0 & Self::POSITION
    }

    /// `rules` のビットだけを `from` から写す。
    pub(crate) fn copy_from(&mut self, from: Self, rules: u8) {
        self.0 = (self.0 & !rules) | (from.0 & rules);
    }
}

/// 表のセルの中身の、行を積む向きの寄せ。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum CellVAlign {
    /// 指定が無い。表を組むときに、行、行の集まりの順で決め、どれにも無ければ中央。
    #[default]
    Unset,
    Baseline,
    Top,
    Middle,
    Bottom,
}

/// Fully resolved style for one element in context.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct ComputedStyle {
    /// Absolute font size in px.
    pub font_size: f32,
    /// 要素の言語（`xml:lang`・`lang`）が決めた漢字の字形の地域。CSS のプロパティではない。
    /// 親から引き継ぎ、字形の地域を決めない言語（`en` など）や空の `lang` は外側の値のままにする。
    /// `all` でも消えない。`None` は、本の言語・設定の既定・OS の順に決める。
    pub(crate) han: Option<crate::font_order::HanForm>,
    /// 要素の言語（`xml:lang`・`lang`）が決めた、語を分ける辞書の選び方。継ぐ。`None` は、本の言語と
    /// 設定の既定で決める。
    pub(crate) word_lang: Option<WordLang>,
    /// 言語・配色の指定と、画像の寸法の出どころの印。
    pub(crate) flags: CascadeFlags,
    /// First family from `font-family`, if set (generic names kept).
    pub font_family: Option<String>,
    /// 利用者のシートの `font-family`（継ぐ）。本の指定を使わない設定（`override_css_font_family`）
    /// でも、利用者の指定は残すので、本の宣言とは別に覚える。
    pub(crate) user_font_family: Option<std::sync::Arc<String>>,
    pub font_weight: u16,
    pub italic: bool,
    /// RGBA.
    pub color: [u8; 4],
    /// True when some rule (UA/author/inline, inherited included)
    /// explicitly set `color`. Theme colour in non-override mode
    /// only replaces the unset default.
    pub color_set: bool,
    /// `background-color`, when set (not inherited).
    pub background_color: Option<[u8; 4]>,
    /// First-line indent in px, or as a fraction of the line length when
    /// [`EdgeRules::INDENT_PERCENT`] is set.
    /// `None` when no rule sets it (layout applies its default);
    /// explicit `text-indent: 0` is `Some(0.0)`.
    pub text_indent: Option<f32>,
    /// Margins in px, by physical side (logical properties are mapped to
    /// these by the writing mode and direction). Layout takes the block-direction
    /// pair (top/bottom horizontal, right/left vertical-rl) as space between
    /// blocks, and sums the line-direction pair over the elements around a block
    /// as its indent from both ends of the line.
    pub margin_top: f32,
    pub margin_bottom: f32,
    pub margin_left: f32,
    pub margin_right: f32,
    /// 辺ごと（上・右・下・左）の、`margin` が `%` で書かれていたときの値（`1.5%` なら 1.5）。
    /// `%` でない値は `NOT_PERCENT`（負の無限大）、`auto` は `AUTO_MARGIN`（正の無限大）の印。
    /// `margin_*` の px は `%` を字の大きさに対して解くので、行の長さに対する割合が要る
    /// 文字のブロックの float の余白は、ここから決める。公開しない。
    pub(crate) margin_pct: [f32; 4],
    /// 辺ごとに、`margin` が書かれていたか（`0` と書かれたのと、書かれていないのを分ける）。公開しない。
    pub(crate) margin_set: [bool; 4],
    /// 辺ごとに `margin` が `auto` か（1・2・4・8 が上・右・下・左）。塊の画像の寄せに使う。公開しない。
    pub(crate) margin_auto: u8,
    /// 余白（`padding`）を書いた辺のビット（上・右・下・左の順）。表のセルの、書いていない辺の余白は
    /// 字の大きさから決める。
    pub(crate) padding_set: u8,
    /// 辺ごとの、`padding` が `%` で書かれていたときの値の 100 倍（`%` でなければ 0）。`padding_sides`
    /// の px は `%` を字の大きさに対して解くので、組版が包む箱の長さに対する割合に置き換える。
    /// 655.35% で切る。公開しない。
    pub(crate) padding_pct: [u16; 4],
    /// `flex-basis` と列の間の `gap` が `%` だけで書かれていたときの値の 100 倍（ほかは 0）。
    /// px の値は `%` を紙の幅か字の大きさに対して解いているので、組版が入れ物の長さに対する
    /// 割合に置き換える。公開しない。
    pub(crate) basis_pct: u16,
    pub(crate) gap_pct: u16,
    /// `row-gap` の割合。値の形は `gap_pct` と同じ。
    pub(crate) row_gap_pct: u16,
    /// `ruby-position: under`: reading on the left in vertical
    /// writing, below the base in horizontal (Aozora left ruby).
    pub ruby_under: bool,
    /// `line-height`. `None` is `normal` or unset.
    pub line_height: Option<LineHeight>,
    pub text_align: TextAlign,
    /// `text-align` が初期値でない（`start` でない値を書いた所がある）。`th` の既定の中央寄せは、
    /// 親が初期値のときだけ（HTML の決まり）。
    pub(crate) text_align_set: bool,
    pub text_combine_upright: bool,
    /// `text-combine-upright: digits N` の N（2〜4）。`Some` のときは、半角の数字だけで
    /// N 桁以下の文字列だけを縦中横にする。`all`・`horizontal` では `None`（全部を組む）。
    pub text_combine_max_digits: Option<u8>,
    /// 圏点 (`text-emphasis`) is set to something other than `none`.
    pub text_emphasis: bool,
    pub float: Float,
    pub clear: Clear,
    pub width: Option<f32>,
    pub height: Option<f32>,
    /// `width`・`height` が割合の指定か。紙のページの `auto`・`scroll` の箱は、割合の大きさを使わない。
    pub(crate) width_is_percent: bool,
    pub(crate) height_is_percent: bool,
    /// `width`・`height`・`max-width`・`max-height`・`min-width`・`min-height` を `%` で書いた値の
    /// 100 倍（書いていなければ 0）。上の px は `%` をページに対して解くので、表は使う所で解ける
    /// ようにこちらを読む。型を小さく保つための詰め方で、655.35% で切る。
    /// 論理の名前（`inline-size` など）は、px と同じく、宣言を読んだ時点の `writing-mode` で
    /// 向きを決める。
    pub(crate) size_pct: [u16; 6],
    /// `min-width` / `max-width` in px (table cell sizing).
    pub min_width: Option<f32>,
    pub max_width: Option<f32>,
    /// `text-decoration` lines. Inherited here (CSS propagates
    /// decorations to descendants, which inheritance approximates).
    pub underline: bool,
    pub overline: bool,
    pub line_through: bool,
    /// Border width in px (0 = none) and colour (None = text colour).
    pub border_width: f32,
    /// `column-count` (multi-column layout).
    pub column_count: Option<usize>,
    /// `column-width` in px.
    pub column_width: Option<f32>,
    /// `column-gap` in px.
    pub column_gap: Option<f32>,
    /// `hyphens`（継ぐ）。`None` は CSS が何も言っていないことで、切るかはアプリの設定
    /// （`LayoutSettings::hyphenation`）が決める。
    pub hyphens: Option<Hyphens>,
    /// `letter-spacing` in px (inherited).
    pub letter_spacing: f32,
    /// `display: none`: element and descendants are not laid out.
    pub display_none: bool,
    /// `visibility: hidden/collapse`: not painted (space is
    /// collapsed in this core; see coverage doc).
    pub visibility_hidden: bool,
    /// `opacity` 0.0..=1.0, multiplies painted alpha.
    pub opacity: f32,
    pub text_transform: TextTransform,
    pub white_space: WhiteSpace,
    /// `word-break: break-all` / `overflow-wrap: anywhere`.
    pub break_all: bool,
    /// `word-break: keep-all`。
    pub keep_all: bool,
    /// `vertical-align: super/sub` as a baseline shift ratio
    /// of the font size (positive raises, horizontal writing).
    pub baseline_shift: f32,
    /// この要素の `vertical-align` だけが決めたずれ（字の大きさに対する比）。継がない。`baseline_shift` は、
    /// 行内の祖先のずれを足した後の値になる。
    pub(crate) own_shift: f32,
    /// 表のセルと行の `vertical-align`（`super`・`sub` は `baseline_shift`）。
    pub(crate) cell_valign: CellVAlign,
    /// `list-style-type` value as written, lowercased.
    pub list_style_type: Option<String>,
    /// `page-break-before/after: always` / `break-*: page`.
    pub page_break_before: bool,
    pub page_break_after: bool,
    /// `break-after: avoid` / `page-break-after: avoid`: keep this block on the
    /// same page as the start of the next one. The UA sheet gives headings this.
    pub break_after_avoid: bool,
    /// `break-inside: avoid` / `page-break-inside: avoid`.
    pub break_inside_avoid: bool,
    /// `direction: rtl`.
    pub direction_rtl: bool,
    /// `image-orientation` と `image-rendering`。
    pub images: ImageStyle,
    /// `font-variant: small-caps` (approximated by uppercase).
    pub small_caps: bool,
    pub min_height: Option<f32>,
    pub max_height: Option<f32>,
    /// `border-radius` in px (uniform corners).
    pub border_radius: f32,
    /// `text-decoration-style`: solid/dashed/dotted/double/wavy.
    pub decoration_style: Option<DecorationStyle>,
    /// `object-fit` for images: contain/cover/fill/none.
    pub object_fit: Option<ObjectFit>,
    /// `writing-mode` declared on this element, when it differs
    /// from the book flow (recorded; per-element flow switching
    /// inside a block is approximated, see coverage doc).
    pub writing_mode: Option<ElementWritingMode>,
    /// `text-orientation: upright/sideways` in vertical text.
    pub text_orientation: Option<TextOrientation>,
    pub display: Display,
    pub flex_direction: FlexDirection,
    pub flex_wrap: bool,
    pub justify_content: JustifyContent,
    pub align_items: AlignItems,
    /// `gap` as (row gap, column gap) in px.
    pub gap: (f32, f32),
    pub flex_grow: f32,
    pub flex_shrink: f32,
    /// `flex-basis` in px (`auto`/`content` = None).
    pub flex_basis: Option<f32>,
    pub order: i32,
    pub align_self: Option<AlignItems>,
    pub grid_template_columns: Vec<TrackSize>,
    pub grid_template_rows: Vec<TrackSize>,
    /// `grid-column: span n` / `grid-row: span n` (1 = default).
    pub grid_column_span: usize,
    pub grid_row_span: usize,
    /// `visibility: collapse` (space removed, unlike `hidden`
    /// which keeps its box).
    pub visibility_collapse: bool,
    /// `content-visibility: hidden`: the element's contents are not laid out, searched or spoken.
    /// Always `false` on a box the property does not apply to (inline boxes, table rows).
    /// Not inherited; the elements inside are `display_none`.
    pub content_hidden: bool,
    /// `font-variant-caps: all-small-caps` (lowercase letters
    /// also become small capitals).
    pub all_small_caps: bool,
    /// `object-position` as (x%, y%) fractions 0..=1.
    pub(crate) object_position: BoxPosition,
    /// `border-radius` per corner (TL, TR, BR, BL) in px.
    pub border_radii: [f32; 4],
    /// `text-decoration-color`, when set.
    pub decoration_color: Option<[u8; 4]>,
    /// `text-decoration-thickness` in px, when set.
    pub decoration_thickness: Option<f32>,
    /// Custom properties (`--name`) in scope, inherited.
    pub custom_properties: Vec<(String, String)>,
    /// `content` raw value (generated content).
    pub content: Option<String>,
    pub position: Position,
    /// top/right/bottom/left offsets in px.
    pub inset: [Option<f32>; 4],
    pub z_index: i32,
    /// `z-index` が `auto`（初期値）。位置指定の箱でも、重なりの文脈を作らない。
    pub(crate) z_index_auto: bool,
    pub transform: Vec<TransformFn>,
    /// transform-origin as (x fraction, y fraction, x px, y px).
    pub transform_origin: (f32, f32, f32, f32),
    pub box_shadow: Vec<Shadow>,
    pub text_shadow: Vec<Shadow>,
    /// 字の塗りと線。[`ComputedStyle::text_paint`] で読む。
    pub(crate) text_paint: Option<Arc<TextPaint>>,
    /// 重ねた背景の絵と、その置き方。背景の絵を書かない要素は `None`。
    pub(crate) backgrounds: Option<Arc<Backgrounds>>,
    /// `clip-path` の円と楕円の中心が「割合 + 長さ」のときの長さ。箱の大きさが決まってから足す。
    pub(crate) clip_center_px: (f32, f32),
    pub outline_width: f32,
    pub outline_color: Option<[u8; 4]>,
    pub outline_style: Option<LineStyle>,
    pub outline_offset: f32,
    pub border_image_gradient: Option<Box<Gradient>>,
    pub border_image_source: Option<String>,
    /// `border-image-slice` (top/right/bottom/left).
    pub(crate) border_image_slice: [BorderImageSlice; 4],
    /// `border-image-repeat` keyword.
    pub border_image_repeat: BorderImageRepeat,
    /// `border-image-width`・`border-image-outset`。どちらも書かない要素は `None`。
    pub(crate) border_image_box: Option<Box<BorderImageBox>>,
    pub filter: Vec<FilterFn>,
    pub backdrop_filter: Vec<FilterFn>,
    pub mix_blend_mode: Option<BlendKeyword>,
    pub isolation: bool,
    /// `box-decoration-break: clone`。切れた箱の背景を、片ごとに置く。
    pub(crate) decoration_clone: bool,
    pub clip_path: Option<ClipPath>,
    pub mask_image: Option<String>,
    pub mask_gradient: Option<Box<Gradient>>,
    /// `mask-mode: luminance`: hide by brightness times opacity, not by opacity.
    pub mask_luminance: bool,
    /// padding-top/right/bottom/left in px.
    pub padding_sides: [f32; 4],
    /// border widths top/right/bottom/left in px.
    pub border_widths: [f32; 4],
    pub border_colors: [Option<[u8; 4]>; 4],
    pub border_styles: [Option<LineStyle>; 4],
    pub box_sizing: BoxSizing,
    pub overflow_x: Overflow,
    pub overflow_y: Overflow,
    pub aspect_ratio: Option<f32>,
    pub text_overflow: TextOverflow,
    pub line_break: LineBreak,
    pub text_justify: TextJustify,
    pub text_align_last: Option<TextAlign>,
    pub edges: EdgeRules,
    pub overflow_wrap: OverflowWrap,
    pub word_spacing: f32,
    pub font_variant_numeric: Vec<(&'static str, u32)>,
    pub font_variant_ligatures: Vec<(&'static str, u32)>,
    pub font_variant_position: FontVariantPosition,
    pub font_variant_east_asian: Vec<(&'static str, u32)>,
    pub font_variant_alternates: Box<str>,
    pub font_feature_settings: Vec<(String, u32)>,
    pub font_kerning: FontKerning,
    /// `font-stretch` as a percentage (100 = normal).
    pub font_stretch: f32,
    pub font_variation_settings: Vec<(String, f32)>,
    pub quotes: Vec<(String, String)>,
    pub counter_reset: Vec<(String, i32)>,
    pub counter_increment: Vec<(String, i32)>,
    pub counter_set: Vec<(String, i32)>,
    pub unicode_bidi: UnicodeBidi,
    pub caption_side: CaptionSide,
    pub empty_cells: EmptyCells,
    pub table_layout: TableLayout,
    pub border_collapse: bool,
    pub border_spacing: (f32, f32),
    pub align_content: Option<JustifyContent>,
    pub justify_items: ItemAlignment,
    pub justify_self: ItemAlignment,
    pub grid_auto_flow: GridAutoFlow,
    pub grid_area: Option<String>,
    pub grid_template_areas: Vec<Vec<String>>,
    pub grid_column_start: Option<i32>,
    pub grid_column_end: Option<i32>,
    pub grid_row_start: Option<i32>,
    pub grid_row_end: Option<i32>,
    pub grid_auto_columns: Vec<TrackSize>,
    pub grid_auto_rows: Vec<TrackSize>,
    pub list_style_position: ListStylePosition,
    pub list_style_image: Option<String>,
    pub ruby_align: RubyAlign,
    /// `text-underline-offset` の px。`auto` は [`AUTO_UNDERLINE_OFFSET`]。
    pub text_underline_offset: f32,
    /// `font-size-adjust`。
    pub font_size_adjust: SizeAdjust,
    /// 継いだ `from-font` の数を量る字体（指定した要素のもの）。指定した要素自身では `None`。
    pub(crate) from_font_face: Option<std::sync::Arc<FromFontFace>>,
    pub accent_color: Option<[u8; 4]>,
    pub caret_color: Option<[u8; 4]>,
    /// `text-emphasis-style` mark character (圏点の字形).
    pub emphasis_mark: Option<String>,
    /// `text-emphasis-color` (None = text colour).
    pub emphasis_color: Option<[u8; 4]>,
    /// `text-emphasis-position: under/left` (mark on the
    /// under side instead of over/right).
    pub emphasis_under: bool,
    /// `orphans` / `widows` minimum lines kept with the
    /// previous/next page (inherited, default 2).
    pub orphans: u8,
    pub widows: u8,
    /// `tab-size` in spaces (inherited, default 8).
    pub tab_size: f32,
    /// `text-spacing-trim`: normal/trim-start/space-all/
    /// space-first/trim-all (inherited).
    pub text_spacing_trim: TextSpacingTrim,
    /// `text-autospace`: normal/no-autospace/ideograph-alpha/
    /// ideograph-numeric (inherited).
    pub text_autospace: TextAutospace,
    /// `ruby-merge`: whether the readings of one `ruby` are set pair by
    /// pair or as one (inherited).
    pub ruby_merge: RubyMerge,
    /// `ruby-overhang`: auto/none (inherited).
    pub ruby_overhang: RubyOverhang,
    /// `initial-letter` size in lines, when set.
    pub initial_letter: Option<f32>,
    /// `column-span: all`.
    pub column_span_all: bool,
    /// `column-rule` width px and colour.
    pub column_rule: Option<(f32, Option<[u8; 4]>)>,
    /// `column-rule-style`。`None` は指定が無いことで、実線で引く。公開しない。
    pub(crate) column_rule_style: Option<LineStyle>,
    /// 線の幅を書いたか（書いていなければ、線を引く時に `medium` にする）。
    /// 辺 4 つ（ビット 0〜3）、`outline`、`column-rule` の順に 1 ビットずつ。
    pub(crate) width_given: u8,
    /// `hyphenate-character` string, when set.
    pub hyphenate_character: Option<String>,
    /// `hyphenate-limit-chars`: (word, before, after).
    pub hyphenate_limit_chars: (u8, u8, u8),
    /// `hyphenate-limit-lines`。ハイフンで終わる行が続いてよい数。
    pub hyphenate_limit_lines: u8,
    /// `text-wrap-mode` / `text-wrap-style` / `text-wrap`
    /// keywords (inherited): nowrap/balance/pretty/stable.
    pub text_wrap: TextWrap,
    /// `break-before/after: recto/verso/column` (page parity
    /// and column breaks beyond plain page breaks).
    pub break_before_parity: Option<PageParity>,
    pub break_after_parity: Option<PageParity>,
    pub break_before_column: bool,
    pub break_after_column: bool,
    /// Named page (`page: name`), matched against `@page name`.
    pub page_name: Option<String>,
}

/// 流し込みの途中の状態をスレッドの間で渡せるように、指定した値は `Send + Sync` に保つ。
const _: () = {
    const fn send_sync<T: Send + Sync>() {}
    send_sync::<ComputedStyle>();
};

impl Default for ComputedStyle {
    fn default() -> Self {
        Self {
            font_size: 16.0,
            han: None,
            word_lang: None,
            flags: CascadeFlags::default(),
            font_family: None,
            user_font_family: None,
            font_weight: 400,
            italic: false,
            color: [0, 0, 0, 255],
            color_set: false,
            background_color: None,
            text_indent: None,
            margin_top: 0.0,
            margin_bottom: 0.0,
            margin_left: 0.0,
            margin_right: 0.0,
            margin_pct: [NOT_PERCENT; 4],
            size_pct: [0; 6],
            margin_set: [false; 4],
            margin_auto: 0,
            padding_set: 0,
            padding_pct: [0; 4],
            basis_pct: 0,
            gap_pct: 0,
            row_gap_pct: 0,
            ruby_under: false,
            line_height: None,
            text_align: TextAlign::Justify,
            text_align_set: false,
            text_combine_upright: false,
            text_combine_max_digits: None,
            text_emphasis: false,
            float: Float::None,
            clear: Clear::None,
            width: None,
            height: None,
            width_is_percent: false,
            height_is_percent: false,
            min_width: None,
            max_width: None,
            underline: false,
            overline: false,
            line_through: false,
            border_width: 0.0,
            column_count: None,
            column_width: None,
            column_gap: None,
            hyphens: None,
            letter_spacing: 0.0,
            display_none: false,
            visibility_hidden: false,
            opacity: 1.0,
            text_transform: TextTransform::None,
            white_space: WhiteSpace::Normal,
            break_all: false,
            keep_all: false,
            baseline_shift: 0.0,
            own_shift: 0.0,
            cell_valign: CellVAlign::Unset,
            list_style_type: None,
            page_break_before: false,
            page_break_after: false,
            break_after_avoid: false,
            break_inside_avoid: false,
            direction_rtl: false,
            images: ImageStyle::default(),
            small_caps: false,
            min_height: None,
            max_height: None,
            border_radius: 0.0,
            decoration_style: None,
            object_fit: None,
            writing_mode: None,
            text_orientation: None,
            display: Display::Block,
            flex_direction: FlexDirection::Row,
            flex_wrap: false,
            justify_content: JustifyContent::Start,
            align_items: AlignItems::Stretch,
            gap: (0.0, 0.0),
            flex_grow: 0.0,
            flex_shrink: 1.0,
            flex_basis: None,
            order: 0,
            align_self: None,
            grid_template_columns: Vec::new(),
            grid_template_rows: Vec::new(),
            grid_column_span: 1,
            grid_row_span: 1,
            visibility_collapse: false,
            content_hidden: false,
            all_small_caps: false,
            object_position: BoxPosition::CENTER,
            border_radii: [0.0; 4],
            decoration_color: None,
            decoration_thickness: None,
            custom_properties: Vec::new(),
            content: None,
            position: Position::Static,
            inset: [None; 4],
            z_index: 0,
            z_index_auto: true,
            transform: Vec::new(),
            transform_origin: (0.5, 0.5, 0.0, 0.0),
            box_shadow: Vec::new(),
            text_shadow: Vec::new(),
            text_paint: None,
            backgrounds: None,
            clip_center_px: (0.0, 0.0),
            outline_width: 0.0,
            outline_color: None,
            outline_style: None,
            outline_offset: 0.0,
            border_image_gradient: None,
            border_image_source: None,
            border_image_slice: INITIAL_BORDER_IMAGE_SLICE,
            border_image_repeat: BorderImageRepeat::Stretch,
            border_image_box: None,
            filter: Vec::new(),
            backdrop_filter: Vec::new(),
            mix_blend_mode: None,
            isolation: false,
            decoration_clone: false,
            clip_path: None,
            mask_image: None,
            mask_gradient: None,
            mask_luminance: false,
            // 宣言の無い辺は負の 0（値は 0 と同じ）。表のセルは、この辺に既定の余白を取る。
            padding_sides: [0.0; 4],
            border_widths: [0.0; 4],
            border_colors: [None; 4],
            border_styles: [None; 4],
            box_sizing: BoxSizing::ContentBox,
            overflow_x: Overflow::Visible,
            overflow_y: Overflow::Visible,
            aspect_ratio: None,
            text_overflow: TextOverflow::Clip,
            line_break: LineBreak::Auto,
            text_justify: TextJustify::Auto,
            text_align_last: None,
            edges: EdgeRules::default(),
            overflow_wrap: OverflowWrap::Normal,
            word_spacing: 0.0,
            font_variant_numeric: Vec::new(),
            font_variant_ligatures: Vec::new(),
            font_variant_position: FontVariantPosition::Normal,
            font_variant_east_asian: Vec::new(),
            font_variant_alternates: Box::default(),
            font_feature_settings: Vec::new(),
            font_kerning: FontKerning::Auto,
            font_stretch: 100.0,
            font_variation_settings: Vec::new(),
            quotes: Vec::new(),
            counter_reset: Vec::new(),
            counter_increment: Vec::new(),
            counter_set: Vec::new(),
            unicode_bidi: UnicodeBidi::Normal,
            caption_side: CaptionSide::Top,
            empty_cells: EmptyCells::Show,
            table_layout: TableLayout::Auto,
            border_collapse: false,
            border_spacing: (0.0, 0.0),
            align_content: None,
            justify_items: ItemAlignment::Stretch,
            justify_self: ItemAlignment::Auto,
            grid_auto_flow: GridAutoFlow::default(),
            grid_area: None,
            grid_template_areas: Vec::new(),
            grid_column_start: None,
            grid_column_end: None,
            grid_row_start: None,
            grid_row_end: None,
            grid_auto_columns: Vec::new(),
            grid_auto_rows: Vec::new(),
            list_style_position: ListStylePosition::Outside,
            list_style_image: None,
            ruby_align: RubyAlign::SpaceAround,
            text_underline_offset: AUTO_UNDERLINE_OFFSET,
            font_size_adjust: SizeAdjust::NONE,
            from_font_face: None,
            accent_color: None,
            caret_color: None,
            emphasis_mark: None,
            emphasis_color: None,
            emphasis_under: false,
            orphans: 2,
            widows: 2,
            tab_size: 8.0,
            text_spacing_trim: TextSpacingTrim::Normal,
            text_autospace: TextAutospace::Normal,
            ruby_merge: RubyMerge::Separate,
            ruby_overhang: RubyOverhang::Auto,
            initial_letter: None,
            column_span_all: false,
            column_rule: None,
            column_rule_style: None,
            width_given: 0,
            hyphenate_character: None,
            hyphenate_limit_chars: (5, 2, 2),
            hyphenate_limit_lines: NO_HYPHEN_LIMIT,
            text_wrap: TextWrap::Wrap,
            break_before_parity: None,
            break_after_parity: None,
            break_before_column: false,
            break_after_column: false,
            page_name: None,
        }
    }
}

/// Context for resolving relative lengths.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct ResolveContext<'w> {
    /// Settings base font size: the CSS `medium`, and what the root element's `em` and `%` follow.
    pub root_font_size: f32,
    /// What `rem` is: the font size of the root element (`html`), which is the settings font size
    /// with the book's `html { font-size }` applied. Equal to `root_font_size` when the book does not
    /// set one.
    pub rem_font_size: f32,
    pub page_width: f32,
    pub page_height: f32,
    /// The largest font size (and line pitch) a style can ask for. It is the
    /// larger side of the page the reader asked for, which is not always
    /// `page_width` / `page_height`: a scroll lays out on a strip that is 2M px
    /// long on one axis, and the cap must not follow the strip.
    pub font_size_cap: f32,
    /// Line-height ratio for `lh` units (the element's own
    /// computed line-height when known, else the book pitch
    /// ratio). `rlh` uses `root_line_height`.
    pub line_height: f32,
    pub root_line_height: f32,
    /// 字に付く絶対の長さ（`font-size`・`line-height`・`text-indent`・`letter-spacing`・
    /// `word-spacing` の px・pt など）に掛ける倍率。設定の字の大きさ（CSS の `medium`）を 16 で割った値。
    pub abs_scale: f32,
    /// `prefers-color-scheme` の答え。
    pub color_scheme: crate::ColorScheme,
    /// セレクタの照合に使える残りの仕事量（[`MAX_MATCH_WORK_PER_CHAPTER`]）。組版の 1 回ごとに
    /// 持つ。`None` は上限なし。
    pub match_work: Option<&'w Cell<u64>>,
    /// 組版 1 回の間の `@media` の答えの控え。`None` は毎回評価する。
    pub(crate) media_answers: Option<&'w MediaAnswers>,
    /// 設定が本の向きを上書きして組むときの、組む向き（縦書きなら `true`）。本の向きで組むときは
    /// `None` で、何も読み替えない。
    pub(crate) forced_vertical: Option<bool>,
    /// 設定が指定した向き（縦書きなら `true`）。本の向きと同じでも入る。`Some` の間は、利用者の
    /// `writing-mode` を読まない。
    pub(crate) setting_vertical: Option<bool>,
    /// 根も要素も向きを書いていない指定を、縦書きとして読むか。本の向きで組むときは本の向き。
    /// 上書きして組むときは、本が縦書きなのを CSS の字面でなく本の情報（ページの進む向きなど）で
    /// 決めたときだけ `true`。
    pub(crate) unmarked_vertical: bool,
    /// 回す要素の長さを解いている。`page_width` と `page_height` は入れ替えてある。
    pub(crate) turned: bool,
}

/// 行の始まりの側の余白（引用は行の頭と終わり）は、論理の名前で書いて、縦組みは上と下、右から左の
/// 横組みは右と左に入れる。
///
/// リストの余白は 1em。行頭の印は、項目の行の先頭の字（1em ほど）として置くので、項目の本文は
/// 行の始まりから 2em の所で始まる。印を余白の中に出すようにするときに 2em にすると、本文の始まりは
/// 同じ所のままになる。
const UA_CSS: &str = "
h1, h2, h3, h4, h5, h6, doctitle, covertitle, bridgehead { break-after: avoid; }
h1, doctitle, covertitle { font-size: 1.5em; font-weight: bold; }
bridgehead { font-size: 1.3em; font-weight: bold; }
h2 { font-size: 1.3em; font-weight: bold; }
h3 { font-size: 1.15em; font-weight: bold; }
h4, h5, h6 { font-size: 1.05em; font-weight: bold; }
b, strong { font-weight: bold; }
i, em { font-style: italic; }
a { color: #0645ad; }
ruby rt { font-size: 50%; }
table { border-spacing: 2px; box-sizing: border-box; }
u, ins { text-decoration: underline; }
s, del, strike { text-decoration: line-through; }
table { display: table; }
thead { display: table-header-group; }
tbody { display: table-row-group; }
tfoot { display: table-footer-group; }
tr { display: table-row; }
td, th { display: table-cell; }
caption { display: table-caption; }
col { display: table-column; }
colgroup { display: table-column-group; }
th { font-weight: bold; text-align: -internal-center; }
td, th { padding: 0.22em; }
small { font-size: 0.8em; }
center { text-align: center; }
img { display: inline; }
big { font-size: larger; }
font[size=\"0\"], font[size=\"1\"], font[size=\"-2\"], font[size=\"-3\"], font[size=\"-4\"], font[size=\"-5\"], font[size=\"-6\"], font[size=\"-7\"] { font-size: x-small; }
font[size=\"2\"], font[size=\"-1\"] { font-size: small; }
font[size=\"3\"] { font-size: medium; }
font[size=\"4\"], font[size=\"+1\"] { font-size: large; }
font[size=\"5\"], font[size=\"+2\"] { font-size: x-large; }
font[size=\"6\"], font[size=\"+3\"] { font-size: xx-large; }
font[size=\"7\"], font[size=\"+4\"], font[size=\"+5\"], font[size=\"+6\"], font[size=\"+7\"] { font-size: xxx-large; }
mark { background-color: #fff3a3; }
code, kbd, samp, var { font-family: monospace; }
dfn, cite { font-style: italic; }
abbr { text-decoration: underline; }
figcaption, caption { font-size: 0.9em; text-align: center; }
summary { font-weight: bold; }
pre { white-space: pre-wrap; font-family: monospace; text-align: start; }
hr { border-top: 1px solid; }
blockquote { margin-inline: 1em; }
ul, ol, menu, dir { padding-inline-start: 1em; }
dd { margin-inline-start: 2em; }
sub { font-size: 0.7em; vertical-align: sub; }
sup { font-size: 0.7em; vertical-align: super; }
[hidden] { display: none; }
template, rp { display: none; }
[dir=\"rtl\" i] { direction: rtl; }
[dir=\"ltr\" i] { direction: ltr; }
bdi, bdo { unicode-bidi: isolate; }
bdo[dir=\"rtl\" i] { unicode-bidi: bidi-override; }
";

/// 紙の版面（固定レイアウトの字のページ）で足す、ブラウザの既定の余白と見出しの大きさ。
/// 流し込みの本は、読むための組み方を持つので足さない。
const PAPER_UA_CSS: &str = "
body { margin: 8px; }
p, pre { margin-top: 1em; margin-bottom: 1em; }
h1 { font-size: 2em; margin-top: 0.67em; margin-bottom: 0.67em; }
h2 { font-size: 1.5em; margin-top: 0.83em; margin-bottom: 0.83em; }
h3 { font-size: 1.17em; margin-top: 1em; margin-bottom: 1em; }
h4 { font-size: 1em; margin-top: 1.33em; margin-bottom: 1.33em; }
h5 { font-size: 0.83em; margin-top: 1.67em; margin-bottom: 1.67em; }
h6 { font-size: 0.67em; margin-top: 2.33em; margin-bottom: 2.33em; }
";

/// Stylesheet resource caps (untrusted input): rule/selector/
/// declaration counts bound cascade cost, which is paid per
/// distinct element context. Legitimate book CSS is orders of
/// magnitude below these.
pub(crate) const MAX_CSS_BYTES: usize = 4 * 1024 * 1024;
const MAX_RULES: usize = 10_000;
const MAX_SELECTORS_PER_RULE: usize = 4096;
/// 1 枚のシートの規則が持つセレクタの合計の上限。入れ子で分け合う並びは、規則ごとに数える。
const MAX_SELECTORS_PER_SHEET: usize = MAX_RULES * 64;
const MAX_SELECTOR_PARTS: usize = 32;
/// `:not(:is(:has(…)))` のように括弧でくるむ入れ子の深さの上限。
/// 解析も照合も入れ子の深さだけ再帰するので、上限が無いと
/// 数 KB の CSS でスタックがあふれて落ちる（`catch_unwind` では受けられない）。
const MAX_SELECTOR_NESTING: usize = 16;
/// 入れ子で親を書き写したときの字の合計の上限。元の CSS の 1 バイトに当てる量と、短い CSS の分。
/// 80〜150 バイトの親の下に 20 バイトほどの子の規則が並ぶ CSS は、字が 4〜8 倍になる。
/// その倍を当てて、手で書く CSS の規則は落とさない。
const NESTING_PER_SOURCE_BYTE: usize = 16;
const NESTING_FLOOR: usize = 64 * 1024;
const MAX_DECLS_PER_RULE: usize = 4096;
const MAX_FONT_FACES: usize = 1024;

/// Parser context carried into nested rules / at-rules.
#[derive(Debug, Clone, Default)]
struct ParseCtx {
    conditions: Arc<[Condition]>,
    layer: Option<usize>,
    layer_name: Option<Arc<str>>,
    scope: Option<Arc<ScopeCond>>,
    /// Enclosing style rule's selectors (CSS nesting).
    parent: Option<Arc<NestParent>>,
    /// 規則の文を集める読み直しだけが持つ。
    collect: Option<Arc<explain::Collecting>>,
}

impl ParseCtx {
    /// `condition` を足した、中の規則の文脈。
    fn under(&self, condition: Condition) -> Self {
        let mut inner = self.clone();
        inner.conditions = self.conditions.iter().cloned().chain([condition]).collect();
        inner
    }
}

/// `@media`・`@container` の問い合わせの字の長さの上限。答えの控えが組版ごとに
/// 読み直すので、手で書く長さを大きく超える物は読まない。
const MAX_QUERY_BYTES: usize = 4 * 1024;

/// `@layer` の名前（親の名前を足した全体）の長さの上限。超える層は、名前の無い層にする。
const MAX_LAYER_NAME_BYTES: usize = 1024;

/// CSS 1 本の `@layer` の数の上限。
const MAX_LAYERS: usize = 256;

/// 上限を超える問い合わせは読まず、当てはまらない条件にする。
fn media_condition(query: &str) -> Condition {
    static NEXT_ID: AtomicU64 = AtomicU64::new(0);
    if query.len() > MAX_QUERY_BYTES {
        Condition::Supports(false)
    } else {
        Condition::Media(Arc::new(MediaQuery {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            text: query.trim().to_ascii_lowercase().into(),
        }))
    }
}

/// Split a rule body into bare declarations and nested rule
/// chunks (prelude, body). Declaration values containing
/// braces inside strings/parens/brackets are kept whole.
fn split_nested_body(body: &str) -> (String, Vec<(&str, &str)>) {
    let mut decls = String::new();
    let mut chunks = Vec::new();
    let mut rest = body;
    loop {
        // Find the first top-level ';' or '{'.
        let mut depth = 0i32;
        let mut quote: Option<char> = None;
        let mut prev = '\0';
        let mut boundary: Option<(usize, char)> = None;
        for (i, c) in rest.char_indices() {
            if let Some(q) = quote {
                if c == q && prev != '\\' {
                    quote = None;
                }
            } else if c == '"' || c == '\'' {
                quote = Some(c);
            } else if c == '(' || c == '[' {
                depth += 1;
            } else if c == ')' || c == ']' {
                depth -= 1;
            } else if depth == 0 && (c == ';' || c == '{') {
                boundary = Some((i, c));
                break;
            }
            prev = c;
        }
        match boundary {
            None => {
                if rest.contains(':') {
                    decls.push_str(rest);
                }
                break;
            }
            Some((i, ';')) => {
                decls.push_str(&rest[..=i]);
                rest = &rest[i + 1..];
            }
            Some((i, _)) => {
                let prelude = rest[..i].trim();
                match take_balanced(&rest[i + 1..]) {
                    Some((inner, after)) => {
                        if !prelude.is_empty() && chunks.len() < MAX_RULES {
                            chunks.push((prelude, inner));
                        }
                        rest = after;
                    }
                    None => break,
                }
            }
        }
    }
    (decls, chunks)
}

thread_local! {
    /// 規則ごとのセレクタの上限で、何かを落としたか。規則を読む所が、読む前に戻して読んだ後に見る。
    static SELECTOR_PAST_LIMIT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn note_selector_past_limit() {
    SELECTOR_PAST_LIMIT.set(true);
}

/// 規則の前書きを、セレクタの並びにする。
fn parse_rule_selectors(prelude: &str) -> Arc<[Selector]> {
    let parts = split_top_level(prelude, ',');
    if parts.len() > MAX_SELECTORS_PER_RULE {
        note_selector_past_limit();
    }
    // 残す列は、初めから要る大きさで確保する（あとで縮めると、規則ごとに確保し直す）。
    let mut selectors = Vec::with_capacity(parts.len().min(MAX_SELECTORS_PER_RULE));
    selectors.extend(
        parts
            .iter()
            .take(MAX_SELECTORS_PER_RULE)
            .filter_map(|s| parse_selector(s.trim(), None)),
    );
    selectors.into()
}

/// 入れ子の規則の前書きを読む。`&` は親のセレクタを指し、`&` の無いセレクタは親の子孫
/// （`>` などで始まるものは、その結合子の相手）になる。返す深さは、親を書き写したときの括弧の深さ。
fn parse_nested_selectors(parent: &Arc<NestParent>, prelude: &str) -> (Arc<[Selector]>, usize) {
    let mut selectors = Vec::new();
    let mut deepest = 0;
    let parts = split_top_level(prelude, ',');
    if parts.len() > MAX_SELECTORS_PER_RULE {
        note_selector_past_limit();
    }
    for part in parts.iter().take(MAX_SELECTORS_PER_RULE) {
        let part = part.trim();
        let depth = parent.depth + 1 + paren_depth(part);
        if depth > MAX_SELECTOR_NESTING {
            note_selector_past_limit();
            continue;
        }
        let selector = if has_nesting_selector(part) {
            parse_selector(part, Some(parent))
        } else {
            parse_relative_selector(parent, part)
        };
        if let Some(selector) = selector {
            selectors.push(selector);
            deepest = deepest.max(depth);
        }
    }
    (selectors.into(), deepest)
}

/// `&` の無い入れ子のセレクタ。親を指す複合セレクタを前に置く。
fn parse_relative_selector(parent: &Arc<NestParent>, part: &str) -> Option<Selector> {
    let (combinator, rest) = split_leading_combinator(part);
    let inner = parse_selector(rest, Some(parent))?;
    if inner.parts.len() >= MAX_SELECTOR_PARTS {
        note_selector_past_limit();
        return None;
    }
    let mut pseudos = Vec::with_capacity(1);
    push_nesting_selector(&mut pseudos, Some(parent));
    let first = Compound {
        rare: Some(Box::new(RareCompound {
            pseudos,
            ..RareCompound::default()
        })),
        ..Compound::default()
    };
    let mut parts = Vec::with_capacity(inner.parts.len() + 1);
    parts.push((None, first));
    parts.extend(inner.parts.into_vec());
    parts[1].0 = Some(combinator.unwrap_or(Combinator::Descendant));
    let (a, b, c) = inner.specificity;
    let (x, y, z) = parent.specificity;
    Some(Selector {
        parts: parts.into_boxed_slice(),
        specificity: (
            a.saturating_add(x),
            b.saturating_add(y),
            c.saturating_add(z),
        ),
    })
}

/// 先頭の結合子と、その後ろ。
fn split_leading_combinator(part: &str) -> (Option<Combinator>, &str) {
    let combinator = match part.as_bytes().first() {
        Some(b'>') => Combinator::Child,
        Some(b'+') => Combinator::Adjacent,
        Some(b'~') => Combinator::Sibling,
        _ => return (None, part),
    };
    (Some(combinator), part[1..].trim())
}

/// 引用符の外に `&` があるか。
fn has_nesting_selector(s: &str) -> bool {
    let mut quote = None;
    let mut prev = '\0';
    for c in s.chars() {
        match quote {
            Some(q) if c == q && prev != '\\' => quote = None,
            Some(_) => {}
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c == '&' => return true,
            None => {}
        }
        prev = c;
    }
    false
}

/// 親のセレクタを子に書き写したときの字の長さ（バイト）の上からの見積もり。`,` で区切った
/// それぞれに、`&` の数（無ければ 1）だけ親が入る。
fn nested_selector_len(parent_len: usize, nested: &str) -> usize {
    let each = parent_len.saturating_add(":is() , ".len());
    let places = split_top_level(nested, ',')
        .iter()
        .map(|part| part.matches('&').count().max(1))
        .sum::<usize>();
    nested.len().saturating_add(places.saturating_mul(each))
}

/// Parse an `@scope` prelude: `(<root>) to (<limit>)`, either
/// part optional.
fn parse_scope_prelude(prelude: &str) -> (Vec<Selector>, Vec<Selector>) {
    let prelude = prelude.trim();
    let mut root = Vec::new();
    let mut limit = Vec::new();
    let mut rest = prelude;
    // Root: a parenthesised selector list, or a bare selector
    // up to ` to `.
    if let Some(stripped) = rest.strip_prefix('(') {
        if let Some(end) = matching_paren(stripped) {
            root = parse_selector_list(&stripped[..end], None);
            rest = stripped[end + 1..].trim();
        }
    } else if !rest.is_empty() {
        let (sel, tail) = match rest.split_once(" to ") {
            Some((sel, tail)) => (sel, Some(tail)),
            None => (rest, None),
        };
        root = parse_selector_list(sel.trim(), None);
        rest = tail.map(|t| t.trim()).unwrap_or("");
        if tail.is_some() {
            // rest is the limit part, handled below.
            let limit_text = rest
                .strip_prefix('(')
                .and_then(|t| matching_paren(t).map(|end| &t[..end]))
                .unwrap_or(rest);
            limit = parse_selector_list(limit_text.trim(), None);
            return (root, limit);
        }
        return (root, limit);
    }
    if let Some(tail) = rest.strip_prefix("to") {
        let tail = tail.trim();
        let limit_text = tail
            .strip_prefix('(')
            .and_then(|t| matching_paren(t).map(|end| &t[..end]))
            .unwrap_or(tail);
        limit = parse_selector_list(limit_text.trim(), None);
    }
    (root, limit)
}

/// Index of the `)` matching an opening paren just consumed.
fn matching_paren(s: &str) -> Option<usize> {
    let mut depth = 1i32;
    let mut quote: Option<char> = None;
    for (i, c) in s.char_indices() {
        if let Some(q) = quote {
            if c == q {
                quote = None;
            }
        } else if c == '"' || c == '\'' {
            quote = Some(c);
        } else if c == '(' {
            depth += 1;
        } else if c == ')' {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
        }
    }
    None
}

/// 解析した利用者のシートの本文。解析が呼び出しごとに 1 回であることを試験が数える。
#[cfg(test)]
pub(crate) static PARSED_USER_SHEETS: std::sync::Mutex<Vec<String>> =
    std::sync::Mutex::new(Vec::new());

/// `@font-face` の字があるか（大文字でもよい）。規則の名前に読むのはこの字だけ。
fn names_font_face(text: &str) -> bool {
    text.match_indices('@').any(|(at, _)| {
        text.as_bytes()
            .get(at + 1..at + "@font-face".len())
            .is_some_and(|name| name.eq_ignore_ascii_case(b"font-face"))
    })
}

/// `css` の初めの [`MAX_CSS_BYTES`] まで（字の境目で切る）。
fn within_css_limit(css: &str) -> &str {
    let mut end = css.len().min(MAX_CSS_BYTES);
    while !css.is_char_boundary(end) {
        end -= 1;
    }
    &css[..end]
}

/// 既定のスタイルシートを解析した結果。
fn ua_sheet() -> std::sync::Arc<StyleSheet> {
    static SHEET: std::sync::OnceLock<std::sync::Arc<StyleSheet>> = std::sync::OnceLock::new();
    std::sync::Arc::clone(SHEET.get_or_init(|| {
        let mut sheet = StyleSheet::default();
        sheet.parse_into(UA_CSS, Origin::Ua);
        std::sync::Arc::new(sheet)
    }))
}

impl StyleSheet {
    pub fn parse(css: &str) -> Self {
        Self::parse_with_ua(css, false)
    }

    /// 紙の版面のシート。UA の既定に [`PAPER_UA_CSS`] を足す。
    pub(crate) fn parse_paper(css: &str) -> Self {
        Self::parse_with_ua(css, true)
    }

    fn parse_with_ua(css: &str, paper: bool) -> Self {
        #[cfg(test)]
        SHEET_PARSES.with(|count| count.set(count.get() + 1));
        let ua = ua_sheet();
        let mut sheet = StyleSheet {
            relations: ua.relations,
            ua: Some(ua),
            ..StyleSheet::default()
        };
        if paper {
            sheet.parse_into(PAPER_UA_CSS, Origin::Ua);
        }
        sheet.parse_into(within_css_limit(css), Origin::Book);
        sheet
    }

    /// 解析済みの本の CSS の後ろに `css` を足す。`css` も [`StyleSheet::parse`] と同じ長さで切る。
    /// どちらもその長さに収まれば、2 つをつないで解析した結果と同じになる。
    pub(crate) fn appended(mut self, css: &str) -> Self {
        self.parse_into(within_css_limit(css), Origin::Book);
        self
    }

    /// 利用者のスタイルシートを解析する。読むのはスタイルの規則と、それを囲む `@media` などだけで、
    /// `@import`・`@font-face`・`@page` と、`url()` を含む宣言は読まない。`page` の宣言も読まない
    /// （本の名前付きの `@page` を、利用者が別の要素に当てられないようにするため）。
    pub(crate) fn parse_user(css: &str) -> Self {
        #[cfg(test)]
        PARSED_USER_SHEETS.lock().unwrap().push(css.to_string());
        let mut sheet = StyleSheet::default();
        sheet.parse_into(css, Origin::User);
        for rule in &mut sheet.rules {
            if rule
                .decls
                .iter()
                .any(|(property, ..)| property.eq_ignore_ascii_case("page"))
            {
                let mut decls = std::mem::take(&mut rule.decls).into_vec();
                decls.retain(|(property, ..)| !property.eq_ignore_ascii_case("page"));
                rule.decls = decls.into_boxed_slice();
            }
        }
        sheet
    }

    /// 利用者のスタイルシートを重ねる。
    pub(crate) fn with_user(mut self, user: Option<std::sync::Arc<StyleSheet>>) -> Self {
        self.user = user;
        self
    }

    /// 本の CSS の `@font-face` だけを読む。返すのは [`StyleSheet::parse`] の
    /// `font_faces` と同じ物で、ほかの規則は解析しない。
    ///
    /// 規則の本数と入れ子の書き写しの上限に当たる CSS では、`parse` が読むのをやめた後ろの
    /// `@font-face` も返る。
    pub(crate) fn font_faces_of(css: &str) -> Vec<FontFace> {
        Self::read_faces(css, false).font_faces
    }

    /// [`StyleSheet::font_faces_of`] と、数の上限で落とした物があるか。
    pub(crate) fn font_faces_and_cut(css: &str) -> (Vec<FontFace>, bool) {
        let sheet = Self::read_faces(css, false);
        (sheet.font_faces, sheet.faces_cut)
    }

    /// [`StyleSheet::font_faces_of`] と同じ物と、拾った規則だけをつないだ CSS。その CSS を
    /// 読み直すと、同じ `font_faces` になる。
    ///
    /// 条件の中の規則は、囲みを外した形で控える。登録のときに条件を見直す作りにするなら、この
    /// 控え方も変える。
    ///
    /// 閉じない引用符のある CSS では、規則だけを抜くとコメントや規則の区切りの読み方が変わることが
    /// ある。そのときは CSS の全文を返す。
    pub(crate) fn font_face_rules(css: &str) -> (Vec<FontFace>, String) {
        let sheet = Self::read_faces(css, true);
        let mut rules = sheet.face_rules.unwrap_or_default();
        // 落とした物がある CSS は、登録のときにも分かるように全文を持つ。
        if sheet.faces_cut || Self::font_faces_of(&rules) != sheet.font_faces {
            rules = css.to_string();
        }
        (sheet.font_faces, rules)
    }

    fn read_faces(css: &str, keep_rules: bool) -> Self {
        let css = within_css_limit(css);
        let cleaned = if css.contains("/*") {
            Cow::Owned(strip_comments(css))
        } else {
            Cow::Borrowed(css)
        };
        let mut sheet = StyleSheet {
            faces_only: true,
            face_rules: keep_rules.then(String::new),
            nesting_left: cleaned
                .len()
                .saturating_mul(NESTING_PER_SOURCE_BYTE)
                .saturating_add(NESTING_FLOOR),
            ..StyleSheet::default()
        };
        sheet.parse_block(&cleaned, Origin::Book, 0, &ParseCtx::default());
        sheet
    }

    fn parse_into(&mut self, css: &str, origin: Origin) {
        let cleaned = strip_comments(css);
        self.scheme_words |= !matches!(origin, Origin::Ua) && mentions_scheme(&cleaned);
        self.nesting_left = cleaned
            .len()
            .saturating_mul(NESTING_PER_SOURCE_BYTE)
            .saturating_add(NESTING_FLOOR);
        self.parse_block(&cleaned, origin, 0, &ParseCtx::default());
        self.release_spare_room();
    }

    /// 解析が済んだあとに、控えと余った容量を手放す。
    fn release_spare_room(&mut self) {
        self.interned = Default::default();
        self.read_memo = Default::default();
        self.rules.shrink_to_fit();
        for index in [
            &mut self.rules_by_id,
            &mut self.rules_by_class,
            &mut self.rules_by_tag,
            &mut self.rules_by_pseudo,
        ] {
            index.shrink_to_fit();
            index.values_mut().for_each(Vec::shrink_to_fit);
        }
        self.rules_universal.shrink_to_fit();
    }

    /// 同じ中身の文字列は、1 つを分け合う。
    fn intern(&mut self, text: String) -> std::sync::Arc<str> {
        if let Some(one) = self.interned.get(text.as_str()) {
            return std::sync::Arc::clone(one);
        }
        let one = std::sync::Arc::<str>::from(text);
        self.interned.insert(std::sync::Arc::clone(&one));
        one
    }

    /// 本か利用者の CSS に、読む上限で当たらなくした規則がある。
    pub(crate) fn left_out(&self) -> bool {
        self.left_out || self.user.as_ref().is_some_and(|user| user.left_out)
    }

    /// 規則の上限に数える本数。既定の規則も数える。
    fn rule_count(&self) -> usize {
        self.rules.len() + self.ua.as_ref().map_or(0, |ua| ua.rules.len())
    }

    /// 入れ子で広げる（か使い回す）セレクタの字を、残りの枠から引く。枠が足りなければ `false`。
    fn charge_nesting(&mut self, bytes: usize) -> bool {
        match self.nesting_left.checked_sub(bytes) {
            Some(left) => {
                self.nesting_left = left;
                true
            }
            None => {
                self.left_out = true;
                false
            }
        }
    }

    fn register_layer(&mut self, name: &str) -> usize {
        if let Some(pos) = self.layer_order.iter().position(|n| n == name) {
            return pos;
        }
        if self.layer_order.len() < MAX_LAYERS {
            self.layer_order.push(name.to_string());
        }
        self.layer_order.len() - 1
    }

    /// 点で区切った名前の、親の層から順に登録する。初めて書かれた順が層の順になるので、名前だけを
    /// 並べる `@layer a.b;` でも `a` を先に登録する。
    fn register_layer_and_ancestors(&mut self, name: &str) -> usize {
        if self.layer_order.len() < MAX_LAYERS && !self.layer_order.iter().any(|n| n == name) {
            for (dot, _) in name.match_indices('.') {
                self.register_layer(&name[..dot]);
            }
        }
        self.register_layer(name)
    }

    fn emit_rule(
        &mut self,
        selectors: Arc<[Selector]>,
        decls_text: &str,
        origin: Origin,
        ctx: &ParseCtx,
    ) {
        if selectors.is_empty() || self.faces_only {
            return;
        }
        if self.rule_count() >= MAX_RULES
            || self.selectors_held + selectors.len() > MAX_SELECTORS_PER_SHEET
        {
            self.left_out = true;
            return;
        }
        let mut decls = parse_decls(decls_text);
        self.left_out |= decls.len() > MAX_DECLS_PER_RULE;
        decls.truncate(MAX_DECLS_PER_RULE);
        for (_, value, _) in &mut decls {
            if let Some(short) = name_data_urls(value, &mut self.data_urls) {
                *value = short;
            }
        }
        if origin == Origin::User {
            decls.retain(|(_, value, _)| {
                let value = value.to_ascii_lowercase();
                !value.contains("url(") && !value.contains("image-set(")
            });
        }
        if decls.is_empty() {
            return;
        }
        self.uses_lh |= decls.iter().any(|(_, value, _)| value.contains("lh"));
        let order = self.rules.len();
        // 通常セレクタは末尾複合セレクタの id / class / tag で索引化し、
        // 擬似要素セレクタは擬似要素名ごとのバケットへ分ける。
        let push_unique = |bucket: &mut Vec<usize>, idx: usize| {
            if bucket.last() != Some(&idx) {
                // 規則が 1 本だけの束が多い。
                if bucket.capacity() == 0 {
                    bucket.reserve_exact(1);
                }
                bucket.push(idx);
            }
        };
        // `<br>` に効くのは `display` だけ。
        let sets_display = decls
            .iter()
            .any(|(name, ..)| name == "display" || name == "all");
        // UA の表の指定は、役の名前の要素にしか当たらないので数えない。
        self.relations.table_display |= origin != Origin::Ua
            && decls.iter().any(|(name, value, ..)| {
                (name == "display" || name == "all") && crate::layout::may_name_table(value)
            });
        for sel in selectors.iter() {
            self.relations.record(sel, sets_display);
            if let Some(pseudo) = selector_pseudo_element(sel) {
                push_unique(
                    self.rules_by_pseudo.entry(pseudo.to_string()).or_default(),
                    order,
                );
            } else if let Some((_, compound)) = sel.parts.last() {
                if let Some(id) = &compound.id {
                    push_unique(self.rules_by_id.entry(id.to_string()).or_default(), order);
                } else if let Some(cls) = compound.classes.first() {
                    push_unique(
                        self.rules_by_class.entry(cls.to_string()).or_default(),
                        order,
                    );
                } else if let Some(tag) = &compound.tag {
                    push_unique(self.rules_by_tag.entry(tag.to_string()).or_default(), order);
                } else {
                    push_unique(&mut self.rules_universal, order);
                }
            } else {
                push_unique(&mut self.rules_universal, order);
            }
        }
        let light_dark = decls.iter().any(|(_, value, _)| has_light_dark(value));
        let mut interned = Vec::with_capacity(decls.len());
        interned.extend(decls.into_iter().map(|(property, value, important)| {
            let (property, value) = (self.intern(property), self.intern(value));
            let read = self.read_memo.read(&property, &value);
            (property, value, important, read)
        }));
        let decls = interned.into_boxed_slice();
        self.selectors_held += selectors.len();
        self.rules.push(Rule {
            selectors,
            light_dark,
            decls,
            order,
            origin,
            conditions: Arc::clone(&ctx.conditions),
            layer: ctx.layer,
            scope: ctx.scope.clone(),
        });
        if let Some(collecting) = &ctx.collect {
            collecting.rule(order, ctx, &self.rules[order]);
        }
    }

    fn parse_block(&mut self, css: &str, origin: Origin, depth: usize, ctx: &ParseCtx) {
        // Crafted nesting (@media inside @media ...) must not
        // overflow the stack.
        if depth > 16 {
            return;
        }
        // Inside a style rule (CSS nesting) or @scope, bare
        // declarations apply to the parent selector / scope
        // root, and nested rules combine with it.
        if ctx.parent.is_some() || ctx.scope.is_some() {
            let (decls, chunks) = split_nested_body(css);
            if !decls.trim().is_empty() {
                let len = ctx.parent.as_ref().map_or(":scope".len(), |p| p.len);
                if self.charge_nesting(len) {
                    let selectors = match &ctx.parent {
                        Some(parent) => Arc::clone(&parent.selectors),
                        None => parse_rule_selectors(":scope"),
                    };
                    self.emit_rule(selectors, &decls, origin, ctx);
                }
            }
            for (prelude, body) in chunks {
                self.parse_rule_chunk(prelude, body, origin, depth + 1, ctx);
            }
            return;
        }
        let mut rest = css;
        loop {
            rest = rest.trim_start();
            if rest.is_empty() {
                break;
            }
            // At-rules without a block (@import, @charset,
            // @namespace, @layer a, b;): handle/skip to ';'.
            if rest.starts_with('@') {
                // `;` と `{` のうち先に来る方を 1 回の走査で見つける。それぞれを残り全体に
                // 向かって探すと、`@a{}` の繰り返しで規則の数 × 残りの長さの時間がかかる。
                if let Some(semi) = rest
                    .find([';', '{'])
                    .filter(|&at| rest.as_bytes()[at] == b';')
                {
                    let stmt = rest[..semi].trim();
                    if self.faces_only {
                        // 字体の宣言は、波かっこの無い文には書けない。
                    } else if let Some(ns) = stmt.strip_prefix("@namespace") {
                        let ns = ns.trim();
                        let (prefix, uri) = match ns.split_once(char::is_whitespace) {
                            Some((pre, uri)) => (pre.trim().to_string(), uri.trim()),
                            None => (String::new(), ns),
                        };
                        let uri = extract_url(uri)
                            .unwrap_or_else(|| uri.trim_matches(['"', '\'']).to_string());
                        if self.namespaces.len() < 64 {
                            self.namespaces.push((prefix, uri));
                        }
                    } else if let Some(names) = stmt.strip_prefix("@layer") {
                        // Layer order declaration: first
                        // mention fixes the cascade order.
                        for name in names.split(',') {
                            let name = name.trim();
                            if !name.is_empty() && name.len() <= MAX_LAYER_NAME_BYTES {
                                self.register_layer_and_ancestors(name);
                            }
                        }
                    }
                    rest = &rest[semi + 1..];
                    continue;
                }
            }
            let Some(open) = rest.find('{') else { break };
            let prelude = rest[..open].trim();
            let Some((body, after)) = take_balanced(&rest[open + 1..]) else {
                break;
            };
            rest = after;
            self.parse_rule_chunk(prelude, body, origin, depth, ctx);
            if self.rule_count() >= MAX_RULES {
                self.left_out |= rest.contains('{');
                break;
            }
        }
    }

    fn parse_rule_chunk(
        &mut self,
        prelude: &str,
        body: &str,
        origin: Origin,
        depth: usize,
        ctx: &ParseCtx,
    ) {
        if depth > 16 {
            return;
        }
        // 字体だけを読むときは、`@font-face` を中にも前にも持たない規則を読み飛ばす。
        if self.faces_only && !names_font_face(prelude) && !names_font_face(body) {
            return;
        }
        if let Some(at) = prelude.strip_prefix('@') {
            let name: String = at
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
                .collect::<String>()
                .to_ascii_lowercase();
            let rest = at[name.len()..].trim();
            if origin == Origin::User
                && !matches!(
                    name.as_str(),
                    "media" | "supports" | "layer" | "scope" | "container"
                )
            {
                return;
            }
            match name.as_str() {
                "font-face" => {
                    // 画面に合わないと決まる条件の中の宣言は、字体の登録にも順にも入れない。
                    if ctx.conditions.iter().all(Condition::may_hold) {
                        if let Some(face) = parse_font_face(body) {
                            self.faces_cut |= face.ranges_cut;
                            if self.font_faces.len() >= MAX_FONT_FACES {
                                self.faces_cut = true;
                                return;
                            }
                            self.font_faces.push(face);
                            if let Some(rules) = &mut self.face_rules {
                                rules.extend(["@font-face {", body, "}\n"]);
                            }
                        }
                    }
                }
                "media" => {
                    self.left_out |= rest.len() > MAX_QUERY_BYTES;
                    let mut inner = ctx.under(media_condition(rest));
                    explain::enter_at_rule(&mut inner.collect, "media", rest);
                    self.parse_block(body, origin, depth + 1, &inner);
                }
                "supports" => {
                    let mut inner = ctx.under(Condition::Supports(eval_supports(rest)));
                    explain::enter_at_rule(&mut inner.collect, "supports", rest);
                    self.parse_block(body, origin, depth + 1, &inner);
                }
                "layer" => {
                    // Named layers nest by dotted path; an
                    // anonymous layer is unique per occurrence
                    // and ordered where it appears.
                    let name = rest.split(',').next().unwrap_or("").trim();
                    let parent_len = ctx.layer_name.as_ref().map_or(0, |p| p.len() + 1);
                    let full = if rest.is_empty() || parent_len + name.len() > MAX_LAYER_NAME_BYTES
                    {
                        self.anon_layer_count += 1;
                        format!("\u{0}anon{}", self.anon_layer_count)
                    } else {
                        match &ctx.layer_name {
                            Some(parent) => format!("{parent}.{name}"),
                            None => name.to_string(),
                        }
                    };
                    let rank = self.register_layer_and_ancestors(&full);
                    let mut inner = ctx.clone();
                    inner.layer = Some(rank);
                    inner.layer_name = Some(full.into());
                    self.parse_block(body, origin, depth + 1, &inner);
                }
                "scope" => {
                    let (root, limit) = parse_scope_prelude(rest);
                    let root: Arc<[Selector]> = if root.is_empty() {
                        match &ctx.parent {
                            Some(parent) if !self.charge_nesting(parent.len) => return,
                            Some(parent) => Arc::clone(&parent.selectors),
                            None => parse_selector_list(":root", None).into(),
                        }
                    } else {
                        root.into()
                    };
                    for sel in root.iter().chain(limit.iter()) {
                        self.relations.record(sel, false);
                    }
                    let mut inner = ctx.clone();
                    inner.scope = Some(Arc::new(ScopeCond { root, limit }));
                    self.parse_block(body, origin, depth + 1, &inner);
                }
                "container" => {
                    // `@container name (min-width: ...)` /
                    // `@container style(--x: y)`: size queries
                    // evaluate against the page box (the
                    // element's own box is not known at style
                    // resolution); style queries evaluate
                    // against inherited custom properties.
                    self.left_out |= rest.len() > MAX_QUERY_BYTES;
                    let condition = if let Some(style_query) = rest
                        .split_once("style(")
                        .and_then(|(_, tail)| tail.strip_suffix(')'))
                    {
                        match style_query.split_once(':') {
                            Some(_) if style_query.len() > MAX_QUERY_BYTES => {
                                Some(Condition::Supports(false))
                            }
                            Some((prop, value)) => Some(Condition::ContainerStyle(
                                prop.trim().into(),
                                value.trim().into(),
                            )),
                            None => None,
                        }
                    } else if rest.len() > MAX_QUERY_BYTES {
                        Some(Condition::Supports(false))
                    } else {
                        Some(media_condition(match rest.find('(') {
                            Some(pos) => &rest[pos..],
                            None => rest,
                        }))
                    };
                    let mut inner = match condition {
                        Some(condition) => ctx.under(condition),
                        None => ctx.clone(),
                    };
                    explain::enter_at_rule(&mut inner.collect, "container", rest);
                    self.parse_block(body, origin, depth + 1, &inner);
                }
                "counter-style" => {
                    let style_name = ascii_lower(rest);
                    if !style_name.is_empty() && self.counter_styles.len() < 256 {
                        self.counter_styles
                            .insert(style_name.into_owned(), parse_counter_style(body));
                    }
                }
                "page" => {
                    if self.page_rules.len() < 64 {
                        self.page_rules.push(parse_page_rule(
                            if rest.is_empty() {
                                None
                            } else {
                                Some(rest.to_string())
                            },
                            body,
                        ));
                    }
                }
                "font-feature-values" => {
                    // @font-feature-values Family { @styleset { name: 1; } }
                    let mut rest2 = body;
                    while let Some(open2) = rest2.find('{') {
                        let prelude2 = rest2[..open2].trim().to_string();
                        let Some((inner, after2)) = take_balanced(&rest2[open2 + 1..]) else {
                            break;
                        };
                        rest2 = after2;
                        let feature = match prelude2
                            .trim_start_matches('@')
                            .split_whitespace()
                            .next()
                            .unwrap_or("")
                        {
                            "styleset" => "ss",
                            "stylistic" => "salt",
                            "swash" => "swsh",
                            "ornaments" => "ornm",
                            "annotation" => "nalt",
                            "character-variant" => "cv",
                            "historical-forms" => "hist",
                            _ => continue,
                        };
                        for (decl_name, value, _) in parse_decls(inner) {
                            if let Ok(n) = value.trim().parse::<u32>() {
                                let tag = if feature == "ss" || feature == "cv" {
                                    format!("{feature}{n:02}")
                                } else {
                                    feature.to_string()
                                };
                                if self.font_feature_values.len() < 256 {
                                    self.font_feature_values
                                        .entry(decl_name)
                                        .or_default()
                                        .push((tag, 1));
                                }
                            }
                        }
                    }
                }
                "property" => {
                    for (k, v, _) in parse_decls(body) {
                        if k == "initial-value" && self.property_initials.len() < 256 {
                            self.uses_lh |= v.contains("lh");
                            self.property_initials.insert(rest.to_string(), v);
                        }
                    }
                }
                "font-palette-values" if self.property_initials.len() < 256 => {
                    // Colour-font palettes: recorded as a
                    // custom property seed so font-palette
                    // references at least resolve by name;
                    // glyph palette selection has no path in
                    // the rasteriser (documented).
                    self.property_initials
                        .insert(format!("--font-palette:{rest}"), body.trim().to_string());
                }
                // @keyframes/@starting-style (animation, out
                // of scope) and unknown at-rules: skipped.
                _ => {}
            }
            return;
        }
        // Style rule, possibly nested inside another style rule.
        // 上限に達した後の、中に規則の無い規則は読まない。
        if self.rule_count() >= MAX_RULES && !body.contains('{') {
            self.left_out = true;
            return;
        }
        SELECTOR_PAST_LIMIT.set(false);
        let (selectors, len, paren) = match &ctx.parent {
            Some(parent) => {
                let len = nested_selector_len(parent.len, prelude);
                if !self.charge_nesting(len) {
                    return;
                }
                let (selectors, paren) = parse_nested_selectors(parent, prelude);
                (selectors, len, paren)
            }
            None => (
                parse_rule_selectors(prelude),
                prelude.len(),
                paren_depth(prelude),
            ),
        };
        self.left_out |= SELECTOR_PAST_LIMIT.get();
        let (decls, chunks) = split_nested_body(body);
        let entered = ctx.collect.is_some().then(|| {
            let mut entered = ctx.clone();
            explain::enter_style_rule(&mut entered.collect, prelude);
            entered
        });
        let ctx = entered.as_ref().unwrap_or(ctx);
        if !decls.trim().is_empty() {
            self.emit_rule(Arc::clone(&selectors), &decls, origin, ctx);
        }
        if !chunks.is_empty() {
            let mut inner = ctx.clone();
            inner.parent = Some(NestParent::new(selectors, len, paren));
            for (chunk_prelude, chunk_body) in chunks {
                self.parse_rule_chunk(chunk_prelude, chunk_body, origin, depth + 1, &inner);
            }
        }
    }

    /// Resolve the computed style for the last element of `path`
    /// (ancestors first, `body` at the start), applying inheritance
    /// down the chain.
    #[cfg_attr(
        not(test),
        allow(
            dead_code,
            reason = "only the tests read it since the module became private"
        )
    )]
    pub fn resolve_path(&self, path: &[ElemRef], ctx: &ResolveContext) -> ComputedStyle {
        let refs: Vec<&ElemRef> = path.iter().collect();
        self.resolve_path_refs(&refs, ctx)
    }

    /// `resolve_path` の、経路を要素の参照の並びで受け取る形。
    pub fn resolve_path_refs(&self, path: &[&ElemRef], ctx: &ResolveContext) -> ComputedStyle {
        let mut style = ComputedStyle {
            font_size: ctx.root_font_size,
            ..ComputedStyle::default()
        };
        let Some(first) = path.first() else {
            return style;
        };
        let rooted = self.with_root_rem(first, ctx);
        let ctx = &rooted;
        for depth in 1..=path.len() {
            style = self.resolve_element(&path[..depth], &style, ctx, depth == 1);
        }
        style
    }

    /// 本か利用者の指定に、要素を見えなくできる宣言があるか。`false` なら、本文を隠すのは
    /// 要素の属性だけ（[`ElemTable::may_hide`](crate::html::ElemTable)）。
    pub(crate) fn may_hide(&self) -> bool {
        let hides = |(property, value, ..): &Declaration| {
            let words: &[&str] = match &**property {
                "display" => &["none", "var(", "\\"],
                "visibility" => &["hidden", "collapse", "var(", "\\"],
                "content-visibility" => &["hidden", "var(", "\\"],
                _ => return false,
            };
            let value = ascii_lower(value);
            words.iter().any(|word| value.contains(word))
        };
        self.rules
            .iter()
            .any(|rule| rule.origin != Origin::Ua && rule.decls.iter().any(hides))
            || self.replaces_content()
            || self.user.as_deref().is_some_and(StyleSheet::may_hide)
    }

    /// 擬似要素でない要素に `content` を書く指定があるか。
    pub(crate) fn replaces_content(&self) -> bool {
        // `content` は、擬似要素でない要素に書いたときだけ、その中身の代わりになる。
        // 索引の束は 1 つの規則をキーの数だけ持つ。束をなめると、セレクタの数 × 宣言の数になる。
        self.rules.iter().any(|rule| {
            rule.origin != Origin::Ua
                && rule.decls.iter().any(|(property, value, ..)| {
                    &**property == "content" && &**value != "normal" && &**value != "none"
                })
                && rule
                    .selectors
                    .iter()
                    .any(|sel| selector_pseudo_element(sel).is_none())
        }) || self
            .user
            .as_deref()
            .is_some_and(StyleSheet::replaces_content)
    }

    /// `root` が根の要素（`html`）のとき、その字の大きさを `rem` にした文脈を返す。
    /// 根の要素の `font-size` は、設定の字の大きさ（`medium`）を親の大きさとして解く。
    /// `rem` で書いた根の `font-size` は、初めの値（設定の字の大きさ）に対して解く。
    pub(crate) fn with_root_rem<'w>(
        &self,
        root: &ElemRef,
        ctx: &ResolveContext<'w>,
    ) -> ResolveContext<'w> {
        let mut ctx = *ctx;
        ctx.rem_font_size = ctx.root_font_size;
        if root.tag == "html" {
            let initial = ComputedStyle {
                font_size: ctx.root_font_size,
                ..ComputedStyle::default()
            };
            let style = self.resolve_element(&[root], &initial, &ctx, true);
            ctx.rem_font_size = style.font_size;
            if let Some(lh) = style.line_height {
                ctx.root_line_height = lh.ratio(style.font_size);
            }
        }
        ctx
    }

    /// 指定した擬似要素を対象とするルールが 1 つでもあれば true。
    pub(crate) fn has_pseudo(&self, pseudo: &str) -> bool {
        self.rules_by_pseudo.contains_key(pseudo)
            || self.ua.as_ref().is_some_and(|ua| ua.has_pseudo(pseudo))
            || self
                .user
                .as_ref()
                .is_some_and(|user| user.has_pseudo(pseudo))
    }

    /// このスタイルシートのセレクタが必要とする兄弟・子孫関係を返す。
    pub(crate) fn selector_relations(&self) -> SelectorRelations {
        let mut relations = self.relations;
        if let Some(user) = &self.user {
            relations.merge(user.relations);
        }
        relations
    }

    /// この擬似要素を対象にして `path` の末尾に当たる規則が、既定か本か利用者のシートにあるか。
    /// 規則の条件（`@media` など）は見ない。
    fn targets_pseudo(&self, path: &[&ElemRef], ctx: &ResolveContext, pseudo: &str) -> bool {
        let found = self.rules_by_pseudo.get(pseudo).is_some_and(|candidates| {
            candidates.iter().any(|&idx| {
                let rule = &self.rules[idx];
                rule.selectors.iter().any(|sel| {
                    selector_pseudo_element(sel) == Some(pseudo)
                        && selector_matches(
                            sel,
                            path,
                            MatchCtx {
                                namespaces: &self.namespaces,
                                scope_index: self.scope_root_index(rule, path, ctx),
                                ua: rule.origin == Origin::Ua,
                                work: ctx.match_work,
                            },
                        )
                })
            })
        });
        found
            || self
                .ua
                .as_ref()
                .is_some_and(|ua| ua.targets_pseudo(path, ctx, pseudo))
            || self
                .user
                .as_ref()
                .is_some_and(|user| user.targets_pseudo(path, ctx, pseudo))
    }

    /// すでに計算済みの要素スタイルを親として引き継ぎ、擬似要素を解決する。
    pub(crate) fn resolve_pseudo_with_parent(
        &self,
        path: &[&ElemRef],
        parent: &ComputedStyle,
        ctx: &ResolveContext,
        pseudo: &str,
    ) -> Option<ComputedStyle> {
        if path.is_empty() {
            return None;
        }
        if !self.targets_pseudo(path, ctx, pseudo) {
            return None;
        }
        let mut probe = self.resolve_element_pseudo(path, parent, ctx, false, Some(pseudo), None);
        // Generated content inherits the element's font size
        // unless the pseudo rule sets its own (resolve_element
        // already inherited from `parent`).
        probe.font_size = probe.font_size.clamp(1.0, ctx.font_size_cap.max(1.0));
        Some(probe)
    }

    /// Resolve a pseudo-element style (`before`, `after`,
    /// `marker`, `first-letter`, `first-line`, ...) for the
    /// element at the end of `path`. `None` when no rule targets
    /// that pseudo-element. The pseudo inherits from the
    /// element's own computed style.
    #[cfg_attr(
        not(test),
        allow(
            dead_code,
            reason = "only the tests read it since the module became private"
        )
    )]
    pub fn resolve_pseudo(
        &self,
        path: &[ElemRef],
        ctx: &ResolveContext,
        pseudo: &str,
    ) -> Option<ComputedStyle> {
        let refs: Vec<&ElemRef> = path.iter().collect();
        self.resolve_pseudo_refs(&refs, ctx, pseudo)
    }

    /// `resolve_pseudo` の、経路を要素の参照の並びで受け取る形。
    pub fn resolve_pseudo_refs(
        &self,
        path: &[&ElemRef],
        ctx: &ResolveContext,
        pseudo: &str,
    ) -> Option<ComputedStyle> {
        if path.is_empty() {
            return None;
        }
        if !self.targets_pseudo(path, ctx, pseudo) {
            return None;
        }
        let parent = self.resolve_path_refs(path, ctx);
        let mut probe = self.resolve_element_pseudo(path, &parent, ctx, false, Some(pseudo), None);
        // Generated content inherits the element's font size
        // unless the pseudo rule sets its own (resolve_element
        // already inherited from `parent`).
        probe.font_size = probe.font_size.clamp(1.0, ctx.font_size_cap.max(1.0));
        Some(probe)
    }

    /// 無名の `@page` の余白（上・右・下・左）。書いていない辺は `None`。
    pub fn page_margins(&self, ctx: &ResolveContext) -> [Option<f32>; 4] {
        self.page_margins_for(ctx, &PageContext::default())
    }

    /// 1 ページに当たる `@page` の規則を重ねた余白（上・右・下・左）。
    ///
    /// 詳しさの順は `名前:擬似` > `名前` > `:first` > `:left`・`:right` > 無名で、同じ詳しさなら
    /// 後の規則が勝つ。解けない値は、その辺を書かなかったものとして扱う。
    pub(crate) fn page_margins_for(
        &self,
        ctx: &ResolveContext,
        page: &PageContext<'_>,
    ) -> [Option<f32>; 4] {
        let mut matched: Vec<((u8, u8, u8), &PageRule)> = self
            .page_rules
            .iter()
            .filter_map(|rule| Some((page_specificity(rule.selector.as_deref(), page)?, rule)))
            .collect();
        // 安定な並べ替えなので、同じ詳しさの規則は書いた順のまま残る。
        matched.sort_by_key(|(specificity, _)| *specificity);
        let mut out = [None; 4];
        for (_, rule) in matched {
            for (i, value) in rule.margin.iter().enumerate() {
                let Some(v) = value else { continue };
                let pct_base = if i % 2 == 0 {
                    ctx.page_height
                } else {
                    ctx.page_width
                };
                if let Some(px) = parse_length_pct(v, ctx.root_font_size, ctx, pct_base) {
                    out[i] = Some(px.max(0.0));
                }
            }
        }
        out
    }

    /// Index into `path` of the `@scope` root element for a
    /// rule, or `None` when the rule is unscoped or the target
    /// is outside the scope (no root ancestor, or a scope-limit
    /// element in between). The innermost matching root wins.
    fn scope_root_index(
        &self,
        rule: &Rule,
        path: &[&ElemRef],
        ctx: &ResolveContext,
    ) -> Option<usize> {
        let scope = rule.scope.as_ref()?;
        let mctx = MatchCtx {
            namespaces: &self.namespaces,
            scope_index: None,
            ua: false,
            work: ctx.match_work,
        };
        let root_index = (0..path.len()).rev().find(|&i| {
            scope
                .root
                .iter()
                .any(|sel| selector_matches(sel, &path[..=i], mctx))
        })?;
        // Scope-limit elements (and their descendants) are out.
        for i in (root_index + 1)..path.len() {
            if scope
                .limit
                .iter()
                .any(|sel| selector_matches(sel, &path[..=i], mctx))
            {
                return None;
            }
        }
        Some(root_index)
    }

    /// 親の計算済みスタイルを引き継いで、パスの末尾要素だけを計算する。
    /// 祖先をキャッシュしながら段階的に解決するために使う。
    pub(crate) fn resolve_step(
        &self,
        path: &[&ElemRef],
        parent: &ComputedStyle,
        ctx: &ResolveContext,
        is_root: bool,
    ) -> ComputedStyle {
        finish_step(self.resolve_element(path, parent, ctx, is_root))
    }

    fn resolve_element(
        &self,
        path: &[&ElemRef],
        parent: &ComputedStyle,
        ctx: &ResolveContext,
        is_root: bool,
    ) -> ComputedStyle {
        self.resolve_element_pseudo(path, parent, ctx, is_root, None, None)
    }

    /// 要素（か擬似要素）に当てはまる宣言を、カスケードの順に並べて集める。
    fn matching_declarations<'a>(
        &'a self,
        path: &[&ElemRef],
        parent: &ComputedStyle,
        ctx: &ResolveContext,
        pseudo: Option<&str>,
    ) -> Vec<MatchedDecl<'a>> {
        self.matching_declarations_recorded(path, parent, ctx, pseudo, None)
    }

    /// [`StyleSheet::matching_declarations`] の、並べた宣言を `record` にも控える形。
    fn matching_declarations_recorded<'a>(
        &'a self,
        path: &[&ElemRef],
        parent: &ComputedStyle,
        ctx: &ResolveContext,
        pseudo: Option<&str>,
        record: Option<&mut explain::ElementRecord>,
    ) -> Vec<MatchedDecl<'a>> {
        // Collect matching declarations with cascade keys:
        // (tier, layer key, specificity, scope proximity,
        // order). See `tier`. Layers order by first
        // declaration within one origin; unlayered normal
        // declarations beat layered ones, while for
        // !important the layer order reverses and unlayered
        // loses. Scope proximity (a nearer @scope root) wins
        // after specificity.
        let mut matched: Vec<MatchedDecl<'_>> = Vec::new();
        // 跡を取るときだけ、宣言がどのシートから来たかを控える。
        let mut slots: Option<Vec<explain::Slot>> = record.is_some().then(Vec::new);
        let mark = |slots: &mut Option<Vec<explain::Slot>>, len: usize, slot| {
            if let Some(slots) = slots {
                slots.resize(len, slot);
            }
        };
        // 名前空間の宣言は、それを書いたシートだけに効く。
        if let Some(ua) = &self.ua {
            ua.collect_rules(path, parent, ctx, pseudo, &ua.namespaces, &mut matched);
        }
        mark(&mut slots, matched.len(), explain::Slot::Ua);
        self.collect_rules(path, parent, ctx, pseudo, &self.namespaces, &mut matched);
        mark(&mut slots, matched.len(), explain::Slot::Main);
        if let Some(user) = &self.user {
            user.collect_rules(path, parent, ctx, pseudo, &user.namespaces, &mut matched);
        }
        mark(&mut slots, matched.len(), explain::Slot::User);
        if pseudo.is_none() {
            // HTML の表の属性は、本の規則より弱い作者の宣言。
            for (i, (prop, value)) in table_hints::table_hints(path).into_iter().enumerate() {
                let light_dark = has_light_dark(&value);
                matched.push((
                    tier::BOOK,
                    i64::MIN,
                    (0, 0, 0),
                    0,
                    i,
                    Cow::Borrowed(prop),
                    Cow::Owned(value),
                    light_dark,
                    read::Read::Later,
                ));
            }
            mark(&mut slots, matched.len(), explain::Slot::Attribute);
            if let Some(inline) = path.last().and_then(|e| e.style()) {
                // `style` 属性のコメントは、シートと違ってここで抜く。
                let inline = if inline.contains("/*") {
                    Cow::Owned(strip_comments(inline))
                } else {
                    Cow::Borrowed(inline)
                };
                for (i, (prop, value, important)) in parse_decls(&inline).into_iter().enumerate() {
                    let tier = if important {
                        tier::INLINE_IMPORTANT
                    } else {
                        tier::INLINE
                    };
                    let light_dark = has_light_dark(&value);
                    matched.push((
                        tier,
                        0,
                        (u32::MAX, 0, 0),
                        0,
                        i,
                        Cow::Owned(prop),
                        Cow::Owned(value),
                        light_dark,
                        read::Read::Later,
                    ));
                }
                mark(&mut slots, matched.len(), explain::Slot::Inline);
            }
        }
        if pseudo.is_none() {
            if let Some(elem) = path.last() {
                // `inline-size`・`block-size` が幅と高さのどちらを指すかは、本の書いた向きで決まる。
                let vertical = rotate::declared(&matched, parent)
                    .0
                    .map_or(ctx.unmarked_vertical, ElementWritingMode::is_vertical);
                presentational_hints(elem, vertical, &mut matched);
                mark(&mut slots, matched.len(), explain::Slot::Attribute);
            }
        }
        if let (Some(record), Some(slots)) = (record, slots) {
            let mut zipped: Vec<_> = matched.drain(..).zip(slots).collect();
            zipped.sort_by_key(|(a, _)| (a.0, a.1, a.2, a.3, a.4));
            // 控えの上限を超える時は、弱い方を控えない。
            let weakest = zipped.len().saturating_sub(explain::MAX_CANDIDATES);
            for (at, (decl, slot)) in zipped.into_iter().enumerate() {
                record.candidate(&decl, slot, at >= weakest);
                matched.push(decl);
            }
        } else if matched.len() > 1 {
            matched.sort_by_key(|a| (a.0, a.1, a.2, a.3, a.4));
        }
        matched
    }

    /// この要素そのものに当たる宣言が指定する性質。`properties`（8 個まで）の順のビットで返す。`font` の
    /// まとめ書きは、字の大きさ・字体・太さ・斜体の指定に数える。
    pub(crate) fn declared(
        &self,
        path: &[&ElemRef],
        parent: &ComputedStyle,
        ctx: &ResolveContext,
        properties: &[&str],
    ) -> u8 {
        let matched = self.matching_declarations(path, parent, ctx, None);
        properties
            .iter()
            .enumerate()
            .filter(|(_, property)| {
                matched.iter().any(|decl| {
                    let name: &str = &decl.5;
                    name == **property
                        || (name == "font"
                            && matches!(
                                **property,
                                "font-size" | "font-family" | "font-weight" | "font-style"
                            ))
                })
            })
            .fold(0, |bits, (i, _)| bits | (1 << i))
    }

    /// この要素の宣言の値に `lh` が現れうるか。宣言の出どころは、既定と本と利用者のシートと、
    /// この要素と祖先の `style` 属性（変数を継ぐ）。
    fn may_use_lh(&self, path: &[&ElemRef]) -> bool {
        self.uses_lh
            || self.ua.as_ref().is_some_and(|ua| ua.uses_lh)
            || self.user.as_ref().is_some_and(|user| user.uses_lh)
            || path.iter().any(|e| e.style_mentions_lh())
    }

    /// このシートの規則のうち、当たる宣言を `matched` に足す。
    fn collect_rules<'a>(
        &'a self,
        path: &[&ElemRef],
        parent: &ComputedStyle,
        ctx: &ResolveContext,
        pseudo: Option<&str>,
        namespaces: &[(String, String)],
        matched: &mut Vec<MatchedDecl<'a>>,
    ) {
        // 照合の仕事量を使い切った後は、どの規則も当たらない。
        if ctx.match_work.map(Cell::get) == Some(MATCH_WORK_REFUSED) {
            return;
        }
        // 索引から候補ルールの添字だけを集めて照合する。
        let mut candidates: Vec<usize> = Vec::new();
        if let Some(p) = pseudo {
            if let Some(list) = self.rules_by_pseudo.get(p) {
                candidates.extend_from_slice(list);
            }
        } else if let Some(elem) = path.last() {
            candidates.extend_from_slice(&self.rules_universal);
            if let Some(list) = self.rules_by_tag.get(elem.tag.as_str()) {
                candidates.extend_from_slice(list);
            }
            let id_opt = elem.id.as_deref().or_else(|| attr_value(elem, "id"));
            if let Some(id) = id_opt {
                if let Some(list) = self.rules_by_id.get(id) {
                    candidates.extend_from_slice(list);
                }
            }
            if let Some(classes) = elem.class.as_deref() {
                for cls in classes.split_whitespace() {
                    if let Some(list) = self.rules_by_class.get(cls) {
                        candidates.extend_from_slice(list);
                    }
                }
            }
            candidates.sort_unstable();
            candidates.dedup();
        }
        for &rule_idx in &candidates {
            let rule = &self.rules[rule_idx];
            // 条件を調べる分も、照合の仕事量から引く。
            if !rule.conditions.iter().all(|c| match c {
                Condition::Media(q) => {
                    charge_match_work(ctx.match_work)
                        && match ctx.media_answers {
                            Some(answers) => answers.answer(q, ctx),
                            None => eval_lowercase_media(&q.text, ctx),
                        }
                }
                Condition::Supports(ok) => *ok,
                // 親で答えが変わるので覚えられない。
                Condition::ContainerStyle(prop, value) => {
                    charge_match_work(ctx.match_work)
                        && parent
                            .custom_properties
                            .iter()
                            .rev()
                            .find(|(k, _)| k.as_str() == &**prop)
                            .is_some_and(|(_, v)| v.trim() == value.trim())
                }
            }) {
                continue;
            }
            let scope_index = if rule.scope.is_some() {
                match self.scope_root_index(rule, path, ctx) {
                    Some(index) => Some(index),
                    None => continue,
                }
            } else {
                None
            };
            let mctx = MatchCtx {
                namespaces,
                scope_index,
                ua: rule.origin == Origin::Ua,
                work: ctx.match_work,
            };
            let spec = rule
                .selectors
                .iter()
                .filter(|sel| selector_pseudo_element(sel) == pseudo)
                .filter(|sel| selector_matches(sel, path, mctx))
                .map(|sel| sel.specificity)
                .max();
            let Some(spec) = spec else { continue };
            for (prop, value, important, read) in &rule.decls {
                let tier = match (rule.origin, important) {
                    (Origin::Ua, _) => tier::UA,
                    (Origin::User, false) => tier::USER,
                    (Origin::Book, false) => tier::BOOK,
                    (Origin::Book, true) => tier::BOOK_IMPORTANT,
                    (Origin::User, true) => tier::USER_IMPORTANT,
                };
                let layer_key = match (tier, rule.layer) {
                    (tier::USER | tier::BOOK, Some(rank)) => rank as i64,
                    (tier::USER | tier::BOOK, None) => i64::MAX / 2,
                    (tier::BOOK_IMPORTANT | tier::USER_IMPORTANT, Some(rank)) => -(rank as i64),
                    (tier::BOOK_IMPORTANT | tier::USER_IMPORTANT, None) => i64::MIN / 2,
                    _ => 0,
                };
                matched.push((
                    tier,
                    layer_key,
                    spec,
                    scope_index.unwrap_or(0),
                    rule.order,
                    Cow::Borrowed(&**prop),
                    Cow::Borrowed(&**value),
                    rule.light_dark && has_light_dark(value),
                    *read,
                ));
            }
        }
    }

    /// 宣言の値の `var()`・`env()` を解き、要素に効くカスタムプロパティの一覧を返す。
    fn cascade_custom_properties(
        &self,
        parent: &ComputedStyle,
        matched: &mut [MatchedDecl<'_>],
    ) -> Vec<(String, String)> {
        // Custom properties first (cascade order), then var()
        // substitution in every value. @property initials seed
        // properties that are never declared.
        let mut custom: Vec<(String, String)> = parent.custom_properties.clone();
        if !self.property_initials.is_empty() {
            for (name, value) in &self.property_initials {
                if !custom.iter().any(|(k, _)| k == name) {
                    custom.push((name.clone(), value.clone()));
                }
            }
        }
        for (_, _, _, _, _, prop, value, ..) in matched.iter() {
            if let Some(name) = prop.strip_prefix("--") {
                let key = format!("--{name}");
                if let Some(slot) = custom.iter_mut().find(|(k, _)| *k == key) {
                    slot.1 = value.to_string();
                } else if custom.len() < 256 {
                    custom.push((key, value.to_string()));
                }
            }
        }
        for decl in matched.iter_mut() {
            if decl.6.contains("var(") {
                decl.6 = Cow::Owned(substitute_vars(&decl.6, &custom, 0));
                // 置き換えた先の値にある `light-dark(` も解く。
                decl.7 = has_light_dark(&decl.6);
            }
            if decl.6.contains("env(") {
                decl.6 = Cow::Owned(substitute_env(&decl.6));
            }
        }
        custom
    }

    fn resolve_element_pseudo(
        &self,
        path: &[&ElemRef],
        parent: &ComputedStyle,
        ctx: &ResolveContext,
        is_root: bool,
        pseudo: Option<&str>,
        mut record: Option<&mut explain::ElementRecord>,
    ) -> ComputedStyle {
        let mut matched =
            self.matching_declarations_recorded(path, parent, ctx, pseudo, record.as_deref_mut());
        let custom = self.cascade_custom_properties(parent, &mut matched);
        if ctx.setting_vertical.is_some() {
            if let Some(record) = record.as_deref_mut() {
                let keep: Vec<bool> = matched.iter().map(|d| !is_user_writing_mode(d)).collect();
                record.drop_decls(&keep, &matched, explain::Outcome::SettingDecides);
            }
            drop_user_writing_modes(&mut matched);
        }
        // `light-dark()` は、要素の `color-scheme`（無ければ配色の設定）の側の色に置き換えてから読む。
        // シートにも `style` 属性（祖先のものも）にも配色の語が無い要素では、宣言をなめない。
        let inline_mentions = pseudo.is_none()
            && path
                .last()
                .and_then(|e| e.style())
                .is_some_and(mentions_scheme);
        let from_inline = inline_mentions || parent.flags.mentions_scheme();
        let mut scheme = parent.flags.scheme();
        if from_inline
            || self.scheme_words
            || self.user.as_ref().is_some_and(|user| user.scheme_words)
        {
            // 紙の地はアプリが塗るので、文書全体の配色はいつも設定に従う。`html` 要素の
            // `color-scheme` は読まず、その内側の要素に書いたものだけが効く。
            let root = pseudo.is_none() && path.last().is_some_and(|elem| elem.tag == "html");
            if !root {
                scheme = matched
                    .iter()
                    .rev()
                    .filter(|decl| decl.5 == "color-scheme")
                    .find_map(|decl| SchemeProperty::parse(&decl.6, scheme))
                    .unwrap_or(scheme);
            }
            let side = scheme.side(ctx);
            // 色を書けない性質の `light-dark()` は、読めない値として宣言ごと捨てる。
            if let Some(record) = record.as_deref_mut() {
                let keep: Vec<bool> = matched
                    .iter()
                    .map(|d| !d.7 || takes_a_colour(&d.5))
                    .collect();
                record.drop_decls(&keep, &matched, explain::Outcome::NotAColour);
            }
            matched.retain(|decl| !decl.7 || takes_a_colour(&decl.5));
            for decl in matched.iter_mut().filter(|decl| decl.7) {
                if let Some(value) = resolve_light_dark(&decl.6, side) {
                    decl.6 = Cow::Owned(value);
                }
            }
        }

        // Until the element's font size is known, `lh` means the parent's line height.
        let parent_lh = parent
            .line_height
            .map_or(ctx.line_height, |lh| lh.ratio(parent.font_size));
        let mut ctx_owned = *ctx;
        ctx_owned.line_height = parent_lh;
        let mut style = inherit_from_parent(parent);
        // MathML Core の `math` は、指定が無ければ行内。`display: block` の指定を見分けられる。
        if pseudo.is_none() && path.last().is_some_and(|elem| elem.tag == "math") {
            style.display = Display::Inline;
        }
        style.flags.set_scheme(scheme);
        style.flags.set_mentions_scheme(from_inline);
        // 一覧の要素は、外側の一覧の印の形を継がない（ブラウザーの既定のスタイルと同じ）。
        if pseudo.is_none()
            && path
                .last()
                .is_some_and(|e| matches!(e.tag.as_ref(), "ol" | "ul" | "menu"))
        {
            style.list_style_type = None;
        }
        style.custom_properties = custom;
        // 本が向きを CSS 以外で決めているときも、論理の指定が設定の向きの辺に当たるようにする。
        if let Some(vertical) = ctx.setting_vertical {
            if is_root && ctx.forced_vertical.is_none() && style.writing_mode.is_none() {
                style.writing_mode = Some(if vertical {
                    ElementWritingMode::VerticalRl
                } else {
                    ElementWritingMode::HorizontalTb
                });
            }
        }
        if pseudo.is_none() {
            if let Some(elem) = path.last() {
                if let Some(han) = element_han_form(elem) {
                    style.han = Some(han);
                    style.flags.set_han_off(false);
                } else if own_lang_attr(elem)
                    .is_some_and(crate::font_order::HanForm::names_other_language)
                {
                    style.flags.set_han_off(true);
                }
                // `lang=""` と `und` は「分からない」という指定なので、親の言語を引き継がない。
                if let Some(tag) = own_lang_attr(elem) {
                    let unknown = tag.trim().is_empty()
                        || tag
                            .trim()
                            .split(['-', '_'])
                            .next()
                            .is_some_and(|p| p.eq_ignore_ascii_case("und"));
                    if unknown {
                        style.word_lang = Some(WordLang::UNKNOWN);
                    } else if let Some(lang) = WordLang::of_tag(tag) {
                        style.word_lang = Some(lang);
                    }
                }
            }
        }
        let parent_font = if is_root {
            ctx.root_font_size
        } else {
            parent.font_size
        };
        // font-size first: other em lengths resolve against it.
        for &(tier, _, _, _, _, ref prop, ref value, ..) in &matched {
            if prop == "font-size" {
                if let Some(kw) = wide::parse(value) {
                    // `revert` は UA の `font-size` を引く。UA に無ければ `unset`。
                    let kw = if kw == wide::Wide::Revert {
                        match reverted(&matched, tier, "font-size")
                            .and_then(|(_, v, _)| parse_font_size(v, parent_font, &ctx_owned))
                        {
                            Some(px) => {
                                style.font_size = px.clamp(1.0, ctx.font_size_cap.max(1.0));
                                continue;
                            }
                            None => wide::Wide::Unset,
                        }
                    } else {
                        kw
                    };
                    style.font_size = wide::font_size(kw, parent.font_size, ctx.root_font_size);
                } else if let Some(px) = parse_font_size(value, parent_font, &ctx_owned) {
                    // A glyph larger than the page is never useful
                    // and would force huge rasterisation downstream.
                    let cap = ctx.font_size_cap.max(1.0);
                    style.font_size = px.clamp(1.0, cap);
                }
            }
        }
        let em = style.font_size;
        // 向きを読み替える要素。擬似要素も同じ決まりで解く。
        let turn = ctx
            .forced_vertical
            .map(|target| rotate::Turn::of(&matched, parent, ctx.unmarked_vertical, target));
        let turns = turn.is_some_and(rotate::Turn::turns);
        let unturned_parent = turn
            .filter(|_| matched.iter().any(|d| wide::parse(d.6.trim()).is_some()))
            .map(|t| rotate::Turn::unturned_parent(parent, ctx.unmarked_vertical, t.to.vertical));
        let parent = unturned_parent.as_ref().unwrap_or(parent);
        // `lh` in the other declarations means this element's own line height, so read it first
        // (only when something asks for it).
        let mut own_lh = style.line_height;
        if self.may_use_lh(path) && matched.iter().any(|d| d.6.contains("lh")) {
            let mut scratch = inherit_from_parent(parent);
            scratch.font_size = em;
            let env = DeclEnv {
                em,
                parent_font,
                ctx: &ctx_owned,
                parent,
                parent_lh,
                sheet: self,
                flow: turn.map(|t| t.from),
            };
            for (_, _, _, _, _, prop, value, ..) in &matched {
                if matches!(prop.as_ref(), "line-height" | "font") {
                    match wide::parse(value) {
                        Some(wide::Wide::Initial) => scratch.line_height = None,
                        Some(wide::Wide::Inherit | wide::Wide::Unset) => {
                            scratch.line_height = parent.line_height;
                        }
                        // 前の出どころへは戻らないので、`lh` の基準だけがわずかに違いうる。
                        Some(wide::Wide::Revert) => {}
                        None => {
                            apply_declaration(&mut scratch, prop, value.trim(), &env);
                        }
                    }
                }
            }
            own_lh = scratch.line_height;
        }
        let mut own_ctx = ctx_owned;
        // 指定が無いか `normal` なら、組版の既定の倍率。親の指定は継いでいれば `own_lh` にある。
        own_ctx.line_height = own_lh.map_or(ctx.line_height, |lh| lh.ratio(em));
        let ctx = &own_ctx;
        // 画像を出す箱は、幅と高さを回さない。背景の画像は、1 枚の絵として置くもの（繰り返さないか、
        // 大きさを指定している）だけを画像の箱とする。敷き詰める地模様の箱は本文の箱。
        let keep_size = turns
            && (path.last().is_some_and(|e| {
                matches!(
                    e.tag.as_str(),
                    "img" | "image" | "svg" | "object" | "video" | "canvas" | "iframe" | "embed"
                )
            }) && pseudo.is_none()
                || shows_one_background_picture(&matched));
        // 寸法を入れ替える要素は、ページの幅と高さを入れ替えて長さを解く。回した後に `%` と
        // ビューポートの単位が、当たる辺のページの大きさになる。
        let mut declaration_ctx = *ctx;
        if turn.is_some_and(rotate::Turn::swaps_axes) && !keep_size {
            std::mem::swap(
                &mut declaration_ctx.page_width,
                &mut declaration_ctx.page_height,
            );
            declaration_ctx.turned = true;
        }
        // 論理の指定を読む向き。上書きしないときは組版が流す向き（`vertical-lr` も右から積んで組む）。
        // 論理の指定が無い要素では調べない。
        let flow = turn.map(|t| t.from).or_else(|| {
            matched
                .iter()
                .any(|d| {
                    let name = d.5.as_ref();
                    name.contains("block")
                        || name.contains("inline")
                        || name.starts_with("inset-")
                        || name.starts_with("border-start-")
                        || name.starts_with("border-end-")
                })
                .then(|| {
                    let (writing_mode, rtl) = rotate::declared(&matched, parent);
                    let vertical =
                        writing_mode.map_or(ctx.unmarked_vertical, ElementWritingMode::is_vertical);
                    rotate::Flow::laid(vertical, rtl)
                })
        });
        let env = DeclEnv {
            em,
            parent_font,
            ctx: &declaration_ctx,
            parent,
            parent_lh,
            sheet: self,
            flow,
        };
        // 利用者の指定は画面の辺と寸法を指すので、組む向きで解き、本の指定と一緒には回さない。
        let screen_env = DeclEnv {
            ctx,
            flow: turn.map(|t| t.to).or(flow),
            ..env
        };
        let initial = ComputedStyle {
            font_size: ctx.root_font_size,
            text_indent: Some(0.0),
            ..ComputedStyle::default()
        };
        // 跡を取るときに、宣言を確かめる指定。要る時に 1 回だけ作る。
        let mut probe_set: Option<Box<ComputedStyle>> = None;
        // UA と利用者の指定は組む向きの指定なので、本の指定と一緒に回る前に、逆へ回しておく。
        let mut author_started = false;
        // `!important` の利用者の指定は本の指定より後なので、本の指定を回し終えてから当てる。
        let mut author_turned = false;
        for (at, tier, _, _, _, _, declared, value, read) in
            matched.iter().enumerate().flat_map(|(at, d)| {
                let value = d.6.trim();
                let user = matches!(d.0, tier::USER | tier::USER_IMPORTANT);
                match flow {
                    Some(flow) => {
                        // UA の指定も、利用者の指定と同じく組む向きの辺を指す。
                        let flow = if user || d.0 == tier::UA {
                            turn.map_or(flow, |t| t.to)
                        } else {
                            flow
                        };
                        rotate::physical(d.5.as_ref(), value, flow)
                    }
                    None => [
                        Some((Cow::Borrowed(d.5.as_ref()), Cow::Borrowed(value))),
                        None,
                        None,
                    ],
                }
                .into_iter()
                .flatten()
                .map(move |(p, v)| {
                    // 向きを読み替えた宣言は、読み替えた後の値を読む。
                    let read = if std::ptr::eq(p.as_ref(), d.5.as_ref())
                        && std::ptr::eq(v.as_ref(), value)
                    {
                        d.8
                    } else {
                        read::Read::Later
                    };
                    (at, &d.0, &d.1, &d.2, &d.3, &d.4, p, v, read)
                })
            })
        {
            let prop: &str = declared.as_ref();
            // 本か利用者が `padding` を書けば、既定の値だけではなくなる。
            if prop.starts_with("padding") {
                // 箱の木が入ったら外す。
                style.flags.set_ua_padding(*tier == tier::UA);
            }
            let from_user = matches!(*tier, tier::USER | tier::USER_IMPORTANT)
                && matches!(prop, "font-family" | "font");
            let mut v: &str = value.as_ref();
            if turns && !author_started && *tier >= tier::BOOK {
                author_started = true;
                if let Some(t) = turn {
                    rotate::rotate(&mut style, t.to, t.from, keep_size);
                }
            }
            if let Some(t) = turn.filter(|_| turns && !author_turned) {
                if *tier == tier::USER_IMPORTANT {
                    author_turned = true;
                    rotate::rotate(&mut style, t.from, t.to, keep_size);
                }
            }
            let env = if matches!(*tier, tier::USER | tier::USER_IMPORTANT) {
                &screen_env
            } else {
                &env
            };
            if let Some(mut kw) = wide::parse(v) {
                if prop == "font-size" {
                    if let Some(record) = record.as_deref_mut() {
                        // 上の `font-size` の処理と同じに、戻るのは 1 つ前だけ。
                        let earlier = (kw == wide::Wide::Revert)
                            .then(|| reverted(&matched, *tier, prop))
                            .flatten()
                            .filter(|(_, v, _)| {
                                parse_font_size(v, parent_font, &ctx_owned).is_some()
                            });
                        match earlier {
                            Some((_, _, from)) => record.reverted(at, from, prop),
                            None => {
                                let inherit = kw != wide::Wide::Initial;
                                record.event(at, prop, explain::Outcome::Applied { inherit });
                            }
                        }
                    }
                    continue; // 上の `font-size` の処理で済んでいる。
                }
                // 前の出どころの同じプロパティの宣言に戻す。戻り先も `revert` なら、その前へ戻る。
                // 無ければ `unset`。
                let mut from_tier = *tier;
                let mut earlier_value = None;
                while kw == wide::Wide::Revert {
                    match reverted(&matched, from_tier, prop) {
                        Some((earlier_tier, earlier, from)) => match wide::parse(earlier.trim()) {
                            Some(next) => (from_tier, kw) = (earlier_tier, next),
                            None => {
                                earlier_value = Some((earlier.trim(), from));
                                break;
                            }
                        },
                        None => kw = wide::Wide::Unset,
                    }
                }
                if let Some(record) = record.as_deref_mut() {
                    match earlier_value {
                        Some((_, from)) => record.reverted(at, from, prop),
                        None => {
                            let inherit = kw == wide::Wide::Inherit
                                || (kw == wide::Wide::Unset && explain::is_inherited(prop));
                            record.event(at, prop, explain::Outcome::Applied { inherit });
                        }
                    }
                }
                if let Some((earlier, _)) = earlier_value {
                    apply_declaration(&mut style, prop, earlier, env);
                    if from_user {
                        // 利用者の `revert` は、利用者の指定が無いことにする。
                        style.user_font_family = None;
                    }
                    continue;
                }
                if wide::apply(&mut style, prop, kw, parent, &initial) {
                    if from_user {
                        style.user_font_family = match kw {
                            wide::Wide::Inherit | wide::Wide::Unset => {
                                parent.user_font_family.clone()
                            }
                            _ => None,
                        };
                    }
                    continue;
                }
                // 表に無いプロパティは、今までどおり宣言として読む（初期値に戻る）。
                v = value.as_ref().trim();
            }
            if prop == "margin" || prop.starts_with("margin-") {
                note_margin_spec(&mut style, prop, v, em, ctx);
            }
            note_size_spec(&mut style, prop, v);
            apply_read(&mut style, prop, v, env, read);
            if let Some(record) = record
                .as_deref_mut()
                .filter(|record| record.keeps(at) && wide::parse(v).is_none())
            {
                let applied = explain::Outcome::Applied { inherit: false };
                let outcome = match explain::reads(prop, v, env) {
                    Some(true) => applied,
                    Some(false) => explain::Outcome::Invalid,
                    None if record.cancelled() => explain::Outcome::Unclear,
                    None => {
                        let set = probe_set.get_or_insert_with(|| probe_base(&initial, env));
                        if decides_the_value([&initial, set], prop, v, env, read) {
                            applied
                        } else {
                            explain::Outcome::Unclear
                        }
                    }
                };
                record.event(at, prop, outcome);
            }
            // UA が要素に字体を指定したら（`code`・`pre` の等幅）、継いだ利用者の指定より先にする。
            // 同じ要素への利用者の宣言は段が後なので、この後で控え直す。
            if *tier == tier::UA && matches!(prop, "font-family" | "font") {
                style.user_font_family = None;
            }
            if from_user && valid::is_valid(prop, v, env.em, env.ctx) {
                style.user_font_family = style.font_family.clone().map(std::sync::Arc::new);
            }
        }
        if let Some(t) = turn.filter(|_| turns && !author_turned) {
            if !author_started {
                rotate::rotate(&mut style, t.to, t.from, keep_size);
            }
            rotate::rotate(&mut style, t.from, t.to, keep_size);
        }
        // 上下左右で置く指定は、本の向きのページを前提にしている。向きを上書きしたら流れに置く。
        if turn.is_some() && matches!(style.position, Position::Absolute | Position::Fixed) {
            style.position = Position::Static;
            style.inset = [None; 4];
            style.z_index = 0;
        }
        if style.content_hidden {
            let display_declared = matched.iter().any(|decl| decl.5 == "display");
            style.content_hidden = path
                .last()
                .is_some_and(|elem| can_skip_contents(&elem.tag, style.display, display_declared));
        }
        drop_clear_text_of_a_text_clip(&mut style, parent, &matched);
        // `display: none` は子孫にも及ぶ。子の `display` の指定では戻らない。中身を飛ばす要素の
        // 中も同じ。
        style.display_none |= parent.display_none || parent.content_hidden;
        // リンクの下線を外す指定は `a` のもの。ほかの要素は親の値を継ぐ。
        if pseudo.is_some() || path.last().is_none_or(|elem| elem.tag != "a") {
            style.flags.set_link_plain(parent.flags.link_plain());
        }
        style.settle_line_widths();
        let tag = match pseudo {
            None => path.last().map(|e| e.tag.as_str()),
            Some(_) => None,
        };
        let display_declared = matched.iter().any(|decl| decl.5 == "display");
        add_outer_shift(
            &mut style,
            parent,
            tag,
            display_declared,
            ctx.root_font_size,
        );
        style
    }
}

/// 行内の要素は、行内の親の基線から `vertical-align` の分だけずれる。親までのずれを長さで足して、
/// 自分の字の大きさに対する比に直す。`top`・`bottom` は行の箱にそろえるので、足さない。`tag` は
/// 擬似要素では `None`。
fn add_outer_shift(
    style: &mut ComputedStyle,
    parent: &ComputedStyle,
    tag: Option<&str>,
    display_declared: bool,
    root_font_size: f32,
) {
    // 別の行を組む要素。ルビの読みと、表の中。
    let apart = tag.is_some_and(|t| {
        matches!(
            t,
            "rt" | "rtc" | "table" | "caption" | "thead" | "tbody" | "tfoot" | "td" | "th"
        )
    });
    let inline = if display_declared || tag.is_none() {
        matches!(style.display, Display::Inline | Display::Contents)
    } else {
        tag.is_some_and(|t| !crate::html::BLOCK_TAGS.contains(&t) && !matches!(t, "html" | "body"))
    };
    let passes = inline && !apart;
    style.flags.set_passes_shift(passes);
    // 行内の画像は、`inline-block` でも、行内の親の基線に置く。
    let takes = passes || (tag == Some("img") && style.display == Display::InlineBlock);
    if !takes
        || !parent.flags.passes_shift()
        || matches!(style.box_align(), BoxAlign::Top | BoxAlign::Bottom)
    {
        return;
    }
    let outer = parent.baseline_shift * parent.font_size;
    if outer == 0.0 || style.font_size <= 0.0 {
        return;
    }
    // 深い入れ子で、字がページの外まで離れないようにする。
    let most = root_font_size * 3.0;
    let shift = (outer + style.own_shift * style.font_size).clamp(-most, most);
    style.baseline_shift = shift / style.font_size;
}

/// 設定が向きを指定したときに読まない、利用者の `writing-mode` を除く。本の指定は、根のものも
/// 残す。
fn drop_user_writing_modes(matched: &mut Vec<MatchedDecl<'_>>) {
    matched.retain(|d| !is_user_writing_mode(d));
}

/// 利用者が書いた `writing-mode` の宣言か。
fn is_user_writing_mode(d: &MatchedDecl<'_>) -> bool {
    matches!(d.5.as_ref(), "writing-mode" | "-epub-writing-mode")
        && matches!(d.0, tier::USER | tier::USER_IMPORTANT)
}

/// `content-visibility: hidden` が効く箱か。大きさを中身から切り離せる箱に限るので、行内の箱と
/// 表の行には効かない。置き換える要素は行内でも効く。`display` の指定が無い要素は、要素の名前で
/// 塊か行内かを見る。
fn can_skip_contents(tag: &str, display: Display, display_declared: bool) -> bool {
    if matches!(tag, "img" | "svg" | "video" | "canvas") {
        return true;
    }
    if matches!(tag, "tr" | "tbody" | "thead" | "tfoot" | "col" | "colgroup") {
        return false;
    }
    match display {
        Display::Inline | Display::Contents | Display::None => false,
        // 表の中の行・行の集まり・列の箱は、大きさを切り離せない。
        Display::TableRowGroup
        | Display::TableHeaderGroup
        | Display::TableFooterGroup
        | Display::TableRow
        | Display::TableColumnGroup
        | Display::TableColumn => false,
        d if d.is_block_like() => display_declared || crate::html::is_ruby_boundary(tag),
        _ => true,
    }
}

/// [`StyleSheet::resolve_step`] がカスケードの結果に加える後始末。
fn finish_step(mut style: ComputedStyle) -> ComputedStyle {
    // 箱を作らない要素は、子に継ぐ値だけを持つ。
    if style.display == Display::Contents {
        style = style.without_box();
    }
    // 塗りを消すのは組みが使うこの入り口だけで、カスケードの結果は指定のまま。
    if style.visibility_hidden {
        style.hide_box_paint();
    }
    style
}

/// [`decides_the_value`] が当てる、どの性質も初期値でない指定。
fn probe_base(initial: &ComputedStyle, env: &DeclEnv<'_>) -> Box<ComputedStyle> {
    let mut set = Box::new(initial.clone());
    for (name, value, _) in parse_decls(explain::PROBE_DECLS) {
        apply_declaration(&mut set, &name, &value, env);
    }
    set
}

/// この宣言が値を決めたと言えるか。`bases` は初期値の指定と、初期値でない指定。
///
/// どちらかで、当てた結果が読めない値を当てた結果と違えば、値を読んでいる。同じでも、読めない値が
/// 初期値でない指定を変えるなら、当て方は値が読めても読めなくても前の値を消すので、この宣言が
/// 決めている。読めない値を捨てる当て方で、何も変わらないときは、言えない。
fn decides_the_value(
    bases: [&ComputedStyle; 2],
    prop: &str,
    v: &str,
    env: &DeclEnv<'_>,
    read: read::Read,
) -> bool {
    // 指定の写しを比べる分も、照合の仕事量から引く。
    for _ in 0..PROBE_WORK {
        if !charge_match_work(env.ctx.match_work) {
            return false;
        }
    }
    let applied = |base: &ComputedStyle, value: &str, read: read::Read| {
        let mut style = base.clone();
        note_size_spec(&mut style, prop, value);
        apply_read(&mut style, prop, value, env, read);
        format!("{style:?}")
    };
    let [initial, set] = bases;
    let unread = applied(set, UNREAD, read::Read::Later);
    applied(set, v, read) != unread
        || (!KEEPS_EARLIER.contains(&prop) && unread != format!("{set:?}"))
        || applied(initial, v, read) != applied(initial, UNREAD, read::Read::Later)
}

/// 読めない値が指定の一部を変えても、前の宣言の値が残る性質。`column-gap` は、読めない値で
/// 段の間の欄だけが空き、`gap` の欄に前の値が残る。
const KEEPS_EARLIER: &[&str] = &["column-gap"];
/// どの性質も読まない値。
const UNREAD: &str = "-kumihan-unread";
/// [`decides_the_value`] 1 回を、照合の何回分に数えるか。
const PROBE_WORK: u32 = 256;

/// `tier` の段の宣言が `revert` したときに戻る値。本とインラインの宣言は利用者と UA、利用者の
/// 宣言は UA の、`prop` の最後の宣言に戻る。
fn reverted<'m>(
    matched: &'m [MatchedDecl<'_>],
    tier: u8,
    prop: &str,
) -> Option<(u8, &'m str, usize)> {
    let last = match tier {
        tier::UA => return None,
        tier::USER | tier::USER_IMPORTANT => tier::UA,
        _ => tier::USER,
    };
    matched
        .iter()
        .enumerate()
        .rev()
        .find(|(_, d)| d.0 <= last && d.5 == prop)
        .map(|(at, d)| (d.0, d.6.as_ref(), at))
}

impl ComputedStyle {
    /// 字の塗りと線の指定。
    pub(crate) fn text_paint(&self) -> TextPaint {
        self.text_paint.as_deref().copied().unwrap_or_default()
    }

    /// 字の塗りと線の指定を 1 つ書き換える。全部が初期値になれば持たない。
    pub(crate) fn change_text_paint(&mut self, change: impl FnOnce(&mut TextPaint)) {
        let mut paint = self.text_paint();
        change(&mut paint);
        self.text_paint = (paint != TextPaint::default()).then(|| Arc::new(paint));
    }

    /// `vertical-align: middle/top/bottom`. Not inherited.
    #[must_use]
    pub fn box_align(&self) -> BoxAlign {
        self.flags.box_align()
    }

    /// 線の種類が `none`（初期値）か `hidden` の辺・`outline`・段の間の線は、幅が無いものにする。
    /// 線を引くのに幅を書いていなければ、初期値の `medium`（3px）にする。書いた印を立てる
    /// ので、宣言を当て終えたスタイルに 1 回だけ呼ぶ。
    fn settle_line_widths(&mut self) {
        const MEDIUM: f32 = 3.0;
        let given = self.width_given;
        let settle = |width: &mut f32, bit: u8, line: Option<LineStyle>| {
            if matches!(line, None | Some(LineStyle::None | LineStyle::Hidden)) {
                *width = 0.0;
            } else if given & bit == 0 {
                *width = MEDIUM;
            }
        };
        settle(&mut self.outline_width, OUTLINE_GIVEN, self.outline_style);
        for (side, (width, line)) in self
            .border_widths
            .iter_mut()
            .zip(self.border_styles)
            .enumerate()
        {
            settle(width, 1 << side, line);
        }
        self.border_width = self.border_widths.iter().copied().fold(0.0, f32::max);
        let (mut width, color) = self.column_rule.unwrap_or((0.0, None));
        settle(&mut width, COLUMN_RULE_GIVEN, self.column_rule_style);
        self.width_given = BORDERS_GIVEN | OUTLINE_GIVEN | COLUMN_RULE_GIVEN;
        self.column_rule = (width > 0.0).then_some((width, color));
    }

    /// 継ぐ値だけを残した `display: contents` の形。余白・枠・背景・寸法・改ページ・浮動などは
    /// 初期値になる。counter の指定は、箱が無くても効く。
    fn without_box(&self) -> Self {
        let mut style = inherit_from_parent(self);
        style.custom_properties = self.custom_properties.clone();
        style.display = Display::Contents;
        style.display_none = self.display_none;
        style.counter_reset = self.counter_reset.clone();
        style.counter_set = self.counter_set.clone();
        style.counter_increment = self.counter_increment.clone();
        style
    }

    /// 絵のある背景の層を持つか。
    pub(crate) fn has_background_picture(&self) -> bool {
        self.backgrounds
            .as_ref()
            .is_some_and(|b| b.pictures.iter().any(|p| *p != BackgroundPicture::None))
    }

    /// 重ねた背景を書き換える。
    pub(super) fn change_backgrounds(&mut self, change: impl FnOnce(&mut Backgrounds)) {
        let mut backgrounds = self.backgrounds.as_deref().cloned().unwrap_or_default();
        change(&mut backgrounds);
        self.backgrounds = backgrounds.kept();
    }

    /// `visibility: hidden` の箱の塗りを透明にする。幅と飾りの有無は変えないので、
    /// 組みの寸法は変わらない。どれも継がない値なので、`visible` に戻した子には及ばない。
    fn hide_box_paint(&mut self) {
        const CLEAR: [u8; 4] = [0; 4];
        if self.background_color.is_some()
            || self.has_background_picture()
            || !self.box_shadow.is_empty()
        {
            self.background_color = Some(CLEAR);
        }
        self.backgrounds = None;
        self.box_shadow.clear();
        self.border_colors = [Some(CLEAR); 4];
        self.border_image_gradient = None;
        self.border_image_source = None;
        self.border_image_box = None;
        self.outline_color = Some(CLEAR);
        if let Some((width, _)) = self.column_rule {
            self.column_rule = Some((width, Some(CLEAR)));
        }
    }
}

/// `background-clip: text` は読まない（背景を字の形に切り抜かない）。そのままでは、字の形を背景に
/// 見せるために透明にした塗りや色の字が消えるので、この指定の要素では透明な塗りを捨て、要素が自分で
/// 書いた透明な `color` は親の色にする。
fn drop_clear_text_of_a_text_clip(
    style: &mut ComputedStyle,
    parent: &ComputedStyle,
    matched: &[MatchedDecl<'_>],
) {
    // 透明な塗りも色も無ければ、捨てるものが無い。宣言を探す前に返る。
    if style.color[3] != 0 && !style.text_paint().fill.is_some_and(|c| c[3] == 0) {
        return;
    }
    let last = |names: &[&str]| {
        matched
            .iter()
            .rev()
            .find(|decl| names.contains(&decl.5.as_ref()))
    };
    let clips = ["background-clip", "-webkit-background-clip", "background"];
    let clips_text = last(&clips).is_some_and(|decl| {
        split_top_level(&decl.6, ',').iter().any(|layer| {
            split_value_tokens(layer)
                .iter()
                .any(|token| token.eq_ignore_ascii_case("text"))
        })
    });
    if !clips_text {
        return;
    }
    if style.text_paint().fill.is_some_and(|c| c[3] == 0) {
        style.change_text_paint(|p| p.fill = None);
    }
    if style.color[3] == 0 && last(&["color"]).is_some() {
        style.color = parent.color;
        style.color_set = parent.color_set;
    }
}

/// カスケードで勝つ順の鍵（層・詳細度など）と、プロパティ名・値、値に `light-dark(` があるかの印、
/// 値を解析の時に読んだ結果。
type MatchedDecl<'a> = (
    u8,
    i64,
    (u32, u32, u32),
    usize,
    usize,
    Cow<'a, str>,
    Cow<'a, str>,
    bool,
    read::Read,
);

/// `img` の幅と高さがどちらも属性だけで決まることを伝える、内部の宣言の名前。CSS には
/// 書けない形にする。
const ATTRIBUTE_SIZE: &str = "\u{0}attribute-size";

/// HTML の見た目の属性を、CSS より弱い宣言にする（HTML の規格の Rendering の章）。本の宣言の
/// 一番下に置くので、UA の宣言と利用者の `!important` でない宣言には勝ち、本のスタイルシートと
/// `style` 属性のどの宣言にも負ける。
fn presentational_hints<'a>(elem: &ElemRef, vertical: bool, matched: &mut Vec<MatchedDecl<'a>>) {
    let tag = elem.tag.as_str();
    // 本の CSS や `style` 属性が片方の寸法だけを決めたら、属性のもう片方は使わず、比から出す
    // （HTML が属性の寸法を比の元にもするのと同じ）。`auto` の指定は、決めたうちに入れない。
    let (mut width_decided, mut height_decided) = (false, false);
    if tag == "img" {
        let (logical_width, logical_height) = if vertical {
            ("block-size", "inline-size")
        } else {
            ("inline-size", "block-size")
        };
        for decl in matched.iter() {
            let property = decl.5.as_ref();
            let width = property == "width" || property == logical_width;
            let height = property == "height" || property == logical_height;
            if (width || height)
                && !matches!(
                    &*ascii_lower(decl.6.trim()),
                    "auto" | "initial" | "unset" | "revert" | "revert-layer"
                )
            {
                width_decided |= width;
                height_decided |= height;
            }
        }
    }
    let mut push = |property: &'static str, value: Cow<'a, str>| {
        matched.push((
            tier::BOOK,
            i64::MIN,
            (0, 0, 0),
            usize::MAX,
            0,
            Cow::Borrowed(property),
            value,
            false,
            read::Read::Later,
        ));
    };
    if matches!(tag, "ol" | "ul" | "li") {
        if let Some(kind) = elem.attr("type") {
            let value = match kind {
                "1" => "decimal",
                "a" => "lower-alpha",
                "A" => "upper-alpha",
                "i" => "lower-roman",
                "I" => "upper-roman",
                _ => ["disc", "circle", "square", "none"]
                    .into_iter()
                    .find(|name| kind.eq_ignore_ascii_case(name))
                    .unwrap_or_default(),
            };
            if !value.is_empty() {
                push("list-style-type", Cow::Borrowed(value));
            }
        }
    }
    if matches!(
        tag,
        "p" | "div"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "thead"
            | "tbody"
            | "tfoot"
            | "tr"
            | "td"
            | "th"
    ) {
        if let Some(align) = elem.attr("align") {
            if let Some(value) = ["left", "center", "right", "justify"]
                .into_iter()
                .find(|name| align.eq_ignore_ascii_case(name))
            {
                push("text-align", Cow::Borrowed(value));
            }
        }
    }
    let colour = |name| {
        let value = elem.attr(name)?.trim();
        if parse_color(value).is_some() {
            Some(value.to_string())
        } else {
            // 古い書き方では `#` を省ける。
            let hex = format!("#{value}");
            parse_color(&hex).map(|_| hex)
        }
    };
    if matches!(tag, "font" | "hr") {
        if let Some(value) = colour("color") {
            push("color", Cow::Owned(value));
        }
    }
    if tag == "font" {
        if let Some(face) = elem.attr("face").filter(|face| !face.trim().is_empty()) {
            push("font-family", Cow::Owned(face.to_string()));
        }
    }
    if tag == "body" {
        if let Some(value) = colour("text") {
            push("color", Cow::Owned(value));
        }
    }
    if matches!(
        tag,
        "body" | "table" | "thead" | "tbody" | "tfoot" | "tr" | "td" | "th"
    ) {
        if let Some(value) = colour("bgcolor") {
            push("background-color", Cow::Owned(value));
        }
    }
    if tag == "img" {
        let mut sizes = 0;
        for name in ["width", "height"] {
            if (name == "width" && height_decided && !width_decided)
                || (name == "height" && width_decided && !height_decided)
            {
                continue;
            }
            // HTML の寸法は、px の数か百分率。
            let Some(value) = elem.attr(name).map(str::trim) else {
                continue;
            };
            let (number, unit) = match value.strip_suffix('%') {
                Some(number) => (number, "%"),
                None => (value, "px"),
            };
            // 割合の高さは、高さの決まらない本文では `auto` と同じになるので、比から出す。
            if name == "height" && unit == "%" {
                continue;
            }
            if number
                .parse::<f32>()
                .is_ok_and(|n| n.is_finite() && n >= 0.0)
            {
                sizes += 1;
                push(name, Cow::Owned(format!("{number}{unit}")));
            }
        }
        // 両方が属性の寸法なら、ページに収めるときも比を保つ。
        if sizes == 2 && !width_decided && !height_decided {
            push(ATTRIBUTE_SIZE, Cow::Borrowed(""));
        }
    }
}

impl DeclEnv<'_> {
    /// 論理の寸法と辺を読む向きが縦か。
    fn is_vertical(&self) -> bool {
        self.flow.is_some_and(|f| f.vertical)
    }
}

/// 宣言を適用するときに、プロパティによらず使う値。
#[derive(Clone, Copy)]
struct DeclEnv<'a> {
    /// この要素の `font-size`（px）。`em` はこれに対して解く。
    em: f32,
    /// `font-size` の `em`・`%` を解く基準（根の要素なら根の字の大きさ、そうでなければ親の字の大きさ）。
    parent_font: f32,
    ctx: &'a ResolveContext<'a>,
    parent: &'a ComputedStyle,
    /// 親の行の高さの倍率（親の字の大きさに対して）。
    parent_lh: f32,
    /// `@font-feature-values` を引くための、いま解いているスタイルシート。
    sheet: &'a StyleSheet,
    /// この要素の論理の指定を読む向き。論理の指定も向きの上書きも無ければ `None`。
    flow: Option<rotate::Flow>,
}

/// 1 つの宣言（プロパティと、`var()` を解いて前後の空白を除いた値）を `style` へ反映する。
/// どのプロパティも 1 つのまとまりの関数だけが受け持つので、並べる順は結果に関わらない。
fn apply_declaration(style: &mut ComputedStyle, prop: &str, v: &str, env: &DeclEnv<'_>) {
    // 読めない値の宣言は捨てて、前の有効な宣言を残す（CSS の決まり）。
    if !valid::is_valid(prop, v, env.em, env.ctx) {
        return;
    }
    apply_valid(style, prop, v, env);
}

/// [`apply_declaration`] と同じ結果を、解析の時に読んだ `read` を使って出す。
fn apply_read(style: &mut ComputedStyle, prop: &str, v: &str, env: &DeclEnv<'_>, read: read::Read) {
    match read {
        read::Read::Later => apply_declaration(style, prop, v, env),
        read::Read::Valid if read::bases_are_small(env.em, env.ctx) => {
            apply_valid(style, prop, v, env);
        }
        read::Read::Valid => apply_declaration(style, prop, v, env),
        read::Read::Color(c) if prop == "color" => {
            style.color = c;
            style.color_set = true;
        }
        read::Read::Color(c) => style.background_color = Some(c),
    }
}

/// 文法を確かめた宣言を `style` へ反映する。
fn apply_valid(style: &mut ComputedStyle, prop: &str, v: &str, env: &DeclEnv<'_>) {
    let _ = apply_font_declaration(style, prop, v, env)
        || apply_text_layout_declaration(style, prop, v, env)
        || apply_text_style_declaration(style, prop, v, env)
        || apply_paint_declaration(style, prop, v, env)
        || apply_box_model_declaration(style, prop, v, env)
        || apply_positioning_declaration(style, prop, v, env)
        || apply_border_declaration(style, prop, v, env)
        || apply_border_decor_declaration(style, prop, v, env)
        || apply_flex_grid_declaration(style, prop, v, env)
        || apply_list_table_declaration(style, prop, v, env)
        || apply_all_declaration(style, prop, v, env);
}

impl ComputedStyle {
    /// ページと違う向きの箱にする要素なら、その箱が縦書きか。`page_vertical` はページの向き。
    /// 設定が本の向きを上書きした組版では、違う向きの箱を作らない。
    ///
    /// `writing_mode` の欄は本の指定のままで、組む向きとは限らないので、組版はここで聞く。
    pub(crate) fn orthogonal(&self, page_vertical: bool, ctx: &ResolveContext) -> Option<bool> {
        if ctx.forced_vertical.is_some() {
            return None;
        }
        let wants_vertical = match self.writing_mode? {
            ElementWritingMode::HorizontalTb => false,
            mode if mode.is_known_vertical() => true,
            _ => return None,
        };
        (wants_vertical != page_vertical).then_some(wants_vertical)
    }
}

/// 背景に画像を 1 枚の絵として置くか。
fn shows_one_background_picture(matched: &[MatchedDecl<'_>]) -> bool {
    let has = |props: &[&str], f: &dyn Fn(&str) -> bool| {
        matched
            .iter()
            .any(|d| props.contains(&d.5.as_ref()) && f(&d.6.to_ascii_lowercase()))
    };
    has(&["background", "background-image"], &|v| {
        v.contains("url(") || (v.contains("image-set(") && extract_url(v).is_some())
    }) && (has(
        &["background", "background-repeat", "background-size"],
        &|v| {
            v.split_whitespace()
                .any(|t| matches!(t, "no-repeat" | "cover" | "contain"))
        },
    ) || has(&["background-size"], &|v| v.trim() != "auto"))
}

/// 継承するプロパティだけを親から受け取り、残りは初期値にした計算済みのスタイル。
/// `from-font` を指定した要素の、字体を選ぶ指定。
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct FromFontFace {
    pub(crate) font_family: Option<String>,
    pub(crate) user_font_family: Option<std::sync::Arc<String>>,
    pub(crate) font_weight: u16,
    pub(crate) italic: bool,
}

/// `from-font` の数は指定した要素の字体で決まるので、子はその指定を持ち回る。
pub(crate) fn inherited_from_font_face(
    parent: &ComputedStyle,
) -> Option<std::sync::Arc<FromFontFace>> {
    parent.font_size_adjust.is_from_font().then(|| {
        parent.from_font_face.clone().unwrap_or_else(|| {
            std::sync::Arc::new(FromFontFace {
                font_family: parent.font_family.clone(),
                user_font_family: parent.user_font_family.clone(),
                font_weight: parent.font_weight,
                italic: parent.italic,
            })
        })
    })
}

pub(crate) fn inherit_from_parent(parent: &ComputedStyle) -> ComputedStyle {
    ComputedStyle {
        font_size: parent.font_size,
        flags: parent.flags.without_box_align().inherited(),
        han: parent.han,
        word_lang: parent.word_lang,
        font_family: parent.font_family.clone(),
        user_font_family: parent.user_font_family.clone(),
        font_weight: parent.font_weight,
        italic: parent.italic,
        color: parent.color,
        color_set: parent.color_set,
        text_indent: parent.text_indent,
        line_height: parent.line_height,
        text_align: parent.text_align,
        text_align_set: parent.text_align_set,
        text_emphasis: parent.text_emphasis,
        emphasis_mark: parent.emphasis_mark.clone(),
        emphasis_color: parent.emphasis_color,
        emphasis_under: parent.emphasis_under,
        orphans: parent.orphans,
        widows: parent.widows,
        tab_size: parent.tab_size,
        text_spacing_trim: parent.text_spacing_trim,
        text_autospace: parent.text_autospace,
        ruby_merge: parent.ruby_merge,
        ruby_overhang: parent.ruby_overhang,
        hyphenate_character: parent.hyphenate_character.clone(),
        hyphenate_limit_chars: parent.hyphenate_limit_chars,
        hyphenate_limit_lines: parent.hyphenate_limit_lines,
        text_wrap: parent.text_wrap,
        ruby_under: parent.ruby_under,
        hyphens: parent.hyphens,
        letter_spacing: parent.letter_spacing,
        underline: parent.underline,
        overline: parent.overline,
        line_through: parent.line_through,
        visibility_hidden: parent.visibility_hidden,
        visibility_collapse: parent.visibility_collapse,
        all_small_caps: parent.all_small_caps,
        text_transform: parent.text_transform,
        white_space: parent.white_space,
        break_all: parent.break_all,
        keep_all: parent.keep_all,
        list_style_type: parent.list_style_type.clone(),
        direction_rtl: parent.direction_rtl,
        images: parent.images,
        small_caps: parent.small_caps,
        decoration_style: parent.decoration_style,
        writing_mode: parent.writing_mode,
        text_orientation: parent.text_orientation,
        custom_properties: parent.custom_properties.clone(),
        text_shadow: parent.text_shadow.clone(),
        text_paint: parent.text_paint.clone(),
        quotes: parent.quotes.clone(),
        line_break: parent.line_break,
        text_justify: parent.text_justify,
        edges: parent.edges,
        overflow_wrap: parent.overflow_wrap,
        word_spacing: parent.word_spacing,
        font_variant_numeric: parent.font_variant_numeric.clone(),
        font_variant_ligatures: parent.font_variant_ligatures.clone(),
        font_variant_position: parent.font_variant_position,
        font_variant_east_asian: parent.font_variant_east_asian.clone(),
        font_variant_alternates: parent.font_variant_alternates.clone(),
        font_feature_settings: parent.font_feature_settings.clone(),
        font_kerning: parent.font_kerning,
        font_stretch: parent.font_stretch,
        font_size_adjust: parent.font_size_adjust,
        from_font_face: inherited_from_font_face(parent),
        font_variation_settings: parent.font_variation_settings.clone(),
        unicode_bidi: parent.unicode_bidi,
        caption_side: parent.caption_side,
        empty_cells: parent.empty_cells,
        border_collapse: parent.border_collapse,
        border_spacing: parent.border_spacing,
        list_style_position: parent.list_style_position,
        list_style_image: parent.list_style_image.clone(),
        ruby_align: parent.ruby_align,
        ..ComputedStyle::default()
    }
}

/// `css` に `light-dark(` か `color-scheme` があるか（大文字小文字は問わない）。確保しない。
fn mentions_scheme(css: &str) -> bool {
    has_light_dark(css)
        || css
            .as_bytes()
            .windows(12)
            .any(|w| w.eq_ignore_ascii_case(b"color-scheme"))
}

/// 1 つの値の中で解く `light-dark(` の数の上限。超える値は置き換えない（入れ子の深さもこれ以下になる）。
const MAX_LIGHT_DARK: usize = 64;

/// 値に色を書ける性質か（カスタムプロパティを含む）。
fn takes_a_colour(prop: &str) -> bool {
    let prop = ["-webkit-", "-epub-"]
        .iter()
        .find_map(|prefix| prop.strip_prefix(prefix))
        .unwrap_or(prop);
    if prop.starts_with("--") || prop.ends_with("color") {
        return true;
    }
    if prop.starts_with("border") {
        return !["width", "style", "radius", "collapse", "spacing"]
            .iter()
            .any(|end| prop.ends_with(end));
    }
    matches!(
        prop,
        "background"
            | "background-image"
            | "outline"
            | "text-decoration"
            | "text-emphasis"
            | "column-rule"
            | "box-shadow"
            | "text-shadow"
            | "text-stroke"
            | "filter"
            | "backdrop-filter"
            | "mask"
            | "mask-image"
    )
}

/// `value` に `light-dark(` があるか（大文字小文字は問わない）。確保しない。
fn has_light_dark(value: &str) -> bool {
    value
        .as_bytes()
        .windows(11)
        .any(|w| w.eq_ignore_ascii_case(b"light-dark("))
}

/// `value` の中の `light-dark(明るい色, 暗い色)` を、`scheme` の側の色にした値。無ければ `None`。
/// 引用符の中の字は変えない。引数が 2 つでないものは、そのまま残す（値の検査で捨てる）。
/// 入れ子は、内側から 1 回のなめで解く。
pub(crate) fn resolve_light_dark(value: &str, scheme: crate::ColorScheme) -> Option<String> {
    if !has_light_dark(value) {
        return None;
    }
    /// 開いている `light-dark(`。位置は `out` の中のバイト位置。
    struct Function {
        start: usize,
        args: usize,
        comma: usize,
        commas: usize,
    }
    let mut out = String::with_capacity(value.len());
    let mut open: Vec<Option<Function>> = Vec::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let mut functions = 0usize;
    let mut changed = false;
    for c in value.chars() {
        if let Some(q) = quote {
            out.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            '"' | '\'' => quote = Some(c),
            '(' => {
                let head = out.len().checked_sub(10).filter(|&start| {
                    out.as_bytes()[start..].eq_ignore_ascii_case(b"light-dark")
                        && !out.as_bytes()[..start]
                            .last()
                            .is_some_and(|&b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                });
                if head.is_some() {
                    functions += 1;
                    if functions > MAX_LIGHT_DARK {
                        return None;
                    }
                }
                open.push(head.map(|start| Function {
                    start,
                    args: out.len() + 1,
                    comma: 0,
                    commas: 0,
                }));
            }
            ',' => {
                if let Some(Some(function)) = open.last_mut() {
                    function.commas += 1;
                    function.comma = out.len();
                }
            }
            ')' => {
                if let Some(Some(function)) = open.pop() {
                    if function.commas == 1 {
                        let side = match scheme {
                            crate::ColorScheme::Light => &out[function.args..function.comma],
                            crate::ColorScheme::Dark => &out[function.comma + 1..],
                        };
                        let side = side.trim().to_string();
                        out.truncate(function.start);
                        out.push_str(&side);
                        changed = true;
                        continue;
                    }
                }
            }
            _ => {}
        }
        out.push(c);
    }
    changed.then_some(out)
}

/// 1 バイトに詰めた印。
///
/// - 要素の言語が、漢字の字形の地域を決めない言語（`en` など）だと分かったか（`han_off`）。立つと、欧文と
///   共用の約物（“ ” … — など）だけの語を、地域の家族で引かない。漢字の地域（`han`）は外側のままで、
///   内側の `lang` が地域を決める言語（`ja` など）なら下りる。空の値や読めない値では変えない。
/// - CSS の `color-scheme`。`light-dark()` が取る側を決める。
///
/// - CSS の `vertical-align` の `middle`・`top`・`bottom`。
/// - 要素の言語（`xml:lang`・`lang`）が決めた、語を分ける辞書の選び方。
///
/// 上の 2 つと言語は継ぎ、`all` でも `han_off` は消えない。`vertical-align` は継がないので、子の計算の初めに戻す。
/// `img` の寸法の印と、ずれを渡す印も継がない。
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct CascadeFlags(u16);

impl CascadeFlags {
    const HAN_OFF: u16 = 1;
    /// 祖先か自分の `style` 属性に配色の語がある。継いだカスタムプロパティに残るので、子もなめる。
    const MENTIONS_SCHEME: u16 = 8;
    /// `img` の寸法の両方が、HTML の属性から来た。継がない。
    const SIZE_FROM_ATTRIBUTES: u16 = 256;
    /// `a` 要素の `text-decoration` が線を外した。リンクの下線を引かない。`a` の中にだけ継ぐ。
    const LINK_PLAIN: u16 = 512;
    /// 中の行内の要素へ `vertical-align` のずれを渡す。ブロックや別の行を組む要素は渡さない。継がない。
    const PASSES_SHIFT: u16 = 1024;
    /// `padding` の指定が既定の値だけ。行の字下げとして足し、箱は作らない。継がない。
    /// 箱の木が入ったら外す。
    const UA_PADDING: u16 = 4096;

    fn passes_shift(self) -> bool {
        self.0 & Self::PASSES_SHIFT != 0
    }

    fn set_passes_shift(&mut self, passes: bool) {
        self.0 = (self.0 & !Self::PASSES_SHIFT) | (u16::from(passes) * Self::PASSES_SHIFT);
    }

    pub(crate) fn ua_padding(self) -> bool {
        self.0 & Self::UA_PADDING != 0
    }

    fn set_ua_padding(&mut self, ua: bool) {
        self.0 = (self.0 & !Self::UA_PADDING) | (u16::from(ua) * Self::UA_PADDING);
    }

    pub(crate) fn link_plain(self) -> bool {
        self.0 & Self::LINK_PLAIN != 0
    }

    fn set_link_plain(&mut self, plain: bool) {
        self.0 = if plain {
            self.0 | Self::LINK_PLAIN
        } else {
            self.0 & !Self::LINK_PLAIN
        };
    }

    /// `display` に行内でない値を書いた。指定の無い `display` と `block` を見分ける。継がない。
    const OWN_BLOCK: u16 = 2048;

    fn inherited(self) -> Self {
        Self(
            self.0
                & !(Self::SIZE_FROM_ATTRIBUTES
                    | Self::PASSES_SHIFT
                    | Self::UA_PADDING
                    | Self::OWN_BLOCK),
        )
    }

    pub(crate) fn own_block(self) -> bool {
        self.0 & Self::OWN_BLOCK != 0
    }

    pub(crate) fn set_own_block(&mut self, block: bool) {
        self.0 = (self.0 & !Self::OWN_BLOCK) | if block { Self::OWN_BLOCK } else { 0 };
    }

    pub(crate) fn size_from_attributes(self) -> bool {
        self.0 & Self::SIZE_FROM_ATTRIBUTES != 0
    }

    fn set_size_from_attributes(&mut self) {
        self.0 |= Self::SIZE_FROM_ATTRIBUTES;
    }

    const BOX_ALIGN: u16 = 0b11_0000;

    fn box_align(self) -> BoxAlign {
        match (self.0 & Self::BOX_ALIGN) >> 4 {
            1 => BoxAlign::Middle,
            2 => BoxAlign::Top,
            3 => BoxAlign::Bottom,
            _ => BoxAlign::Baseline,
        }
    }

    fn without_box_align(self) -> Self {
        Self(self.0 & !Self::BOX_ALIGN)
    }

    fn set_box_align(&mut self, align: BoxAlign) {
        self.0 = (self.0 & !Self::BOX_ALIGN) | (u16::from(align as u8) << 4);
    }

    fn mentions_scheme(self) -> bool {
        self.0 & Self::MENTIONS_SCHEME != 0
    }

    fn set_mentions_scheme(&mut self, mentions: bool) {
        self.0 = (self.0 & !Self::MENTIONS_SCHEME) | (u16::from(mentions) << 3);
    }

    pub(crate) fn han_off(self) -> bool {
        self.0 & Self::HAN_OFF != 0
    }

    fn set_han_off(&mut self, off: bool) {
        self.0 = (self.0 & !Self::HAN_OFF) | u16::from(off);
    }

    fn scheme(self) -> SchemeProperty {
        match (self.0 >> 1) & 3 {
            1 => SchemeProperty::Light,
            2 => SchemeProperty::Dark,
            _ => SchemeProperty::Normal,
        }
    }

    fn set_scheme(&mut self, scheme: SchemeProperty) {
        self.0 = (self.0 & !0b110) | (u16::from(scheme as u8) << 1);
    }
}

/// 旗のビットがどれも重ならないことを、定数の並びから確かめる。旗を足したら、ここにも足す。
const _: () = {
    let bits = [
        CascadeFlags::HAN_OFF,
        CascadeFlags::MENTIONS_SCHEME,
        CascadeFlags::BOX_ALIGN,
        CascadeFlags::SIZE_FROM_ATTRIBUTES,
        CascadeFlags::LINK_PLAIN,
        CascadeFlags::PASSES_SHIFT,
        CascadeFlags::OWN_BLOCK,
        CascadeFlags::UA_PADDING,
    ];
    let (mut seen, mut i) = (0u16, 0);
    while i < bits.len() {
        assert!(seen & bits[i] == 0, "CascadeFlags のビットが重なっている");
        seen |= bits[i];
        i += 1;
    }
};

/// 要素の CSS `color-scheme`。継ぐ。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum SchemeProperty {
    /// どこにも書かれていないか、`normal`、両方の配色を挙げた値。設定の側。
    #[default]
    Normal,
    Light,
    Dark,
}

impl SchemeProperty {
    /// `color-scheme` の値を読む。空の値は `None`。
    fn parse(value: &str, parent: Self) -> Option<Self> {
        let value = ascii_lower(value.trim());
        match &*value {
            "" => return None,
            "inherit" | "unset" => return Some(parent),
            "initial" | "revert" | "revert-layer" => return Some(Self::Normal),
            _ => {}
        }
        let has = |name| value.split_ascii_whitespace().any(|token| token == name);
        Some(match (has("light"), has("dark")) {
            (true, false) => Self::Light,
            (false, true) => Self::Dark,
            _ => Self::Normal,
        })
    }

    /// `light-dark()` が取る側。
    fn side(self, ctx: &ResolveContext) -> crate::ColorScheme {
        match self {
            Self::Light => crate::ColorScheme::Light,
            Self::Dark => crate::ColorScheme::Dark,
            Self::Normal => ctx.color_scheme,
        }
    }
}

/// font-family・font-weight・font-variant など、字体に関わるプロパティを、`style` へ反映する。
/// 扱うプロパティなら `true`、扱わないなら何もせず `false` を返す。
fn apply_font_declaration(
    style: &mut ComputedStyle,
    _prop: &str,
    v: &str,
    env: &DeclEnv<'_>,
) -> bool {
    let DeclEnv {
        parent_font,
        parent,
        ctx,
        sheet,
        ..
    } = *env;
    match _prop {
        "font-size" => {}
        "font-family" => {
            // Keep the whole fallback list; layout
            // picks the primary and uses the rest for
            // unicode-range / missing-glyph fallback.
            style.font_family = family_list(v);
        }
        "font-weight" => {
            style.font_weight = parse_weight(v, parent.font_weight);
        }
        "font-style" => {
            style.italic = v.starts_with("italic") || v.starts_with("oblique");
        }
        "font-variant" => {
            let v = ascii_lower(v);
            style.all_small_caps = v.contains("all-small-caps");
            style.small_caps = style.all_small_caps || v.contains("small-caps");
            style.font_variant_numeric = numeric_font_features(&v);
            style.font_variant_ligatures = ligature_font_features(&v);
            style.font_variant_position = FontVariantPosition::parse(&v);
            style.font_variant_east_asian = east_asian_font_features(&v);
            style.font_variant_alternates = Box::default();
        }
        "font-variant-caps" => {
            let v = ascii_lower(v);
            style.all_small_caps = v.contains("all-small-caps");
            style.small_caps = style.all_small_caps || v.contains("small-caps");
        }
        "font-variant-numeric" => {
            style.font_variant_numeric = numeric_font_features(&v.to_ascii_lowercase());
        }
        "font-variant-ligatures" => {
            style.font_variant_ligatures = ligature_font_features(&v.to_ascii_lowercase());
        }
        "font-variant-position" => {
            style.font_variant_position = FontVariantPosition::parse(&v.to_ascii_lowercase());
        }
        "font-variant-east-asian" => {
            style.font_variant_east_asian = east_asian_font_features(&v.to_ascii_lowercase());
        }
        "font-variant-alternates" => {
            style.font_variant_alternates = v.to_ascii_lowercase().into_boxed_str();
            // styleset(name) etc. resolve through
            // @font-feature-values at layout time via
            // font_feature_settings merge below.
            for token in split_value_tokens(v) {
                if let Some(open) = token.find('(') {
                    if let Some(close) = token.find(')') {
                        let name = &token[open + 1..close];
                        if let Some(features) = sheet.font_feature_values.get(name.trim()) {
                            style.font_feature_settings.extend(features.iter().cloned());
                        }
                    }
                }
            }
        }
        "font-feature-settings" => {
            style.font_feature_settings = parse_feature_settings(v);
        }
        "font-kerning" => style.font_kerning = FontKerning::parse(&v.to_ascii_lowercase()),
        "font-stretch" | "font-width" => {
            let v = ascii_lower(v.trim());
            style.font_stretch = font_stretch_keyword(&v)
                .or_else(|| v.strip_suffix('%').and_then(|n| n.parse::<f32>().ok()))
                .unwrap_or(100.0)
                .clamp(10.0, 400.0);
        }
        "font-variation-settings" => {
            style.font_variation_settings = split_top_level(v, ',')
                .iter()
                .filter_map(|part| {
                    let tokens = split_value_tokens(part.trim());
                    let tag = tokens.first()?.trim_matches(['"', '\'']).to_string();
                    let value = tokens.get(1)?.parse::<f32>().ok()?;
                    Some((tag, value))
                })
                .take(32)
                .collect();
        }
        "font-optical-sizing" => {}
        "font" => {
            // font: [style] [variant] [weight] size[/line-height] family
            let tokens = split_value_tokens(v);
            let mut size_idx = None;
            // 書かなかった欄は初期値に戻る。大きさが読めなければ何も変えない。
            let (mut italic, mut small_caps, mut weight, mut stretch) = (false, false, 400, 100.0);
            for (i, token) in tokens.iter().enumerate() {
                let t = ascii_lower(token);
                match &*t {
                    "italic" | "oblique" => italic = true,
                    "small-caps" => small_caps = true,
                    "bold" | "bolder" | "lighter" => weight = parse_weight(&t, parent.font_weight),
                    "normal" => {}
                    _ => {
                        if let Ok(w) = t.parse::<u16>() {
                            if (1..=1000).contains(&w) {
                                weight = w;
                                continue;
                            }
                        }
                        if let Some(percent) = font_stretch_keyword(&t) {
                            stretch = percent;
                            continue;
                        }
                        let size_part = t.split('/').next().unwrap_or("");
                        if is_font_size_keyword(size_part)
                            || (parse_length(size_part, parent_font, ctx).is_some()
                                && size_part.chars().next().is_some_and(|c| c.is_ascii_digit()))
                        {
                            size_idx = Some(i);
                            break;
                        }
                    }
                }
            }
            if let Some(i) = size_idx {
                style.italic = italic;
                style.small_caps = small_caps;
                style.all_small_caps = false;
                style.font_weight = weight;
                style.font_stretch = stretch;
                style.font_size_adjust = SizeAdjust::NONE;
                style.line_height = None;
                style.font_variant_numeric = Vec::new();
                style.font_variant_ligatures = Vec::new();
                style.font_variant_position = FontVariantPosition::Normal;
                style.font_variant_east_asian = Vec::new();
                style.font_variant_alternates = Box::default();
                style.font_kerning = FontKerning::Auto;
                let token = tokens[i].clone();
                if let Some(px) =
                    parse_font_size(token.split('/').next().unwrap_or(""), parent_font, ctx)
                {
                    let cap = ctx.font_size_cap.max(1.0);
                    style.font_size = px.clamp(1.0, cap);
                }
                // 一括指定は、書かない `line-height` を `normal` に戻す。
                style.line_height = None;
                if let Some((_, lh)) = token.split_once('/') {
                    // 基準は、今この一括指定で決めた字の大きさ。
                    if lh.eq_ignore_ascii_case("normal") {
                        style.line_height = None;
                    } else if let Some(lh) = parse_line_height(lh, style.font_size, env) {
                        style.line_height = Some(lh);
                    }
                }
                if i + 1 < tokens.len() {
                    style.font_family = family_list(&tokens[i + 1..].join(" "));
                }
            }
        }
        _ => return false,
    }
    true
}

/// 行の組み方（行揃え・折り返し・禁則・書字方向・字間）に関わるプロパティを、`style` へ反映する。
/// 扱うプロパティなら `true`、扱わないなら何もせず `false` を返す。
fn apply_text_layout_declaration(
    style: &mut ComputedStyle,
    prop: &str,
    v: &str,
    env: &DeclEnv<'_>,
) -> bool {
    let DeclEnv { ctx, em, .. } = *env;
    match prop {
        "text-indent" => {
            if let Some((px, rules)) = parse_text_indent(v, em, ctx) {
                style.text_indent = Some(px);
                style.edges.copy_from(rules, EdgeRules::INDENT);
            }
        }
        "line-height" => {
            if v.eq_ignore_ascii_case("normal") {
                style.line_height = None;
            } else if let Some(lh) = parse_line_height(v, em, env) {
                style.line_height = Some(lh);
            }
        }
        "text-align" => {
            // `justify-all` は、最後の行も両端揃えにする。
            style.text_align_last =
                (v.eq_ignore_ascii_case("justify-all")).then_some(TextAlign::Justify);
            let inherited_set = style.text_align_set;
            style.text_align_set = match &*ascii_lower(v) {
                "start" => false,
                "-internal-center" => true,
                _ => true,
            };
            style.text_align = match &*ascii_lower(v) {
                "center" => TextAlign::Center,
                "right" | "end" => TextAlign::End,
                "justify" | "justify-all" => TextAlign::Justify,
                // `th` の既定（`UA_CSS`）。親の値が初期値でなければ、親の値のままにする。
                "-internal-center" if inherited_set => style.text_align,
                "-internal-center" => TextAlign::Center,
                _ => TextAlign::Start,
            };
        }
        "text-combine-upright" | "-epub-text-combine" => {
            // `-epub-text-combine`・`-webkit-text-combine` は `normalize_property` で
            // `-epub-text-combine` になる。EPUB 3.0 の `horizontal`（と `horizontal 整数`）は
            // 「組む」、`none` は「組まない」。接頭辞のない `text-combine-upright` は
            // `horizontal` を読まない。
            let (combine, max_digits) = parse_text_combine(v, prop == "-epub-text-combine");
            style.text_combine_upright = combine;
            style.text_combine_max_digits = max_digits;
        }
        "tab-size" => {
            style.tab_size = if let Ok(n) = v.trim().parse::<f32>() {
                n.clamp(0.0, 100.0)
            } else {
                parse_length(v, em, ctx)
                    .map(|px| (px / (em * 0.5)).clamp(0.0, 100.0))
                    .unwrap_or(style.tab_size)
            };
        }
        "hyphenate-limit-chars" => {
            let nums: Vec<usize> = v
                .split_whitespace()
                .map(|t| t.parse::<usize>().unwrap_or(0))
                .collect();
            if !nums.is_empty() {
                let at = |i: usize, max: usize| {
                    let n = nums.get(i).copied().unwrap_or(2).clamp(1, max);
                    u8::try_from(n).unwrap_or(u8::MAX)
                };
                style.hyphenate_limit_chars = (at(0, 100), at(1, 50), at(2, 50));
            }
        }
        "hyphenate-limit-lines" => {
            let v = v.trim();
            if v.eq_ignore_ascii_case("no-limit") {
                style.hyphenate_limit_lines = NO_HYPHEN_LIMIT;
            } else if let Ok(lines) = v.parse::<u32>() {
                // 254 行より多い上限は、254 行と同じ。
                style.hyphenate_limit_lines = lines.min(u32::from(NO_HYPHEN_LIMIT - 1)) as u8;
            }
        }
        "text-wrap" | "text-wrap-mode" | "text-wrap-style" => {
            let v = ascii_lower(v.trim());
            style.text_wrap = TextWrap::parse(&v);
        }
        "letter-spacing" => {
            if v.eq_ignore_ascii_case("normal") {
                style.letter_spacing = 0.0;
            } else if let Some(px) = parse_text_length(v, em, ctx) {
                style.letter_spacing = px.clamp(-em, em * 4.0);
            }
        }
        "hyphens" | "-epub-hyphens" | "-webkit-hyphens" => {
            style.hyphens = match &*ascii_lower(v) {
                "none" => Some(Hyphens::None),
                "manual" => Some(Hyphens::Manual),
                "auto" => Some(Hyphens::Auto),
                _ => style.hyphens,
            };
        }
        "white-space" => {
            style.white_space = match &*ascii_lower(v) {
                "pre" => WhiteSpace::Pre,
                "pre-wrap" | "break-spaces" => WhiteSpace::PreWrap,
                "nowrap" => WhiteSpace::Nowrap,
                "pre-line" => WhiteSpace::PreLine,
                _ => WhiteSpace::Normal,
            };
        }
        "word-break" => {
            style.break_all = v.eq_ignore_ascii_case("break-all");
            style.keep_all = v.eq_ignore_ascii_case("keep-all");
        }
        "overflow-wrap" | "word-wrap" => {
            style.overflow_wrap = OverflowWrap::parse(&v.to_ascii_lowercase());
        }
        "vertical-align" => {
            let v = ascii_lower(v);
            style.flags.set_box_align(match &*v {
                "middle" => BoxAlign::Middle,
                "top" => BoxAlign::Top,
                "bottom" => BoxAlign::Bottom,
                _ => BoxAlign::Baseline,
            });
            style.cell_valign = match &*v {
                "top" => CellVAlign::Top,
                "middle" => CellVAlign::Middle,
                "bottom" => CellVAlign::Bottom,
                _ => CellVAlign::Baseline,
            };
            style.baseline_shift = match &*v {
                "super" => 0.35,
                "sub" => -0.2,
                _ => parse_length(&v, em, ctx).map(|px| px / em).unwrap_or(0.0),
            }
            .clamp(-1.0, 1.0);
            style.own_shift = style.baseline_shift;
        }
        "direction" => {
            style.direction_rtl = v.eq_ignore_ascii_case("rtl");
        }
        "writing-mode" | "-epub-writing-mode" => {
            style.writing_mode = Some(ElementWritingMode::parse(&v.to_ascii_lowercase()));
        }
        "image-orientation" => {
            if v.eq_ignore_ascii_case("none") {
                style.images.set_as_stored(true);
            } else if v.eq_ignore_ascii_case("from-image") {
                style.images.set_as_stored(false);
            }
        }
        "image-rendering" => {
            use crate::display::ImageRendering;
            let rendering = match &*ascii_lower(v) {
                "pixelated" | "crisp-edges" | "-moz-crisp-edges" => ImageRendering::Pixelated,
                "auto" | "smooth" | "high-quality" | "-webkit-optimize-contrast" => {
                    ImageRendering::Auto
                }
                _ => style.images.rendering(),
            };
            style.images.set_rendering(rendering);
        }
        "text-orientation" => {
            style.text_orientation = Some(TextOrientation::parse(&v.to_ascii_lowercase()));
        }
        "text-overflow" => style.text_overflow = TextOverflow::parse(&v.to_ascii_lowercase()),
        "line-break" => style.line_break = LineBreak::parse(&v.to_ascii_lowercase()),
        "text-justify" => style.text_justify = TextJustify::parse(&v.to_ascii_lowercase()),
        "text-align-last" => {
            style.text_align_last = Some(match &*ascii_lower(v) {
                "center" => TextAlign::Center,
                "right" | "end" => TextAlign::End,
                "justify" => TextAlign::Justify,
                _ => TextAlign::Start,
            });
        }
        "hanging-punctuation" => {
            if let Some(rules) = parse_hanging_punctuation(v) {
                style.edges.copy_from(rules, EdgeRules::HANG);
            }
        }
        "word-spacing" => {
            style.word_spacing = if v.eq_ignore_ascii_case("normal") {
                0.0
            } else {
                parse_text_length(v, em, ctx)
                    .unwrap_or(0.0)
                    .clamp(-em, em * 4.0)
            };
        }
        "unicode-bidi" => style.unicode_bidi = UnicodeBidi::parse(&v.to_ascii_lowercase()),
        _ => return false,
    }
    true
}

/// 文字の見た目（色・下線・圏点・ルビ・生成する内容・カウンター）に関わるプロパティを、`style` へ反映する。
/// 扱うプロパティなら `true`、扱わないなら何もせず `false` を返す。
fn apply_text_style_declaration(
    style: &mut ComputedStyle,
    prop: &str,
    v: &str,
    env: &DeclEnv<'_>,
) -> bool {
    let DeclEnv { ctx, em, .. } = *env;
    match prop {
        "color" => {
            if let Some(c) = parse_color(v) {
                style.color = c;
                style.color_set = true;
            }
        }
        "text-fill-color" => {
            if let Some(color) = parse_paint_color(v) {
                style.change_text_paint(|p| p.fill = color);
            }
        }
        "text-stroke-color" => {
            if let Some(color) = parse_paint_color(v) {
                style.change_text_paint(|p| p.color = color);
            }
        }
        "text-stroke-width" => {
            if let Some(width) = parse_stroke_width(v, em, ctx) {
                style.change_text_paint(|p| p.width = width);
            }
        }
        "text-stroke" => {
            if let Some((width, color)) = parse_text_stroke(v, em, ctx) {
                style.change_text_paint(|p| (p.width, p.color) = (width, color));
            }
        }
        "paint-order" => {
            if let Some(stroke_first) = parse_paint_order(v) {
                style.change_text_paint(|p| p.stroke_first = stroke_first);
            }
        }
        "ruby-position" => {
            // `-webkit-ruby-position` の `after` は `under`、`before` は `over`。
            let v = v.to_ascii_lowercase();
            style.ruby_under = v.contains("under") || v.trim() == "after";
        }
        "text-emphasis" => {
            // Shorthand: <style> || <color>. 順はどちらでもよく、書かなかった欄は初期値に戻る。
            let mut color = None;
            let mut rest = Vec::new();
            for token in split_value_tokens(v) {
                match parse_color(&token) {
                    Some(c) => color = Some(c),
                    None if token.eq_ignore_ascii_case("currentcolor") => {}
                    None => rest.push(token),
                }
            }
            let mark = parse_emphasis_style(&rest.join(" "))
                .and_then(|(mark, _)| mark)
                .filter(|_| !rest.is_empty());
            style.text_emphasis = mark.is_some();
            style.emphasis_mark = mark;
            style.emphasis_color = color;
        }
        "text-emphasis-style" => {
            if let Some((mark, _)) = parse_emphasis_style(v) {
                style.text_emphasis = mark.is_some();
                style.emphasis_mark = mark;
            }
        }
        "text-emphasis-color" => {
            style.emphasis_color = parse_color(v);
        }
        "text-emphasis-position" => {
            let v = ascii_lower(v);
            style.emphasis_under = v.contains("under") || v.contains("left");
        }
        "text-spacing-trim" => {
            style.text_spacing_trim = TextSpacingTrim::parse(&v.trim().to_ascii_lowercase());
        }
        "text-autospace" => {
            style.text_autospace = TextAutospace::parse(&v.trim().to_ascii_lowercase());
        }
        "ruby-merge" => {
            style.ruby_merge = RubyMerge::parse(&v.trim().to_ascii_lowercase());
        }
        "ruby-overhang" => {
            style.ruby_overhang = RubyOverhang::parse(&v.trim().to_ascii_lowercase());
        }
        "initial-letter" => {
            // <number> [<integer>]: size in lines.
            style.initial_letter = v
                .split_whitespace()
                .next()
                .and_then(|n| n.parse::<f32>().ok())
                .filter(|n| *n >= 1.0)
                .map(|n| n.min(10.0));
        }
        "hyphenate-character" => {
            let v = v.trim();
            style.hyphenate_character = if v.eq_ignore_ascii_case("auto") {
                None
            } else {
                Some(v.trim_matches(['"', '\'']).chars().take(4).collect())
            };
        }
        "text-decoration" | "text-decoration-line" => {
            let tokens: Vec<String> = split_value_tokens(v)
                .iter()
                .map(|t| t.to_ascii_lowercase())
                .collect();
            let has = |line: &str| tokens.iter().any(|t| t == line);
            style.flags.set_link_plain(has("none") && !has("underline"));
            // 祖先が引いた線は子で消えない（`none` でも）。親の分は残して、自分の分を入れ替える。
            let parent = env.parent;
            style.underline = parent.underline || has("underline");
            style.overline = parent.overline || has("overline");
            style.line_through = parent.line_through || has("line-through");
            if prop == "text-decoration" {
                // 一括指定は、書かなかった欄を初期値に戻す。祖先の線があるときは、その形・色・
                // 太さを残す。
                let inherited = parent.underline || parent.overline || parent.line_through;
                style.decoration_style = parent.decoration_style.filter(|_| inherited);
                style.decoration_color = parent.decoration_color.filter(|_| inherited);
                style.decoration_thickness = parent.decoration_thickness.filter(|_| inherited);
                for t in &tokens {
                    match t.as_str() {
                        "solid" | "double" | "dotted" | "dashed" | "wavy" => {
                            style.decoration_style = Some(DecorationStyle::parse(t));
                        }
                        "none" | "underline" | "overline" | "line-through" | "blink" | "auto"
                        | "from-font" | "currentcolor" => {}
                        _ => {
                            if let Some(color) = parse_color(t) {
                                style.decoration_color = Some(color);
                            } else if let Some(px) = parse_length(t, em, ctx) {
                                style.decoration_thickness = Some(px.clamp(0.5, 100.0));
                            }
                        }
                    }
                }
            }
        }
        "text-decoration-color" => {
            style.decoration_color = parse_color(v);
        }
        "text-decoration-thickness" => {
            style.decoration_thickness = parse_length(v, em, ctx).map(|px| px.clamp(0.5, 100.0));
        }
        "text-transform" => {
            style.text_transform = match &*ascii_lower(v) {
                "uppercase" => TextTransform::Uppercase,
                "lowercase" => TextTransform::Lowercase,
                "capitalize" => TextTransform::Capitalize,
                "full-width" | "-epub-fullwidth" => TextTransform::FullWidth,
                _ => TextTransform::None,
            };
        }
        "text-decoration-style" => {
            style.decoration_style = Some(DecorationStyle::parse(&v.to_ascii_lowercase()));
        }
        "content" => {
            style.content = Some(v.to_string());
        }
        "quotes" => style.quotes = parse_quotes(v),
        "counter-reset" => style.counter_reset = parse_counter_list(v, 0),
        "counter-increment" => style.counter_increment = parse_counter_list(v, 1),
        "counter-set" => style.counter_set = parse_counter_list(v, 0),
        "text-underline-position" => {
            if let Some(rules) = parse_underline_position(v) {
                style.edges.copy_from(rules, EdgeRules::POSITION);
            }
        }
        "font-size-adjust" => {
            if let Some(adjust) = SizeAdjust::parse(v) {
                style.font_size_adjust = adjust;
                style.from_font_face = None;
            }
        }
        "ruby-align" => {
            // 知らない値の宣言は無いものとする。
            let value = RubyAlign::parse(&v.to_ascii_lowercase());
            if value != RubyAlign::Other {
                style.ruby_align = value;
            }
        }
        "text-underline-offset" => {
            if v.trim().eq_ignore_ascii_case("auto") {
                style.text_underline_offset = AUTO_UNDERLINE_OFFSET;
            } else if let Some(px) = parse_length(v, em, ctx).filter(|px| px.is_finite()) {
                style.text_underline_offset = px;
            }
        }
        "text-decoration-skip-ink" => {}
        _ => return false,
    }
    true
}

/// 背景・変形・影・フィルター・マスクなど、塗りに関わるプロパティを、`style` へ反映する。
/// 扱うプロパティなら `true`、扱わないなら何もせず `false` を返す。
fn apply_paint_declaration(
    style: &mut ComputedStyle,
    prop: &str,
    v: &str,
    env: &DeclEnv<'_>,
) -> bool {
    let DeclEnv { ctx, em, .. } = *env;
    match prop {
        "background-color" => {
            style.background_color = if v.eq_ignore_ascii_case("currentcolor") {
                Some(style.color)
            } else {
                parse_color(v)
            };
        }
        "background" => {
            // 一括指定は、書かなかった欄を初期値に戻す。
            style.background_color = None;
            let layers = split_top_level(v, ',');
            // 混ぜ方は一括指定に入らないので、残す。
            let mut backgrounds = Backgrounds {
                blends: style
                    .backgrounds
                    .as_deref()
                    .map_or_else(Vec::new, |b| b.blends.clone()),
                ..Backgrounds::default()
            };
            // 色だけの指定（よく書かれる）は、層を作らない。
            let color_only = layers.len() == 1 && {
                let value = ascii_lower(v.trim());
                matches!(&*value, "none" | "currentcolor") || parse_color(&value).is_some()
            };
            if !color_only {
                backgrounds.over = layers.len() > MAX_BACKGROUND_LAYERS;
                for layer in layers.iter().take(MAX_BACKGROUND_LAYERS) {
                    backgrounds.push_shorthand(layer, em, ctx);
                }
            }
            style.backgrounds = backgrounds.kept();
            // 色は最後の層にだけ書ける。
            for token in layers
                .last()
                .map(|l| split_value_tokens(l))
                .unwrap_or_default()
            {
                let t = ascii_lower(&token);
                if t == "currentcolor" {
                    style.background_color = Some(style.color);
                } else if let Some(c) = parse_color(&t) {
                    style.background_color = Some(c);
                }
            }
        }
        "opacity" => {
            if let Ok(n) = v.trim_end_matches('%').parse::<f32>() {
                let n = if v.ends_with('%') { n / 100.0 } else { n };
                if n.is_finite() {
                    style.opacity = n.clamp(0.0, 1.0);
                }
            }
        }
        "object-fit" => {
            style.object_fit = Some(ObjectFit::parse(&v.to_ascii_lowercase()));
        }
        "object-position" => {
            if let Some(position) = parse_position(v, em, ctx, true) {
                style.object_position = position;
            }
        }
        "transform" => {
            style.transform = parse_transform(v, em, ctx);
        }
        "transform-origin" => {
            if let Some(origin) = parse_transform_origin(v, em, ctx) {
                style.transform_origin = origin;
            }
        }
        "translate" => {
            let tokens = split_value_tokens(v);
            let len = |t: Option<&String>| -> (f32, f32) {
                match t {
                    Some(t) if t.ends_with('%') => (
                        0.0,
                        t.strip_suffix('%')
                            .and_then(|n| n.parse::<f32>().ok())
                            .unwrap_or(0.0),
                    ),
                    Some(t) => (parse_length(t, em, ctx).unwrap_or(0.0), 0.0),
                    None => (0.0, 0.0),
                }
            };
            let (x, xp) = len(tokens.first());
            let (y, yp) = len(tokens.get(1));
            style
                .transform
                .insert(0, TransformFn::Translate(x, xp, y, yp));
        }
        "rotate" => {
            let angle = split_value_tokens(v)
                .iter()
                .find_map(|t| parse_angle(t))
                .unwrap_or(0.0);
            style.transform.insert(0, TransformFn::Rotate(angle));
        }
        "scale" => {
            let tokens = split_value_tokens(v);
            let sx = tokens
                .first()
                .and_then(|t| parse_percent_or_number(t))
                .unwrap_or(1.0);
            let sy = tokens
                .get(1)
                .and_then(|t| parse_percent_or_number(t))
                .unwrap_or(sx);
            style.transform.insert(0, TransformFn::Scale(sx, sy));
        }
        "box-shadow" => {
            style.box_shadow = parse_shadows(v, em, ctx, style.color);
        }
        "text-shadow" => {
            style.text_shadow = parse_shadows(v, em, ctx, style.color);
        }
        "background-image" => {
            let pictures = background_values(v, |part| {
                if part.eq_ignore_ascii_case("none") {
                    BackgroundPicture::None
                } else if let Some(gradient) = parse_gradient(part, em, ctx) {
                    BackgroundPicture::Gradient(Box::new(gradient))
                } else {
                    extract_url(part).map_or(BackgroundPicture::None, BackgroundPicture::Url)
                }
            });
            let over = split_top_level(v, ',').len() > MAX_BACKGROUND_LAYERS;
            style.change_backgrounds(|b| {
                b.pictures = pictures;
                b.over = over;
            });
        }
        "background-size" => {
            let sizes = background_values(v, |part| {
                Some(BackgroundSize::parse(&part.to_ascii_lowercase()))
            });
            style.change_backgrounds(|b| b.sizes = sizes);
        }
        "background-position" => {
            // 読めない値が 1 つでもあれば、宣言ごと捨てる。
            let positions: Option<Vec<_>> =
                background_values(v, |part| parse_position(part, em, ctx, true))
                    .into_iter()
                    .collect();
            if let Some(positions) = positions {
                style.change_backgrounds(|b| b.positions = positions);
            }
        }
        "background-repeat" => {
            let repeats = background_values(v, |part| {
                BackgroundRepeat::parse(&part.to_ascii_lowercase())
                    .unwrap_or(BackgroundRepeat::BOTH)
            });
            style.change_backgrounds(|b| b.repeats = repeats);
        }
        "filter" => {
            style.filter = parse_filter(v, em, ctx, style.color);
        }
        "backdrop-filter" => {
            style.backdrop_filter = parse_filter(v, em, ctx, style.color);
        }
        "mix-blend-mode" => {
            style.mix_blend_mode = if v.eq_ignore_ascii_case("normal") {
                None
            } else {
                Some(BlendKeyword::parse(&v.to_ascii_lowercase()))
            };
        }
        "background-clip" | "-webkit-background-clip" => {
            let clips =
                background_values(v, |part| BackgroundBox::parse(&part.to_ascii_lowercase()));
            style.change_backgrounds(|b| b.clips = clips);
        }
        "background-origin" => {
            let origins =
                background_values(v, |part| BackgroundBox::parse(&part.to_ascii_lowercase()));
            style.change_backgrounds(|b| b.origins = origins);
        }
        // ページには動く背景が無いので、どの値も `scroll` と同じ。
        "background-attachment" => {}
        "background-blend-mode" => {
            let blends = background_values(v, |part| {
                (!part.eq_ignore_ascii_case("normal"))
                    .then(|| BlendKeyword::parse(&part.to_ascii_lowercase()))
            });
            style.change_backgrounds(|b| b.blends = blends);
        }
        "isolation" => style.isolation = v.eq_ignore_ascii_case("isolate"),
        "box-decoration-break" | "-webkit-box-decoration-break" => {
            style.decoration_clone = v.eq_ignore_ascii_case("clone");
        }
        "clip-path" => {
            let mut center_px = (0.0, 0.0);
            let clip = parse_clip_path(v, em, ctx, &mut center_px);
            // 中心の位置が読めない値は、宣言ごと捨てる。
            if clip.is_some() || !ascii_lower(v).contains(" at ") {
                style.clip_path = clip;
                style.clip_center_px = center_px;
            }
        }
        "mask" | "mask-image" | "-webkit-mask-image" => {
            // 一括指定は、書いていない `mask-mode` を初期値に戻す。
            if prop == "mask" {
                style.mask_luminance =
                    first_layer_words(v).any(|word| word.eq_ignore_ascii_case("luminance"));
            }
            style.mask_gradient = parse_gradient(v, em, ctx).map(Box::new);
            style.mask_image = style
                .mask_gradient
                .is_none()
                .then(|| extract_url(v))
                .flatten();
        }
        // `match-source` は画像とグラデーションでは不透明度。1 枚目の値だけを使う。
        "mask-mode" => match ascii_lower(v.split(',').next().unwrap_or("").trim()).as_ref() {
            "luminance" => style.mask_luminance = true,
            "alpha" | "match-source" | "initial" | "unset" | "revert" | "revert-layer" => {
                style.mask_luminance = false;
            }
            _ => {}
        },
        "accent-color" => style.accent_color = parse_color(v),
        "caret-color" => style.caret_color = parse_color(v),
        _ => return false,
    }
    true
}

/// 余白・大きさ・はみ出し・`box-sizing` など、箱の寸法に関わるプロパティを、`style` へ反映する。
/// 扱うプロパティなら `true`、扱わないなら何もせず `false` を返す。
fn apply_box_model_declaration(
    style: &mut ComputedStyle,
    _prop: &str,
    v: &str,
    env: &DeclEnv<'_>,
) -> bool {
    let DeclEnv { ctx, em, .. } = *env;
    match _prop {
        "margin" => {
            // `auto` は 0 として数え、後ろの値の位置をずらさない。
            let vals: Vec<f32> = split_value_tokens(v)
                .iter()
                .filter_map(|x| parse_length_or_auto(x, em, ctx))
                .collect();
            match vals.len() {
                1 => {
                    style.margin_top = vals[0];
                    style.margin_bottom = vals[0];
                    style.margin_left = vals[0];
                    style.margin_right = vals[0];
                }
                2 => {
                    style.margin_top = vals[0];
                    style.margin_bottom = vals[0];
                    style.margin_left = vals[1];
                    style.margin_right = vals[1];
                }
                3 => {
                    style.margin_top = vals[0];
                    style.margin_left = vals[1];
                    style.margin_right = vals[1];
                    style.margin_bottom = vals[2];
                }
                4.. => {
                    style.margin_top = vals[0];
                    style.margin_right = vals[1];
                    style.margin_bottom = vals[2];
                    style.margin_left = vals[3];
                }
                _ => {}
            }
        }
        "margin-top" => {
            if let Some(px) = parse_length_or_auto(v, em, ctx) {
                style.margin_top = px;
            }
        }
        "margin-bottom" => {
            if let Some(px) = parse_length_or_auto(v, em, ctx) {
                style.margin_bottom = px;
            }
        }
        "margin-left" => {
            if let Some(px) = parse_length_or_auto(v, em, ctx) {
                style.margin_left = px;
            }
        }
        "margin-right" => {
            if let Some(px) = parse_length_or_auto(v, em, ctx) {
                style.margin_right = px;
            }
        }
        // Percentages on box sizes refer to the page, not
        // the font size (img width: 50%, td width: 30%).
        ATTRIBUTE_SIZE => style.flags.set_size_from_attributes(),
        "width" => {
            style.width = parse_box_length(v, em, ctx, ctx.page_width);
            style.width_is_percent = v.contains('%');
        }
        "height" => {
            style.height = parse_box_length(v, em, ctx, ctx.page_height);
            style.height_is_percent = v.contains('%');
        }
        "min-width" => style.min_width = parse_box_length(v, em, ctx, ctx.page_width),
        "max-width" => style.max_width = parse_box_length(v, em, ctx, ctx.page_width),
        // Logical sizes map through the element's
        // writing mode (vertical: inline = height).
        "inline-size" => {
            if env.is_vertical() {
                style.height = parse_box_length(v, em, ctx, ctx.page_height);
                style.height_is_percent = v.contains('%');
            } else {
                style.width = parse_box_length(v, em, ctx, ctx.page_width);
                style.width_is_percent = v.contains('%');
            }
        }
        "block-size" => {
            if env.is_vertical() {
                style.width = parse_box_length(v, em, ctx, ctx.page_width);
                style.width_is_percent = v.contains('%');
            } else {
                style.height = parse_box_length(v, em, ctx, ctx.page_height);
                style.height_is_percent = v.contains('%');
            }
        }
        "min-inline-size" => {
            if env.is_vertical() {
                style.min_height = parse_box_length(v, em, ctx, ctx.page_height);
            } else {
                style.min_width = parse_box_length(v, em, ctx, ctx.page_width);
            }
        }
        "max-inline-size" => {
            if env.is_vertical() {
                style.max_height = parse_box_length(v, em, ctx, ctx.page_height);
            } else {
                style.max_width = parse_box_length(v, em, ctx, ctx.page_width);
            }
        }
        "min-block-size" => {
            if env.is_vertical() {
                style.min_width = parse_box_length(v, em, ctx, ctx.page_width);
            } else {
                style.min_height = parse_box_length(v, em, ctx, ctx.page_height);
            }
        }
        "max-block-size" => {
            if env.is_vertical() {
                style.max_width = parse_box_length(v, em, ctx, ctx.page_width);
            } else {
                style.max_height = parse_box_length(v, em, ctx, ctx.page_height);
            }
        }
        "padding" => {
            let vals: Vec<(f32, u16)> = split_value_tokens(v)
                .iter()
                .filter_map(|t| Some((parse_length(t, em, ctx)?.max(0.0), percent_100(t))))
                .collect();
            // 上・右・下・左の辺が読む、書いた値の番号。
            let sides = match vals.len() {
                1 => Some([0, 0, 0, 0]),
                2 => Some([0, 1, 0, 1]),
                3 => Some([0, 1, 2, 1]),
                4.. => Some([0, 1, 2, 3]),
                _ => None,
            };
            if let Some(sides) = sides {
                style.padding_sides = sides.map(|i| vals[i].0);
                style.padding_pct = sides.map(|i| vals[i].1);
                style.padding_set = 0xf;
            }
        }
        "min-height" => style.min_height = parse_box_length(v, em, ctx, ctx.page_height),
        "max-height" => style.max_height = parse_box_length(v, em, ctx, ctx.page_height),
        "padding-top" => {
            if let Some(px) = parse_length(v, em, ctx) {
                style.padding_sides[0] = px.max(0.0);
                style.padding_pct[0] = percent_100(v);
                style.padding_set |= 1;
            }
        }
        "padding-right" => {
            if let Some(px) = parse_length(v, em, ctx) {
                style.padding_sides[1] = px.max(0.0);
                style.padding_pct[1] = percent_100(v);
                style.padding_set |= 2;
            }
        }
        "padding-bottom" => {
            if let Some(px) = parse_length(v, em, ctx) {
                style.padding_sides[2] = px.max(0.0);
                style.padding_pct[2] = percent_100(v);
                style.padding_set |= 4;
            }
        }
        "padding-left" => {
            if let Some(px) = parse_length(v, em, ctx) {
                style.padding_sides[3] = px.max(0.0);
                style.padding_pct[3] = percent_100(v);
                style.padding_set |= 8;
            }
        }
        "box-sizing" => style.box_sizing = BoxSizing::parse(&v.to_ascii_lowercase()),
        "overflow" => {
            let tokens = split_value_tokens(v);
            if let Some(first) = tokens.first() {
                style.overflow_x = Overflow::parse(&first.to_ascii_lowercase());
                style.overflow_y = tokens
                    .get(1)
                    .map(|t| Overflow::parse(&t.to_ascii_lowercase()))
                    .unwrap_or(style.overflow_x);
            }
        }
        "overflow-x" => style.overflow_x = Overflow::parse(&v.to_ascii_lowercase()),
        "overflow-y" => style.overflow_y = Overflow::parse(&v.to_ascii_lowercase()),
        "aspect-ratio" => {
            let v = ascii_lower(v.trim());
            style.aspect_ratio = if v == "auto" {
                None
            } else if let Some((a, b)) = v.split_once('/') {
                let a: f32 = a
                    .trim()
                    .trim_start_matches("auto")
                    .trim()
                    .parse()
                    .unwrap_or(0.0);
                let b: f32 = b.trim().parse().unwrap_or(0.0);
                if a > 0.0 && b > 0.0 {
                    Some(a / b)
                } else {
                    None
                }
            } else {
                v.parse::<f32>().ok().filter(|n| *n > 0.0)
            };
        }
        _ => return false,
    }
    true
}

/// `display`・`float`・`position`・段組・改ページなど、箱の置き方に関わるプロパティを、`style` へ反映する。
/// 扱うプロパティなら `true`、扱わないなら何もせず `false` を返す。
fn apply_positioning_declaration(
    style: &mut ComputedStyle,
    prop: &str,
    v: &str,
    env: &DeclEnv<'_>,
) -> bool {
    let DeclEnv { ctx, em, .. } = *env;
    match prop {
        "orphans" => {
            if let Ok(n) = v.trim().parse::<usize>() {
                style.orphans = n.clamp(1, 100) as u8;
            }
        }
        "widows" => {
            if let Ok(n) = v.trim().parse::<usize>() {
                style.widows = n.clamp(1, 100) as u8;
            }
        }
        "column-span" => {
            style.column_span_all = v.trim().eq_ignore_ascii_case("all");
        }
        "column-rule" => {
            let Some(short) = LineShorthand::parse(v, em, ctx) else {
                return true;
            };
            style.column_rule_style = Some(short.line());
            set_given(
                &mut style.width_given,
                COLUMN_RULE_GIVEN,
                short.width.is_some(),
            );
            let width = short.width.unwrap_or(0.0).min(50.0);
            style.column_rule = Some((width, short.color));
        }
        "column-rule-width" => {
            let Some(short) = LineShorthand::parse(v, em, ctx) else {
                return true;
            };
            set_given(
                &mut style.width_given,
                COLUMN_RULE_GIVEN,
                short.width.is_some(),
            );
            let width = short.width.unwrap_or(0.0).min(50.0);
            let color = style.column_rule.and_then(|rule| rule.1);
            style.column_rule = Some((width, color));
        }
        "column-rule-style" => {
            let Some(line) = line_keyword(&v.to_ascii_lowercase()) else {
                return true;
            };
            style.column_rule_style = Some(line);
        }
        "column-rule-color" => {
            // 線より先に色を書いたときは、幅 0 の線として色を持つ。線の種類を書かなければ、
            // `settle_line_widths` が線ごと落とす。
            let width = style.column_rule.map_or(0.0, |rule| rule.0);
            style.column_rule = Some((width, parse_color(v)));
        }
        "page" => {
            let v = v.trim();
            style.page_name = if v.eq_ignore_ascii_case("auto") || v.is_empty() {
                None
            } else {
                Some(v.chars().take(64).collect())
            };
        }
        "float" => {
            style.float = match &*ascii_lower(v) {
                "left" => Float::Left,
                "right" => Float::Right,
                // Logical floats resolve against the
                // direction; in vertical writing the
                // inline start is the top of the column,
                // approximated by the block-start side.
                "inline-start" => {
                    if style.direction_rtl {
                        Float::Right
                    } else {
                        Float::Left
                    }
                }
                "inline-end" => {
                    if style.direction_rtl {
                        Float::Left
                    } else {
                        Float::Right
                    }
                }
                _ => Float::None,
            };
        }
        "clear" => {
            style.clear = match &*ascii_lower(v) {
                "left" => Clear::Left,
                "right" => Clear::Right,
                "both" => Clear::Both,
                "inline-start" => {
                    if style.direction_rtl {
                        Clear::Right
                    } else {
                        Clear::Left
                    }
                }
                "inline-end" => {
                    if style.direction_rtl {
                        Clear::Left
                    } else {
                        Clear::Right
                    }
                }
                _ => Clear::None,
            };
        }
        "column-count" => {
            style.column_count = v.trim().parse::<usize>().ok().filter(|n| *n >= 1);
        }
        "column-width" => {
            style.column_width = parse_length(v, em, ctx).filter(|w| *w > 0.0);
        }
        "column-gap" => {
            style.column_gap = parse_length(v, em, ctx).filter(|w| *w >= 0.0);
            if let Some(px) = style.column_gap {
                style.gap.1 = px;
                style.gap_pct = percent_100(v);
            }
        }
        "columns" => {
            // Shorthand: count and/or width in any order.
            style.column_count = None;
            style.column_width = None;
            for token in v.split_whitespace() {
                if let Ok(n) = token.parse::<usize>() {
                    if n >= 1 {
                        style.column_count = Some(n);
                    }
                } else if let Some(w) = parse_length(token, em, ctx) {
                    if w > 0.0 {
                        style.column_width = Some(w);
                    }
                }
            }
        }
        "display" => {
            style.display = match &*ascii_lower(v) {
                "none" => Display::None,
                "contents" => Display::Contents,
                "flex" => Display::Flex,
                "inline-flex" => Display::InlineFlex,
                "grid" => Display::Grid,
                "inline-grid" => Display::InlineGrid,
                "inline" | "math" | "inline math" | "math inline" => Display::Inline,
                "inline-block" => Display::InlineBlock,
                "table" => Display::Table,
                "inline-table" => Display::InlineTable,
                "table-row-group" => Display::TableRowGroup,
                "table-header-group" => Display::TableHeaderGroup,
                "table-footer-group" => Display::TableFooterGroup,
                "table-row" => Display::TableRow,
                "table-cell" => Display::TableCell,
                "table-column-group" => Display::TableColumnGroup,
                "table-column" => Display::TableColumn,
                "table-caption" => Display::TableCaption,
                "list-item" => Display::ListItem,
                _ => Display::Block,
            };
            style.display_none = style.display == Display::None;
            style.flags.set_own_block(!matches!(
                style.display,
                Display::Inline | Display::InlineBlock
            ));
        }
        "visibility" => {
            let v = ascii_lower(v);
            style.visibility_hidden = v == "hidden" || v == "collapse";
            style.visibility_collapse = v == "collapse";
        }
        "content-visibility" => style.content_hidden = v.eq_ignore_ascii_case("hidden"),
        "page-break-before" | "break-before" => {
            let v = ascii_lower(v);
            style.page_break_before = matches!(
                &*v,
                "always" | "page" | "left" | "right" | "recto" | "verso"
            );
            style.break_before_parity = page_parity(&v);
            style.break_before_column = v == "column";
        }
        "page-break-after" | "break-after" => {
            let v = ascii_lower(v);
            style.page_break_after = matches!(
                &*v,
                "always" | "page" | "left" | "right" | "recto" | "verso"
            );
            style.break_after_parity = page_parity(&v);
            style.break_after_column = v == "column";
            style.break_after_avoid = matches!(&*v, "avoid" | "avoid-page");
        }
        "page-break-inside" | "break-inside" => {
            style.break_inside_avoid = v.eq_ignore_ascii_case("avoid");
        }
        "position" => {
            style.position = match &*ascii_lower(v) {
                "relative" => Position::Relative,
                "absolute" => Position::Absolute,
                "fixed" => Position::Fixed,
                "sticky" => Position::Sticky,
                _ => Position::Static,
            };
        }
        "top" => style.inset[0] = parse_box_length(v, em, ctx, ctx.page_height),
        "right" => style.inset[1] = parse_box_length(v, em, ctx, ctx.page_width),
        "bottom" => style.inset[2] = parse_box_length(v, em, ctx, ctx.page_height),
        "left" => style.inset[3] = parse_box_length(v, em, ctx, ctx.page_width),
        "inset" => {
            let vals: Vec<Option<f32>> = split_value_tokens(v)
                .iter()
                .map(|t| parse_box_length(t, em, ctx, ctx.page_width))
                .collect();
            style.inset = match vals.len() {
                1 => [vals[0]; 4],
                2 => [vals[0], vals[1], vals[0], vals[1]],
                3 => [vals[0], vals[1], vals[2], vals[1]],
                4.. => [vals[0], vals[1], vals[2], vals[3]],
                _ => style.inset,
            };
        }
        "z-index" => {
            style.z_index_auto = v.eq_ignore_ascii_case("auto");
            style.z_index = if style.z_index_auto {
                0
            } else {
                v.parse::<i32>().unwrap_or(0).clamp(-100_000, 100_000)
            };
        }
        _ => return false,
    }
    true
}

/// `border` とその辺ごとの指定を、`style` へ反映する。
/// 扱うプロパティなら `true`、扱わないなら何もせず `false` を返す。
/// 線の一括指定（`border`・辺ごと・`column-rule`）を読んだ値。書かなかったものは `None`。
struct LineShorthand {
    width: Option<f32>,
    line: Option<LineStyle>,
    color: Option<[u8; 4]>,
}

impl LineShorthand {
    /// 知らない語が 1 つでもあれば `None`（CSS と同じく、宣言ごと捨てる）。
    fn parse(v: &str, em: f32, ctx: &ResolveContext) -> Option<Self> {
        let mut out = Self {
            width: None,
            line: None,
            color: None,
        };
        for token in split_value_tokens(v) {
            let t = ascii_lower(&token);
            match &*t {
                "thin" | "medium" | "thick" => out.width = line_width(&t, em, ctx),
                "currentcolor" => out.color = None,
                _ => {
                    if let Some(line) = line_keyword(&t) {
                        out.line = Some(line);
                    } else if let Some(color) = parse_color(&t) {
                        out.color = Some(color);
                    } else {
                        let number = t.starts_with(|c: char| c.is_ascii_digit() || c == '.');
                        let function = ["calc(", "min(", "max(", "clamp("]
                            .iter()
                            .any(|f| t.starts_with(f));
                        if !(number || function) {
                            return None;
                        }
                        out.width = Some(parse_length(&t, em, ctx)?.max(0.0));
                    }
                }
            }
        }
        Some(out)
    }

    /// 線の種類。書かなければ初期値の `none`（線を引かない）。
    fn line(&self) -> LineStyle {
        self.line.unwrap_or(LineStyle::None)
    }
}

/// 線の幅の値。`thin`・`medium`・`thick` は 1px・3px・5px。
fn line_width(token: &str, em: f32, ctx: &ResolveContext) -> Option<f32> {
    match &*ascii_lower(token) {
        "thin" => Some(1.0),
        "medium" => Some(3.0),
        "thick" => Some(5.0),
        _ => parse_length(token, em, ctx).map(|px| px.max(0.0)),
    }
}

/// 塗りや線の色。`currentColor` は `Some(None)`、読めなければ `None`。
fn parse_paint_color(v: &str) -> Option<Option<[u8; 4]>> {
    if v.eq_ignore_ascii_case("currentcolor") {
        return Some(None);
    }
    parse_color(v).map(Some)
}

/// `-webkit-text-stroke-width` の値（px）。負と % は読めない。計算の結果が有限でなければ 0。
pub(crate) fn parse_stroke_width(v: &str, em: f32, ctx: &ResolveContext) -> Option<f32> {
    let px = match &*ascii_lower(v) {
        "thin" => 1.0,
        "medium" => 3.0,
        "thick" => 5.0,
        t if t.ends_with('%') => return None,
        _ => parse_length(v, em, ctx)?,
    };
    if !px.is_finite() {
        return Some(0.0);
    }
    (px >= 0.0).then_some(px)
}

/// `-webkit-text-stroke` の太さと色。省いた側は初期値（太さ 0、`currentColor`）。
pub(crate) fn parse_text_stroke(
    v: &str,
    em: f32,
    ctx: &ResolveContext,
) -> Option<(f32, Option<[u8; 4]>)> {
    let tokens = split_value_tokens(v);
    if !(1..=2).contains(&tokens.len()) {
        return None;
    }
    let (mut width, mut color) = (None, None);
    for token in &tokens {
        match (parse_stroke_width(token, em, ctx), parse_paint_color(token)) {
            (Some(w), _) if width.is_none() => width = Some(w),
            (_, Some(c)) if color.is_none() => color = Some(c),
            _ => return None,
        }
    }
    Some((width.unwrap_or(0.0), color.flatten()))
}

/// `paint-order` で線が塗りより先か。読めなければ `None`。
pub(crate) fn parse_paint_order(v: &str) -> Option<bool> {
    if v.eq_ignore_ascii_case("normal") {
        return Some(false);
    }
    let mut named: Vec<&str> = Vec::new();
    for token in v.split_ascii_whitespace() {
        let name = ["fill", "stroke", "markers"]
            .into_iter()
            .find(|name| token.eq_ignore_ascii_case(name))?;
        if named.contains(&name) {
            return None;
        }
        named.push(name);
    }
    if named.is_empty() {
        return None;
    }
    // 書かなかった語は、塗り → 線の順で後ろに続く。
    let at = |name, at_end| named.iter().position(|n| *n == name).unwrap_or(at_end);
    Some(at("stroke", 4) < at("fill", 3))
}

/// 線の種類の語。知らない語は `None`。
fn line_keyword(t: &str) -> Option<LineStyle> {
    matches!(
        t,
        "none"
            | "hidden"
            | "solid"
            | "dashed"
            | "dotted"
            | "double"
            | "groove"
            | "ridge"
            | "inset"
            | "outset"
    )
    .then(|| LineStyle::parse(t))
}

/// 一括指定は、書かなかった幅・種類・色を初期値に戻す。色の初期値は字の色。
fn reset_side(style: &mut ComputedStyle, side: usize, short: &LineShorthand) {
    style.border_widths[side] = short.width.unwrap_or(0.0);
    set_given(&mut style.width_given, 1 << side, short.width.is_some());
    style.border_styles[side] = Some(short.line());
    style.border_colors[side] = short.color;
    style.border_width = style.border_widths.iter().copied().fold(0.0, f32::max);
}

/// 論理の名前の枠の指定が当たる辺（上 0・右 1・下 2・左 3）。`border-inline` と
/// `border-block` は始まりの側、終わりの側の順。向きを上書きした組版では、もともとの向きの辺
/// （`vertical-lr` も含む）。
fn logical_sides(prop: &str, style: &ComputedStyle, env: &DeclEnv<'_>) -> Cow<'static, [usize]> {
    if let Some(flow) = env.flow {
        let [block_start, inline_end, block_end, inline_start] = flow.sides();
        return Cow::Owned(match prop {
            "border-inline" => vec![inline_start, inline_end],
            "border-block" => vec![block_start, block_end],
            "border-inline-start" => vec![inline_start],
            "border-inline-end" => vec![inline_end],
            "border-block-start" => vec![block_start],
            _ => vec![block_end],
        });
    }
    let vertical = is_vertical_mode(style.writing_mode);
    let rtl = style.direction_rtl;
    Cow::Borrowed(match (prop, vertical, rtl) {
        ("border-inline", false, false) => &[3, 1],
        ("border-inline", false, true) => &[1, 3],
        ("border-inline", true, _) => &[0, 2],
        ("border-block", false, _) => &[0, 2],
        ("border-block", true, _) => &[1, 3],
        ("border-inline-start", false, false) => &[3],
        ("border-inline-start", false, true) => &[1],
        ("border-inline-start", true, _) => &[0],
        ("border-inline-end", false, false) => &[1],
        ("border-inline-end", false, true) => &[3],
        ("border-inline-end", true, _) => &[2],
        ("border-block-start", false, _) => &[0],
        ("border-block-start", true, _) => &[1],
        ("border-block-end", false, _) => &[2],
        ("border-block-end", true, _) => &[3],
        _ => &[],
    })
}

/// `border-inline-start-width` のような、論理の名前の幅・種類・色。値が 2 つあれば、
/// 始まりの側と終わりの側。読めない値があれば、宣言ごと捨てる。
fn apply_logical_longhand(style: &mut ComputedStyle, prop: &str, v: &str, env: &DeclEnv<'_>) {
    let DeclEnv { ctx, em, .. } = *env;
    let Some((prefix, part)) = prop.rsplit_once('-') else {
        return;
    };
    let sides = logical_sides(prefix, style, env);
    let tokens = split_value_tokens(v);
    if tokens.is_empty() || tokens.len() > sides.len() {
        return;
    }
    let value = |i: usize| tokens[i.min(tokens.len() - 1)].to_ascii_lowercase();
    match part {
        "width" => {
            let widths: Vec<_> = (0..sides.len())
                .filter_map(|i| line_width(&value(i), em, ctx))
                .collect();
            if widths.len() != sides.len() {
                return;
            }
            for (&side, px) in sides.iter().zip(widths) {
                style.border_widths[side] = px;
                style.width_given |= 1 << side;
            }
            style.border_width = style.border_widths.iter().copied().fold(0.0, f32::max);
        }
        "style" => {
            let lines: Vec<_> = (0..sides.len())
                .filter_map(|i| line_keyword(&value(i)))
                .collect();
            if lines.len() != sides.len() {
                return;
            }
            for (&side, line) in sides.iter().zip(lines) {
                style.border_styles[side] = Some(line);
            }
        }
        _ => {
            for (i, &side) in sides.iter().enumerate() {
                style.border_colors[side] = parse_color(&value(i));
            }
        }
    }
}

fn apply_border_declaration(
    style: &mut ComputedStyle,
    prop: &str,
    v: &str,
    env: &DeclEnv<'_>,
) -> bool {
    let DeclEnv { ctx, em, .. } = *env;
    match prop {
        // Logical border shorthands map to physical
        // sides through the writing mode/direction.
        "border-inline"
        | "border-block"
        | "border-inline-start"
        | "border-inline-end"
        | "border-block-start"
        | "border-block-end" => {
            let sides = logical_sides(prop, style, env);
            let Some(short) = LineShorthand::parse(v, em, ctx) else {
                return true;
            };
            for &side in sides.iter() {
                reset_side(style, side, &short);
            }
        }
        "border-inline-width"
        | "border-block-width"
        | "border-inline-start-width"
        | "border-inline-end-width"
        | "border-block-start-width"
        | "border-block-end-width"
        | "border-inline-style"
        | "border-block-style"
        | "border-inline-start-style"
        | "border-inline-end-style"
        | "border-block-start-style"
        | "border-block-end-style"
        | "border-inline-color"
        | "border-block-color"
        | "border-inline-start-color"
        | "border-inline-end-color"
        | "border-block-start-color"
        | "border-block-end-color" => apply_logical_longhand(style, prop, v, env),
        "border" => {
            let Some(short) = LineShorthand::parse(v, em, ctx) else {
                return true;
            };
            style.border_image_gradient = None;
            style.border_image_source = None;
            for side in 0..4 {
                reset_side(style, side, &short);
            }
        }
        "border-width" => {
            let vals: Vec<f32> = split_value_tokens(v)
                .iter()
                .filter_map(|t| line_width(t, em, ctx))
                .collect();
            style.border_widths = match vals.len() {
                1 => [vals[0]; 4],
                2 => [vals[0], vals[1], vals[0], vals[1]],
                3 => [vals[0], vals[1], vals[2], vals[1]],
                4.. => [vals[0], vals[1], vals[2], vals[3]],
                _ => style.border_widths,
            };
            if !vals.is_empty() {
                style.width_given |= BORDERS_GIVEN;
            }
            style.border_width = style.border_widths.iter().copied().fold(0.0, f32::max);
        }
        "border-color" => {
            let vals: Vec<Option<[u8; 4]>> = split_value_tokens(v)
                .iter()
                .map(|t| parse_color(t))
                .collect();
            style.border_colors = match vals.len() {
                1 => [vals[0]; 4],
                2 => [vals[0], vals[1], vals[0], vals[1]],
                3 => [vals[0], vals[1], vals[2], vals[1]],
                4.. => [vals[0], vals[1], vals[2], vals[3]],
                _ => style.border_colors,
            };
        }
        "border-style" => {
            let tokens = split_value_tokens(v);
            let styles: Vec<Option<LineStyle>> = tokens
                .iter()
                .filter_map(|t| line_keyword(&t.to_ascii_lowercase()))
                .map(Some)
                .collect();
            if styles.len() != tokens.len() {
                return true;
            }
            style.border_styles = match styles.len() {
                1 => [styles[0], styles[0], styles[0], styles[0]],
                2 => [styles[0], styles[1], styles[0], styles[1]],
                3 => [styles[0], styles[1], styles[2], styles[1]],
                4.. => [styles[0], styles[1], styles[2], styles[3]],
                _ => style.border_styles,
            };
        }
        "border-top" | "border-right" | "border-bottom" | "border-left" => {
            let side = match prop {
                "border-top" => 0,
                "border-right" => 1,
                "border-bottom" => 2,
                _ => 3,
            };
            if let Some(short) = LineShorthand::parse(v, em, ctx) {
                reset_side(style, side, &short);
            }
        }
        "border-top-width" | "border-right-width" | "border-bottom-width" | "border-left-width" => {
            let side = match prop {
                "border-top-width" => 0,
                "border-right-width" => 1,
                "border-bottom-width" => 2,
                _ => 3,
            };
            if let Some(px) = line_width(v.trim(), em, ctx) {
                style.border_widths[side] = px;
                style.width_given |= 1 << side;
            }
        }
        "border-top-color" | "border-right-color" | "border-bottom-color" | "border-left-color" => {
            let side = match prop {
                "border-top-color" => 0,
                "border-right-color" => 1,
                "border-bottom-color" => 2,
                _ => 3,
            };
            style.border_colors[side] = parse_color(v);
        }
        "border-top-style" | "border-right-style" | "border-bottom-style" | "border-left-style" => {
            let side = match prop {
                "border-top-style" => 0,
                "border-right-style" => 1,
                "border-bottom-style" => 2,
                _ => 3,
            };
            if let Some(line) = line_keyword(&v.to_ascii_lowercase()) {
                style.border_styles[side] = Some(line);
            }
        }
        _ => return false,
    }
    true
}

/// 角丸・`outline`・`border-image`を、`style` へ反映する。
/// 扱うプロパティなら `true`、扱わないなら何もせず `false` を返す。
fn apply_border_decor_declaration(
    style: &mut ComputedStyle,
    _prop: &str,
    v: &str,
    env: &DeclEnv<'_>,
) -> bool {
    let DeclEnv { ctx, em, .. } = *env;
    match _prop {
        "border-radius" => {
            // 1-4 values, CSS corner order TL TR BR BL;
            // a `/` part (vertical radii) is ignored.
            let vals: Vec<f32> = v
                .split('/')
                .next()
                .unwrap_or("")
                .split_whitespace()
                .filter_map(|t| parse_length(t, em, ctx))
                .map(|px| px.clamp(0.0, 10_000.0))
                .collect();
            style.border_radii = match vals.len() {
                0 => [0.0; 4],
                1 => [vals[0]; 4],
                2 => [vals[0], vals[1], vals[0], vals[1]],
                3 => [vals[0], vals[1], vals[2], vals[1]],
                _ => [vals[0], vals[1], vals[2], vals[3]],
            };
            style.border_radius = style.border_radii[0];
        }
        "border-top-left-radius" => {
            if let Some(px) = parse_length(v, em, ctx) {
                style.border_radii[0] = px.clamp(0.0, 10_000.0);
            }
        }
        "border-top-right-radius" => {
            if let Some(px) = parse_length(v, em, ctx) {
                style.border_radii[1] = px.clamp(0.0, 10_000.0);
            }
        }
        "border-bottom-right-radius" => {
            if let Some(px) = parse_length(v, em, ctx) {
                style.border_radii[2] = px.clamp(0.0, 10_000.0);
            }
        }
        "border-bottom-left-radius" => {
            if let Some(px) = parse_length(v, em, ctx) {
                style.border_radii[3] = px.clamp(0.0, 10_000.0);
            }
        }
        "outline" => {
            style.outline_style = None;
            style.outline_color = None;
            style.outline_width = 0.0;
            style.width_given &= !OUTLINE_GIVEN;
            for token in split_value_tokens(v) {
                let t = ascii_lower(&token);
                match &*t {
                    "none" | "hidden" | "solid" | "dashed" | "dotted" | "double" | "groove"
                    | "ridge" | "inset" | "outset" | "auto" => {
                        style.outline_style = Some(LineStyle::parse(&t));
                    }
                    "thin" | "medium" | "thick" => {
                        style.outline_width = line_width(&t, em, ctx).unwrap_or(0.0);
                        style.width_given |= OUTLINE_GIVEN;
                    }
                    _ => {
                        if let Some(px) = parse_length(&t, em, ctx) {
                            if t.chars()
                                .next()
                                .is_some_and(|c| c.is_ascii_digit() || c == '.')
                            {
                                style.outline_width = px;
                                style.width_given |= OUTLINE_GIVEN;
                                continue;
                            }
                        }
                        if let Some(c) = parse_color(&t) {
                            style.outline_color = Some(c);
                        }
                    }
                }
            }
        }
        "outline-width" => {
            if let Some(px) = line_width(v.trim(), em, ctx) {
                style.outline_width = px;
                style.width_given |= OUTLINE_GIVEN;
            }
        }
        "outline-color" => {
            style.outline_color = parse_color(v).or(Some(style.color));
        }
        "outline-style" => {
            style.outline_style = Some(LineStyle::parse(&v.to_ascii_lowercase()));
        }
        "outline-offset" => {
            style.outline_offset = parse_length(v, em, ctx).unwrap_or(0.0);
        }
        "border-image" | "border-image-source" => {
            if _prop == "border-image" {
                style.border_image_gradient = None;
                style.border_image_source = None;
                style.border_image_slice = INITIAL_BORDER_IMAGE_SLICE;
                style.border_image_repeat = BorderImageRepeat::Stretch;
                style.border_image_box = None;
            }
            // 出どころは 1 つ。後の宣言が、前のもう一方を消す。
            let gradient = parse_gradient(v, em, ctx).map(Box::new);
            style.border_image_source = if gradient.is_some() {
                None
            } else {
                extract_url(v)
            };
            style.border_image_gradient = gradient;
            // Shorthand may carry slice / width / outset / repeat after
            // the source: `url(x) 30 / 10px / 2px round`.
            // 0 は切り幅、1 は幅、2 は外への出。
            let mut part = 0usize;
            let mut slices = Vec::new();
            let mut lengths: [Vec<String>; 2] = Default::default();
            for token in split_value_tokens(&spaced_slashes(v)) {
                let t = ascii_lower(&token);
                if t == "/" {
                    part += 1;
                } else if matches!(&*t, "stretch" | "repeat" | "round" | "space") {
                    style.border_image_repeat = BorderImageRepeat::parse(&t);
                } else if let Some(written) = part.checked_sub(1) {
                    if let Some(values) = lengths.get_mut(written) {
                        values.push(t.into_owned());
                    }
                } else if let Some(slice) = BorderImageSlice::parse(&t) {
                    slices.push(slice);
                }
            }
            if let Some(slices) = four_sides(&slices) {
                style.border_image_slice = slices;
            }
            let [widths, outsets] = lengths;
            if let Some(widths) = parse_border_image_sides(&widths, em, ctx, true) {
                style.border_image_box.get_or_insert_default().width = Some(widths);
            }
            if let Some(outsets) = parse_border_image_sides(&outsets, em, ctx, false) {
                style.border_image_box.get_or_insert_default().outset = Some(outsets);
            }
        }
        "border-image-slice" => {
            let values: Vec<_> = v
                .split_whitespace()
                .filter(|t| !t.eq_ignore_ascii_case("fill"))
                .map(BorderImageSlice::parse)
                .collect();
            let values: Option<Vec<_>> = values.into_iter().collect();
            if let Some(slices) = values.as_deref().and_then(four_sides) {
                style.border_image_slice = slices;
            }
        }
        "border-image-width" | "border-image-outset" => {
            let width = _prop == "border-image-width";
            let tokens: Vec<String> = v
                .split_whitespace()
                .map(|t| ascii_lower(t).into_owned())
                .collect();
            if let Some(sides) = parse_border_image_sides(&tokens, em, ctx, width) {
                let area = style.border_image_box.get_or_insert_default();
                if width {
                    area.width = Some(sides);
                } else {
                    area.outset = Some(sides);
                }
            }
        }
        "border-image-repeat" => {
            style.border_image_repeat = BorderImageRepeat::parse(&v.trim().to_ascii_lowercase());
        }
        _ => return false,
    }
    true
}

/// flex・grid・配置（`justify-*`・`align-*`・`place-*`）を、`style` へ反映する。
/// 扱うプロパティなら `true`、扱わないなら何もせず `false` を返す。
fn apply_flex_grid_declaration(
    style: &mut ComputedStyle,
    _prop: &str,
    v: &str,
    env: &DeclEnv<'_>,
) -> bool {
    let DeclEnv { ctx, em, .. } = *env;
    match _prop {
        "flex-direction" => {
            style.flex_direction = match &*ascii_lower(v) {
                "row-reverse" => FlexDirection::RowReverse,
                "column" => FlexDirection::Column,
                "column-reverse" => FlexDirection::ColumnReverse,
                _ => FlexDirection::Row,
            };
        }
        "flex-wrap" => {
            style.flex_wrap = matches!(&*ascii_lower(v), "wrap" | "wrap-reverse");
        }
        "flex-flow" => {
            style.flex_direction = FlexDirection::Row;
            style.flex_wrap = false;
            for token in v.split_whitespace() {
                match &*ascii_lower(token) {
                    "row-reverse" => style.flex_direction = FlexDirection::RowReverse,
                    "column" => style.flex_direction = FlexDirection::Column,
                    "column-reverse" => style.flex_direction = FlexDirection::ColumnReverse,
                    "wrap" | "wrap-reverse" => style.flex_wrap = true,
                    "nowrap" => style.flex_wrap = false,
                    _ => {}
                }
            }
        }
        "justify-content" => {
            style.justify_content = parse_justify(v);
        }
        "align-items" => {
            style.align_items = parse_align(v);
        }
        "align-self" => {
            style.align_self = if v.eq_ignore_ascii_case("auto") {
                None
            } else {
                Some(parse_align(v))
            };
        }
        "align-content" => {
            style.align_content = Some(parse_justify(v));
        }
        "gap" | "grid-gap" => {
            let tokens = split_value_tokens(v);
            let vals: Vec<Option<f32>> = tokens
                .iter()
                .map(|x| parse_length(x, em, ctx).map(|px| px.max(0.0)))
                .collect();
            if let Some(&row) = vals.first() {
                let column = vals.get(1).copied().unwrap_or(row);
                style.gap = (row.unwrap_or(0.0), column.unwrap_or(0.0));
                style.column_gap = column;
                style.row_gap_pct = tokens.first().map_or(0, |t| percent_100(t));
                style.gap_pct = tokens
                    .get(1)
                    .or(tokens.first())
                    .map_or(0, |t| percent_100(t));
            }
        }
        "row-gap" | "grid-row-gap" => {
            if let Some(px) = parse_length(v, em, ctx) {
                style.gap.0 = px.max(0.0);
                style.row_gap_pct = percent_100(v);
            }
        }
        "flex-grow" => {
            if let Ok(n) = v.parse::<f32>() {
                if n.is_finite() {
                    style.flex_grow = n.clamp(0.0, 1000.0);
                }
            }
        }
        "flex-shrink" => {
            if let Ok(n) = v.parse::<f32>() {
                if n.is_finite() {
                    style.flex_shrink = n.clamp(0.0, 1000.0);
                }
            }
        }
        "flex-basis" => {
            style.flex_basis = parse_box_length(v, em, ctx, ctx.page_width).filter(|w| *w >= 0.0);
            style.basis_pct = percent_100(v);
        }
        "flex" => {
            // Shorthand: none | auto | <grow> [<shrink>] [<basis>].
            let lower = ascii_lower(v);
            style.basis_pct = 0;
            let (grow, shrink, basis) = match lower.trim() {
                "none" => (0.0, 0.0, None),
                "auto" => (1.0, 1.0, None),
                "initial" => (0.0, 1.0, None),
                value => {
                    let mut nums = Vec::new();
                    // 書かなかった基準は 0%（大きさを書いたとき、`auto` を書いたときを除く）。
                    let mut basis = Some(0.0);
                    for token in split_value_tokens(value) {
                        match token.parse::<f32>() {
                            Ok(n) if n.is_finite() && nums.len() < 2 => {
                                nums.push(n.clamp(0.0, 1000.0));
                            }
                            _ => {
                                style.basis_pct = percent_100(&token);
                                basis = parse_box_length(&token, em, ctx, ctx.page_width)
                                    .map(|px| px.max(0.0));
                            }
                        }
                    }
                    (
                        nums.first().copied().unwrap_or(1.0),
                        nums.get(1).copied().unwrap_or(1.0),
                        basis,
                    )
                }
            };
            style.flex_grow = grow;
            style.flex_shrink = shrink;
            style.flex_basis = basis;
        }
        "order" => {
            if let Ok(n) = v.parse::<i32>() {
                style.order = n.clamp(-100_000, 100_000);
            }
        }
        "grid-template-columns" => {
            style.grid_template_columns = parse_tracks(v, em, ctx);
        }
        "grid-template-rows" => {
            style.grid_template_rows = parse_tracks(v, em, ctx);
        }
        "grid-column" => {
            style.grid_column_span = 1;
            let parts: Vec<&str> = v.split('/').collect();
            style.grid_column_start = parts.first().and_then(|p| p.trim().parse().ok());
            style.grid_column_end = parts.get(1).and_then(|p| p.trim().parse().ok());
            if let Some(n) = parse_span(v) {
                style.grid_column_span = n;
            } else if let (Some(start), Some(end)) =
                (style.grid_column_start, style.grid_column_end)
            {
                if end > start {
                    style.grid_column_span = ((end - start) as usize).clamp(1, 64);
                }
            }
        }
        "grid-column-end" => {
            style.grid_column_end = v.trim().parse().ok();
            if let Some(n) = parse_span(v) {
                style.grid_column_span = n;
            }
        }
        "grid-row" => {
            style.grid_row_span = 1;
            let parts: Vec<&str> = v.split('/').collect();
            style.grid_row_start = parts.first().and_then(|p| p.trim().parse().ok());
            style.grid_row_end = parts.get(1).and_then(|p| p.trim().parse().ok());
            if let Some(n) = parse_span(v) {
                style.grid_row_span = n;
            } else if let (Some(start), Some(end)) = (style.grid_row_start, style.grid_row_end) {
                if end > start {
                    style.grid_row_span = ((end - start) as usize).clamp(1, 64);
                }
            }
        }
        "grid-row-end" => {
            style.grid_row_end = v.trim().parse().ok();
            if let Some(n) = parse_span(v) {
                style.grid_row_span = n;
            }
        }
        "justify-items" => style.justify_items = ItemAlignment::parse(&v.to_ascii_lowercase()),
        "justify-self" => style.justify_self = ItemAlignment::parse(&v.to_ascii_lowercase()),
        "place-items" => {
            let tokens = split_value_tokens(v);
            if let Some(first) = tokens.first() {
                style.align_items = parse_align(first);
                style.justify_items = ItemAlignment::parse(
                    &tokens
                        .get(1)
                        .map(|t| t.to_ascii_lowercase())
                        .unwrap_or_else(|| first.to_ascii_lowercase()),
                );
            }
        }
        "place-content" => {
            let tokens = split_value_tokens(v);
            if let Some(first) = tokens.first() {
                style.align_content = Some(parse_justify(first));
                style.justify_content =
                    parse_justify(tokens.get(1).map(|t| t.as_str()).unwrap_or(first));
            }
        }
        "place-self" => {
            let tokens = split_value_tokens(v);
            if let Some(first) = tokens.first() {
                style.align_self = Some(parse_align(first));
                style.justify_self = ItemAlignment::parse(
                    &tokens
                        .get(1)
                        .map(|t| t.to_ascii_lowercase())
                        .unwrap_or_else(|| first.to_ascii_lowercase()),
                );
            }
        }
        "grid-auto-flow" => style.grid_auto_flow = GridAutoFlow::parse(&v.to_ascii_lowercase()),
        "grid-area" => style.grid_area = Some(v.trim().to_string()),
        "grid-template-areas" => {
            style.grid_template_areas = split_value_tokens(v)
                .into_iter()
                .map(|row| {
                    row.trim_matches(['"', '\''])
                        .split_whitespace()
                        .map(|c| c.to_string())
                        .collect()
                })
                .take(64)
                .collect();
        }
        // `grid` は、`grid-template` と同じ書き方だけを読む。
        // `grid` の `auto-flow` の書き方は読まないが、書いていない `grid-template-*` は戻す。
        "grid" if v.contains("auto-flow") => {
            style.grid_template_areas = Vec::new();
            style.grid_template_rows = Vec::new();
            style.grid_template_columns = Vec::new();
        }
        "grid-template" | "grid" => {
            // `<rows> / <columns>`。行の側には、領域の名前の行を書ける。書かなかった欄は空に戻る。
            let (rows, columns) = v.split_once('/').map_or((v, ""), |(r, c)| (r, c));
            let mut areas = Vec::new();
            let mut tracks = Vec::new();
            for token in split_value_tokens(rows) {
                if token.starts_with('"') || token.starts_with('\'') {
                    if areas.len() < 64 {
                        areas.push(
                            token
                                .trim_matches(['"', '\''])
                                .split_whitespace()
                                .map(|c| c.to_string())
                                .collect(),
                        );
                    }
                } else {
                    tracks.push(token);
                }
            }
            style.grid_template_areas = areas;
            style.grid_template_rows = parse_tracks(&tracks.join(" "), em, ctx);
            style.grid_template_columns = parse_tracks(columns, em, ctx);
        }
        "grid-column-start" => {
            style.grid_column_start = v.trim().parse().ok();
            if let Some(n) = parse_span(v) {
                style.grid_column_span = n;
            }
        }
        "grid-row-start" => {
            style.grid_row_start = v.trim().parse().ok();
            if let Some(n) = parse_span(v) {
                style.grid_row_span = n;
            }
        }
        "grid-auto-columns" => {
            style.grid_auto_columns = parse_tracks(v, em, ctx);
        }
        "grid-auto-rows" => {
            style.grid_auto_rows = parse_tracks(v, em, ctx);
        }
        _ => return false,
    }
    true
}

/// リストと表（`list-style`・`border-collapse` など）を、`style` へ反映する。
/// 扱うプロパティなら `true`、扱わないなら何もせず `false` を返す。
fn apply_list_table_declaration(
    style: &mut ComputedStyle,
    _prop: &str,
    v: &str,
    env: &DeclEnv<'_>,
) -> bool {
    let DeclEnv { ctx, em, .. } = *env;
    match _prop {
        "list-style-type" => {
            // String / symbols() markers keep their case.
            let trimmed = v.trim();
            style.list_style_type = Some(
                if trimmed.starts_with(['"', '\''])
                    || trimmed.to_ascii_lowercase().starts_with("symbols(")
                {
                    trimmed.to_string()
                } else {
                    marker_type_name(trimmed)
                },
            );
        }
        "list-style" => {
            // <type> || <position> || <image>。書かなかった欄は初期値（`disc`・`outside`・`none`）に戻る。
            let mut kind = None;
            let mut none = false;
            style.list_style_position = ListStylePosition::Outside;
            style.list_style_image = None;
            for token in split_value_tokens(v) {
                let t = ascii_lower(&token);
                if t == "inside" || t == "outside" {
                    style.list_style_position = ListStylePosition::parse(&t);
                } else if t == "none" {
                    none = true;
                } else if t.starts_with("url(")
                    || t.starts_with("image-set(")
                    || t.starts_with("-webkit-image-set(")
                {
                    style.list_style_image = extract_url(&token);
                } else if t.starts_with(['"', '\'']) || t.starts_with("symbols(") {
                    kind = Some(token);
                } else {
                    kind = Some(marker_type_name(&token));
                }
            }
            let fallback = if none { "none" } else { "disc" };
            style.list_style_type = Some(kind.unwrap_or_else(|| fallback.to_string()));
        }
        "caption-side" => style.caption_side = CaptionSide::parse(&v.to_ascii_lowercase()),
        "empty-cells" => style.empty_cells = EmptyCells::parse(&v.to_ascii_lowercase()),
        "table-layout" => style.table_layout = TableLayout::parse(&v.to_ascii_lowercase()),
        "border-collapse" => {
            style.border_collapse = v.eq_ignore_ascii_case("collapse");
        }
        "border-spacing" => {
            let vals: Vec<f32> = split_value_tokens(v)
                .iter()
                .filter_map(|t| parse_length(t, em, ctx))
                .collect();
            if let Some(&first) = vals.first() {
                style.border_spacing = (
                    first.max(0.0),
                    vals.get(1).copied().unwrap_or(first).max(0.0),
                );
            }
        }
        "list-style-position" => {
            style.list_style_position = ListStylePosition::parse(&v.to_ascii_lowercase());
        }
        "list-style-image" => {
            style.list_style_image = extract_url(v);
        }
        _ => return false,
    }
    true
}

/// `all` の一括リセットを、`style` へ反映する。
/// 扱うプロパティなら `true`、扱わないなら何もせず `false` を返す。
fn apply_all_declaration(
    style: &mut ComputedStyle,
    prop: &str,
    _v: &str,
    _env: &DeclEnv<'_>,
) -> bool {
    if prop != "all" {
        return false;
    }
    // all: initial/unset/inherit — reset the
    // non-inherited paint/box properties.
    let keep_custom = style.custom_properties.clone();
    let keep_font = style.font_size;
    let keep_han = style.han;
    let mut keep_flags = CascadeFlags::default();
    keep_flags.set_han_off(style.flags.han_off());
    keep_flags.set_mentions_scheme(style.flags.mentions_scheme());
    let keep_word_lang = style.word_lang;
    *style = ComputedStyle {
        font_size: keep_font,
        han: keep_han,
        word_lang: keep_word_lang,
        flags: keep_flags,
        custom_properties: keep_custom,
        ..ComputedStyle::default()
    };
    true
}

fn strip_comments(css: &str) -> String {
    strip_comments_with(css, false)
}

/// `blank` のときは、コメントを同じ長さの空白にする（改行は残す）。結果の中の位置と行が、
/// 元の文と同じになる。
fn strip_comments_with(css: &str, blank: bool) -> String {
    // String-aware: `content: "/*"` is not a comment.
    let mut cleaned = String::with_capacity(css.len());
    let mut chars = css.chars().peekable();
    let mut quote: Option<char> = None;
    while let Some(c) = chars.next() {
        if let Some(q) = quote {
            cleaned.push(c);
            if c == '\\' {
                if let Some(next) = chars.next() {
                    cleaned.push(next);
                }
            } else if c == q {
                quote = None;
            }
            continue;
        }
        if c == '"' || c == '\'' {
            quote = Some(c);
            cleaned.push(c);
            continue;
        }
        if c == '/' && chars.peek() == Some(&'*') {
            chars.next();
            if blank {
                cleaned.push_str("  ");
            }
            let mut prev = '\0';
            for c in chars.by_ref() {
                if blank {
                    if c == '\n' {
                        cleaned.push('\n');
                    } else {
                        cleaned.extend(std::iter::repeat_n(' ', c.len_utf8()));
                    }
                }
                if prev == '*' && c == '/' {
                    break;
                }
                prev = c;
            }
            if !blank {
                cleaned.push(' ');
            }
            continue;
        }
        cleaned.push(c);
    }
    cleaned
}

/// Given the text after an opening `{`, return (body, rest after `}`).
/// String-aware so `content: "}"` does not end the block.
fn take_balanced(s: &str) -> Option<(&str, &str)> {
    let mut depth = 1usize;
    let mut quote: Option<char> = None;
    let mut prev = '\0';
    for (i, c) in s.char_indices() {
        if let Some(q) = quote {
            if c == q && prev != '\\' {
                quote = None;
            }
        } else if c == '"' || c == '\'' {
            quote = Some(c);
        } else if c == '{' {
            depth += 1;
        } else if c == '}' {
            depth -= 1;
            if depth == 0 {
                return Some((&s[..i], &s[i + 1..]));
            }
        }
        prev = c;
    }
    None
}

/// `text-combine-upright`（と EPUB 3.0 の `-epub-text-combine`）の値を (組むか, `digits N` の N) に読む。
/// `all` は全部を組み、`digits [N]` は N 桁以下の数字だけを組む（N は 2〜4、省くと 2）。
/// `epub` が真（`-epub-text-combine`・`-webkit-text-combine` の書き方）のときだけ、`horizontal` と
/// `horizontal 整数` も全部を組む。整数は今は `all` と同じに扱い、値は見ない。
/// `none` と、読めない値は組まない。
fn parse_text_combine(value: &str, epub: bool) -> (bool, Option<u8>) {
    let value = ascii_lower(value.trim());
    let mut words = value.split_whitespace();
    match (words.next(), words.next(), words.next()) {
        (Some("all"), None, None) => (true, None),
        (Some("horizontal"), None, None) if epub => (true, None),
        (Some("horizontal"), Some(n), None)
            if epub && !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) =>
        {
            (true, None)
        }
        (Some("digits"), n, None) => {
            let digits = match n {
                None => 2,
                Some(n) => match n.parse::<u8>() {
                    Ok(n) => n.clamp(2, 4),
                    Err(_) => return (false, None),
                },
            };
            (true, Some(digits))
        }
        _ => (false, None),
    }
}

/// Map vendor-prefixed property names to the standard name:
/// the EPUB CSS profile's `-epub-` aliases (and the common
/// `-webkit-`/`-moz-` spellings found in books) behave as
/// their unprefixed equivalents.
fn normalize_property(prop: &str) -> String {
    // `horizontal` を組むと読むのは、この 2 つの書き方のときだけなので、名前を分けておく。
    if matches!(prop, "-epub-text-combine" | "-webkit-text-combine") {
        return "-epub-text-combine".to_string();
    }
    let stripped = ["-epub-", "-webkit-", "-moz-", "-o-", "-ms-"]
        .iter()
        .find_map(|pre| prop.strip_prefix(pre))
        .unwrap_or(prop);
    match stripped {
        "text-combine" | "text-combine-horizontal" => "text-combine-upright".to_string(),
        "text-orientation" => "text-orientation".to_string(),
        "ruby-position" => "ruby-position".to_string(),
        "column-break-before" => "break-before".to_string(),
        "column-break-after" => "break-after".to_string(),
        "column-break-inside" => "break-inside".to_string(),
        _ => stripped.to_string(),
    }
}

fn parse_decls(body: &str) -> Vec<(String, String, bool)> {
    let mut decls = Vec::new();
    // Split on top-level ';' only: data URIs, content strings
    // and calc() contain semicolons/colons that are not
    // declaration boundaries.
    for decl in split_top_level(body, ';') {
        // First top-level ':' separates property and value.
        let mut depth = 0i32;
        let mut quote: Option<char> = None;
        let mut split_at = None;
        for (i, c) in decl.char_indices() {
            if let Some(q) = quote {
                if c == q {
                    quote = None;
                }
            } else if c == '"' || c == '\'' {
                quote = Some(c);
            } else if c == '(' {
                depth += 1;
            } else if c == ')' {
                depth -= 1;
            } else if c == ':' && depth == 0 {
                split_at = Some(i);
                break;
            }
        }
        let Some(split_at) = split_at else { continue };
        let (k, v) = decl.split_at(split_at);
        let v = &v[1..];
        let mut value = v.trim().to_string();
        let important = value.to_ascii_lowercase().ends_with("!important");
        if important {
            value = value[..value.len() - "!important".len()].trim().to_string();
        }
        let prop = k.trim();
        // Custom property names are case-sensitive.
        let prop = if prop.starts_with("--") {
            prop.to_string()
        } else {
            normalize_property(&prop.to_ascii_lowercase())
        };
        // 書き方の誤った `image-set()` の宣言は読まず、前の宣言を生かす。変数の値は、当てる
        // 所で読む。
        let invalid = !prop.starts_with("--")
            && value.contains('(')
            && !ascii_lower(&value).contains("var(")
            && image_set::has_invalid_image_set(&value);
        if !prop.is_empty() && !invalid {
            decls.push((prop, value, important));
        }
    }
    decls
}

fn parse_font_face(body: &str) -> Option<FontFace> {
    let decls = parse_decls(body);
    let get = |name: &str| {
        decls
            .iter()
            .rev()
            .find(|(k, _, _)| k == name)
            .map(|(_, v, _)| v.clone())
    };
    let family = first_family(&get("font-family")?)?;
    let src_decl = get("src")?;
    let mut srcs = src_urls(&src_decl).into_iter();
    let src = srcs.next()?;
    let other_srcs = srcs.collect();
    let (weight, weight_max) = match get("font-weight") {
        Some(v) => {
            let nums: Vec<u16> = v
                .split_whitespace()
                .filter_map(|w| w.parse::<u16>().ok())
                .collect();
            if nums.len() >= 2 {
                (Some(nums[0].min(nums[1])), Some(nums[0].max(nums[1])))
            } else if nums.len() == 1 {
                (Some(nums[0]), None)
            } else {
                (
                    match v.trim() {
                        "bold" => Some(700),
                        "normal" => Some(400),
                        _ => None,
                    },
                    None,
                )
            }
        }
        None => (None, None),
    };
    let weight_auto = get("font-weight").is_none_or(|v| matches!(v.trim(), "normal" | "auto"));
    let italic = get("font-style").map(|v| v.starts_with("italic") || v.starts_with("oblique"));
    let (unicode_ranges, ranges_cut) = get("unicode-range")
        .map(|v| parse_unicode_ranges(&v))
        .unwrap_or_default();
    let display = get("font-display").map(|v| v.trim().to_ascii_lowercase());
    let stretch = get("font-stretch").and_then(|v| {
        let nums: Vec<f32> = v
            .split_whitespace()
            .filter_map(|t| {
                t.strip_suffix('%')
                    .and_then(|n| n.parse::<f32>().ok())
                    .or(match t {
                        "ultra-condensed" => Some(50.0),
                        "extra-condensed" => Some(62.5),
                        "condensed" => Some(75.0),
                        "semi-condensed" => Some(87.5),
                        "normal" => Some(100.0),
                        "semi-expanded" => Some(112.5),
                        "expanded" => Some(125.0),
                        "extra-expanded" => Some(150.0),
                        "ultra-expanded" => Some(200.0),
                        _ => None,
                    })
            })
            .collect();
        match nums.len() {
            1 => Some((nums[0], nums[0])),
            2.. => Some((nums[0].min(nums[1]), nums[0].max(nums[1]))),
            _ => None,
        }
    });
    Some(FontFace {
        family,
        src,
        other_srcs,
        weight,
        weight_max,
        weight_auto,
        italic,
        unicode_ranges,
        display,
        stretch,
        ranges_cut,
        metrics: [
            "size-adjust",
            "ascent-override",
            "descent-override",
            "line-gap-override",
        ]
        .map(|name| get(name).and_then(|v| descriptor_percentage(&v))),
    })
}

/// `@font-face` の記述子の、負でない割合（`120%` が 1.2）。ほかの書き方は `None`。
fn descriptor_percentage(value: &str) -> Option<f32> {
    let number: f32 = value.trim().strip_suffix('%')?.parse().ok()?;
    (number.is_finite() && number >= 0.0).then_some(number / 100.0)
}

/// 1 つの `unicode-range` で持つ範囲の数の上限。
const MAX_UNICODE_RANGES: usize = 4096;

/// Parse a `unicode-range` descriptor: `U+XXXX`, `U+XXXX-YYYY`
/// and wildcard `U+4??` forms, comma-separated. One item outside the grammar makes
/// the whole descriptor invalid (empty). The second value tells that items past
/// [`MAX_UNICODE_RANGES`] were left out.
fn parse_unicode_ranges(v: &str) -> (Vec<(u32, u32)>, bool) {
    let hex = |text: &str| {
        ((1..=6).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_hexdigit()))
            .then(|| u32::from_str_radix(text, 16).ok())
            .flatten()
    };
    let range = |part: &str| {
        let part = part.trim();
        let rest = part
            .strip_prefix("u+")
            .or_else(|| part.strip_prefix("U+"))?;
        let (first, last) = if let Some((first, last)) = rest.split_once('-') {
            (hex(first)?, hex(last)?)
        } else if let Some(at) = rest.find('?') {
            let (digits, marks) = rest.split_at(at);
            if marks.bytes().any(|b| b != b'?') || rest.len() > 6 {
                return None;
            }
            let lowest = if digits.is_empty() { 0 } else { hex(digits)? };
            let bits = 4 * marks.len() as u32;
            (lowest << bits, (lowest << bits) | ((1 << bits) - 1))
        } else {
            let one = hex(rest)?;
            (one, one)
        };
        (first <= last && last <= 0x10FFFF).then_some((first, last))
    };
    let mut out = Vec::new();
    let mut cut = false;
    for part in v.split(',') {
        let Some(found) = range(part) else {
            return (Vec::new(), false);
        };
        if out.len() < MAX_UNICODE_RANGES {
            out.push(found);
        } else {
            cut = true;
        }
    }
    (out, cut)
}

/// `url(` の後ろを読む。返すのは、中の URL と、閉じる `)` の次の位置。引用符の中の `)` は
/// URL の一部（`%` で書いた SVG の `data:` に現れる）。
fn url_token(rest: &str) -> Option<(&str, usize)> {
    let start = rest.len() - rest.trim_start().len();
    let quote = rest[start..].chars().next();
    if let Some(quote @ ('"' | '\'')) = quote {
        let body = start + 1;
        let mut escaped = false;
        let end = body
            + rest[body..].find(|c| {
                let found = c == quote && !escaped;
                escaped = c == '\\' && !escaped;
                found
            })?;
        let close = end + 1 + rest[end + 1..].find(')')?;
        return Some((&rest[body..end], close + 1));
    }
    let end = rest.find(')')?;
    Some((rest[..end].trim().trim_matches(['"', '\'']), end + 1))
}

/// 1 つの `src` で試す URL の数の上限。
const MAX_FONT_SRCS: usize = 16;

/// `src` の値の `url()` を、書かれた順に返す。`local()` などの中と文字列の中は数えない。
fn src_urls(value: &str) -> Vec<String> {
    let bytes = value.as_bytes();
    let mut urls = Vec::new();
    let mut at = 0;
    let mut depth = 0usize;
    while at < bytes.len() && urls.len() < MAX_FONT_SRCS {
        match bytes[at] {
            quote @ (b'"' | b'\'') => {
                at += 1;
                while at < bytes.len() && bytes[at] != quote {
                    at += 1 + usize::from(bytes[at] == b'\\');
                }
                at += 1;
            }
            b'(' => {
                depth += 1;
                at += 1;
            }
            b')' => {
                depth = depth.saturating_sub(1);
                at += 1;
            }
            _ if depth == 0
                && bytes
                    .get(at..at + 4)
                    .is_some_and(|word| word.eq_ignore_ascii_case(b"url(")) =>
            {
                let Some((url, len)) = url_token(&value[at + 4..]) else {
                    break;
                };
                if !url.is_empty() {
                    urls.push(url.to_string());
                }
                at += 4 + len;
            }
            _ => at += 1,
        }
    }
    urls
}

fn extract_url(v: &str) -> Option<String> {
    image_set::image_url(v)
}

/// 引用符の中の `\"` などを、書いた字に戻す。
fn unescape_url(url: &str) -> Cow<'_, str> {
    if !url.contains('\\') {
        return Cow::Borrowed(url);
    }
    let mut chars = url.chars();
    let mut plain = String::with_capacity(url.len());
    while let Some(c) = chars.next() {
        let c = if c == '\\' { chars.next() } else { Some(c) };
        plain.extend(c.filter(|&c| c != '\n'));
    }
    Cow::Owned(plain)
}

/// コメントと文字列の外の `url()`、`image-set()` の直下の文字列と、`@import` の後ろの文字列を、
/// `map` が返す参照に書き換える。`imports` が偽なら、`@import` の文字列は読まない。
pub(crate) fn map_urls(
    css: &str,
    imports: bool,
    map: impl Fn(&str) -> Option<String>,
) -> Cow<'_, str> {
    let bytes = css.as_bytes();
    let starts = |at: usize, word: &[u8]| {
        bytes
            .get(at..at + word.len())
            .is_some_and(|found| found.eq_ignore_ascii_case(word))
    };
    // 文字列の閉じ引用符の位置。改行までに閉じなければ、そこで終わる。
    let string_end = |mut at: usize, quote: u8| {
        while at < bytes.len() && bytes[at] != quote && bytes[at] != b'\n' {
            at += 1 + usize::from(bytes[at] == b'\\');
        }
        at.min(bytes.len())
    };
    let quoted = |url: &str| url.replace('\\', "\\\\").replace('"', "\\\"");
    let mut out = String::new();
    let mut written = 0;
    let mut at = 0;
    let mut import = false;
    // 丸かっこの深さと、`image-set(` を開いた深さ。
    let (mut depth, mut set) = (0usize, None);
    // `@namespace` の文の中。名前空間の URL は参照ではないので、書き換えない。
    let mut namespace = false;
    let word_goes_on = |at: usize| {
        bytes
            .get(at)
            .is_some_and(|&b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    };
    while at < bytes.len() {
        match bytes[at] {
            b'/' if bytes.get(at + 1) == Some(&b'*') => {
                at = css[at + 2..]
                    .find("*/")
                    .map_or(bytes.len(), |end| at + 4 + end);
            }
            quote @ (b'"' | b'\'') => {
                let end = string_end(at + 1, quote);
                if import || set == Some(depth) {
                    if let Some(new) = map(&unescape_url(&css[at + 1..end])) {
                        out.push_str(&css[written..at + 1]);
                        out.push_str(&quoted(&new).replace('\'', "\\'"));
                        written = end;
                    }
                    import = false;
                }
                at = end + 1;
            }
            b'\\' => at += 2,
            b'@' if starts(at, b"@import") && !word_goes_on(at + "@import".len()) => {
                import = imports;
                at += "@import".len();
            }
            b'@' if starts(at, b"@namespace") && !word_goes_on(at + "@namespace".len()) => {
                namespace = true;
                at += "@namespace".len();
            }
            b';' | b'{' | b'}' => {
                namespace = false;
                import = false;
                (depth, set) = (0, None);
                at += 1;
            }
            b'(' => {
                depth += 1;
                if set.is_none() && image_set::opens_image_set(&bytes[..at]) {
                    set = Some(depth);
                }
                at += 1;
            }
            b')' => {
                if set == Some(depth) {
                    set = None;
                }
                depth = depth.saturating_sub(1);
                at += 1;
            }
            _ if starts(at, b"url(")
                && !(at > 0
                    && (bytes[at - 1].is_ascii_alphanumeric()
                        || matches!(bytes[at - 1], b'-' | b'_'))) =>
            {
                let start = at + "url(".len();
                let Some((url, len)) = url_token(&css[start..]) else {
                    break;
                };
                let new = (!namespace).then(|| map(&unescape_url(url))).flatten();
                if let Some(new) = new {
                    out.push_str(&css[written..start]);
                    out.push('"');
                    out.push_str(&quoted(&new));
                    out.push_str("\")");
                    written = start + len;
                }
                import = false;
                at = start + len;
            }
            _ => at += 1,
        }
    }
    if written == 0 && out.is_empty() {
        return Cow::Borrowed(css);
    }
    out.push_str(&css[written..]);
    Cow::Owned(out)
}

/// `@font-face` の中の `url(data:…)` の、URL の字の範囲と中身。1 回の走査で、書いた順に返す。
/// コメントと文字列の中の字は数えない。
pub(crate) fn font_face_data_urls(css: &str) -> Vec<(std::ops::Range<usize>, Cow<'_, str>)> {
    let bytes = css.as_bytes();
    let starts = |at: usize, word: &[u8]| {
        bytes
            .get(at..at + word.len())
            .is_some_and(|found| found.eq_ignore_ascii_case(word))
    };
    // コメントなら、その後ろの位置。
    let comment = |at: usize| {
        starts(at, b"/*").then(|| {
            css[at + 2..]
                .find("*/")
                .map_or(bytes.len(), |end| at + 4 + end)
        })
    };
    let mut found = Vec::new();
    // `@font-face` の波かっこの中か。
    let mut inside = false;
    let mut at = 0;
    while at < bytes.len() {
        if let Some(after) = comment(at) {
            at = after;
            continue;
        }
        match bytes[at] {
            quote @ (b'"' | b'\'') => {
                at += 1;
                while at < bytes.len() && bytes[at] != quote && bytes[at] != b'\n' {
                    at += 1 + usize::from(bytes[at] == b'\\');
                }
                at += 1;
            }
            b'\\' => at += 2,
            b'@' if !inside && starts(at + 1, b"font-face") => {
                at += "@font-face".len();
                loop {
                    if let Some(after) = comment(at) {
                        at = after;
                    } else if bytes.get(at).is_some_and(u8::is_ascii_whitespace) {
                        at += 1;
                    } else {
                        break;
                    }
                }
                if bytes.get(at) == Some(&b'{') {
                    inside = true;
                    at += 1;
                }
            }
            b'}' => {
                inside = false;
                at += 1;
            }
            _ if starts(at, b"url(") => {
                let start = at + "url(".len();
                let Some((url, len)) = url_token(&css[start..]) else {
                    break;
                };
                if inside && crate::book::is_data_url(url) && !crate::data_url::is_name(url) {
                    let from = url.as_ptr() as usize - css.as_ptr() as usize;
                    found.push((from..from + url.len(), unescape_url(url)));
                }
                at = start + len;
            }
            _ => at += 1,
        }
    }
    found
}

/// 値の中の `url(data:…)` を短い名前に置き換える。宣言の値は当たる要素ごとに写すので、
/// 長いままにしない。置き換えた URL は `found` に控える。`data:` が無ければ `None`。
pub(crate) fn name_data_urls(value: &str, found: &mut HashMap<String, Arc<str>>) -> Option<String> {
    let as_urls = if value.contains('(') {
        image_set::data_strings_as_urls(value)
    } else {
        None
    };
    let changed = as_urls.is_some();
    let value = as_urls.as_deref().unwrap_or(value);
    let mut out = String::new();
    let mut copied = 0;
    let mut at = 0;
    while let Some(hit) = value[at..].find("url(") {
        let start = at + hit + 4;
        let Some((url, len)) = url_token(&value[start..]) else {
            break;
        };
        at = start + len;
        if !crate::book::is_data_url(url) || crate::data_url::is_name(url) {
            continue;
        }
        let url = unescape_url(url);
        let name = crate::data_url::name_of(&url);
        out.push_str(&value[copied..start]);
        out.push_str(&name);
        out.push(')');
        copied = at;
        found.entry(name).or_insert_with(|| Arc::from(&*url));
    }
    if copied == 0 {
        return changed.then(|| value.to_string());
    }
    out.push_str(&value[copied..]);
    Some(out)
}

/// CSS の総称のうち、このエンジンが持つ 5 つの外のもの。寄せる先の総称の語を返し、行き先の無い
/// `math`・`emoji` は `Some(None)`。総称でない語は `None`。引用符で囲んだ名前は、呼ぶ側で除く。
pub(crate) fn generic_alias(word: &str) -> Option<Option<&'static str>> {
    [
        ("ui-serif", Some("serif")),
        ("fangsong", Some("serif")),
        ("system-ui", Some("sans-serif")),
        ("ui-sans-serif", Some("sans-serif")),
        ("ui-rounded", Some("sans-serif")),
        ("ui-monospace", Some("monospace")),
        ("math", None),
        ("emoji", None),
    ]
    .into_iter()
    .find(|(alias, _)| word.eq_ignore_ascii_case(alias))
    .map(|(_, generic)| generic)
}

/// `font-family` の値を、引き当てに使う名前の並び（16 個まで）にする。名前が無ければ `None`。
fn family_list(v: &str) -> Option<String> {
    let families: Vec<String> = used_families(v).take(16).collect();
    (!families.is_empty()).then(|| families.join(", "))
}

/// `font-family` の並びの名前。引用符は外す。ほかの総称の語は、本の同じ名前の字体があるかで読み方が
/// 変わるので、組むときに寄せる。そのため、引用符で囲んだ同じ名前は、引用符を残して区別する。
fn used_families(v: &str) -> impl Iterator<Item = String> + '_ {
    split_top_level(v, ',').into_iter().filter_map(|entry| {
        let entry = entry.trim();
        let name = entry.trim_matches(['"', '\'']);
        if name.len() != entry.len() && generic_alias(name).is_some() {
            return Some(format!("\"{name}\""));
        }
        (!name.is_empty()).then(|| name.to_string())
    })
}

fn first_family(v: &str) -> Option<String> {
    let first = v.split(',').next()?.trim().trim_matches(['"', '\'']);
    if first.is_empty() {
        None
    } else {
        Some(first.to_string())
    }
}

fn compound_specificity(c: &Compound) -> (u32, u32, u32) {
    let mut spec = (
        u32::from(c.id.is_some()),
        c.classes.len() as u32 + c.attrs().len() as u32,
        u32::from(c.tag.is_some()) + u32::from(c.pseudo_element().is_some()),
    );
    for pseudo in c.pseudos() {
        match pseudo {
            Pseudo::Not(sels) | Pseudo::Is(sels) => {
                if let Some(max) = sels.iter().map(|s| s.specificity).max() {
                    spec.0 += max.0;
                    spec.1 += max.1;
                    spec.2 += max.2;
                }
            }
            Pseudo::Has(sels) => {
                if let Some(max) = sels.iter().map(|(_, s)| s.specificity).max() {
                    spec.0 += max.0;
                    spec.1 += max.1;
                    spec.2 += max.2;
                }
            }
            Pseudo::Where(_) => {}
            Pseudo::Nest { parent, times } => {
                let (a, b, c) = parent.specificity;
                spec.0 = spec.0.saturating_add(a.saturating_mul(*times));
                spec.1 = spec.1.saturating_add(b.saturating_mul(*times));
                spec.2 = spec.2.saturating_add(c.saturating_mul(*times));
            }
            Pseudo::Nth { of: Some(sels), .. } => {
                spec.1 += 1;
                if let Some(max) = sels.iter().map(|s| s.specificity).max() {
                    spec.0 += max.0;
                    spec.1 += max.1;
                    spec.2 += max.2;
                }
            }
            _ => spec.1 += 1,
        }
    }
    spec
}

/// 括弧の入れ子のいちばん深い所の深さ。
/// 引用符は見ない：`parse_compound` が引数を切り出すときの数え方と同じにして、
/// 再帰の深さが必ずこの値以下に収まるようにする。
fn paren_depth(s: &str) -> usize {
    let mut depth = 0usize;
    let mut deepest = 0usize;
    for b in s.bytes() {
        match b {
            b'(' => {
                depth += 1;
                deepest = deepest.max(depth);
            }
            b')' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    deepest
}

/// 括弧の入れ子が `MAX_SELECTOR_NESTING` を超えるか。
fn selector_nesting_exceeds_limit(s: &str) -> bool {
    let exceeds = paren_depth(s) > MAX_SELECTOR_NESTING;
    if exceeds {
        note_selector_past_limit();
    }
    exceeds
}

fn parse_selector_list(s: &str, nest: Option<&Arc<NestParent>>) -> Vec<Selector> {
    if selector_nesting_exceeds_limit(s) {
        return Vec::new();
    }
    let parts = split_top_level(s, ',');
    if parts.len() > MAX_SELECTORS_PER_RULE {
        note_selector_past_limit();
    }
    parts
        .iter()
        .take(MAX_SELECTORS_PER_RULE)
        .filter_map(|part| parse_selector(part.trim(), nest))
        .collect()
}

fn parse_selector(s: &str, nest: Option<&Arc<NestParent>>) -> Option<Selector> {
    if s.is_empty() || selector_nesting_exceeds_limit(s) {
        return None;
    }
    // Tokenise into compounds and combinators at depth 0.
    let mut tokens: Vec<String> = Vec::new();
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    let mut cur = String::new();
    let chars = s.chars().peekable();
    let mut prev = '\0';
    for c in chars {
        if let Some(q) = quote {
            cur.push(c);
            if c == q && prev != '\\' {
                quote = None;
            }
        } else if c == '"' || c == '\'' {
            quote = Some(c);
            cur.push(c);
        } else if c == '(' || c == '[' {
            depth += 1;
            cur.push(c);
        } else if c == ')' || c == ']' {
            depth -= 1;
            cur.push(c);
        } else if depth == 0 && matches!(c, '>' | '+' | '~') {
            if !cur.trim().is_empty() {
                tokens.push(cur.trim().to_string());
            }
            cur = String::new();
            tokens.push(c.to_string());
        } else if depth == 0 && c.is_whitespace() {
            if !cur.trim().is_empty() {
                tokens.push(cur.trim().to_string());
                cur = String::new();
            }
        } else {
            cur.push(c);
        }
        prev = c;
    }
    if !cur.trim().is_empty() {
        tokens.push(cur.trim().to_string());
    }
    let compounds = tokens
        .iter()
        .filter(|token| !matches!(token.as_str(), ">" | "+" | "~"))
        .count();
    let mut parts: Vec<(Option<Combinator>, Compound)> =
        Vec::with_capacity(compounds.min(MAX_SELECTOR_PARTS + 1));
    let mut specificity = (0u32, 0u32, 0u32);
    let mut pending: Option<Combinator> = None;
    for token in tokens {
        match token.as_str() {
            ">" => pending = Some(Combinator::Child),
            "+" => pending = Some(Combinator::Adjacent),
            "~" => pending = Some(Combinator::Sibling),
            _ => {
                let compound = parse_compound(&token, nest)?;
                let cs = compound_specificity(&compound);
                specificity.0 += cs.0;
                specificity.1 += cs.1;
                specificity.2 += cs.2;
                let combinator = if parts.is_empty() {
                    None
                } else {
                    Some(pending.unwrap_or(Combinator::Descendant))
                };
                parts.push((combinator, compound));
                if parts.len() > MAX_SELECTOR_PARTS {
                    note_selector_past_limit();
                    return None;
                }
                pending = None;
            }
        }
    }
    if parts.is_empty() {
        None
    } else {
        let parts = parts.into_boxed_slice();
        Some(Selector { parts, specificity })
    }
}

fn parse_attr_selector(inner: &str) -> Option<AttrSelector> {
    let inner = inner.trim();
    // Optional namespace prefix: `ns|attr`, `*|attr`, `|attr`.
    // A `|` that is part of the `|=` operator is not a prefix.
    let (namespace, inner) = match inner.split_once('|') {
        Some((pre, rest))
            if !rest.starts_with('=')
                && (pre.is_empty()
                    || pre == "*"
                    || pre
                        .chars()
                        .all(|c| c.is_alphanumeric() || c == '-' || c == '_')) =>
        {
            let ns = match pre {
                "" => NsSel::None,
                "*" => NsSel::Any,
                _ => NsSel::Prefix(pre.to_ascii_lowercase()),
            };
            (Some(ns), rest.trim())
        }
        _ => (None, inner),
    };
    let (name, rest) = read_ident(inner)?;
    let rest = rest.trim();
    if rest.is_empty() {
        return Some(AttrSelector {
            namespace,
            name: name.to_ascii_lowercase(),
            op: None,
        });
    }
    let (op, rest) = if let Some(r) = rest.strip_prefix("~=") {
        ("~=", r)
    } else if let Some(r) = rest.strip_prefix("|=") {
        ("|=", r)
    } else if let Some(r) = rest.strip_prefix("^=") {
        ("^=", r)
    } else if let Some(r) = rest.strip_prefix("$=") {
        ("$=", r)
    } else if let Some(r) = rest.strip_prefix("*=") {
        ("*=", r)
    } else {
        let r = rest.strip_prefix('=')?;
        ("=", r)
    };
    let rest = rest.trim();
    let (value, rest) = if let Some(q) = rest.chars().next().filter(|c| *c == '"' || *c == '\'') {
        let body = &rest[q.len_utf8()..];
        let end = body.find(q)?;
        (body[..end].to_string(), body[end + q.len_utf8()..].trim())
    } else {
        let (v, r) = read_ident(rest)?;
        (v, r.trim())
    };
    let insensitive = rest.eq_ignore_ascii_case("i");
    Some(AttrSelector {
        namespace,
        name: name.to_ascii_lowercase(),
        op: Some((op.to_string(), value, insensitive)),
    })
}

fn parse_pseudo(name: &str, arg: Option<&str>, nest: Option<&Arc<NestParent>>) -> Option<Pseudo> {
    Some(match name {
        "first-child" => Pseudo::FirstChild,
        "last-child" => Pseudo::LastChild,
        "only-child" => Pseudo::OnlyChild,
        "first-of-type" => Pseudo::FirstOfType,
        "last-of-type" => Pseudo::LastOfType,
        "only-of-type" => Pseudo::OnlyOfType,
        "nth-child" | "nth-last-child" | "nth-of-type" | "nth-last-of-type" => {
            let (a, b, of) = parse_nth(arg?)?;
            Pseudo::Nth {
                a,
                b,
                from_end: name.contains("last"),
                of_type: name.contains("of-type"),
                of: of.map(|o| parse_selector_list(&o, nest)),
            }
        }
        "empty" => Pseudo::Empty,
        "root" => Pseudo::Root,
        "link" | "any-link" => Pseudo::Link,
        "not" => Pseudo::Not(parse_selector_list(arg?, nest)),
        "is" | "matches" | "-webkit-any" | "-moz-any" => {
            Pseudo::Is(parse_selector_list(arg?, nest))
        }
        "where" => Pseudo::Where(parse_selector_list(arg?, nest)),
        "has" => {
            let mut rels = Vec::new();
            for part in split_top_level(arg?, ',') {
                let part = part.trim();
                let (comb, rest) = if let Some(r) = part.strip_prefix('>') {
                    (Some(Combinator::Child), r.trim())
                } else if let Some(r) = part.strip_prefix('+') {
                    (Some(Combinator::Adjacent), r.trim())
                } else if let Some(r) = part.strip_prefix('~') {
                    (Some(Combinator::Sibling), r.trim())
                } else {
                    (None, part)
                };
                if let Some(sel) = parse_selector(rest, nest) {
                    rels.push((comb, sel));
                }
            }
            Pseudo::Has(rels)
        }
        "scope" => Pseudo::Scope,
        "lang" => Pseudo::Lang(arg?.trim().trim_matches(['"', '\'']).to_ascii_lowercase()),
        "dir" => Pseudo::Dir(arg?.trim().to_ascii_lowercase()),
        "checked" | "disabled" | "enabled" | "required" | "optional" | "read-only"
        | "read-write" | "placeholder-shown" | "default" | "indeterminate" | "valid"
        | "invalid" | "in-range" | "out-of-range" | "autofill" | "user-valid" | "user-invalid" => {
            Pseudo::State(name.to_string())
        }
        // Interaction / navigation state: a static paged core
        // never enters these, but the selector must still parse
        // (and simply not match) instead of dropping the rule.
        "hover" | "focus" | "focus-within" | "focus-visible" | "active" | "visited" | "target"
        | "defined" | "host" | "host-context" | "slotted" | "part" | "fullscreen" | "modal"
        | "popover-open" | "open" | "closed" | "paused" | "playing" | "muted" | "locked"
        | "seeking" | "buffering" | "stalled" | "current" | "past" | "future" => Pseudo::Never,
        _ => return None,
    })
}

const PSEUDO_ELEMENTS: &[&str] = &[
    "before",
    "after",
    "first-line",
    "first-letter",
    "marker",
    "selection",
    "placeholder",
    "backdrop",
    "file-selector-button",
    "grammar-error",
    "spelling-error",
    "target-text",
    "highlight",
    "view-transition",
    "view-transition-group",
    "view-transition-image-pair",
    "view-transition-old",
    "view-transition-new",
];

/// `&` を 1 つ足す。入れ子の中では親を指し、ほかでは `:scope` と同じ。
fn push_nesting_selector(pseudos: &mut Vec<Pseudo>, nest: Option<&Arc<NestParent>>) {
    let Some(nest) = nest else {
        pseudos.push(Pseudo::Scope);
        return;
    };
    // 同じ複合セレクタの 2 つ目からは数えるだけにして、親を何度も照らさない。
    for pseudo in pseudos.iter_mut() {
        if let Pseudo::Nest { times, .. } = pseudo {
            *times = times.saturating_add(1);
            return;
        }
    }
    pseudos.push(Pseudo::Nest {
        parent: Arc::clone(nest),
        times: 1,
    });
}

fn parse_compound(s: &str, nest: Option<&Arc<NestParent>>) -> Option<Compound> {
    let mut compound = Compound::default();
    let mut classes: Vec<Box<str>> = Vec::new();
    let mut rare = RareCompound::default();
    let mut rest = s;
    // Nesting selector `&` (also the @scope root reference).
    if let Some(stripped) = rest.strip_prefix('&') {
        push_nesting_selector(&mut rare.pseudos, nest);
        rest = stripped;
    }
    // Optional namespace prefix: `ns|tag`, `*|tag`, `|tag`.
    if let Some(pipe) = rest.find('|') {
        let before = &rest[..pipe];
        if before == "*"
            || before.is_empty()
            || before
                .chars()
                .all(|c| c.is_alphanumeric() || c == '-' || c == '_')
        {
            rare.namespace = Some(match before {
                "" => NsSel::None,
                "*" => NsSel::Any,
                _ => NsSel::Prefix(before.to_ascii_lowercase()),
            });
            rest = &rest[pipe + 1..];
        }
    }
    if let Some(stripped) = rest.strip_prefix('*') {
        rest = stripped;
    } else if let Some((tag, tail)) = read_ident(rest) {
        // A leading ident is a type selector only when what
        // follows starts a new simple selector (or ends).
        if tail.is_empty()
            || tail.starts_with(['.', '#', '[', ':'])
            || (nest.is_some() && tail.starts_with('&'))
        {
            compound.tag = Some(tag.to_ascii_lowercase().into());
            rest = tail;
        }
    }
    while !rest.is_empty() {
        let kind = rest.chars().next()?;
        match kind {
            '.' => {
                let (name, tail) = read_ident(&rest[1..])?;
                // クラス 1 つが多いので初めはちょうどで確保し、2 つ目からは倍に伸ばす。
                if classes.is_empty() {
                    classes.reserve_exact(1);
                }
                classes.push(name.into());
                rest = tail;
            }
            '#' => {
                let (name, tail) = read_ident(&rest[1..])?;
                compound.id = Some(name.into());
                rest = tail;
            }
            '[' => {
                let end = rest.find(']')?;
                rare.attrs.push(parse_attr_selector(&rest[1..end])?);
                rest = &rest[end + 1..];
            }
            ':' => {
                let mut tail = &rest[1..];
                let mut is_element = false;
                if let Some(t) = tail.strip_prefix(':') {
                    is_element = true;
                    tail = t;
                }
                let (name, after) = read_ident(tail)?;
                let name = name.to_ascii_lowercase();
                let (arg, after) = if let Some(inner) = after.strip_prefix('(') {
                    // Balanced argument.
                    let mut depth = 1i32;
                    let mut end = None;
                    for (i, c) in inner.char_indices() {
                        match c {
                            '(' => depth += 1,
                            ')' => {
                                depth -= 1;
                                if depth == 0 {
                                    end = Some(i);
                                    break;
                                }
                            }
                            _ => {}
                        }
                    }
                    let end = end?;
                    (Some(inner[..end].to_string()), &inner[end + 1..])
                } else {
                    (None, after)
                };
                if is_element
                    || matches!(&*name, "before" | "after" | "first-line" | "first-letter")
                {
                    if PSEUDO_ELEMENTS.contains(&&*name) || is_element {
                        rare.pseudo_element = Some(name);
                    } else {
                        return None;
                    }
                } else {
                    rare.pseudos
                        .push(parse_pseudo(&name, arg.as_deref(), nest)?);
                }
                rest = after;
            }
            '&' => {
                push_nesting_selector(&mut rare.pseudos, nest);
                rest = &rest[1..];
            }
            _ => return None,
        }
    }
    compound.classes = classes.into_boxed_slice();
    let RareCompound {
        namespace,
        attrs,
        pseudos,
        pseudo_element,
    } = &mut rare;
    if namespace.is_some() || pseudo_element.is_some() || !attrs.is_empty() || !pseudos.is_empty() {
        attrs.shrink_to_fit();
        pseudos.shrink_to_fit();
        compound.rare = Some(Box::new(rare));
    }
    Some(compound)
}

/// 要素自身の `xml:lang`（なければ `lang`）の値。祖先は見ない。属性が無ければ `None`。
/// 空の値は「言語を示さない」を表すので、空のまま返す。
pub(crate) fn own_lang_attr(elem: &ElemRef) -> Option<&str> {
    attr_value(elem, "xml:lang").or_else(|| attr_value(elem, "lang"))
}

/// 要素自身の言語が決める漢字の字形の地域。決めない言語や空の値は `None`（外側の要素のまま）。
fn element_han_form(elem: &ElemRef) -> Option<crate::font_order::HanForm> {
    crate::font_order::HanForm::of_language(own_lang_attr(elem)?)
}

fn attr_value<'a>(elem: &'a ElemRef, name: &str) -> Option<&'a str> {
    if let Some(v) = elem.attr(name) {
        return Some(v);
    }
    // Synthesise from the dedicated fields for elements built
    // without a full attribute list (synthetic body, tests).
    match name {
        "class" => elem.class.as_deref(),
        "id" => elem.id.as_deref(),
        // 属性の一覧に入る値と同じ長さで読む。
        "style" => elem.style().map(attr_length),
        "href" => elem.href().map(attr_length),
        "epub:type" => elem.epub_type(),
        _ => None,
    }
}

/// 属性の一覧に入る値の長さに切る。
fn attr_length(value: &str) -> &str {
    &value[..value.floor_char_boundary(crate::html::MAX_ATTR_VALUE_BYTES)]
}

fn pseudo_matches(pseudo: &Pseudo, elem: &ElemRef, path: &[&ElemRef], mctx: MatchCtx) -> bool {
    match pseudo {
        Pseudo::FirstChild => elem.sibling_index <= 1,
        Pseudo::LastChild => elem.sibling_count == 0 || elem.sibling_index >= elem.sibling_count,
        Pseudo::OnlyChild => elem.sibling_count <= 1,
        Pseudo::FirstOfType => elem.type_index <= 1,
        Pseudo::LastOfType => elem.type_count == 0 || elem.type_index >= elem.type_count,
        Pseudo::OnlyOfType => elem.type_count <= 1,
        Pseudo::Nth {
            a,
            b,
            from_end,
            of_type,
            of,
        } => {
            let index = if let Some(selectors) = of {
                // Position among siblings matching `of S`.
                // 兄弟の前の兄弟の窓は、`of S` の中に `+`・`~`・`:has()`・`of S` 付きの
                // `:nth-*()` があるときだけ読まれる。無いときは、兄弟ごとに窓の先頭を渡さない。
                // 窓は親の子の並びの範囲なので、兄弟ごとに一覧を作り直さない（作ると、1 回の照合が
                // 兄弟の数の 2 乗になる）。
                let mut needs = SelectorRelations::default();
                for sel in selectors {
                    record_selector_relations(sel, &mut needs);
                }
                let needs_prev = needs.prev_siblings || needs.next_siblings;
                // 兄弟を 1 つずつ、親までの経路の末尾に差し替えて調べる（兄弟ごとに経路を写さない）。
                let parents = &path[..path.len().saturating_sub(1)];
                let matches_here = |sibling: &ElemRef| -> bool {
                    let mut trial: Vec<&ElemRef> = Vec::with_capacity(parents.len() + 1);
                    trial.extend_from_slice(parents);
                    trial.push(sibling);
                    selectors
                        .iter()
                        .any(|sel| selector_matches(sel, &trial, mctx))
                };
                // 自分自身が `of S` に当てはまらなければ、数える前に外れる。
                if !matches_here(elem) {
                    return false;
                }
                // 数えるのは、前から数えるなら自分より前、後ろから数えるなら自分より後だけ。
                let mut count = 0usize;
                if *from_end {
                    if let Some((tree, ids)) = elem.next_window() {
                        for &s in ids {
                            if matches_here(&tree.candidate(s, None)) {
                                count += 1;
                            }
                        }
                    }
                } else if let Some((tree, ids, start)) = elem.prev_window() {
                    for &s in ids {
                        // 前の兄弟を要素として取り出すとき、その要素の前の兄弟の窓は、
                        // 自分の窓の先頭から（要るときだけ）。
                        let lo = needs_prev.then_some(start);
                        if matches_here(&tree.candidate(s, lo)) {
                            count += 1;
                        }
                    }
                }
                count + 1
            } else if *of_type {
                if *from_end {
                    (elem.type_count + 1 - elem.type_index.min(elem.type_count.max(1))) as usize
                } else {
                    elem.type_index.max(1) as usize
                }
            } else if *from_end {
                (elem.sibling_count + 1 - elem.sibling_index.min(elem.sibling_count.max(1)))
                    as usize
            } else {
                elem.sibling_index.max(1) as usize
            };
            nth_matches(*a, *b, index)
        }
        Pseudo::Empty => elem.is_empty,
        Pseudo::Root => path.len() <= 1,
        Pseudo::Scope => match mctx.scope_index {
            Some(index) => path.len() == index + 1,
            // Outside @scope/nesting, :scope is the root element.
            None => path.len() <= 1,
        },
        Pseudo::Link => {
            elem.tag == "a" && (elem.href().is_some() || attr_value(elem, "href").is_some())
        }
        Pseudo::Not(selectors) => !selectors
            .iter()
            .any(|sel| selector_matches(sel, path, mctx)),
        Pseudo::Is(selectors) | Pseudo::Where(selectors) => selectors
            .iter()
            .any(|sel| selector_matches(sel, path, mctx)),
        Pseudo::Nest { parent, .. } => parent
            .selectors
            .iter()
            .any(|sel| selector_matches(sel, path, mctx)),
        Pseudo::Has(rels) => rels
            .iter()
            .any(|(comb, sel)| has_matches(comb, sel, elem, path, mctx)),
        // 要素の言語は、自分から根へ向かって最初に言語の属性を持つ要素のもの。その要素の言語が合わなければ、
        // さらに外側の要素は見ない。空の値（`lang=""`）は言語が不明の印で、どの `:lang()` にも合わない。
        Pseudo::Lang(lang) => path
            .iter()
            .rev()
            .find_map(|e| own_lang_attr(e))
            .is_some_and(|v| {
                let v = ascii_lower(v);
                v == *lang || v.starts_with(&format!("{lang}-"))
            }),
        Pseudo::Dir(dir) => {
            let actual = path
                .iter()
                .rev()
                .find_map(|e| attr_value(e, "dir"))
                .unwrap_or("ltr");
            actual.eq_ignore_ascii_case(dir)
        }
        Pseudo::State(name) => state_matches(name, elem),
        Pseudo::Never => false,
    }
}

/// `:has()` with a complex selector: the candidate set is the
/// anchor's descendants (or following siblings and theirs),
/// each evaluated on its real ancestor path — intermediate
/// ancestors come from the parent chain of the element tree, so
/// `:has(> ul li.active)` and `:has(~ div p)` resolve through
/// the actual tree instead of a flattened approximation.
fn has_matches(
    comb: &Option<Combinator>,
    sel: &Selector,
    elem: &ElemRef,
    path: &[&ElemRef],
    mctx: MatchCtx,
) -> bool {
    let anchor_depth = elem.depth;
    let sibling = matches!(comb, Some(Combinator::Adjacent) | Some(Combinator::Sibling));
    let Some((tree, candidates)) =
        elem.has_candidates(sibling, matches!(comb, Some(Combinator::Child)))
    else {
        return false;
    };
    for first in candidates {
        // Rebuild the candidate's ancestor path: the anchor's
        // own path for descendant relations; for sibling
        // relations the shared parent path plus the chain from
        // the following sibling down to the candidate.
        let mut chain: Vec<ElemRef> = Vec::new();
        let mut cursor = Some(first);
        while let Some(id) = cursor {
            let mut candidate = tree.candidate(id, None);
            if candidate.depth <= anchor_depth && comb.is_some() && !chain.is_empty() {
                break;
            }
            // A candidate whose depth is not greater than the anchor's
            // (no usable parent information) is taken at face
            // value as a direct relation candidate.
            let unknown_depth = candidate.depth <= anchor_depth;
            if unknown_depth {
                candidate.depth = match comb {
                    Some(Combinator::Adjacent) | Some(Combinator::Sibling) => anchor_depth,
                    _ => anchor_depth + 1,
                };
            }
            chain.push(candidate);
            if unknown_depth {
                break;
            }
            cursor = tree.parent_of(id);
            if chain.len() > 64 {
                break;
            }
        }
        chain.reverse();
        let candidate_path: Vec<&ElemRef> = match comb {
            Some(Combinator::Adjacent) | Some(Combinator::Sibling) => {
                let mut p = path[..path.len().saturating_sub(1)].to_vec();
                p.extend(chain.iter());
                p
            }
            _ => {
                let mut p = path.to_vec();
                p.extend(chain.iter());
                p
            }
        };
        if candidate_path.len() <= path.len().saturating_sub(1) {
            continue;
        }
        // The selector's first compound must land on an element
        // in the required relation to the anchor.
        let relation_ok = |first: &ElemRef| match comb {
            Some(Combinator::Child) => first.depth == anchor_depth + 1,
            Some(Combinator::Adjacent) => {
                first.depth == anchor_depth
                    && (first.sibling_index == elem.sibling_index + 1 || elem.sibling_index == 0)
            }
            Some(Combinator::Sibling) => {
                first.depth == anchor_depth
                    && (first.sibling_index > elem.sibling_index || elem.sibling_index == 0)
            }
            _ => first.depth > anchor_depth,
        };
        if selector_matches_first(sel, &candidate_path, mctx, &relation_ok) {
            return true;
        }
    }
    false
}

fn state_matches(name: &str, elem: &ElemRef) -> bool {
    let has = |attr: &str| attr_value(elem, attr).is_some();
    let form_control = matches!(
        elem.tag.as_str(),
        "input" | "button" | "select" | "textarea" | "option" | "fieldset"
    );
    match name {
        "checked" => has("checked") || has("selected"),
        "disabled" => has("disabled"),
        "enabled" => form_control && !has("disabled"),
        "required" => has("required"),
        "optional" => form_control && !has("required"),
        "read-only" => has("readonly") || !matches!(elem.tag.as_str(), "input" | "textarea"),
        "read-write" => {
            matches!(elem.tag.as_str(), "input" | "textarea") && !has("readonly")
                || attr_value(elem, "contenteditable")
                    .map(|v| v != "false")
                    .unwrap_or(false)
        }
        "placeholder-shown" => {
            has("placeholder")
                && attr_value(elem, "value")
                    .map(|v| v.is_empty())
                    .unwrap_or(true)
        }
        "default" => has("checked") || has("selected"),
        "indeterminate" => false,
        // No constraint validation in a static core: values as
        // written are taken as valid.
        "valid" | "user-valid" | "in-range" => form_control,
        "invalid" | "user-invalid" | "out-of-range" => false,
        "autofill" => false,
        _ => false,
    }
}

/// Value of an attribute for a namespace-aware selector.
/// Without a prefix only no-namespace attributes match (plus
/// the synthesised class/id/style/href); `*|` matches any
/// namespace by local name; a prefix resolves through the
/// sheet's `@namespace` declarations.
fn attr_selector_value<'a>(
    elem: &'a ElemRef,
    attr: &AttrSelector,
    mctx: MatchCtx,
) -> Option<std::borrow::Cow<'a, str>> {
    use std::borrow::Cow;
    match &attr.namespace {
        None | Some(NsSel::None) => attr_value(elem, &attr.name).map(Cow::Borrowed),
        Some(NsSel::Any) => {
            if let Some(v) = attr_value(elem, &attr.name) {
                return Some(Cow::Borrowed(v));
            }
            elem.attrs()
                .iter()
                .find(|(k, _)| k.rsplit(':').next() == Some(attr.name.as_str()))
                .map(|(_, v)| Cow::Borrowed(v.as_str()))
        }
        Some(NsSel::Prefix(prefix)) => {
            let uri = mctx.resolve_prefix(prefix)?;
            // epub:type is synthesised from the attribute.
            if uri == "http://www.idpf.org/2007/ops" && attr.name == "type" {
                if let Some(v) = elem.epub_type() {
                    return Some(Cow::Borrowed(v));
                }
            }
            elem.attrs().iter().find_map(|(k, v)| {
                let (attr_prefix, local) = match k.split_once(':') {
                    Some((pre, local)) => (Some(pre), local),
                    None => (None, k.as_str()),
                };
                if local != attr.name {
                    return None;
                }
                let attr_uri = elem
                    .attr_namespaces()
                    .iter()
                    .find(|(name, _)| name.as_str() == k.as_str())
                    .map(|(_, uri)| uri.as_str());
                match attr_uri {
                    Some(found) if found == uri => Some(Cow::Borrowed(v.as_str())),
                    // Synthetic elements carry no namespace map;
                    // fall back to the qualified prefix.
                    None if attr_prefix == Some(prefix.as_str()) => Some(Cow::Borrowed(v.as_str())),
                    _ => None,
                }
            })
        }
    }
}

/// 1 章の組版でセレクタの照合に使える仕事量の上限。規則の数 × 要素の数 × 兄弟の数で
/// 増える入力（`of S` 付きの `:nth-child` など）が、組版を止めないようにする。
/// 使い切ったあとの照合は「当てはまらない」になり、章は残りの規則なしで組まれる。
pub(crate) const MAX_MATCH_WORK_PER_CHAPTER: u64 = 50_000_000;

/// 仕事量の残りがこの値なら、使い切った後に照合を 1 回以上断った（知らせを出す）。
pub(crate) const MATCH_WORK_REFUSED: u64 = u64::MAX;

/// 値を読む照合は、この長さごとに 1 回ぶんを足して数える。ふつうの `class` と属性の値は
/// これより短く、数は変わらない。
const MATCH_WORK_BYTES: usize = 64;

/// 照合で読んだ値の長さを数える。上限を使い切っていたら `false`。
fn charge_read_value(work: Option<&Cell<u64>>, len: usize) -> bool {
    let Some(work) = work else {
        return true;
    };
    if len < MATCH_WORK_BYTES {
        return true;
    }
    match work.get() {
        0 | MATCH_WORK_REFUSED => {
            work.set(MATCH_WORK_REFUSED);
            false
        }
        left => {
            work.set(left.saturating_sub((len / MATCH_WORK_BYTES) as u64));
            true
        }
    }
}

/// 照合 1 回ぶんの仕事を数える。上限を使い切っていたら `false`。
fn charge_match_work(work: Option<&Cell<u64>>) -> bool {
    let Some(work) = work else {
        return true;
    };
    match work.get() {
        0 | MATCH_WORK_REFUSED => {
            work.set(MATCH_WORK_REFUSED);
            false
        }
        left => {
            work.set(left - 1);
            true
        }
    }
}

fn compound_matches(
    compound: &Compound,
    elem: &ElemRef,
    path: &[&ElemRef],
    mctx: MatchCtx,
) -> bool {
    if !charge_match_work(mctx.work) {
        return false;
    }
    // Namespace constraint on the type/universal selector.
    let ns_ok = match compound.namespace() {
        Some(NsSel::Any) => true,
        Some(NsSel::None) => elem.namespace().is_none(),
        Some(NsSel::Prefix(prefix)) => match mctx.resolve_prefix(prefix) {
            Some(uri) => elem.namespace() == Some(uri),
            None => false,
        },
        None => match mctx.default_namespace() {
            // A default @namespace restricts unprefixed type
            // selectors to that namespace; a bare `*`/compound
            // without a type selector is unrestricted.
            Some(uri) if compound.tag.is_some() => elem.namespace() == Some(uri),
            // 既定の規則の型は本の要素の名前なので、SVG と MathML の同じ名前には当てない。
            // ほかの語彙（DTBook など）の要素には当てる。
            _ if mctx.ua && compound.tag.is_some() => !matches!(
                elem.namespace(),
                Some("http://www.w3.org/2000/svg" | "http://www.w3.org/1998/Math/MathML")
            ),
            _ => true,
        },
    };
    if !ns_ok {
        return false;
    }
    if let Some(tag) = &compound.tag {
        if *elem.tag != **tag {
            return false;
        }
    }
    if let Some(id) = &compound.id {
        if elem.id.as_deref() != Some(&**id) && attr_value(elem, "id") != Some(&**id) {
            return false;
        }
    }
    if !compound.classes.is_empty() {
        let len = elem.class.as_deref().map_or(0, str::len);
        if !charge_read_value(mctx.work, len.saturating_mul(compound.classes.len()))
            || !compound.classes.iter().all(|c| elem.has_class(c))
        {
            return false;
        }
    }
    for attr in compound.attrs() {
        let Some(value) = attr_selector_value(elem, attr, mctx) else {
            return false;
        };
        if !charge_read_value(mctx.work, value.len()) {
            return false;
        }
        if let Some((op, want, insensitive)) = &attr.op {
            let (value, want) = if *insensitive {
                (value.to_ascii_lowercase(), want.to_ascii_lowercase())
            } else {
                (value.into_owned(), want.clone())
            };
            let ok = match op.as_str() {
                "=" => value == want,
                "~=" => value.split_whitespace().any(|w| w == want),
                "|=" => value == want || value.starts_with(&format!("{want}-")),
                "^=" => !want.is_empty() && value.starts_with(&want),
                "$=" => !want.is_empty() && value.ends_with(&want),
                "*=" => !want.is_empty() && value.contains(&want),
                _ => false,
            };
            if !ok {
                return false;
            }
        }
    }
    compound
        .pseudos()
        .iter()
        .all(|p| pseudo_matches(p, elem, path, mctx))
}

fn selector_matches(selector: &Selector, path: &[&ElemRef], mctx: MatchCtx) -> bool {
    selector_matches_first(selector, path, mctx, &|_| true)
}

/// Like `selector_matches`, but the element matched by the
/// first compound must also satisfy `first_ok` (used by
/// `:has()` relation checks).
fn selector_matches_first(
    selector: &Selector,
    path: &[&ElemRef],
    mctx: MatchCtx,
    first_ok: &dyn Fn(&ElemRef) -> bool,
) -> bool {
    if path.is_empty() || selector.parts.is_empty() {
        return false;
    }
    fn match_from(
        parts: &[(Option<Combinator>, Compound)],
        part: usize,
        path: &[&ElemRef],
        mctx: MatchCtx,
        first_ok: &dyn Fn(&ElemRef) -> bool,
    ) -> bool {
        if path.is_empty() {
            return false;
        }
        let elem = &path[path.len() - 1];
        if !compound_matches(&parts[part].1, elem, path, mctx) {
            return false;
        }
        if part == 0 {
            return first_ok(elem);
        }
        match parts[part].0 {
            Some(Combinator::Child) => {
                path.len() > 1
                    && match_from(parts, part - 1, &path[..path.len() - 1], mctx, first_ok)
            }
            Some(Combinator::Adjacent) => match elem.prev_window() {
                Some((tree, ids, start)) => {
                    // 直前の兄弟。その要素の前の兄弟の窓は、自分の窓の先頭から（直前の兄弟の手前まで）。
                    let Some(&last) = ids.last() else {
                        return false;
                    };
                    let prev_elem = tree.candidate(last, Some(start));
                    let mut p = path[..path.len() - 1].to_vec();
                    p.push(&prev_elem);
                    match_from(parts, part - 1, &p, mctx, first_ok)
                }
                None => false,
            },
            Some(Combinator::Sibling) => match elem.prev_window() {
                Some((tree, ids, start)) => ids.iter().any(|&prev| {
                    let prev_elem = tree.candidate(prev, Some(start));
                    let mut p = path[..path.len() - 1].to_vec();
                    p.push(&prev_elem);
                    match_from(parts, part - 1, &p, mctx, first_ok)
                }),
                None => false,
            },
            _ => {
                (1..path.len()).any(|len| match_from(parts, part - 1, &path[..len], mctx, first_ok))
            }
        }
    }
    match_from(
        &selector.parts,
        selector.parts.len() - 1,
        path,
        mctx,
        first_ok,
    )
}

/// `sel` の主語が `<br>` になりえて、どれに当たるかが兄弟の並びで変わるか。
/// 末尾の複合セレクタが、兄弟の並びで相手を選ぶか。
fn br_by_order(sel: &Selector) -> bool {
    sel.parts.last().is_some_and(|(comb, compound)| {
        matches!(comb, Some(Combinator::Adjacent | Combinator::Sibling))
            || compound.pseudos().iter().any(|pseudo| match pseudo {
                Pseudo::FirstChild
                | Pseudo::LastChild
                | Pseudo::OnlyChild
                | Pseudo::FirstOfType
                | Pseudo::LastOfType
                | Pseudo::OnlyOfType
                | Pseudo::Nth { .. }
                | Pseudo::Has(_) => true,
                Pseudo::Not(sels) | Pseudo::Is(sels) | Pseudo::Where(sels) => {
                    sels.iter().any(br_by_order)
                }
                Pseudo::Nest { parent, .. } => parent.br_order,
                _ => false,
            })
    })
}

fn br_depends_on_order(sel: &Selector) -> bool {
    sel.parts.last().is_some_and(|(_, compound)| {
        compound
            .tag
            .as_ref()
            .is_none_or(|tag| tag.eq_ignore_ascii_case("br"))
    }) && br_by_order(sel)
}

fn record_selector_relations(sel: &Selector, rel: &mut SelectorRelations) {
    for (comb, compound) in &sel.parts {
        if matches!(comb, Some(Combinator::Adjacent | Combinator::Sibling)) {
            rel.prev_siblings = true;
        }
        for pseudo in compound.pseudos() {
            if matches!(
                pseudo,
                Pseudo::FirstChild
                    | Pseudo::LastChild
                    | Pseudo::OnlyChild
                    | Pseudo::FirstOfType
                    | Pseudo::LastOfType
                    | Pseudo::OnlyOfType
                    | Pseudo::Nth { .. }
            ) {
                rel.positional = true;
            }
            match pseudo {
                Pseudo::Nth { of: Some(sels), .. } => {
                    rel.prev_siblings = true;
                    rel.next_siblings = true;
                    for s in sels {
                        record_selector_relations(s, rel);
                    }
                }
                Pseudo::Has(list) => {
                    rel.prev_siblings = true;
                    rel.next_siblings = true;
                    rel.has_tree = true;
                    for (_, s) in list {
                        record_selector_relations(s, rel);
                    }
                }
                Pseudo::Not(sels) | Pseudo::Is(sels) | Pseudo::Where(sels) => {
                    for s in sels {
                        record_selector_relations(s, rel);
                    }
                }
                Pseudo::Nest { parent, .. } => rel.merge(parent.relations),
                _ => {}
            }
        }
    }
}

/// The pseudo-element a selector targets, if any (last compound).
fn selector_pseudo_element(selector: &Selector) -> Option<&str> {
    selector.parts.last().and_then(|(_, c)| c.pseudo_element())
}

fn parse_weight(v: &str, parent: u16) -> u16 {
    match &*ascii_lower(v.trim()) {
        "normal" => 400,
        "bold" => 700,
        "bolder" => (parent + 300).min(900),
        "lighter" => parent.saturating_sub(300).max(100),
        other => other
            .parse::<f32>()
            .ok()
            .filter(|n| n.is_finite())
            .map_or(parent, |n| n.round().clamp(100.0, 900.0) as u16),
    }
}

const NAMED_COLORS: &[(&str, [u8; 4])] = &[
    ("aliceblue", [240, 248, 255, 255]),
    ("antiquewhite", [250, 235, 215, 255]),
    ("aqua", [0, 255, 255, 255]),
    ("aquamarine", [127, 255, 212, 255]),
    ("azure", [240, 255, 255, 255]),
    ("beige", [245, 245, 220, 255]),
    ("bisque", [255, 228, 196, 255]),
    ("black", [0, 0, 0, 255]),
    ("blanchedalmond", [255, 235, 205, 255]),
    ("blue", [0, 0, 255, 255]),
    ("blueviolet", [138, 43, 226, 255]),
    ("brown", [165, 42, 42, 255]),
    ("burlywood", [222, 184, 135, 255]),
    ("cadetblue", [95, 158, 160, 255]),
    ("chartreuse", [127, 255, 0, 255]),
    ("chocolate", [210, 105, 30, 255]),
    ("coral", [255, 127, 80, 255]),
    ("cornflowerblue", [100, 149, 237, 255]),
    ("cornsilk", [255, 248, 220, 255]),
    ("crimson", [220, 20, 60, 255]),
    ("cyan", [0, 255, 255, 255]),
    ("darkblue", [0, 0, 139, 255]),
    ("darkcyan", [0, 139, 139, 255]),
    ("darkgoldenrod", [184, 134, 11, 255]),
    ("darkgray", [169, 169, 169, 255]),
    ("darkgreen", [0, 100, 0, 255]),
    ("darkgrey", [169, 169, 169, 255]),
    ("darkkhaki", [189, 183, 107, 255]),
    ("darkmagenta", [139, 0, 139, 255]),
    ("darkolivegreen", [85, 107, 47, 255]),
    ("darkorange", [255, 140, 0, 255]),
    ("darkorchid", [153, 50, 204, 255]),
    ("darkred", [139, 0, 0, 255]),
    ("darksalmon", [233, 150, 122, 255]),
    ("darkseagreen", [143, 188, 143, 255]),
    ("darkslateblue", [72, 61, 139, 255]),
    ("darkslategray", [47, 79, 79, 255]),
    ("darkslategrey", [47, 79, 79, 255]),
    ("darkturquoise", [0, 206, 209, 255]),
    ("darkviolet", [148, 0, 211, 255]),
    ("deeppink", [255, 20, 147, 255]),
    ("deepskyblue", [0, 191, 255, 255]),
    ("dimgray", [105, 105, 105, 255]),
    ("dimgrey", [105, 105, 105, 255]),
    ("dodgerblue", [30, 144, 255, 255]),
    ("firebrick", [178, 34, 34, 255]),
    ("floralwhite", [255, 250, 240, 255]),
    ("forestgreen", [34, 139, 34, 255]),
    ("fuchsia", [255, 0, 255, 255]),
    ("gainsboro", [220, 220, 220, 255]),
    ("ghostwhite", [248, 248, 255, 255]),
    ("gold", [255, 215, 0, 255]),
    ("goldenrod", [218, 165, 32, 255]),
    ("gray", [128, 128, 128, 255]),
    ("green", [0, 128, 0, 255]),
    ("greenyellow", [173, 255, 47, 255]),
    ("grey", [128, 128, 128, 255]),
    ("honeydew", [240, 255, 240, 255]),
    ("hotpink", [255, 105, 180, 255]),
    ("indianred", [205, 92, 92, 255]),
    ("indigo", [75, 0, 130, 255]),
    ("ivory", [255, 255, 240, 255]),
    ("khaki", [240, 230, 140, 255]),
    ("lavender", [230, 230, 250, 255]),
    ("lavenderblush", [255, 240, 245, 255]),
    ("lawngreen", [124, 252, 0, 255]),
    ("lemonchiffon", [255, 250, 205, 255]),
    ("lightblue", [173, 216, 230, 255]),
    ("lightcoral", [240, 128, 128, 255]),
    ("lightcyan", [224, 255, 255, 255]),
    ("lightgoldenrodyellow", [250, 250, 210, 255]),
    ("lightgray", [211, 211, 211, 255]),
    ("lightgreen", [144, 238, 144, 255]),
    ("lightgrey", [211, 211, 211, 255]),
    ("lightpink", [255, 182, 193, 255]),
    ("lightsalmon", [255, 160, 122, 255]),
    ("lightseagreen", [32, 178, 170, 255]),
    ("lightskyblue", [135, 206, 250, 255]),
    ("lightslategray", [119, 136, 153, 255]),
    ("lightslategrey", [119, 136, 153, 255]),
    ("lightsteelblue", [176, 196, 222, 255]),
    ("lightyellow", [255, 255, 224, 255]),
    ("lime", [0, 255, 0, 255]),
    ("limegreen", [50, 205, 50, 255]),
    ("linen", [250, 240, 230, 255]),
    ("magenta", [255, 0, 255, 255]),
    ("maroon", [128, 0, 0, 255]),
    ("mediumaquamarine", [102, 205, 170, 255]),
    ("mediumblue", [0, 0, 205, 255]),
    ("mediumorchid", [186, 85, 211, 255]),
    ("mediumpurple", [147, 112, 219, 255]),
    ("mediumseagreen", [60, 179, 113, 255]),
    ("mediumslateblue", [123, 104, 238, 255]),
    ("mediumspringgreen", [0, 250, 154, 255]),
    ("mediumturquoise", [72, 209, 204, 255]),
    ("mediumvioletred", [199, 21, 133, 255]),
    ("midnightblue", [25, 25, 112, 255]),
    ("mintcream", [245, 255, 250, 255]),
    ("mistyrose", [255, 228, 225, 255]),
    ("moccasin", [255, 228, 181, 255]),
    ("navajowhite", [255, 222, 173, 255]),
    ("navy", [0, 0, 128, 255]),
    ("oldlace", [253, 245, 230, 255]),
    ("olive", [128, 128, 0, 255]),
    ("olivedrab", [107, 142, 35, 255]),
    ("orange", [255, 165, 0, 255]),
    ("orangered", [255, 69, 0, 255]),
    ("orchid", [218, 112, 214, 255]),
    ("palegoldenrod", [238, 232, 170, 255]),
    ("palegreen", [152, 251, 152, 255]),
    ("paleturquoise", [175, 238, 238, 255]),
    ("palevioletred", [219, 112, 147, 255]),
    ("papayawhip", [255, 239, 213, 255]),
    ("peachpuff", [255, 218, 185, 255]),
    ("peru", [205, 133, 63, 255]),
    ("pink", [255, 192, 203, 255]),
    ("plum", [221, 160, 221, 255]),
    ("powderblue", [176, 224, 230, 255]),
    ("purple", [128, 0, 128, 255]),
    ("rebeccapurple", [102, 51, 153, 255]),
    ("red", [255, 0, 0, 255]),
    ("rosybrown", [188, 143, 143, 255]),
    ("royalblue", [65, 105, 225, 255]),
    ("saddlebrown", [139, 69, 19, 255]),
    ("salmon", [250, 128, 114, 255]),
    ("sandybrown", [244, 164, 96, 255]),
    ("seagreen", [46, 139, 87, 255]),
    ("seashell", [255, 245, 238, 255]),
    ("sienna", [160, 82, 45, 255]),
    ("silver", [192, 192, 192, 255]),
    ("skyblue", [135, 206, 235, 255]),
    ("slateblue", [106, 90, 205, 255]),
    ("slategray", [112, 128, 144, 255]),
    ("slategrey", [112, 128, 144, 255]),
    ("snow", [255, 250, 250, 255]),
    ("springgreen", [0, 255, 127, 255]),
    ("steelblue", [70, 130, 180, 255]),
    ("tan", [210, 180, 140, 255]),
    ("teal", [0, 128, 128, 255]),
    ("thistle", [216, 191, 216, 255]),
    ("tomato", [255, 99, 71, 255]),
    ("turquoise", [64, 224, 208, 255]),
    ("violet", [238, 130, 238, 255]),
    ("wheat", [245, 222, 179, 255]),
    ("white", [255, 255, 255, 255]),
    ("whitesmoke", [245, 245, 245, 255]),
    ("yellow", [255, 255, 0, 255]),
    ("yellowgreen", [154, 205, 50, 255]),
];

/// Parse a CSS color: hex, rgb()/rgba(), hsl()/hsla(), hwb(),
/// lab()/lch()/oklab()/oklch(), color(), color-mix(), and the
/// full named-colour set. `currentcolor` returns None (callers
/// substitute the element colour).
pub fn parse_color(v: &str) -> Option<[u8; 4]> {
    let v = ascii_lower(v.trim());
    if v == "transparent" {
        return Some([0, 0, 0, 0]);
    }
    if v == "currentcolor" {
        return None;
    }
    if let Some(hex) = v.strip_prefix('#') {
        // 宣言の検査と当てる側の 2 回読むので、割り当てない。
        let (mut digits, mut count) = ([0u8; 8], 0);
        for c in hex.chars() {
            let digit = c.to_digit(16)? as u8;
            if let Some(slot) = digits.get_mut(count) {
                *slot = digit;
            }
            count += 1;
        }
        return match count {
            3 => Some([digits[0] * 17, digits[1] * 17, digits[2] * 17, 255]),
            4 => Some([
                digits[0] * 17,
                digits[1] * 17,
                digits[2] * 17,
                digits[3] * 17,
            ]),
            6 => Some([
                digits[0] * 16 + digits[1],
                digits[2] * 16 + digits[3],
                digits[4] * 16 + digits[5],
                255,
            ]),
            8 => Some([
                digits[0] * 16 + digits[1],
                digits[2] * 16 + digits[3],
                digits[4] * 16 + digits[5],
                digits[6] * 16 + digits[7],
            ]),
            _ => None,
        };
    }
    // Function forms.
    if let Some(open) = v.find('(') {
        if v.ends_with(')') {
            let name = &v[..open];
            let inner = &v[open + 1..v.len() - 1];
            return parse_color_function(name, inner);
        }
        return None;
    }
    NAMED_COLORS
        .iter()
        .find(|(name, _)| *name == v)
        .map(|(_, color)| *color)
}

fn color_args(inner: &str) -> Vec<String> {
    // Modern space syntax with `/ alpha`, legacy comma syntax.
    let inner = inner.replace('/', " / ");
    if inner.contains(',') {
        split_top_level(&inner, ',')
            .into_iter()
            .map(|p| p.trim().to_string())
            .collect()
    } else {
        split_value_tokens(&inner)
    }
}

fn alpha_arg(args: &[String]) -> u8 {
    // Alpha is the token after `/`, or the 4th comma argument.
    let raw = if let Some(pos) = args.iter().position(|a| a == "/") {
        args.get(pos + 1)
    } else if args.len() >= 4 {
        args.get(3)
    } else {
        None
    };
    match raw {
        Some(a) => {
            let f = parse_percent_or_number(a).unwrap_or(1.0);
            (f.clamp(0.0, 1.0) * 255.0).round() as u8
        }
        None => 255,
    }
}

fn channel_arg(arg: &str) -> Option<f32> {
    let arg = arg.trim();
    if let Some(pct) = arg.strip_suffix('%') {
        pct.parse::<f32>().ok().map(|n| n / 100.0 * 255.0)
    } else {
        arg.parse::<f32>().ok()
    }
}

fn hsl_to_rgb(h: f32, s: f32, l: f32) -> [u8; 3] {
    let h = h.rem_euclid(360.0) / 360.0;
    let s = s.clamp(0.0, 1.0);
    let l = l.clamp(0.0, 1.0);
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h * 6.0) % 2.0 - 1.0).abs());
    let m = l - c / 2.0;
    let (r, g, b) = match (h * 6.0) as i32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    [
        ((r + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((g + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((b + m) * 255.0).round().clamp(0.0, 255.0) as u8,
    ]
}

fn linear_to_srgb(c: f32) -> u8 {
    let c = if c <= 0.0031308 {
        12.92 * c
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    (c * 255.0).round().clamp(0.0, 255.0) as u8
}

/// CIE Lab (D50 in CSS, Bradford-adapted to D65)
/// and Oklab to sRGB.
fn lab_to_rgb(l: f32, a: f32, b: f32, oklab: bool) -> [u8; 3] {
    let (lr, lg, lb) = if oklab {
        let l_ = l + 0.396_337_78 * a + 0.215_803_76 * b;
        let m_ = l - 0.105_561_346 * a - 0.063_854_17 * b;
        let s_ = l - 0.089_484_18 * a - 1.291_485_5 * b;
        let (l3, m3, s3) = (l_.powi(3), m_.powi(3), s_.powi(3));
        (
            4.076_741_7 * l3 - 3.307_711_6 * m3 + 0.230_969_94 * s3,
            -1.268_438 * l3 + 2.609_757_4 * m3 - 0.341_319_38 * s3,
            -0.0041960863 * l3 - 0.703_418_6 * m3 + 1.707_614_7 * s3,
        )
    } else {
        // Lab D50 -> XYZ D50 -> Bradford adaptation to D65
        // (CSS Color 4 matrix) -> linear sRGB.
        let fy = (l + 16.0) / 116.0;
        let fx = fy + a / 500.0;
        let fz = fy - b / 200.0;
        let f = |t: f32| {
            if t > 6.0 / 29.0 {
                t.powi(3)
            } else {
                3.0 * (6.0f32 / 29.0).powi(2) * (t - 4.0 / 29.0)
            }
        };
        let (x50, y50, z50) = (f(fx) * 0.96422, f(fy), f(fz) * 0.82521);
        let x = 0.9555766 * x50 - 0.0230393 * y50 + 0.0631636 * z50;
        let y = -0.0282895 * x50 + 1.0099416 * y50 + 0.0210077 * z50;
        let z = 0.0122982 * x50 - 0.0204830 * y50 + 1.3299098 * z50;
        (
            3.2404542 * x - 1.5371385 * y - 0.4985314 * z,
            -0.969_266 * x + 1.8760108 * y + 0.0415560 * z,
            0.0556434 * x - 0.2040259 * y + 1.0572252 * z,
        )
    };
    [linear_to_srgb(lr), linear_to_srgb(lg), linear_to_srgb(lb)]
}

fn parse_color_function(name: &str, inner: &str) -> Option<[u8; 4]> {
    let args = color_args(inner);
    let alpha = alpha_arg(&args);
    let num = |i: usize| args.get(i).and_then(|a| parse_percent_or_number(a));
    let pct = |i: usize| -> Option<f32> {
        let a = args.get(i)?;
        if let Some(p) = a.strip_suffix('%') {
            p.parse::<f32>().ok().map(|n| n / 100.0)
        } else {
            a.parse::<f32>().ok()
        }
    };
    let hue = |i: usize| args.get(i).and_then(|a| parse_angle(a));
    match name {
        "rgb" | "rgba" => Some([
            channel_arg(args.first()?)?.round().clamp(0.0, 255.0) as u8,
            channel_arg(args.get(1)?)?.round().clamp(0.0, 255.0) as u8,
            channel_arg(args.get(2)?)?.round().clamp(0.0, 255.0) as u8,
            alpha,
        ]),
        "hsl" | "hsla" => {
            let [r, g, b] = hsl_to_rgb(hue(0)?, pct(1)?, pct(2)?);
            Some([r, g, b, alpha])
        }
        "hwb" => {
            let h = hue(0)?;
            let w = pct(1)?.clamp(0.0, 1.0);
            let blk = pct(2)?.clamp(0.0, 1.0);
            if w + blk >= 1.0 {
                let gray = (w / (w + blk) * 255.0).round() as u8;
                return Some([gray, gray, gray, alpha]);
            }
            let [r, g, b] = hsl_to_rgb(h, 1.0, 0.5);
            let f = |c: u8| {
                ((f32::from(c) / 255.0 * (1.0 - w - blk) + w) * 255.0)
                    .round()
                    .clamp(0.0, 255.0) as u8
            };
            Some([f(r), f(g), f(b), alpha])
        }
        "lab" => {
            let l = pct(0).map(|p| if args[0].ends_with('%') { p * 100.0 } else { p })?;
            let [r, g, b] = lab_to_rgb(l, num(1)?, num(2)?, false);
            Some([r, g, b, alpha])
        }
        "lch" => {
            let l = pct(0).map(|p| if args[0].ends_with('%') { p * 100.0 } else { p })?;
            let c = num(1)?;
            let h = hue(2)?.to_radians();
            let [r, g, b] = lab_to_rgb(l, c * h.cos(), c * h.sin(), false);
            Some([r, g, b, alpha])
        }
        "oklab" => {
            let [r, g, b] = lab_to_rgb(pct(0)?, num(1)?, num(2)?, true);
            Some([r, g, b, alpha])
        }
        "oklch" => {
            let l = pct(0)?;
            let c = num(1)?;
            let h = hue(2)?.to_radians();
            let [r, g, b] = lab_to_rgb(l, c * h.cos(), c * h.sin(), true);
            Some([r, g, b, alpha])
        }
        "color" => {
            // color(srgb r g b / a), display-p3 approximated as srgb.
            let space = args.first()?.as_str();
            if !matches!(space, "srgb" | "display-p3" | "srgb-linear") {
                return None;
            }
            let conv = |i: usize| -> Option<u8> {
                let v = num(i)?;
                if space == "srgb-linear" {
                    Some(linear_to_srgb(v))
                } else {
                    Some((v.clamp(0.0, 1.0) * 255.0).round() as u8)
                }
            };
            Some([conv(1)?, conv(2)?, conv(3)?, alpha])
        }
        "color-mix" => {
            // color-mix(in srgb, red 30%, blue)
            let parts = split_top_level(inner, ',');
            if parts.len() < 3 {
                return None;
            }
            let parse_part = |part: &str| -> Option<([u8; 4], Option<f32>)> {
                let tokens = split_value_tokens(part.trim());
                let mut percent = None;
                let mut color_tokens: Vec<String> = Vec::new();
                for token in tokens {
                    if let Some(p) = token.strip_suffix('%') {
                        if let Ok(n) = p.parse::<f32>() {
                            percent = Some(n / 100.0);
                            continue;
                        }
                    }
                    color_tokens.push(token);
                }
                let color = parse_color(&color_tokens.join(" "))?;
                Some((color, percent))
            };
            let (c1, p1) = parse_part(&parts[1])?;
            let (c2, p2) = parse_part(&parts[2])?;
            let (p1, p2) = match (p1, p2) {
                (Some(a), Some(b)) => (a, b),
                (Some(a), None) => (a, 1.0 - a),
                (None, Some(b)) => (1.0 - b, b),
                (None, None) => (0.5, 0.5),
            };
            let total = p1 + p2;
            if total <= 0.0 {
                return None;
            }
            let alpha_mult = total.min(1.0);
            let mut out = [0u8; 4];
            for i in 0..3 {
                out[i] = ((f32::from(c1[i]) * p1 + f32::from(c2[i]) * p2) / total)
                    .round()
                    .clamp(0.0, 255.0) as u8;
            }
            out[3] = (((f32::from(c1[3]) * p1 + f32::from(c2[3]) * p2) / total) * alpha_mult)
                .round()
                .clamp(0.0, 255.0) as u8;
            Some(out)
        }
        _ => None,
    }
}

/// Parse a box-size length: like [`parse_length`], but `%`
/// resolves against `pct_base` (page width/height) instead of
/// the font size.
fn parse_box_length(v: &str, em_base: f32, ctx: &ResolveContext, pct_base: f32) -> Option<f32> {
    parse_length_pct(v, em_base, ctx, pct_base)
}

/// ASCII の大文字を小文字にした値。大文字が無ければ、写さずに借りる。
fn ascii_lower(s: &str) -> Cow<'_, str> {
    if s.bytes().any(|b| b.is_ascii_uppercase()) {
        Cow::Owned(s.to_ascii_lowercase())
    } else {
        Cow::Borrowed(s)
    }
}

/// Parse a CSS length to px. `em_base` is the reference for em
/// (parent font size for `font-size`, own font size elsewhere);
/// `%` resolves against the font size here (see
/// [`parse_box_length`] for box percentages).
fn parse_length(v: &str, em_base: f32, ctx: &ResolveContext) -> Option<f32> {
    parse_length_pct(v, em_base, ctx, em_base)
}

fn parse_length_pct(v: &str, em_base: f32, ctx: &ResolveContext, pct_base: f32) -> Option<f32> {
    // 字に付く長さでない所は、絶対の長さに倍率を掛けない。
    if ctx.abs_scale != 1.0 {
        let plain = ResolveContext {
            abs_scale: 1.0,
            forced_vertical: None,
            setting_vertical: None,
            unmarked_vertical: false,
            turned: false,
            ..*ctx
        };
        return parse_scaled_length(v, em_base, &plain, pct_base);
    }
    parse_scaled_length(v, em_base, ctx, pct_base)
}

/// `line-height` の `normal` でない値を読む。長さと % は `em_base` の字で px にする。負の値と
/// 読めない値は `None`。大きすぎる値は、字の大きさの 10 倍で頭打ちにする。
fn parse_line_height(v: &str, em_base: f32, env: &DeclEnv<'_>) -> Option<LineHeight> {
    const MAX_RATIO: f32 = 10.0;
    if let Ok(n) = v.parse::<f32>() {
        return (n.is_finite() && n >= 0.0).then(|| LineHeight::Number(n.min(MAX_RATIO)));
    }
    // `line-height` 自体の `lh` は、親の行の高さを指す。
    let mut ctx = *env.ctx;
    ctx.line_height = env.parent_lh * env.parent.font_size / em_base;
    let mut px = parse_text_length(v, em_base, &ctx)?;
    // 計算の結果が負になる `calc()` は、CSS では 0 に丸める。
    if v.get(..5)
        .is_some_and(|head| head.eq_ignore_ascii_case("calc("))
    {
        px = px.max(0.0);
    }
    (px >= 0.0).then(|| LineHeight::Px(px.min(em_base * MAX_RATIO)))
}

/// 字に付く長さ（`text-indent`・`letter-spacing`・`word-spacing`・`line-height` の長さ）を px にする。
/// px・pt など絶対の長さと、単位の無い大きい数には `ctx.abs_scale` を掛ける。
fn parse_text_length(v: &str, em_base: f32, ctx: &ResolveContext) -> Option<f32> {
    parse_scaled_length(v, em_base, ctx, em_base)
}

/// `text-indent` の値。長さ 1 つと、順を問わない `hanging`・`each-line`。ほかの語や、長さが
/// 0 個か 2 個以上なら読まない。
fn parse_text_indent(v: &str, em_base: f32, ctx: &ResolveContext) -> Option<(f32, EdgeRules)> {
    let mut rules = EdgeRules::default();
    let mut length = None;
    for token in split_value_tokens(v) {
        let rule = if token.eq_ignore_ascii_case("hanging") {
            EdgeRules::INDENT_HANGING
        } else if token.eq_ignore_ascii_case("each-line") {
            EdgeRules::INDENT_EACH_LINE
        } else {
            if length.is_some() {
                return None;
            }
            length = Some(match pure_percent(&token) {
                Some(percent) => {
                    rules.set(EdgeRules::INDENT_PERCENT, true);
                    pack_indent(percent / 100.0, 0.0)
                }
                None => match parse_indent_calc(&token, em_base, ctx) {
                    Some(packed) => {
                        rules.set(EdgeRules::INDENT_PERCENT, true);
                        packed
                    }
                    None => parse_text_length(&token, em_base, ctx)?,
                },
            });
            continue;
        };
        if rules.has(rule) {
            return None;
        }
        rules.set(rule, true);
    }
    Some((length?, rules))
}

/// 割合の字下げを、行の長さに対する割合と px の和として 1 つの `f32` に詰める（`ComputedStyle` を
/// 大きくしない）。割合は 1 万分の 1 で ±327%、px は 1/4 で ±2047px に寄せる。指数部が全部 1 に
/// ならないように詰めるので、NaN にならず、値どうしは等しく比べられる。
fn pack_indent(share: f32, px: f32) -> f32 {
    let share = (share * 1e4).round() as i16 as u16;
    let px = ((px * 4.0).round().clamp(-8192.0, 8191.0) as i16 as u16) & 0x3fff;
    f32::from_bits(u32::from(px) << 16 | u32::from(share))
}

/// [`pack_indent`] の割合と px。
pub(crate) fn unpack_indent(packed: f32) -> (f32, f32) {
    let bits = packed.to_bits();
    let share = f32::from(bits as u16 as i16) * 1e-4;
    // 14 ビットの符号を広げる。
    let px = ((((bits >> 16) as u16) << 2) as i16) >> 2;
    (share, f32::from(px) * 0.25)
}

/// `%` を含む `calc()` などの字下げを、割合と px の和にする。割合に比例しない値（`min()` などで
/// 切り替わる物）は `None`。
fn parse_indent_calc(v: &str, em_base: f32, ctx: &ResolveContext) -> Option<f32> {
    if !v.contains('%') {
        return None;
    }
    let at = |base: f32| parse_scaled_length(v, em_base, ctx, base);
    let (none, half, full) = (at(0.0)?, at(500.0)?, at(1000.0)?);
    ((half * 2.0 - none - full).abs() < 0.01).then(|| pack_indent((full - none) * 1e-3, none))
}

/// `hanging-punctuation` の値: `none | [ first || [ force-end | allow-end ] || last ]`。
/// 行末の 3 つの語は、どれも同じ行末のぶら下げにする。読めない語があれば読まない。
fn parse_hanging_punctuation(v: &str) -> Option<EdgeRules> {
    let mut rules = EdgeRules::default();
    if v.trim().eq_ignore_ascii_case("none") {
        return Some(rules);
    }
    let (mut first, mut end, mut last) = (false, false, false);
    for token in v.split_ascii_whitespace() {
        let seen = match &*ascii_lower(token) {
            "first" => &mut first,
            "force-end" | "allow-end" => &mut end,
            "last" => &mut last,
            _ => return None,
        };
        if std::mem::replace(seen, true) {
            return None;
        }
    }
    rules.set(EdgeRules::HANG_FIRST, first);
    rules.set(EdgeRules::HANG_END, end || last);
    (first || end || last).then_some(rules)
}

/// `hyphenate-limit-lines` の `no-limit`。
pub(crate) const NO_HYPHEN_LIMIT: u8 = u8::MAX;

/// `text-underline-offset` の `auto`。有限でない決まった値なので、`auto` どうしは等しい。
pub(crate) const AUTO_UNDERLINE_OFFSET: f32 = f32::INFINITY;

/// `text-underline-position` の値: `auto | [ from-font | under ] || [ left | right ]`。
/// `from-font` は字体の線の位置を読まないので、`auto` と同じに扱う。読めない語があれば読まない。
fn parse_underline_position(v: &str) -> Option<EdgeRules> {
    let mut rules = EdgeRules::default();
    if v.trim().eq_ignore_ascii_case("auto") {
        return Some(rules);
    }
    let (mut line, mut side) = (false, false);
    for token in v.split_ascii_whitespace() {
        let (seen, rule) = match &*ascii_lower(token) {
            "from-font" => (&mut line, 0),
            "under" => (&mut line, EdgeRules::UNDER | EdgeRules::UNDER_SET),
            "left" => (&mut side, EdgeRules::UNDER_LEFT),
            "right" => (&mut side, EdgeRules::UNDER_SET),
            _ => return None,
        };
        if std::mem::replace(seen, true) {
            return None;
        }
        rules.set(rule, true);
    }
    (line || side).then_some(rules)
}

/// `font-size` のキーワード（`font` の一括指定の大きさにも書ける）。
fn is_font_size_keyword(v: &str) -> bool {
    matches!(
        v,
        "xx-small"
            | "x-small"
            | "small"
            | "medium"
            | "large"
            | "x-large"
            | "xx-large"
            | "xxx-large"
            | "larger"
            | "smaller"
    )
}

/// `font-size` の値を px にする。`xx-small` から `xxx-large` は設定の字の大きさ（`medium`）に対する
/// 割合で、親の大きさには掛けない。`larger`・`smaller` は親の 1.2 倍と 1/1.2 倍。
pub(crate) fn parse_font_size(v: &str, parent_font: f32, ctx: &ResolveContext) -> Option<f32> {
    let medium = ctx.root_font_size;
    match &*ascii_lower(v.trim()) {
        "xx-small" => Some(medium * 3.0 / 5.0),
        "x-small" => Some(medium * 3.0 / 4.0),
        "small" => Some(medium * 8.0 / 9.0),
        "medium" => Some(medium),
        "large" => Some(medium * 6.0 / 5.0),
        "x-large" => Some(medium * 3.0 / 2.0),
        "xx-large" => Some(medium * 2.0),
        "xxx-large" => Some(medium * 3.0),
        "larger" => Some(parent_font * 1.2),
        "smaller" => Some(parent_font / 1.2),
        _ => parse_text_length(v, parent_font, ctx),
    }
}

/// 読める長さの大きさの上限（px）。割合を後から解いた長さも、ここで切る。
pub(crate) const MAX_LENGTH_PX: f32 = 100_000.0;

fn parse_scaled_length(v: &str, em_base: f32, ctx: &ResolveContext, pct_base: f32) -> Option<f32> {
    let v = ascii_lower(v.trim());
    let px = eval_length_expr(&v, em_base, ctx, pct_base, 0)?;
    // Reject inf/NaN and absurd magnitudes: layout arithmetic
    // must stay finite and page-bounded.
    if px.is_finite() && px.abs() <= MAX_LENGTH_PX {
        Some(px)
    } else {
        None
    }
}

/// Evaluate a length expression: plain lengths, `calc()`,
/// `min()`/`max()`/`clamp()`, arithmetic with + - * / and
/// parentheses. Percentages resolve against `pct_base`.
fn eval_length_expr(
    v: &str,
    em_base: f32,
    ctx: &ResolveContext,
    pct_base: f32,
    depth: usize,
) -> Option<f32> {
    if depth > 16 {
        return None;
    }
    let v = v.trim();
    for func in ["calc", "min", "max", "clamp"] {
        if let Some(inner) = v
            .strip_prefix(func)
            .and_then(|s| s.trim_start().strip_prefix('('))
            .and_then(|s| s.strip_suffix(')'))
        {
            let args: Vec<f32> = split_top_level(inner, ',')
                .iter()
                .map(|arg| eval_length_expr(arg, em_base, ctx, pct_base, depth + 1))
                .collect::<Option<Vec<_>>>()?;
            return match func {
                "calc" => args.into_iter().next(),
                "min" => args.into_iter().reduce(f32::min),
                "max" => args.into_iter().reduce(f32::max),
                "clamp" if args.len() >= 3 => {
                    Some(args[1].clamp(args[0].min(args[2]), args[0].max(args[2])))
                }
                _ => None,
            };
        }
    }
    // Binary operators at top level (lowest precedence first).
    // A leading sign belongs to the first term.
    for ops in [['+', '-'], ['*', '/']] {
        let mut level = 0i32;
        let mut split_at: Option<(usize, char)> = None;
        let mut previous = None;
        for (i, c) in v.char_indices() {
            let before = previous.replace(c);
            match c {
                '(' => level += 1,
                ')' => level -= 1,
                _ if level == 0 && i > 0 && ops.contains(&c) => {
                    // `1e-3` exponent sign is not an operator.
                    if c == '-' && matches!(before, Some('e' | 'E')) {
                        continue;
                    }
                    split_at = Some((i, c));
                }
                _ => {}
            }
        }
        if let Some((i, op)) = split_at {
            // 演算子は ASCII の 1 バイト。
            let (left, right) = (&v[..i], &v[i + 1..]);
            let l = eval_length_expr(left, em_base, ctx, pct_base, depth + 1)?;
            let r = eval_length_expr(right, em_base, ctx, pct_base, depth + 1)?;
            return match op {
                '+' => Some(l + r),
                '-' => Some(l - r),
                '*' => Some(l * r),
                '/' => {
                    if r == 0.0 {
                        None
                    } else {
                        Some(l / r)
                    }
                }
                _ => None,
            };
        }
    }
    if let Some(inner) = v.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
        return eval_length_expr(inner, em_base, ctx, pct_base, depth + 1);
    }
    // Plain length / number / keyword.
    let (num, unit) = {
        let split = v
            .find(|c: char| c.is_ascii_alphabetic() || c == '%')
            .unwrap_or(v.len());
        (&v[..split], &v[split..])
    };
    let n: f32 = num.trim().parse().ok()?;
    if unit.is_empty() {
        // Unitless: small magnitudes are em (text-indent: 1
        // shorthand), larger ones px. Inside calc() a unitless
        // factor must stay a plain number for `*`/`/`; the
        // magnitude heuristic keeps `calc(2 * 1em)` working
        // because 2em would double-count... so unitless values
        // in expressions are numbers, and only a bare top-level
        // value uses the em heuristic.
        if depth > 0 {
            return Some(n);
        }
        if !n.is_finite() || n.abs() > 100_000.0 {
            return None;
        }
        return Some(if n.abs() <= 4.0 {
            n * em_base
        } else {
            n * ctx.abs_scale
        });
    }
    let abs = ctx.abs_scale;
    let px = match unit {
        "px" => n * abs,
        "em" => n * em_base,
        "rem" => n * ctx.rem_font_size,
        "%" => n / 100.0 * pct_base,
        "pt" => n * 96.0 / 72.0 * abs,
        "pc" => n * 16.0 * abs,
        "in" => n * 96.0 * abs,
        "cm" => n * 96.0 / 2.54 * abs,
        "mm" => n * 96.0 / 25.4 * abs,
        "q" => n * 96.0 / 101.6 * abs,
        // Viewport units: the page box is the viewport. Small/
        // large/dynamic variants coincide in a paged reader.
        "vw" | "svw" | "lvw" | "dvw" => n / 100.0 * ctx.page_width,
        "vh" | "svh" | "lvh" | "dvh" => n / 100.0 * ctx.page_height,
        "vmin" | "svmin" | "lvmin" | "dvmin" => n / 100.0 * ctx.page_width.min(ctx.page_height),
        "vmax" | "svmax" | "lvmax" | "dvmax" => n / 100.0 * ctx.page_width.max(ctx.page_height),
        // 行の向きと積む向きの単位は、回す要素でも回る前のページの大きさのままにする。
        "vi" | "svi" | "lvi" | "dvi" if ctx.turned => n / 100.0 * ctx.page_height,
        "vi" | "svi" | "lvi" | "dvi" => n / 100.0 * ctx.page_width,
        "vb" | "svb" | "lvb" | "dvb" if ctx.turned => n / 100.0 * ctx.page_width,
        "vb" | "svb" | "lvb" | "dvb" => n / 100.0 * ctx.page_height,
        // Font-relative units approximated from the font size
        // (exact metrics need the shaped font; ch/ex/cap are
        // close to these ratios for book fonts).
        "ch" => n * em_base * 0.5,
        "ex" => n * em_base * 0.5,
        "cap" => n * em_base * 0.7,
        "ic" => n * em_base,
        "lh" => n * em_base * ctx.line_height.max(0.1),
        "rlh" => n * ctx.rem_font_size * ctx.root_line_height.max(0.1),
        _ => return None,
    };
    Some(px)
}

fn parse_justify(v: &str) -> JustifyContent {
    match &*ascii_lower(v.trim()) {
        "flex-end" | "end" | "right" => JustifyContent::End,
        "center" => JustifyContent::Center,
        "space-between" => JustifyContent::SpaceBetween,
        "space-around" => JustifyContent::SpaceAround,
        "space-evenly" => JustifyContent::SpaceEvenly,
        _ => JustifyContent::Start,
    }
}

fn parse_align(v: &str) -> AlignItems {
    match &*ascii_lower(v.trim()) {
        "flex-start" | "start" | "self-start" => AlignItems::Start,
        "flex-end" | "end" | "self-end" => AlignItems::End,
        "center" => AlignItems::Center,
        "baseline" => AlignItems::Baseline,
        _ => AlignItems::Stretch,
    }
}

/// `grid-column: span 2` / `1 / span 2` / `1 / 3` -> span count.
fn parse_span(v: &str) -> Option<usize> {
    let lower = ascii_lower(v);
    if let Some(pos) = lower.find("span") {
        let n: usize = lower[pos + 4..].split_whitespace().next()?.parse().ok()?;
        return Some(n.clamp(1, 64));
    }
    let parts: Vec<&str> = lower.split('/').collect();
    if parts.len() == 2 {
        let start: i64 = parts[0].trim().parse().ok()?;
        let end: i64 = parts[1].trim().parse().ok()?;
        if end > start {
            return Some(((end - start) as usize).clamp(1, 64));
        }
    }
    None
}

/// Parse a grid track list: lengths, `fr`, `%`, `auto`,
/// `repeat(n, ...)`, `minmax(a, b)` (takes the max side, or the
/// fr side). Track count is capped.
fn parse_tracks(v: &str, em: f32, ctx: &ResolveContext) -> Vec<TrackSize> {
    fn one(token: &str, em: f32, ctx: &ResolveContext) -> Option<TrackSize> {
        let t = ascii_lower(token.trim());
        if t == "auto" || t == "min-content" || t == "max-content" {
            return Some(TrackSize::Auto);
        }
        if let Some(fr) = t.strip_suffix("fr") {
            let n: f32 = fr.trim().parse().ok()?;
            return (n.is_finite() && n > 0.0).then_some(TrackSize::Fr(n.min(1000.0)));
        }
        if let Some(pct) = t.strip_suffix('%') {
            let n: f32 = pct.trim().parse().ok()?;
            return (n.is_finite() && n >= 0.0).then_some(TrackSize::Percent(n.min(1000.0)));
        }
        if let Some(inner) = t.strip_prefix("minmax(").and_then(|s| s.strip_suffix(')')) {
            let parts: Vec<&str> = inner.split(',').collect();
            // Prefer the max side; an fr max wins over a fixed min.
            if let Some(max) = parts.get(1) {
                if let Some(track) = one(max, em, ctx) {
                    return Some(track);
                }
            }
            return parts.first().and_then(|min| one(min, em, ctx));
        }
        parse_length(&t, em, ctx)
            .filter(|px| *px >= 0.0)
            .map(TrackSize::Px)
    }
    // Split on top-level whitespace (repeat/minmax contain spaces).
    let mut tokens: Vec<String> = Vec::new();
    let mut depth = 0i32;
    let mut cur = String::new();
    for c in v.chars() {
        match c {
            '(' => {
                depth += 1;
                cur.push(c);
            }
            ')' => {
                depth -= 1;
                cur.push(c);
            }
            c if c.is_whitespace() && depth == 0 => {
                if !cur.is_empty() {
                    tokens.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    let mut tracks = Vec::new();
    for token in tokens {
        let lower = ascii_lower(&token);
        if let Some(inner) = lower
            .strip_prefix("repeat(")
            .and_then(|s| s.strip_suffix(')'))
        {
            if let Some((count, rest)) = inner.split_once(',') {
                let n: usize = count.trim().parse().unwrap_or(1).clamp(1, 64);
                let inner_tracks = parse_tracks(rest, em, ctx);
                for _ in 0..n {
                    tracks.extend(inner_tracks.iter().copied());
                    if tracks.len() >= 64 {
                        break;
                    }
                }
            }
        } else if let Some(track) = one(&token, em, ctx) {
            tracks.push(track);
        }
        if tracks.len() >= 64 {
            break;
        }
    }
    tracks.truncate(64);
    tracks
}

#[cfg(test)]
thread_local! {
    /// このスレッドで [`StyleSheet::parse`] を呼んだ回数。
    pub(crate) static SHEET_PARSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Evaluate a media query list against the page box. Supported:
/// media types (screen/all match, print/speech do not), `not`,
/// `only`, `and`, comma lists, and the features width/height
/// (min-/max-), orientation, aspect-ratio (min-/max-),
/// resolution-ish features are treated as matching only when
/// they ask for a screen-like density, `prefers-color-scheme`
/// (the context's scheme; light here), `hover`/`pointer` (none/coarse: touch reader),
/// `update` (fast). Unknown features make that query false,
/// per spec.
pub(crate) fn eval_media_query(query: &str, width: f32, height: f32) -> bool {
    eval_media_in(query, width, height, crate::ColorScheme::Light)
}

/// [`eval_media_query`] の、配色を指定する形。
pub(crate) fn eval_media_in(
    query: &str,
    width: f32,
    height: f32,
    color_scheme: crate::ColorScheme,
) -> bool {
    eval_media(
        query,
        &ResolveContext {
            root_font_size: 16.0,
            rem_font_size: 16.0,
            page_width: width,
            page_height: height,
            font_size_cap: width.max(height),
            line_height: 1.8,
            root_line_height: 1.8,
            abs_scale: 1.0,
            color_scheme,
            match_work: None,
            media_answers: None,
            forced_vertical: None,
            setting_vertical: None,
            unmarked_vertical: false,
            turned: false,
        },
    )
}

fn eval_media(query: &str, ctx: &ResolveContext) -> bool {
    eval_lowercase_media(&query.trim().to_ascii_lowercase(), ctx)
}

/// [`eval_media`] の、小文字にして前後の空白を外した問い合わせの形。
fn eval_lowercase_media(q: &str, ctx: &ResolveContext) -> bool {
    if q.is_empty() {
        return true;
    }
    q.split(',')
        .any(|single| eval_media_single(single.trim(), ctx))
}

fn eval_media_single(query: &str, ctx: &ResolveContext) -> bool {
    let mut rest = query.trim();
    let mut negate = false;
    if let Some(r) = rest.strip_prefix("not ") {
        negate = true;
        rest = r.trim();
    } else if let Some(r) = rest.strip_prefix("only ") {
        rest = r.trim();
    }
    // Simpler: re-split the whole query on " and " outside parens.
    let mut terms: Vec<String> = Vec::new();
    {
        let mut depth = 0i32;
        let mut cur = String::new();
        let bytes: Vec<char> = rest.chars().collect();
        let mut i = 0;
        while i < bytes.len() {
            let c = bytes[i];
            if c == '(' {
                depth += 1;
            } else if c == ')' {
                depth -= 1;
            }
            if depth == 0 && bytes[i..].starts_with(&[' ', 'a', 'n', 'd', ' ']) {
                terms.push(std::mem::take(&mut cur));
                i += 5;
                continue;
            }
            cur.push(c);
            i += 1;
        }
        terms.push(cur);
    }
    let mut result = true;
    for term in terms {
        let term = term.trim();
        if term.is_empty() {
            continue;
        }
        if let Some(feature) = term.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
            if !eval_media_feature(feature.trim(), ctx) {
                result = false;
            }
        } else {
            // Media type.
            match term {
                "screen" | "all" => {}
                _ => result = false,
            }
        }
    }
    result != negate
}

fn eval_media_feature(feature: &str, ctx: &ResolveContext) -> bool {
    let (name, value) = match feature.split_once(':') {
        Some((n, v)) => (n.trim(), Some(v.trim())),
        None => (feature.trim(), None),
    };
    let length = |v: &str| parse_length(v, ctx.root_font_size, ctx);
    let cmp = |actual: f32, v: Option<&str>, kind: &str| -> bool {
        let Some(v) = v else { return actual > 0.0 };
        let Some(target) = length(v) else {
            return false;
        };
        match kind {
            "min" => actual >= target,
            "max" => actual <= target,
            _ => (actual - target).abs() < 0.5,
        }
    };
    match name {
        "width" => cmp(ctx.page_width, value, "eq"),
        "min-width" => cmp(ctx.page_width, value, "min"),
        "max-width" => cmp(ctx.page_width, value, "max"),
        "height" => cmp(ctx.page_height, value, "eq"),
        "min-height" => cmp(ctx.page_height, value, "min"),
        "max-height" => cmp(ctx.page_height, value, "max"),
        "device-width" | "min-device-width" => cmp(ctx.page_width, value, "min"),
        "max-device-width" => cmp(ctx.page_width, value, "max"),
        "device-height" | "min-device-height" => cmp(ctx.page_height, value, "min"),
        "max-device-height" => cmp(ctx.page_height, value, "max"),
        "orientation" => match value {
            Some("portrait") => ctx.page_height >= ctx.page_width,
            Some("landscape") => ctx.page_width > ctx.page_height,
            _ => false,
        },
        "aspect-ratio" | "min-aspect-ratio" | "max-aspect-ratio" => {
            let Some(v) = value else { return false };
            let Some((a, b)) = v.split_once('/') else {
                return false;
            };
            let (Ok(a), Ok(b)) = (a.trim().parse::<f32>(), b.trim().parse::<f32>()) else {
                return false;
            };
            if b == 0.0 {
                return false;
            }
            let actual = ctx.page_width / ctx.page_height.max(1.0);
            let target = a / b;
            match name {
                "min-aspect-ratio" => actual >= target,
                "max-aspect-ratio" => actual <= target,
                _ => (actual - target).abs() < 0.01,
            }
        }
        // A paged reader on a screen: no hover, coarse pointer, fast update, no reduced
        // motion preference declared.
        "prefers-color-scheme" => match ctx.color_scheme {
            crate::ColorScheme::Light => value == Some("light"),
            crate::ColorScheme::Dark => value == Some("dark"),
        },
        // Static reader environment: no scripting, paged
        // overflow, standalone display, sRGB output.
        "scripting" => value == Some("none"),
        "overflow-block" => value == Some("paged"),
        "overflow-inline" => value == Some("none"),
        "display-mode" => value == Some("standalone"),
        "forced-colors" => value == Some("none"),
        "inverted-colors" => value == Some("none"),
        "any-hover" => value == Some("none"),
        "any-pointer" => value == Some("coarse"),
        "color-gamut" => matches!(value, Some("srgb")),
        "dynamic-range" => value == Some("standard"),
        "prefers-contrast" => value == Some("no-preference"),
        "prefers-reduced-data" => value == Some("no-preference"),
        "prefers-reduced-transparency" => value == Some("no-preference"),
        "grid" => value.is_none_or(|v| v == "0"),
        "scan" => value == Some("progressive"),
        "environment-blending" => value == Some("opaque"),
        "nav-controls" => value == Some("none"),
        "horizontal-viewport-segments" | "vertical-viewport-segments" => {
            value.is_none_or(|v| v == "1")
        }
        "device-posture" => value == Some("continuous"),
        "prefers-reduced-motion" => value == Some("no-preference"),
        "hover" => value == Some("none"),
        "pointer" => value == Some("coarse"),
        "update" => value == Some("fast"),
        "color" => true,
        "monochrome" => value.is_none_or(|v| v == "0"),
        "resolution" | "min-resolution" | "max-resolution" => {
            // Report 96dpi (1dppx).
            let Some(v) = value else { return true };
            let dpi = if let Some(n) = v.strip_suffix("dppx") {
                n.trim().parse::<f32>().ok().map(|n| n * 96.0)
            } else if let Some(n) = v.strip_suffix("dpi") {
                n.trim().parse::<f32>().ok()
            } else if let Some(n) = v.strip_suffix("dpcm") {
                n.trim().parse::<f32>().ok().map(|n| n * 2.54)
            } else {
                None
            };
            let Some(target) = dpi else { return false };
            match name {
                "min-resolution" => 96.0 >= target,
                "max-resolution" => 96.0 <= target,
                _ => (96.0 - target).abs() < 0.5,
            }
        }
        _ => false,
    }
}

/// Properties this core implements, for `@supports` evaluation.
/// A declaration `(prop: value)` is supported when the property
/// is in this set (value-level checks for display/writing-mode).
/// Parse a `text-emphasis-style` value into the mark
/// character: `filled/open` x `dot/circle/double-circle/
/// triangle/sesame`, a quoted string, or `none`. Returns the
/// mark (None for `none`) and the unconsumed tail (for the
/// shorthand's colour part).
/// `list-style-type` の名前。決まった名前は大文字小文字を区別せず小文字にし、
/// `@counter-style` の名前は書いたまま持つ。
fn marker_type_name(name: &str) -> String {
    const BUILT_IN: [&str; 21] = [
        "none",
        "disc",
        "circle",
        "square",
        "decimal",
        "decimal-leading-zero",
        "lower-alpha",
        "lower-latin",
        "upper-alpha",
        "upper-latin",
        "lower-roman",
        "upper-roman",
        "hiragana",
        "hiragana-iroha",
        "katakana",
        "katakana-iroha",
        "cjk-decimal",
        "cjk-ideographic",
        "inherit",
        "initial",
        "unset",
    ];
    let lower = ascii_lower(name);
    if BUILT_IN.contains(&&*lower) {
        lower.into_owned()
    } else {
        name.to_string()
    }
}

/// `border-image-slice` の初期値（各辺の 3 分の 1）。
/// `border-image-width`・`border-image-outset` の 1 辺。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum BorderImageSide {
    /// 枠の幅の何倍か。
    Widths(f32),
    /// px。
    Px(f32),
    /// 枠を置く箱の幅か高さに対する割合（`50%` なら 50）。幅だけ。
    Percent(f32),
    /// 画像の切り幅のまま。幅だけ。
    Auto,
}

/// 枠の画像を置く所。辺は上・右・下・左の順で、書かない欄は `None`。
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct BorderImageBox {
    pub(crate) width: Option<[BorderImageSide; 4]>,
    pub(crate) outset: Option<[BorderImageSide; 4]>,
}

/// 1〜4 個の値を 4 辺にする。読めない値か負の値があれば `None`。`%` と `auto` は幅だけが持つ。
fn parse_border_image_sides(
    tokens: &[String],
    em: f32,
    ctx: &ResolveContext,
    width: bool,
) -> Option<[BorderImageSide; 4]> {
    let side = |t: &String| {
        let number = |n: &str| n.parse::<f32>().ok().filter(|n| n.is_finite() && *n >= 0.0);
        if let Some(n) = number(t) {
            Some(BorderImageSide::Widths(n))
        } else if width && t == "auto" {
            Some(BorderImageSide::Auto)
        } else if let Some(pct) = t.strip_suffix('%') {
            number(pct).filter(|_| width).map(BorderImageSide::Percent)
        } else {
            parse_length(t, em, ctx)
                .filter(|px| px.is_finite() && *px >= 0.0)
                .map(BorderImageSide::Px)
        }
    };
    let sides = tokens.iter().map(side).collect::<Option<Vec<_>>>()?;
    four_sides(&sides)
}

/// 1〜4 個の値を、上・右・下・左に配る。
fn four_sides<T: Copy>(values: &[T]) -> Option<[T; 4]> {
    Some(match *values {
        [a] => [a; 4],
        [a, b] => [a, b, a, b],
        [a, b, c] => [a, b, c, b],
        [a, b, c, d] => [a, b, c, d],
        _ => return None,
    })
}

/// `border-image-slice` の 1 辺の切り幅。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum BorderImageSlice {
    /// 画像の幅か高さに対する割合（`30%` なら 0.3）。
    Fraction(f32),
    /// 画像の画素（単位の無い数）。
    Pixels(f32),
}

impl BorderImageSlice {
    fn parse(token: &str) -> Option<Self> {
        let number = |n: &str| n.parse::<f32>().ok().filter(|n| n.is_finite() && *n >= 0.0);
        match token.strip_suffix('%') {
            Some(pct) => number(pct).map(|n| Self::Fraction((n / 100.0).min(1.0))),
            None => number(token).map(Self::Pixels),
        }
    }

    /// 長さが `side` 画素の辺に対する割合。
    pub(crate) fn fraction(self, side: f32) -> f32 {
        match self {
            Self::Fraction(f) => f,
            Self::Pixels(px) => (px / side.max(1.0)).min(1.0),
        }
    }
}

const INITIAL_BORDER_IMAGE_SLICE: [BorderImageSlice; 4] = [BorderImageSlice::Fraction(0.333); 4];

/// `font-stretch` の名前の値（%）。
fn font_stretch_keyword(v: &str) -> Option<f32> {
    Some(match v {
        "ultra-condensed" => 50.0,
        "extra-condensed" => 62.5,
        "condensed" => 75.0,
        "semi-condensed" => 87.5,
        "normal" => 100.0,
        "semi-expanded" => 112.5,
        "expanded" => 125.0,
        "extra-expanded" => 150.0,
        "ultra-expanded" => 200.0,
        _ => return None,
    })
}

/// `/` を 1 つの語にする（括弧と引用符の中は、そのまま）。
fn spaced_slashes(v: &str) -> String {
    let mut out = String::with_capacity(v.len() + 2);
    let (mut depth, mut quote) = (0usize, None);
    for c in v.chars() {
        match (quote, c) {
            (Some(q), _) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '(') => depth += 1,
            (None, ')') => depth = depth.saturating_sub(1),
            (None, '/') if depth == 0 => {
                out.push_str(" / ");
                continue;
            }
            _ => {}
        }
        out.push(c);
    }
    out
}

fn parse_emphasis_style(v: &str) -> Option<(Option<String>, String)> {
    let v = v.trim();
    if v.eq_ignore_ascii_case("none") {
        return Some((None, String::new()));
    }
    if let Some(q) = v.chars().next().filter(|c| *c == '"' || *c == '\'') {
        let body = &v[q.len_utf8()..];
        let end = body.find(q)?;
        return Some((
            Some(body[..end].to_string()),
            body[end + q.len_utf8()..].trim().to_string(),
        ));
    }
    let mut filled = true;
    let mut shape = None;
    let mut tail = Vec::new();
    for token in v.split_whitespace() {
        match &*ascii_lower(token) {
            "filled" => filled = true,
            "open" => filled = false,
            "dot" | "circle" | "double-circle" | "triangle" | "sesame" => {
                shape = Some(token.to_ascii_lowercase())
            }
            _ => tail.push(token),
        }
    }
    let mark = match (shape.as_deref(), filled) {
        (Some("dot"), true) => "•",
        (Some("dot"), false) => "◦",
        (Some("circle"), true) => "●",
        (Some("circle"), false) => "○",
        (Some("double-circle"), true) => "◉",
        (Some("double-circle"), false) => "◎",
        (Some("triangle"), true) => "▲",
        (Some("triangle"), false) => "△",
        (Some("sesame"), true) => "﹅",
        (Some("sesame"), false) => "﹆",
        // Bare filled/open defaults to sesame in vertical
        // Japanese text and dot in horizontal; sesame is the
        // book-common case.
        (None, true) => "﹅",
        (None, false) => "﹆",
        _ => "・",
    };
    Some((Some(mark.to_string()), tail.join(" ")))
}

fn is_vertical_mode(mode: Option<ElementWritingMode>) -> bool {
    mode.is_some_and(ElementWritingMode::is_vertical)
}

/// `env()` in a paged reader: safe-area insets are zero;
/// other environment variables use their fallback when given.
fn substitute_env(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(pos) = rest.find("env(") {
        out.push_str(&rest[..pos]);
        let inner_start = pos + 4;
        let mut depth = 1i32;
        let mut end = None;
        for (i, c) in rest[inner_start..].char_indices() {
            match c {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        end = Some(inner_start + i);
                        break;
                    }
                }
                _ => {}
            }
        }
        let Some(end) = end else {
            out.push_str(&rest[pos..]);
            return out;
        };
        let inner = &rest[inner_start..end];
        let fallback = inner.split_once(',').map(|(_, f)| f.trim());
        out.push_str(fallback.unwrap_or("0px"));
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    out
}

fn eval_supports(query: &str) -> bool {
    let q = ascii_lower(query.trim());
    // Tokenise into terms joined by and/or/not at top level.
    fn eval_expr(q: &str) -> bool {
        let q = q.trim();
        if let Some(rest) = q.strip_prefix("not ") {
            return !eval_expr(rest);
        }
        // Split on top-level " and " / " or ".
        let mut depth = 0i32;
        let bytes: Vec<char> = q.chars().collect();
        let mut i = 0;
        while i < bytes.len() {
            match bytes[i] {
                '(' => depth += 1,
                ')' => depth -= 1,
                _ => {}
            }
            if depth == 0 {
                for (word, is_and) in [(" and ", true), (" or ", false)] {
                    let w: Vec<char> = word.chars().collect();
                    if bytes[i..].starts_with(&w) {
                        let left: String = bytes[..i].iter().collect();
                        let right: String = bytes[i + w.len()..].iter().collect();
                        return if is_and {
                            eval_expr(&left) && eval_expr(&right)
                        } else {
                            eval_expr(&left) || eval_expr(&right)
                        };
                    }
                }
            }
            i += 1;
        }
        let inner = q
            .strip_prefix('(')
            .and_then(|s| s.strip_suffix(')'))
            .unwrap_or(q)
            .trim();
        if let Some(sel) = inner
            .strip_prefix("selector(")
            .and_then(|s| s.strip_suffix(')'))
        {
            return parse_selector(sel.trim(), None).is_some();
        }
        if let Some(fmt) = inner
            .strip_prefix("font-format(")
            .and_then(|s| s.strip_suffix(')'))
        {
            return matches!(
                fmt.trim().trim_matches(['"', '\'']),
                "woff2" | "woff" | "opentype" | "truetype" | "collection" | "svg"
            );
        }
        if let Some(tech) = inner
            .strip_prefix("font-tech(")
            .and_then(|s| s.strip_suffix(')'))
        {
            // Registered variation axes are mapped; colour-font
            // palettes / COLR and incremental fonts are not.
            return matches!(tech.trim(), "variations");
        }
        if inner.contains('(') && !inner.contains(':') {
            return eval_expr(inner);
        }
        let Some((prop, value)) = inner.split_once(':') else {
            return false;
        };
        let prop = prop
            .trim()
            .trim_start_matches("-epub-")
            .trim_start_matches("-webkit-");
        let value = value.trim();
        match prop {
            "display" => matches!(
                value,
                "block"
                    | "inline"
                    | "inline-block"
                    | "flex"
                    | "inline-flex"
                    | "grid"
                    | "inline-grid"
                    | "none"
                    | "table"
                    | "inline-table"
                    | "table-row-group"
                    | "table-header-group"
                    | "table-footer-group"
                    | "table-row"
                    | "table-cell"
                    | "table-column-group"
                    | "table-column"
                    | "table-caption"
                    | "list-item"
            ),
            "writing-mode" => matches!(
                value,
                "horizontal-tb" | "vertical-rl" | "vertical-lr" | "sideways-rl" | "sideways-lr"
            ),
            _ => SUPPORTED_PROPERTIES.contains(&prop),
        }
    }
    eval_expr(&q)
}

const SUPPORTED_PROPERTIES: &[&str] = &[
    "font-size",
    "font-family",
    "font-weight",
    "font-style",
    "color",
    "background-color",
    "background",
    "text-indent",
    "margin",
    "margin-top",
    "margin-bottom",
    "margin-left",
    "margin-right",
    "margin-block-start",
    "margin-block-end",
    "margin-inline-start",
    "padding-inline-start",
    "ruby-position",
    "line-height",
    "text-align",
    "text-combine-upright",
    "text-emphasis",
    "text-emphasis-style",
    "text-emphasis-color",
    "text-emphasis-position",
    "orphans",
    "widows",
    "tab-size",
    "text-spacing-trim",
    "text-autospace",
    "ruby-merge",
    "ruby-overhang",
    "initial-letter",
    "column-span",
    "column-rule",
    "column-rule-style",
    "hyphenate-character",
    "hyphenate-limit-chars",
    "hyphenate-limit-lines",
    "text-wrap",
    "inline-size",
    "block-size",
    "border-inline",
    "border-block",
    "border-inline-width",
    "border-inline-style",
    "border-inline-color",
    "border-block-width",
    "border-block-style",
    "border-block-color",
    "border-inline-start-width",
    "border-inline-start-style",
    "border-inline-start-color",
    "border-inline-end-width",
    "border-inline-end-style",
    "border-inline-end-color",
    "border-block-start-width",
    "border-block-start-style",
    "border-block-start-color",
    "border-block-end-width",
    "border-block-end-style",
    "border-block-end-color",
    "page",
    "letter-spacing",
    "hyphens",
    "float",
    "clear",
    "width",
    "height",
    "min-width",
    "max-width",
    "min-height",
    "max-height",
    "text-decoration",
    "text-decoration-line",
    "text-decoration-color",
    "text-decoration-style",
    "text-decoration-thickness",
    "border",
    "border-width",
    "border-color",
    "border-style",
    "border-radius",
    "padding",
    "column-count",
    "column-width",
    "column-gap",
    "columns",
    "display",
    "visibility",
    "content-visibility",
    "opacity",
    "text-transform",
    "white-space",
    "word-break",
    "overflow-wrap",
    "word-wrap",
    "vertical-align",
    "list-style-type",
    "list-style",
    "page-break-before",
    "page-break-after",
    "page-break-inside",
    "break-before",
    "break-after",
    "break-inside",
    "direction",
    "font-variant",
    "font-variant-caps",
    "object-fit",
    "object-position",
    "writing-mode",
    "text-orientation",
    "image-orientation",
    "image-rendering",
    "flex-direction",
    "flex-wrap",
    "flex-flow",
    "justify-content",
    "align-items",
    "align-self",
    "align-content",
    "gap",
    "row-gap",
    "flex-grow",
    "flex-shrink",
    "flex-basis",
    "flex",
    "order",
    "grid-template-columns",
    "grid-template-rows",
    "grid-column",
    "grid-row",
    "grid-column-end",
    "grid-row-end",
    "grid-gap",
    "grid-row-gap",
    "content",
    "position",
    "top",
    "right",
    "bottom",
    "left",
    "inset",
    "z-index",
    "transform",
    "transform-origin",
    "translate",
    "rotate",
    "scale",
    "box-shadow",
    "text-shadow",
    "text-fill-color",
    "text-stroke",
    "text-stroke-width",
    "text-stroke-color",
    "paint-order",
    "background-image",
    "background-size",
    "background-position",
    "background-repeat",
    "background-clip",
    "-webkit-background-clip",
    "background-origin",
    "background-attachment",
    "outline",
    "outline-width",
    "outline-color",
    "outline-style",
    "outline-offset",
    "border-image",
    "border-image-width",
    "border-image-outset",
    "filter",
    "backdrop-filter",
    "mix-blend-mode",
    "background-blend-mode",
    "isolation",
    "box-decoration-break",
    "clip-path",
    "mask",
    "mask-image",
    "mask-mode",
    "padding-top",
    "padding-right",
    "padding-bottom",
    "padding-left",
    "padding-block",
    "padding-inline",
    "margin-block",
    "margin-inline",
    "border-top",
    "border-right",
    "border-bottom",
    "border-left",
    "box-sizing",
    "overflow",
    "overflow-x",
    "overflow-y",
    "aspect-ratio",
    "text-overflow",
    "line-break",
    "text-justify",
    "text-align-last",
    "hanging-punctuation",
    "word-spacing",
    "font-variant-numeric",
    "font-variant-ligatures",
    "font-variant-position",
    "font-variant-east-asian",
    "font-variant-alternates",
    "font-feature-settings",
    "font-kerning",
    "font-stretch",
    "font-variation-settings",
    "quotes",
    "counter-reset",
    "counter-increment",
    "counter-set",
    "unicode-bidi",
    "caption-side",
    "empty-cells",
    "table-layout",
    "border-collapse",
    "border-spacing",
    "justify-items",
    "justify-self",
    "place-items",
    "place-content",
    "place-self",
    "grid-auto-flow",
    "grid-area",
    "grid-template-areas",
    "grid-template",
    "grid-column-start",
    "grid-row-start",
    "grid-auto-columns",
    "grid-auto-rows",
    "list-style-position",
    "list-style-image",
    "ruby-align",
    "text-underline-offset",
    "font-size-adjust",
    "text-underline-position",
    "accent-color",
    "caret-color",
    "font",
    "all",
    "inset-block",
    "inset-inline",
    "inset-block-start",
    "inset-block-end",
    "inset-inline-start",
    "inset-inline-end",
];

// ---------- Value parsing: calc/var, colours, gradients, ... ----------

/// Substitute `var(--name[, fallback])` references. Depth-capped
/// so cyclic custom properties terminate.
fn substitute_vars(value: &str, custom: &[(String, String)], depth: usize) -> String {
    if depth > 8 || !value.contains("var(") {
        return value.to_string();
    }
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(pos) = rest.find("var(") {
        out.push_str(&rest[..pos]);
        let inner_start = pos + 4;
        // Balanced argument.
        let mut level = 1i32;
        let mut end = None;
        for (i, c) in rest[inner_start..].char_indices() {
            match c {
                '(' => level += 1,
                ')' => {
                    level -= 1;
                    if level == 0 {
                        end = Some(inner_start + i);
                        break;
                    }
                }
                _ => {}
            }
        }
        let Some(end) = end else {
            out.push_str(&rest[pos..]);
            return out;
        };
        let arg = &rest[inner_start..end];
        let (name, fallback) = match split_top_level(arg, ',').split_first() {
            Some((first, rest_parts)) => (
                first.trim().to_string(),
                if rest_parts.is_empty() {
                    None
                } else {
                    Some(rest_parts.join(","))
                },
            ),
            None => (String::new(), None),
        };
        let resolved = custom
            .iter()
            .rev()
            .find(|(k, _)| *k == name)
            .map(|(_, v)| v.clone())
            .or(fallback)
            .unwrap_or_default();
        out.push_str(&substitute_vars(&resolved, custom, depth + 1));
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    out
}

fn parse_counter_style(body: &str) -> CounterStyle {
    let mut style = CounterStyle {
        system: "symbolic".to_string(),
        suffix: ". ".to_string(),
        negative: "-".to_string(),
        ..CounterStyle::default()
    };
    for (k, v, _) in parse_decls(body) {
        match k.as_str() {
            "system" => {
                style.system = v
                    .split_whitespace()
                    .next()
                    .unwrap_or("symbolic")
                    .to_ascii_lowercase()
            }
            "symbols" | "additive-symbols" => {
                style.symbols = split_value_tokens(&v)
                    .into_iter()
                    .map(|t| t.trim_matches(['"', '\'']).to_string())
                    .filter(|t| !t.is_empty())
                    .take(256)
                    .collect();
            }
            "prefix" => style.prefix = v.trim().trim_matches(['"', '\'']).to_string(),
            "suffix" => style.suffix = v.trim().trim_matches(['"', '\'']).to_string(),
            "negative" => {
                style.negative = split_value_tokens(&v)
                    .first()
                    .map(|t| t.trim_matches(['"', '\'']).to_string())
                    .unwrap_or_else(|| "-".to_string())
            }
            "pad" => {
                let tokens = split_value_tokens(&v);
                if tokens.len() >= 2 {
                    if let Ok(n) = tokens[0].parse::<usize>() {
                        style.pad =
                            Some((n.min(32), tokens[1].trim_matches(['"', '\'']).to_string()));
                    }
                }
            }
            "range" => {
                let nums: Vec<i64> = v
                    .split_whitespace()
                    .filter_map(|t| t.parse().ok())
                    .collect();
                if nums.len() >= 2 {
                    style.range = Some((nums[0], nums[1]));
                }
            }
            "fallback" => style.fallback = Some(v.trim().to_ascii_lowercase()),
            _ => {}
        }
    }
    style
}

/// `@page` の規則を選ぶための、1 ページの性質。
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct PageContext<'a> {
    /// 使うページの名前（`page` プロパティの値）。
    pub name: Option<&'a str>,
    /// 文書の 1 ページ目。
    pub first: bool,
    /// ページの左右。分からなければ `None`（`:left`・`:right` はどれも当たらない）。
    pub side: Option<PageSide>,
}

/// `break-before`・`break-after` の値が求めるページ。
fn page_parity(v: &str) -> Option<PageParity> {
    match v {
        "left" => Some(PageParity::Left),
        "right" => Some(PageParity::Right),
        "recto" => Some(PageParity::Recto),
        "verso" => Some(PageParity::Verso),
        _ => None,
    }
}

/// `selector`（`,` で区切った並び）のうち `page` に当たるものの、いちばん高い詳しさ。
/// どれも当たらなければ `None`。知らない擬似クラスを含む並びは、CSS と同じに全体を捨てる。
fn page_specificity(selector: Option<&str>, page: &PageContext<'_>) -> Option<(u8, u8, u8)> {
    let Some(list) = selector else {
        return Some((0, 0, 0));
    };
    let mut best = None;
    for part in list.split(',') {
        let mut pieces = part.trim().split(':');
        let name = pieces.next().unwrap_or("");
        if name.contains(char::is_whitespace) {
            return None;
        }
        let mut matches = name.is_empty() || page.name == Some(name);
        let mut specificity = (u8::from(!name.is_empty()), 0u8, 0u8);
        for pseudo in pieces {
            let (hit, first_like) = match &*ascii_lower(pseudo) {
                "first" => (page.first, true),
                // 空きページは区間の規則のままにするので、当たらない。
                "blank" => (false, true),
                "left" => (page.side == Some(PageSide::Left), false),
                "right" => (page.side == Some(PageSide::Right), false),
                _ => return None,
            };
            matches &= hit;
            if first_like {
                specificity.1 = specificity.1.saturating_add(1);
            } else {
                specificity.2 = specificity.2.saturating_add(1);
            }
        }
        if matches {
            best = best.max(Some(specificity));
        }
    }
    best
}

fn parse_page_rule(selector: Option<String>, body: &str) -> PageRule {
    let mut rule = PageRule {
        selector,
        ..PageRule::default()
    };
    // Margin boxes are nested blocks; declarations outside them
    // are the page declarations.
    let mut rest = body;
    let mut decl_text = String::new();
    while let Some(open) = rest.find('{') {
        let prelude = rest[..open].trim().to_string();
        let Some((inner, after)) = take_balanced(&rest[open + 1..]) else {
            break;
        };
        // Text before the last ';' in the prelude belongs to
        // page declarations; the tail is the margin-box name.
        let (decls_part, box_name) = match prelude.rfind(';') {
            Some(pos) => (&prelude[..=pos], prelude[pos + 1..].trim()),
            None => ("", prelude.trim()),
        };
        decl_text.push_str(decls_part);
        if let Some(name) = box_name.strip_prefix('@') {
            for (k, v, _) in parse_decls(inner) {
                if k == "content" && rule.margin_boxes.len() < 16 {
                    rule.margin_boxes.push((name.to_string(), v));
                }
            }
        }
        rest = after;
    }
    decl_text.push_str(rest);
    for (k, v, _) in parse_decls(&decl_text) {
        match k.as_str() {
            "margin" => {
                let vals: Vec<&str> = v.split_whitespace().collect();
                let sides: Vec<Option<String>> = match vals.len() {
                    1 => vec![Some(vals[0].into()); 4],
                    2 => vec![
                        Some(vals[0].into()),
                        Some(vals[1].into()),
                        Some(vals[0].into()),
                        Some(vals[1].into()),
                    ],
                    3 => vec![
                        Some(vals[0].into()),
                        Some(vals[1].into()),
                        Some(vals[2].into()),
                        Some(vals[1].into()),
                    ],
                    4.. => vals[..4].iter().map(|x| Some(x.to_string())).collect(),
                    _ => vec![None; 4],
                };
                rule.margin = [
                    sides[0].clone(),
                    sides[1].clone(),
                    sides[2].clone(),
                    sides[3].clone(),
                ];
            }
            "margin-top" => rule.margin[0] = Some(v),
            "margin-right" => rule.margin[1] = Some(v),
            "margin-bottom" => rule.margin[2] = Some(v),
            "margin-left" => rule.margin[3] = Some(v),
            "size" => rule.size = Some(v),
            _ => {}
        }
    }
    rule
}

/// `margin` の値。`auto` は、長さとしては 0。
fn parse_length_or_auto(v: &str, em: f32, ctx: &ResolveContext) -> Option<f32> {
    if v.eq_ignore_ascii_case("auto") {
        Some(0.0)
    } else {
        parse_length(v, em, ctx)
    }
}

/// `%` で書いていない辺の `margin_pct`（値の型を小さくするための印）。
pub(crate) const NOT_PERCENT: f32 = f32::NEG_INFINITY;

/// `10%` のように、`%` だけの長さの値（単位が `%` の 1 つの数）。
fn pure_percent(v: &str) -> Option<f32> {
    let n: f32 = v.trim().strip_suffix('%')?.trim().parse().ok()?;
    n.is_finite().then_some(n)
}

/// `%` だけの値の 100 倍。ほかは 0。655.35% で切る。
fn percent_100(v: &str) -> u16 {
    // `as` は範囲に収める。
    pure_percent(v).map_or(0, |p| (p * 100.0).round() as u16)
}

/// [`ComputedStyle::size_pct`] の `0%`。
pub(crate) const ZERO_PERCENT: u16 = u16::MAX;

/// 大きさの宣言の `%` を控える。
fn note_size_spec(style: &mut ComputedStyle, prop: &str, v: &str) {
    let vertical = is_vertical_mode(style.writing_mode);
    let at = |inline: bool| usize::from(inline == vertical);
    let slot = match prop {
        "width" => 0,
        "height" => 1,
        "max-width" => 2,
        "max-height" => 3,
        "inline-size" => at(true),
        "block-size" => at(false),
        "max-inline-size" => 2 + at(true),
        "max-block-size" => 2 + at(false),
        "min-width" => 4,
        "min-height" => 5,
        "min-inline-size" => 4 + at(true),
        "min-block-size" => 4 + at(false),
        _ => return,
    };
    // 655.35% より大きい値は、そこで切る（`as` は範囲に収める）。
    style.size_pct[slot] = match pure_percent(v) {
        // 0 は指定なしの印なので、`0%` は別の値で控える。
        Some(0.0) => ZERO_PERCENT,
        Some(p) => ((p * 100.0).round() as u16).min(ZERO_PERCENT - 1),
        None => 0,
    };
}

/// `margin` の宣言を、辺ごとの「書かれたか」と「`%` の値」に控える。`margin_*` の px は、`%` を
/// 字の大きさに対して解いてしまうので、別に持つ。どの辺に何が入るかは、宣言を読む側
/// （`margin`・`margin-block` など）と同じ並べ方にする。
fn note_margin_spec(style: &mut ComputedStyle, prop: &str, v: &str, em: f32, ctx: &ResolveContext) {
    // （辺の番号の並び, 値）。辺は上 0・右 1・下 2・左 3。
    let auto = |token: &str| token.eq_ignore_ascii_case("auto");
    let readable = |token: &str| auto(token) || parse_length(token, em, ctx).is_some();
    let mut put = |sides: &[usize], token: &str| {
        for &i in sides {
            style.margin_auto = (style.margin_auto & !(1 << i)) | (u8::from(auto(token)) << i);
            style.margin_set[i] = true;
            style.margin_pct[i] = pure_percent(token).unwrap_or(NOT_PERCENT);
        }
    };
    match prop {
        "margin" => {
            let tokens: Vec<&str> = v.split_whitespace().filter(|t| readable(t)).collect();
            match tokens.len() {
                1 => put(&[0, 1, 2, 3], tokens[0]),
                2 => {
                    put(&[0, 2], tokens[0]);
                    put(&[1, 3], tokens[1]);
                }
                3 => {
                    put(&[0], tokens[0]);
                    put(&[1, 3], tokens[1]);
                    put(&[2], tokens[2]);
                }
                4.. => {
                    put(&[0], tokens[0]);
                    put(&[1], tokens[1]);
                    put(&[2], tokens[2]);
                    put(&[3], tokens[3]);
                }
                _ => {}
            }
        }
        "margin-top" | "margin-right" | "margin-bottom" | "margin-left" if readable(v) => {
            let side = match prop {
                "margin-top" => 0,
                "margin-right" => 1,
                "margin-bottom" => 2,
                _ => 3,
            };
            put(&[side], v);
        }
        _ => {}
    }
}

/// Split a declaration value into top-level whitespace tokens
/// (parentheses and quotes keep tokens together).
fn split_value_tokens(v: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    let mut cur = String::new();
    let mut prev = '\0';
    for c in v.chars() {
        if let Some(q) = quote {
            cur.push(c);
            if c == q && prev != '\\' {
                quote = None;
            }
        } else if c == '"' || c == '\'' {
            quote = Some(c);
            cur.push(c);
        } else if c == '(' {
            depth += 1;
            cur.push(c);
        } else if c == ')' {
            depth -= 1;
            cur.push(c);
        } else if c.is_whitespace() && depth == 0 {
            if !cur.is_empty() {
                tokens.push(std::mem::take(&mut cur));
            }
        } else {
            cur.push(c);
        }
        prev = c;
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    tokens
}

/// Parse an angle to degrees (deg/grad/rad/turn, bare = deg).
fn parse_angle(v: &str) -> Option<f32> {
    let v = ascii_lower(v.trim());
    for (unit, factor) in [
        ("deg", 1.0f32),
        ("grad", 0.9),
        ("rad", 180.0 / std::f32::consts::PI),
        ("turn", 360.0),
    ] {
        if let Some(num) = v.strip_suffix(unit) {
            return num.trim().parse::<f32>().ok().map(|n| n * factor);
        }
    }
    v.parse::<f32>().ok()
}

fn parse_percent_or_number(v: &str) -> Option<f32> {
    let v = v.trim();
    if let Some(pct) = v.strip_suffix('%') {
        pct.trim().parse::<f32>().ok().map(|n| n / 100.0)
    } else {
        v.parse::<f32>().ok()
    }
    .filter(|n| n.is_finite())
}

/// Format a counter value under a `@counter-style` (or a
/// built-in system name). Used for list markers and
/// `content: counter(...)`.
pub fn format_counter(style: &CounterStyle, value: i64) -> String {
    let symbols = &style.symbols;
    if symbols.is_empty() {
        return value.to_string();
    }
    let negative = value < 0;
    let mut n = value.unsigned_abs();
    let body = match style.system.as_str() {
        "cyclic" => {
            let idx = ((value - 1).rem_euclid(symbols.len() as i64)) as usize;
            symbols[idx].clone()
        }
        "fixed" => {
            if n >= 1 && (n as usize) <= symbols.len() {
                symbols[n as usize - 1].clone()
            } else {
                return value.to_string();
            }
        }
        "symbolic" => {
            if n == 0 {
                return value.to_string();
            }
            let idx = ((n - 1) as usize) % symbols.len();
            let repeats = ((n - 1) as usize) / symbols.len() + 1;
            symbols[idx].repeat(repeats.min(64))
        }
        "alphabetic" => {
            if n == 0 {
                return value.to_string();
            }
            let base = symbols.len() as u64;
            let mut out = String::new();
            while n > 0 {
                n -= 1;
                out = format!("{}{}", symbols[(n % base) as usize], out);
                n /= base;
                if out.len() > 128 {
                    break;
                }
            }
            out
        }
        "numeric" => {
            let base = symbols.len() as u64;
            if n == 0 {
                symbols[0].clone()
            } else {
                let mut out = String::new();
                while n > 0 {
                    out = format!("{}{}", symbols[(n % base) as usize], out);
                    n /= base;
                }
                out
            }
        }
        "additive" => {
            // symbols are "weight symbol" pairs in the raw list;
            // parse_counter_style flattened them, so pairs are
            // (weight, symbol) alternating when numeric.
            let mut pairs: Vec<(u64, String)> = Vec::new();
            let mut i = 0;
            while i + 1 < symbols.len() {
                if let Ok(w) = symbols[i].parse::<u64>() {
                    pairs.push((w, symbols[i + 1].clone()));
                    i += 2;
                } else {
                    break;
                }
            }
            if pairs.is_empty() {
                return value.to_string();
            }
            pairs.sort_by_key(|(w, _)| std::cmp::Reverse(*w));
            let mut out = String::new();
            for (w, sym) in pairs {
                while w > 0 && n >= w {
                    out.push_str(&sym);
                    n -= w;
                    if out.len() > 256 {
                        break;
                    }
                }
            }
            if n > 0 {
                return value.to_string();
            }
            out
        }
        _ => return value.to_string(),
    };
    let body = if let Some((width, pad)) = &style.pad {
        let mut b = body;
        while b.chars().count() < *width {
            b = format!("{pad}{b}");
        }
        b
    } else {
        body
    };
    if negative {
        format!("{}{}", style.negative, body)
    } else {
        body
    }
}

/// 1 つの宣言で当てる counter の数の上限。
pub(crate) const MAX_COUNTERS_PER_DECLARATION: usize = 64;

/// Parse `counter-reset` / `counter-increment` / `counter-set`
/// value: `name [integer] ...` or `none`.
fn parse_counter_list(v: &str, default: i32) -> Vec<(String, i32)> {
    let v = v.trim();
    if v.eq_ignore_ascii_case("none") || v.is_empty() {
        return Vec::new();
    }
    let tokens = split_value_tokens(v);
    let mut out = Vec::new();
    let mut i = 0;
    // 1 つ多く読んで、切ったことが分かるようにする（`apply_counters` が知らせる）。
    while i < tokens.len() && out.len() <= MAX_COUNTERS_PER_DECLARATION {
        let name = tokens[i].clone();
        i += 1;
        let value = if i < tokens.len() {
            match tokens[i].parse::<i32>() {
                Ok(n) => {
                    i += 1;
                    n
                }
                Err(_) => default,
            }
        } else {
            default
        };
        out.push((name, value));
    }
    out
}

/// Parse `quotes: "「" "」" "『" "』"` into pairs.
fn parse_quotes(v: &str) -> Vec<(String, String)> {
    if v.trim().eq_ignore_ascii_case("none") || v.trim().eq_ignore_ascii_case("auto") {
        return Vec::new();
    }
    let strings: Vec<String> = split_value_tokens(v)
        .into_iter()
        .map(|t| t.trim_matches(['"', '\'']).to_string())
        .collect();
    strings
        .chunks(2)
        .filter(|c| c.len() == 2)
        .map(|c| (c[0].clone(), c[1].clone()))
        .take(16)
        .collect()
}

/// Parse `font-feature-settings: "liga" 1, "tnum"`.
fn parse_feature_settings(v: &str) -> Vec<(String, u32)> {
    if v.trim().eq_ignore_ascii_case("normal") {
        return Vec::new();
    }
    split_top_level(v, ',')
        .iter()
        .filter_map(|part| {
            let tokens = split_value_tokens(part.trim());
            let tag = tokens.first()?.trim_matches(['"', '\'']).to_string();
            if tag.len() != 4 {
                return None;
            }
            let value = tokens
                .get(1)
                .map(|t| match &*ascii_lower(t) {
                    "on" => 1,
                    "off" => 0,
                    other => other.parse().unwrap_or(1),
                })
                .unwrap_or(1);
            Some((tag, value))
        })
        .take(64)
        .collect()
}

/// Parse a shadow list (`box-shadow` / `text-shadow`).
fn parse_shadows(v: &str, em: f32, ctx: &ResolveContext, current: [u8; 4]) -> Vec<Shadow> {
    if v.trim().eq_ignore_ascii_case("none") {
        return Vec::new();
    }
    split_top_level(v, ',')
        .iter()
        .take(16)
        .filter_map(|part| {
            let mut lengths: Vec<f32> = Vec::new();
            let mut color = current;
            let mut inset = false;
            for token in split_value_tokens(part.trim()) {
                let t = ascii_lower(&token);
                if t == "inset" {
                    inset = true;
                } else if let Some(px) = parse_length(&t, em, ctx) {
                    if t.chars()
                        .next()
                        .is_some_and(|c| c.is_ascii_digit() || c == '-' || c == '.')
                        || t.starts_with("calc(")
                    {
                        lengths.push(px);
                        continue;
                    }
                    if let Some(c) = parse_color(&t) {
                        color = c;
                    }
                } else if let Some(c) = parse_color(&t) {
                    color = c;
                }
            }
            if lengths.len() < 2 {
                return None;
            }
            Some(Shadow {
                dx: lengths[0].clamp(-10_000.0, 10_000.0),
                dy: lengths[1].clamp(-10_000.0, 10_000.0),
                blur: lengths.get(2).copied().unwrap_or(0.0).clamp(0.0, 1000.0),
                spread: lengths
                    .get(3)
                    .copied()
                    .unwrap_or(0.0)
                    .clamp(-1000.0, 1000.0),
                color: color.into(),
                inset,
            })
        })
        .collect()
}

/// 1 つのグラデーションの色の止まりの上限。手で書くグラデーションはまず超えない。
pub(crate) const MAX_GRADIENT_STOPS: usize = 1024;

/// Parse a gradient function value, when the value contains one.
fn parse_gradient(v: &str, em: f32, ctx: &ResolveContext) -> Option<Gradient> {
    // 勾配の無い値（`url()` など）では、`image-set()` を探す手間を足さない。
    let found = parse_layer_gradient(v, em, ctx)?;
    if !ascii_lower(v).contains("image-set(") {
        return Some(found);
    }
    // `image-set()` の中の勾配は候補なので、その層では描かない。
    split_top_level(v, ',')
        .iter()
        .filter(|layer| !image_set::holds_gradient(layer))
        .find_map(|layer| parse_layer_gradient(layer.trim_start(), em, ctx))
}

fn parse_layer_gradient(v: &str, em: f32, ctx: &ResolveContext) -> Option<Gradient> {
    let lower = ascii_lower(v);
    let (kind_name, start) = [
        "repeating-linear-gradient(",
        "repeating-radial-gradient(",
        "repeating-conic-gradient(",
        "linear-gradient(",
        "radial-gradient(",
        "conic-gradient(",
    ]
    .iter()
    .find_map(|name| lower.find(name).map(|pos| (*name, pos)))?;
    let repeating = kind_name.starts_with("repeating-");
    let inner_start = start + kind_name.len();
    let mut depth = 1i32;
    let mut end = None;
    for (i, c) in v[inner_start..].char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    end = Some(inner_start + i);
                    break;
                }
            }
            _ => {}
        }
    }
    let inner = &v[inner_start..end?];
    let parts = split_top_level(inner, ',');
    let mut kind = if kind_name.contains("linear") {
        GradientKind::Linear { angle_deg: 180.0 }
    } else if kind_name.contains("radial") {
        GradientKind::Radial {
            cx: 0.5,
            cy: 0.5,
            radius: 0.71,
        }
    } else {
        GradientKind::Conic {
            cx: 0.5,
            cy: 0.5,
            from_deg: 0.0,
        }
    };
    let mut center_px = (0.0, 0.0);
    let mut stops: Vec<(Option<f32>, [u8; 4])> = Vec::new();
    for (index, part) in parts.iter().enumerate() {
        let part = part.trim();
        let part_lower = ascii_lower(part);
        if index == 0 {
            // Direction / shape preamble.
            let mut consumed = false;
            if let Some(dir) = part_lower.strip_prefix("to ") {
                let angle = match dir.trim() {
                    "top" => 0.0,
                    "right" => 90.0,
                    "bottom" => 180.0,
                    "left" => 270.0,
                    "top right" | "right top" => 45.0,
                    "bottom right" | "right bottom" => 135.0,
                    "bottom left" | "left bottom" => 225.0,
                    "top left" | "left top" => 315.0,
                    _ => 180.0,
                };
                kind = GradientKind::Linear { angle_deg: angle };
                consumed = true;
            } else if part_lower.starts_with("from ") || part_lower.contains(" at ") {
                // conic: from <angle> at <pos>; radial: <shape> at <pos>
                let mut from_deg = 0.0f32;
                let mut center = (0.5f32, 0.5f32);
                if let Some(from_part) = part_lower.strip_prefix("from ") {
                    let angle_token = from_part.split_whitespace().next().unwrap_or("0");
                    from_deg = parse_angle(angle_token).unwrap_or(0.0);
                }
                if let Some(at_pos) = part_lower.find(" at ") {
                    let at = parse_position(&part_lower[at_pos + 4..], em, ctx, true)?;
                    center = (at.fx, at.fy);
                    center_px = (at.px, at.py);
                }
                kind = if kind_name.contains("conic") {
                    GradientKind::Conic {
                        cx: center.0,
                        cy: center.1,
                        from_deg,
                    }
                } else {
                    GradientKind::Radial {
                        cx: center.0,
                        cy: center.1,
                        radius: 0.71,
                    }
                };
                consumed = true;
            } else if matches!(
                part_lower.split_whitespace().next().unwrap_or(""),
                "circle"
                    | "ellipse"
                    | "closest-side"
                    | "closest-corner"
                    | "farthest-side"
                    | "farthest-corner"
            ) {
                consumed = true;
            } else if let Some(angle) = parse_angle(&part_lower) {
                if part_lower.ends_with("deg")
                    || part_lower.ends_with("grad")
                    || part_lower.ends_with("rad")
                    || part_lower.ends_with("turn")
                {
                    kind = GradientKind::Linear { angle_deg: angle };
                    consumed = true;
                }
            }
            if consumed {
                continue;
            }
        }
        // Colour stop: colour [position [position]].
        let tokens = split_value_tokens(part);
        if tokens.is_empty() {
            continue;
        }
        // Colour may be a function spanning one token, or a
        // named/hex token. A bare position is a colour hint.
        if let Some(color) = parse_color(&tokens[0]) {
            let positions: Vec<f32> = tokens[1..]
                .iter()
                .filter_map(|t| {
                    if let Some(pct) = t.strip_suffix('%') {
                        pct.parse::<f32>().ok().map(|n| n / 100.0)
                    } else {
                        parse_length(t, em, ctx).map(|px| px / ctx.page_width.max(1.0))
                    }
                })
                .collect();
            if positions.is_empty() {
                stops.push((None, color));
            } else {
                for pos in positions.into_iter().take(2) {
                    stops.push((Some(pos), color));
                }
            }
        }
    }
    if stops.is_empty() {
        return None;
    }
    // Fill in missing stop positions evenly (CSS rules).
    let n = stops.len();
    if stops[0].0.is_none() {
        stops[0].0 = Some(0.0);
    }
    if stops[n - 1].0.is_none() {
        stops[n - 1].0 = Some(1.0);
    }
    let mut i = 0;
    while i < n {
        if stops[i].0.is_none() {
            let start = i - 1;
            let mut j = i;
            while j < n && stops[j].0.is_none() {
                j += 1;
            }
            let (p0, p1) = (stops[start].0.unwrap_or(0.0), stops[j].0.unwrap_or(1.0));
            for (k, stop) in stops.iter_mut().enumerate().take(j).skip(i) {
                stop.0 = Some(p0 + (p1 - p0) * (k - start) as f32 / (j - start) as f32);
            }
            i = j;
        } else {
            i += 1;
        }
    }
    // Positions are non-decreasing.
    let mut last = f32::MIN;
    let mut stops: Vec<(f32, Color)> = stops
        .into_iter()
        .map(|(pos, color)| {
            let pos = pos.unwrap_or(0.0).max(last);
            last = pos;
            (pos, Color::from(color))
        })
        .collect();
    // 上限を超えた分は、終わりの色を残して間を切る。間引くと絵が変わらないとは言えないので、切って
    // 知らせる。
    let cut = stops.len() > MAX_GRADIENT_STOPS;
    if cut {
        let end = stops[stops.len() - 1];
        stops.truncate(MAX_GRADIENT_STOPS - 1);
        stops.push(end);
    }
    Some(Gradient {
        kind,
        stops,
        repeating,
        cut,
        center_px,
    })
}

/// CSS の位置の値（`background-position` など）。横と縦を、残りの長さに対する割合と、
/// それに足す長さ（px）で持つ。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct BoxPosition {
    pub(crate) fx: f32,
    pub(crate) fy: f32,
    pub(crate) px: f32,
    pub(crate) py: f32,
}

impl BoxPosition {
    pub(crate) const CENTER: Self = Self::fractions(0.5, 0.5);
    pub(crate) const TOP_LEFT: Self = Self::fractions(0.0, 0.0);

    const fn fractions(fx: f32, fy: f32) -> Self {
        Self {
            fx,
            fy,
            px: 0.0,
            py: 0.0,
        }
    }
}

/// 位置の値の字句。`Value` は（割合, 長さ）。
#[derive(Debug, Clone, Copy, PartialEq)]
enum PositionToken {
    Left,
    Right,
    Top,
    Bottom,
    Center,
    Value(f32, f32),
}

fn position_token(t: &str, em: f32, ctx: &ResolveContext) -> Option<PositionToken> {
    Some(match t {
        "left" => PositionToken::Left,
        "right" => PositionToken::Right,
        "top" => PositionToken::Top,
        "bottom" => PositionToken::Bottom,
        "center" => PositionToken::Center,
        _ => {
            // 単位の無い数は 0 だけ。割合の混ざる `min()` などは、一次式にならないので読まない。
            if t.parse::<f32>().is_ok_and(|n| n != 0.0)
                || (t.contains('%') && ["min(", "max(", "clamp("].iter().any(|f| t.contains(f)))
            {
                return None;
            }
            // 式は割合の一次式なので、基準を 0 と 100 にした値から、長さと割合を分ける。
            let px = parse_length_pct(t, em, ctx, 0.0)?;
            let at_hundred = parse_length_pct(t, em, ctx, 100.0)?;
            PositionToken::Value((at_hundred - px) / 100.0, px)
        }
    })
}

/// `<position>` を読む。`edge_offsets` は「right 10px bottom 20px」の形（3 つか 4 つの値）も
/// 読むか。読めない値は `None`（呼んだ側は宣言ごと捨てる）。
fn parse_position(
    v: &str,
    em: f32,
    ctx: &ResolveContext,
    edge_offsets: bool,
) -> Option<BoxPosition> {
    use PositionToken::{Bottom, Center, Left, Right, Top, Value};
    let tokens = split_value_tokens(&ascii_lower(v.trim()))
        .iter()
        .map(|t| position_token(t, em, ctx))
        .collect::<Option<Vec<_>>>()?;
    let center = (0.5, 0.0);
    let horizontal = |t| match t {
        Left => Some((0.0, 0.0)),
        Right => Some((1.0, 0.0)),
        Center => Some(center),
        Value(f, px) => Some((f, px)),
        Top | Bottom => None,
    };
    let vertical = |t| match t {
        Top => Some((0.0, 0.0)),
        Bottom => Some((1.0, 0.0)),
        Center => Some(center),
        Value(f, px) => Some((f, px)),
        Left | Right => None,
    };
    let (x, y) = match tokens[..] {
        [one @ (Top | Bottom)] => (center, vertical(one)?),
        [one] => (horizontal(one)?, center),
        [a, b] => {
            // キーワードだけなら、「top left」のように縦を先に書ける。
            let swapped = matches!(
                (a, b),
                (Top | Bottom, Left | Right | Center) | (Center, Left | Right)
            );
            let (a, b) = if swapped { (b, a) } else { (a, b) };
            (horizontal(a)?, vertical(b)?)
        }
        [_, _, _] | [_, _, _, _] if edge_offsets => {
            // キーワードと、その辺からの距離の組を 2 つ。
            let mut groups: Vec<(PositionToken, Option<(f32, f32)>)> = Vec::new();
            for token in tokens {
                if let Value(f, px) = token {
                    let last = groups.last_mut()?;
                    if last.1.is_some() || last.0 == Center {
                        return None;
                    }
                    last.1 = Some((f, px));
                } else {
                    groups.push((token, None));
                }
            }
            let [a, b] = groups[..] else {
                return None;
            };
            let swapped = matches!(a.0, Top | Bottom) || matches!(b.0, Left | Right);
            let (h, v) = if swapped { (b, a) } else { (a, b) };
            let from_edge = |(edge, offset): (PositionToken, Option<(f32, f32)>), near, far| {
                let (f, px) = offset.unwrap_or_default();
                if edge == near {
                    Some((f, px))
                } else if edge == far {
                    Some((1.0 - f, -px))
                } else {
                    (edge == Center).then_some(center)
                }
            };
            (from_edge(h, Left, Right)?, from_edge(v, Top, Bottom)?)
        }
        _ => return None,
    };
    Some(BoxPosition {
        fx: x.0,
        fy: y.0,
        px: x.1,
        py: y.1,
    })
}

/// `transform-origin` を (横の割合, 縦の割合, 横の長さ, 縦の長さ) にする。3 つ目の値（z の長さ）は
/// 読み飛ばす。
fn parse_transform_origin(v: &str, em: f32, ctx: &ResolveContext) -> Option<(f32, f32, f32, f32)> {
    let mut tokens = split_value_tokens(v.trim());
    if tokens.len() == 3 {
        let z = tokens.pop()?;
        if z.contains('%') {
            return None;
        }
        parse_length(&z, em, ctx)?;
    }
    let p = parse_position(&tokens.join(" "), em, ctx, false)?;
    Some((p.fx, p.fy, p.px, p.py))
}

/// 中心の位置の 1 方向を、切り抜きの座標にする。割合と長さの両方があるときは、座標は割合で持ち、
/// 長さを 2 つ目に返す。
fn clip_center(fraction: f32, px: f32) -> (ClipCoord, f32) {
    let coord = |value, percent| ClipCoord { value, percent };
    if fraction == 0.0 && px != 0.0 {
        (coord(px, false), 0.0)
    } else {
        (coord(fraction * 100.0, true), px)
    }
}
/// Parse a `transform` function list.
fn parse_transform(v: &str, em: f32, ctx: &ResolveContext) -> Vec<TransformFn> {
    if v.trim().eq_ignore_ascii_case("none") {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut rest = v.trim();
    while let Some(open) = rest.find('(') {
        let name = rest[..open].trim().to_ascii_lowercase();
        let name = name
            .rsplit(char::is_whitespace)
            .next()
            .unwrap_or("")
            .to_string();
        let Some(close) = rest[open..].find(')') else {
            break;
        };
        let arg = &rest[open + 1..open + close];
        rest = &rest[open + close + 1..];
        let args: Vec<String> = split_top_level(arg, ',')
            .into_iter()
            .flat_map(|part| split_value_tokens(&part))
            .collect();
        let length = |t: Option<&String>| -> (f32, f32) {
            // (px, percent)
            match t {
                Some(t) if t.ends_with('%') => (
                    0.0,
                    t.strip_suffix('%')
                        .and_then(|n| n.parse::<f32>().ok())
                        .unwrap_or(0.0),
                ),
                Some(t) => (parse_length(t, em, ctx).unwrap_or(0.0), 0.0),
                None => (0.0, 0.0),
            }
        };
        let number = |t: Option<&String>| -> f32 {
            t.and_then(|t| parse_percent_or_number(t)).unwrap_or(0.0)
        };
        let angle = |t: Option<&String>| -> f32 { t.and_then(|t| parse_angle(t)).unwrap_or(0.0) };
        match name.as_str() {
            "translate" => {
                let (x, xp) = length(args.first());
                let (y, yp) = length(args.get(1));
                out.push(TransformFn::Translate(x, xp, y, yp));
            }
            "translatex" => {
                let (x, xp) = length(args.first());
                out.push(TransformFn::Translate(x, xp, 0.0, 0.0));
            }
            "translatey" => {
                let (y, yp) = length(args.first());
                out.push(TransformFn::Translate(0.0, 0.0, y, yp));
            }
            "translate3d" => {
                let (x, xp) = length(args.first());
                let (y, yp) = length(args.get(1));
                out.push(TransformFn::Translate(x, xp, y, yp));
            }
            "rotate" | "rotatez" => out.push(TransformFn::Rotate(angle(args.first()))),
            "scale" => {
                let sx = number(args.first());
                let sy = if args.len() > 1 {
                    number(args.get(1))
                } else {
                    sx
                };
                out.push(TransformFn::Scale(sx, sy));
            }
            "scalex" => out.push(TransformFn::Scale(number(args.first()), 1.0)),
            "scaley" => out.push(TransformFn::Scale(1.0, number(args.first()))),
            "scale3d" => out.push(TransformFn::Scale(
                number(args.first()),
                number(args.get(1)),
            )),
            "skew" => out.push(TransformFn::Skew(angle(args.first()), angle(args.get(1)))),
            "skewx" => out.push(TransformFn::Skew(angle(args.first()), 0.0)),
            "skewy" => out.push(TransformFn::Skew(0.0, angle(args.first()))),
            "matrix" if args.len() >= 6 => {
                let mut m = [0.0f32; 6];
                for (i, slot) in m.iter_mut().enumerate() {
                    *slot = number(args.get(i));
                }
                out.push(TransformFn::Matrix(m));
            }
            // 3D functions projected orthographically to 2D:
            // rotateX foreshortens Y, rotateY foreshortens X.
            "rotatex" => {
                let c = angle(args.first()).to_radians().cos();
                out.push(TransformFn::Scale(1.0, c));
            }
            "rotatey" => {
                let c = angle(args.first()).to_radians().cos();
                out.push(TransformFn::Scale(c, 1.0));
            }
            "rotate3d" => {
                let (x, y, z) = (
                    number(args.first()),
                    number(args.get(1)),
                    number(args.get(2)),
                );
                let a = angle(args.get(3));
                let len = (x * x + y * y + z * z).sqrt().max(1e-6);
                let (x, y, z) = (x / len, y / len, z / len);
                if z.abs() > 0.9 {
                    out.push(TransformFn::Rotate(a * z.signum()));
                } else {
                    let c = a.to_radians().cos();
                    out.push(TransformFn::Scale(
                        1.0 - y.abs() * (1.0 - c),
                        1.0 - x.abs() * (1.0 - c),
                    ));
                }
            }
            "matrix3d" if args.len() >= 16 => {
                // Column-major; keep the 2D part (a, b, c, d,
                // e, f) = (m0, m1, m4, m5, m12, m13).
                let n = |i: usize| number(args.get(i));
                out.push(TransformFn::Matrix([n(0), n(1), n(4), n(5), n(12), n(13)]));
            }
            // No orthographic effect.
            "perspective" | "translatez" | "scalez" => {}
            _ => {}
        }
        if out.len() >= 32 {
            break;
        }
    }
    out
}

/// Parse a `filter` / `backdrop-filter` function list.
fn parse_filter(v: &str, em: f32, ctx: &ResolveContext, current: [u8; 4]) -> Vec<FilterFn> {
    if v.trim().eq_ignore_ascii_case("none") {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut rest = v.trim();
    while let Some(open) = rest.find('(') {
        let name = rest[..open]
            .trim()
            .rsplit(char::is_whitespace)
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        // Balanced close (drop-shadow contains no parens, but
        // colour functions inside it do).
        let mut depth = 1i32;
        let mut close = None;
        for (i, c) in rest[open + 1..].char_indices() {
            match c {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        close = Some(open + 1 + i);
                        break;
                    }
                }
                _ => {}
            }
        }
        let Some(close) = close else { break };
        let arg = rest[open + 1..close].trim().to_string();
        rest = &rest[close + 1..];
        let amount = |default: f32| parse_percent_or_number(&arg).unwrap_or(default);
        match name.as_str() {
            "blur" => out.push(FilterFn::Blur(
                parse_length(&arg, em, ctx).unwrap_or(0.0).clamp(0.0, 200.0),
            )),
            "brightness" => out.push(FilterFn::Brightness(amount(1.0).clamp(0.0, 10.0))),
            "contrast" => out.push(FilterFn::Contrast(amount(1.0).clamp(0.0, 10.0))),
            "grayscale" => out.push(FilterFn::Grayscale(amount(1.0).clamp(0.0, 1.0))),
            "sepia" => out.push(FilterFn::Sepia(amount(1.0).clamp(0.0, 1.0))),
            "saturate" => out.push(FilterFn::Saturate(amount(1.0).clamp(0.0, 10.0))),
            "hue-rotate" => out.push(FilterFn::HueRotate(parse_angle(&arg).unwrap_or(0.0))),
            "invert" => out.push(FilterFn::Invert(amount(1.0).clamp(0.0, 1.0))),
            "opacity" => out.push(FilterFn::Opacity(amount(1.0).clamp(0.0, 1.0))),
            "drop-shadow" => {
                if let Some(shadow) = parse_shadows(&arg, em, ctx, current).into_iter().next() {
                    out.push(FilterFn::DropShadow(shadow));
                }
            }
            _ => {}
        }
        if out.len() >= 32 {
            break;
        }
    }
    out
}

/// 値の 1 枚目（コンマの前）の、括弧と引用符の外の語。
fn first_layer_words(v: &str) -> impl Iterator<Item = &str> {
    let (mut depth, mut quote) = (0usize, None);
    let mut start = 0;
    let mut words = Vec::new();
    for (i, c) in v.char_indices() {
        match (quote, c) {
            (Some(q), _) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '(') => depth += 1,
            (None, ')') => depth = depth.saturating_sub(1),
            (None, ',') if depth == 0 => {
                words.push(&v[start..i]);
                start = v.len();
                break;
            }
            (None, c) if depth == 0 && c.is_ascii_whitespace() => {
                words.push(&v[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    words.push(&v[start..]);
    words.into_iter().filter(|w| !w.is_empty())
}

/// Parse `clip-path` basic shapes.
fn parse_clip_path(
    v: &str,
    em: f32,
    ctx: &ResolveContext,
    // 円と楕円の中心が割合と長さの両方のときの、長さ。
    center_px: &mut (f32, f32),
) -> Option<ClipPath> {
    let v = ascii_lower(v.trim());
    let coord = |t: &str| -> ClipCoord {
        if let Some(pct) = t.strip_suffix('%') {
            ClipCoord {
                value: pct.parse().unwrap_or(0.0),
                percent: true,
            }
        } else {
            ClipCoord {
                value: parse_length(t, em, ctx).unwrap_or(0.0),
                percent: false,
            }
        }
    };
    let inner = |name: &str| -> Option<String> {
        v.strip_prefix(name)
            .and_then(|s| s.strip_prefix('('))
            .and_then(|s| s.strip_suffix(')'))
            .map(|s| s.to_string())
    };
    if let Some(arg) = inner("inset") {
        // 角の丸みは、4 隅と縦横で同じ長さだけを読む。
        let (sides_part, radius) = match arg.split_once(" round ") {
            Some((sides, radius)) => {
                let mut values = radius.split(|c: char| c == '/' || c.is_ascii_whitespace());
                let first = values.by_ref().find(|t| !t.is_empty()).unwrap_or("0");
                let same = values.all(|t| t.is_empty() || t == first);
                let length = (same && !first.ends_with('%'))
                    .then(|| parse_length(first, em, ctx))
                    .flatten();
                (sides.to_string(), length.unwrap_or(0.0).max(0.0))
            }
            None => (arg.clone(), 0.0),
        };
        let vals: Vec<ClipCoord> = sides_part.split_whitespace().map(coord).collect();
        let sides = match vals.len() {
            1 => [vals[0]; 4],
            2 => [vals[0], vals[1], vals[0], vals[1]],
            3 => [vals[0], vals[1], vals[2], vals[1]],
            4.. => [vals[0], vals[1], vals[2], vals[3]],
            _ => return None,
        };
        return Some(ClipPath::Inset {
            top: sides[0],
            right: sides[1],
            bottom: sides[2],
            left: sides[3],
            radius,
        });
    }
    if let Some(arg) = inner("circle") {
        let (radius_part, center) = match arg.split_once(" at ") {
            Some((r, c)) => (r.trim().to_string(), parse_position(c, em, ctx, true)?),
            None => (arg.trim().to_string(), BoxPosition::CENTER),
        };
        let (cx, px) = clip_center(center.fx, center.px);
        let (cy, py) = clip_center(center.fy, center.py);
        *center_px = (px, py);
        let radius = if radius_part.is_empty()
            || matches!(
                radius_part.as_str(),
                "closest-side" | "farthest-side" | "closest-corner" | "farthest-corner"
            ) {
            ClipCoord {
                value: 50.0,
                percent: true,
            }
        } else {
            coord(radius_part.split_whitespace().next().unwrap_or("50%"))
        };
        return Some(ClipPath::Circle { radius, cx, cy });
    }
    if let Some(arg) = inner("ellipse") {
        let (radii_part, center) = match arg.split_once(" at ") {
            Some((r, c)) => (r.trim().to_string(), parse_position(c, em, ctx, true)?),
            None => (arg.trim().to_string(), BoxPosition::CENTER),
        };
        let radii: Vec<ClipCoord> = radii_part.split_whitespace().map(coord).collect();
        if radii.len() < 2 {
            return None;
        }
        let (cx, px) = clip_center(center.fx, center.px);
        let (cy, py) = clip_center(center.fy, center.py);
        *center_px = (px, py);
        return Some(ClipPath::Ellipse {
            rx: radii[0],
            ry: radii[1],
            cx,
            cy,
        });
    }
    if let Some(arg) = inner("polygon") {
        let parts = split_top_level(&arg, ',');
        let even_odd = parts
            .first()
            .is_some_and(|rule| rule.trim().eq_ignore_ascii_case("evenodd"));
        let points: Vec<(ClipCoord, ClipCoord)> = parts
            .iter()
            .filter_map(|pair| {
                let coords: Vec<&str> = pair.split_whitespace().collect();
                if coords.len() >= 2 {
                    Some((coord(coords[0]), coord(coords[1])))
                } else {
                    None
                }
            })
            .take(256)
            .collect();
        if points.len() >= 3 {
            return Some(if even_odd {
                ClipPath::EvenOddPolygon(points)
            } else {
                ClipPath::Polygon(points)
            });
        }
        return None;
    }
    if let Some(arg) = inner("rect") {
        // rect(top right bottom left)
        let vals: Vec<ClipCoord> = arg.split_whitespace().map(coord).collect();
        if vals.len() >= 4 {
            return Some(ClipPath::Inset {
                top: vals[0],
                right: vals[1],
                bottom: vals[2],
                left: vals[3],
                radius: 0.0,
            });
        }
    }
    // url(...) references and margin-box keywords: no clip.
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::html::ElemRef;

    #[test]
    fn only_rules_of_the_book_and_the_reader_say_a_table_may_be_named() {
        let named = |css: &str| StyleSheet::parse_with_ua(css, false).selector_relations();
        assert!(!named("p { color: red }").table_display);
        assert!(named(".a { display: table }").table_display);
        assert!(named(".a { display: var(--d) }").table_display);
    }

    #[test]
    fn what_a_single_rule_leaves_out_is_told() {
        let selectors = |n: usize| format!("{} {{ color: red }}", vec!["p"; n].join(","));
        let parts = |n: usize| format!("{} {{ color: red }}", vec!["p"; n].join(" "));
        let in_is = |n: usize| format!(":is({}) {{ color: red }}", vec!["p"; n].join(","));
        let nested = |n: usize| {
            let selector = "p:is(".repeat(n) + "p" + &")".repeat(n);
            format!("{selector} {{ color: red }}")
        };
        let inside = |n: usize| format!("div {{ {} }}", selectors(n));
        let decls = |n: usize| format!("p {{ {} }}", "color: red; ".repeat(n));
        type Sheet<'a> = &'a dyn Fn(usize) -> String;
        let cases: [(&str, Sheet<'_>, usize); 6] = [
            ("selectors", &selectors, MAX_SELECTORS_PER_RULE),
            ("parts", &parts, MAX_SELECTOR_PARTS),
            ("in :is", &in_is, MAX_SELECTORS_PER_RULE),
            ("parentheses", &nested, MAX_SELECTOR_NESTING),
            ("nested rule", &inside, MAX_SELECTORS_PER_RULE),
            ("declarations", &decls, MAX_DECLS_PER_RULE),
        ];
        for (what, css, max) in cases {
            assert!(!StyleSheet::parse(&css(max)).left_out(), "{what} at {max}");
            assert!(
                StyleSheet::parse(&css(max + 1)).left_out(),
                "{what} past {max}"
            );
        }
    }

    /// 初期化の CSS は、80 個を超える要素を 1 つの規則に並べる。最後の要素まで効き、知らせも出ない。
    #[test]
    fn a_long_reset_list_reaches_its_last_element() {
        let names = "html,body,div,span,applet,object,iframe,h1,h2,h3,h4,h5,h6,p,blockquote,pre,a,\
                     abbr,acronym,address,big,cite,code,del,dfn,em,img,ins,kbd,q,s,samp,small,strike,\
                     strong,sub,sup,tt,var,b,u,i,center,dl,dt,dd,ol,ul,li,fieldset,form,label,legend,\
                     table,caption,tbody,tfoot,thead,tr,th,td,article,aside,canvas,details,embed,figure,\
                     figcaption,footer,header,hgroup,menu,nav,output,ruby,section,summary,time,mark,\
                     audio,video";
        assert!(names.split(',').count() > 80);
        let sheet = StyleSheet::parse(&format!("{names} {{ text-indent: 3em }}"));
        assert!(!sheet.left_out());
        let root = ComputedStyle::default();
        let style = sheet.resolve_path(&[elem("video", None)], &ctx());
        assert_ne!(style.text_indent, root.text_indent);
    }

    /// シートのセレクタの合計の上限を超えた規則は、知らせて外す。
    #[test]
    fn selectors_past_the_total_of_a_sheet_are_told() {
        let rule = format!(
            "{} {{ color: red }}",
            vec!["p"; MAX_SELECTORS_PER_RULE].join(",")
        );
        let fits = MAX_SELECTORS_PER_SHEET / MAX_SELECTORS_PER_RULE;
        assert!(!StyleSheet::parse(&rule.repeat(fits)).left_out());
        assert!(StyleSheet::parse(&rule.repeat(fits + 1)).left_out());
    }

    /// `inset()` の `round` は、4 隅と縦横で同じ長さのときだけ角を丸める。
    #[test]
    fn an_inset_rounds_only_equal_circular_corners() {
        let ctx = ctx();
        let radius = |v: &str| match parse_clip_path(v, 16.0, &ctx, &mut (0.0, 0.0)) {
            Some(ClipPath::Inset { radius, .. }) => radius,
            other => panic!("{v}: {other:?}"),
        };
        for v in [
            "inset(0 round 8px)",
            "inset(0 round 8px 8px 8px 8px)",
            "inset(0 round 8px / 8px)",
            "inset(0 round 8px/8px)",
        ] {
            assert_eq!(radius(v), 8.0, "{v}");
        }
        for v in [
            "inset(0 round 8px 0)",
            "inset(0 round 8px / 4px)",
            "inset(0 round 50%)",
            "inset(0 round -8px)",
        ] {
            assert_eq!(radius(v), 0.0, "{v}");
        }
    }

    fn elem(tag: &str, class: Option<&str>) -> ElemRef {
        let mut e = ElemRef::bare(tag);
        e.class = class.map(crate::html::Tag::from);
        e
    }

    /// 紙の版面の UA の指定は、同じ詳細度の既定の UA の指定より後に当たる。
    #[test]
    fn the_paper_sheet_wins_over_the_default_one() {
        let sheet = StyleSheet::parse_paper("");
        let ctx = ctx();
        for (tag, scale, margin) in [
            ("h1", 2.0, 0.67),
            ("h2", 1.5, 0.83),
            ("h3", 1.17, 1.0),
            ("h4", 1.0, 1.33),
            ("h5", 0.83, 1.67),
            ("h6", 0.67, 2.33),
        ] {
            let style = sheet.resolve_path(&[elem(tag, None)], &ctx);
            let size = ctx.root_font_size * scale;
            assert!((style.font_size - size).abs() < 0.01, "{tag}");
            let top = style.margin_top;
            assert!((top - size * margin).abs() < 0.01, "{tag}: {top}");
        }
    }

    fn ctx() -> ResolveContext<'static> {
        ResolveContext {
            root_font_size: 40.0,
            rem_font_size: 40.0,
            page_width: 1200.0,
            font_size_cap: 1200.0,
            page_height: 1600.0,
            line_height: 1.8,
            root_line_height: 1.8,
            abs_scale: 1.0,
            color_scheme: crate::ColorScheme::Light,
            match_work: None,
            media_answers: None,
            forced_vertical: None,
            setting_vertical: None,
            unmarked_vertical: false,
            turned: false,
        }
    }

    fn with_lang(tag: &str, attrs: &[(&str, &str)]) -> ElemRef {
        let mut e = elem(tag, None);
        e.set_attrs(
            attrs
                .iter()
                .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                .collect(),
        );
        e
    }

    /// `p:lang(ja)` が、この経路の `p` に当てはまるか。
    fn lang_matches(css_lang: &str, path: Vec<ElemRef>) -> bool {
        let css = StyleSheet::parse(&format!("p:lang({css_lang}) {{ color: red; }}"));
        css.resolve_path(&path, &ctx()).color == [255, 0, 0, 255]
    }

    #[test]
    fn lang_pseudo_class_follows_the_nearest_language() {
        let body = || with_lang("body", &[]);
        // 自分の言語。部分一致でなく、`ja-JP` は `ja` に合い、`jab` は合わない。
        assert!(lang_matches(
            "ja",
            vec![body(), with_lang("p", &[("lang", "ja")])]
        ));
        assert!(lang_matches(
            "ja",
            vec![body(), with_lang("p", &[("lang", "JA-jp")])]
        ));
        assert!(!lang_matches(
            "ja",
            vec![body(), with_lang("p", &[("lang", "jab")])]
        ));
        // 祖先の言語は引き継ぐ。
        assert!(lang_matches(
            "ko",
            vec![with_lang("body", &[("lang", "ko")]), with_lang("p", &[])]
        ));
        // いちばん近い言語が決める。内側が合わなければ、外側が合っていても合わない。
        assert!(!lang_matches(
            "ja",
            vec![
                with_lang("body", &[("lang", "ja")]),
                with_lang("p", &[("lang", "en")])
            ]
        ));
        assert!(lang_matches(
            "en",
            vec![
                with_lang("body", &[("lang", "ja")]),
                with_lang("p", &[("lang", "en")])
            ]
        ));
        // `xml:lang` を先に読む。
        assert!(lang_matches(
            "ja",
            vec![
                body(),
                with_lang("p", &[("lang", "en"), ("xml:lang", "ja")])
            ]
        ));
        assert!(!lang_matches(
            "en",
            vec![
                body(),
                with_lang("p", &[("lang", "en"), ("xml:lang", "ja")])
            ]
        ));
        // 空の値は言語が不明の印で、外側の言語にも、どの言語にも合わない。
        assert!(!lang_matches(
            "ja",
            vec![
                with_lang("body", &[("lang", "ja")]),
                with_lang("p", &[("lang", "")])
            ]
        ));
        // 言語がどこにも無ければ合わない。
        assert!(!lang_matches("ja", vec![body(), with_lang("p", &[])]));
    }

    #[test]
    fn specificity_and_descendant_selectors() {
        let css = StyleSheet::parse(
            "p { color: red; font-size: 1em; }
             .note p { color: blue; }
             p.lead { color: green; }
             #special { color: purple; }
             div > p { text-indent: 2em; }",
        );
        let path = vec![
            elem("body", None),
            elem("div", Some("note")),
            elem("p", None),
        ];
        let style = css.resolve_path(&path, &ctx());
        assert_eq!(style.color, [0, 0, 255, 255]);
        assert_eq!(style.text_indent, Some(80.0));

        let path = vec![elem("body", None), elem("p", Some("lead"))];
        assert_eq!(css.resolve_path(&path, &ctx()).color, [0, 128, 0, 255]);

        let mut p = elem("p", Some("lead"));
        p.id = Some("special".into());
        let path = vec![elem("body", None), p];
        assert_eq!(css.resolve_path(&path, &ctx()).color, [128, 0, 128, 255]);
    }

    #[test]
    fn selector_matching_stops_when_the_work_budget_is_spent() {
        let css = StyleSheet::parse("p { color: red; }");
        let path = vec![elem("body", None), elem("p", None)];
        // 上限なしでは当てはまる。
        assert_eq!(css.resolve_path(&path, &ctx()).color, [255, 0, 0, 255]);
        // 上限を使い切ったあとは、規則が当てはまらない（組版は残りの規則なしで進む）。
        let none = Cell::new(0);
        let with_none = ResolveContext {
            match_work: Some(&none),
            ..ctx()
        };
        assert_ne!(css.resolve_path(&path, &with_none).color, [255, 0, 0, 255]);
        // 十分な上限があれば当てはまる。上限はその組版の中だけのもの。
        let enough = Cell::new(1_000);
        let with_enough = ResolveContext {
            match_work: Some(&enough),
            ..ctx()
        };
        assert_eq!(
            css.resolve_path(&path, &with_enough).color,
            [255, 0, 0, 255]
        );
        assert_eq!(css.resolve_path(&path, &ctx()).color, [255, 0, 0, 255]);
    }

    #[test]
    fn many_empty_at_rules_are_skipped_in_linear_time() {
        crate::test_scaling::assert_not_quadratic("空の at 規則の数", 125_000, |n| {
            let css = format!("{}p {{ color: red; }}", "@a{}".repeat(n));
            let start = crate::test_scaling::Stopwatch::start();
            let sheet = StyleSheet::parse(&css);
            let took = start.elapsed();
            let path = vec![elem("body", None), elem("p", None)];
            assert_eq!(sheet.resolve_path(&path, &ctx()).color, [255, 0, 0, 255]);
            took
        });
    }

    #[test]
    fn at_rules_with_a_semicolon_or_a_block_are_read_as_before() {
        let css = StyleSheet::parse(
            "@charset \"utf-8\"; @namespace x url(http://example.com/x); @layer a, b; \
             @media screen { p { color: blue; } } p { font-size: 2em; }",
        );
        let path = vec![elem("body", None), elem("p", None)];
        let style = css.resolve_path(&path, &ctx());
        assert_eq!(style.color, [0, 0, 255, 255]);
        assert_eq!(style.font_size, 80.0);
    }

    #[test]
    fn nth_child_of_counts_only_the_siblings_that_match() {
        let css = StyleSheet::parse(
            "p:nth-child(2 of .a) { color: red; }
             p:nth-last-child(1 of .a) { color: blue; }
             p:nth-child(odd of :not(.a)) { color: green; }
             p:nth-child(2 of .a + p) { text-indent: 1em; }",
        );
        let parsed = crate::html::parse_chapter(
            "<html><body><p class=\"a\">1</p><p>2</p><p class=\"a\">3</p>\
             <p class=\"a\">4</p><p>5</p><p class=\"a\">6</p></body></html>",
            "c.xhtml",
        );
        let colors: Vec<[u8; 4]> = parsed
            .blocks
            .iter()
            .map(|b| {
                css.resolve_path_refs(&parsed.elems.chain(b.elem).refs(), &ctx())
                    .color
            })
            .collect();
        let default = css.resolve_path(&[elem("body", None)], &ctx()).color;
        let (red, blue, green) = ([255, 0, 0, 255], [0, 0, 255, 255], [0, 128, 0, 255]);
        assert_eq!(
            colors,
            vec![default, green, red, default, default, blue],
            "1 番目の .a・2 番目の .a（赤）・3 番目の .a・最後の .a（青）、.a でない 1 番目（緑）"
        );
    }

    /// `of S` 付きの `:nth-child` の規則を `rules` 個、兄弟が `siblings` 個の章に当てて、
    /// 複合セレクタを試した回数を返す。`last_only` なら最後の段落だけ、でなければ全部の段落を調べる。
    /// 回数は 1 章の照合の上限の残りから数えるので、時間には頼らない。
    fn nth_of_match_work(rules: usize, siblings: usize, last_only: bool) -> u64 {
        let css = StyleSheet::parse(&"p:nth-child(2n+1 of .a){color:red}".repeat(rules));
        let body = "<p class=\"a\">x</p>".repeat(siblings);
        let parsed =
            crate::html::parse_chapter(&format!("<html><body>{body}</body></html>"), "c.xhtml");
        assert_eq!(parsed.blocks.len(), siblings);
        const LIMIT: u64 = u64::MAX / 2;
        let left = Cell::new(LIMIT);
        let ctx = ResolveContext {
            match_work: Some(&left),
            ..ctx()
        };
        let blocks = if last_only {
            &parsed.blocks[siblings - 1..]
        } else {
            &parsed.blocks[..]
        };
        for block in blocks {
            css.resolve_path_refs(&parsed.elems.chain(block.elem).refs(), &ctx);
        }
        LIMIT - left.get()
    }

    #[test]
    fn reading_a_long_value_counts_as_more_match_work() {
        let css = StyleSheet::parse(".a{color:red} [title*=a]{color:red}");
        let spent = |len: usize| {
            let parsed = crate::html::parse_chapter(
                &format!(
                    "<html><body><p class=\"a {0}\" title=\"{0}\">x</p></body></html>",
                    "b".repeat(len)
                ),
                "c.xhtml",
            );
            const LIMIT: u64 = 1_000_000;
            let left = Cell::new(LIMIT);
            let ctx = ResolveContext {
                match_work: Some(&left),
                ..ctx()
            };
            let block = &parsed.blocks[0];
            css.resolve_path_refs(&parsed.elems.chain(block.elem).refs(), &ctx);
            LIMIT - left.get()
        };
        // ふつうの長さの値は数を変えない。長い値は、読んだ長さの分だけ増える。
        assert_eq!(spent(10), spent(60));
        assert!(
            spent(8_000) >= spent(60) + 2 * (8_000 / 64),
            "{}",
            spent(8_000)
        );
    }

    #[test]
    fn nth_child_of_work_grows_linearly_with_the_siblings() {
        // 1 つの段落の照合は、自分と前の兄弟を 1 回ずつ S に当てはめるだけで済む。
        // 兄弟ごとに前の兄弟の一覧を作り直すと、1 回の照合が兄弟の数の 2 乗になる。
        // 最後の段落の 1 規則ぶんは、兄弟が 1 つ増えるごとにちょうど 1 回増える。
        // （前の兄弟の一覧は 64 個までなので、それより少ない数で数える。）
        let work = |siblings| nth_of_match_work(1, siblings, true);
        let (w10, w20, w40) = (work(10), work(20), work(40));
        assert_eq!(w20 - w10, 10, "兄弟 10→20 で {w10}→{w20} 回");
        assert_eq!(w40 - w20, 20, "兄弟 20→40 で {w20}→{w40} 回");
        assert!(w10 < 10 + 20, "兄弟 10 で {w10} 回");
    }

    #[test]
    fn nth_child_of_work_grows_linearly_with_the_rules_and_stays_under_the_cap() {
        let work = |rules| nth_of_match_work(rules, 40, false);
        let (r100, r200, r300) = (work(100), work(200), work(300));
        assert_eq!(
            r200 - r100,
            r300 - r200,
            "規則が 100 増えるごとに同じだけ増える（{r100} {r200} {r300}）"
        );
        // 規則 300・兄弟 150 の章（時間で見ていたテストと同じ入力）は、
        // 規則・段落・前の兄弟（64 個まで）の積を超えず、上限の 5,000 万回に届かない。
        let all = nth_of_match_work(300, 150, false);
        assert!(all <= 300 * 150 * (64 + 10), "{all} 回");
        assert!(all < MAX_MATCH_WORK_PER_CHAPTER / 4, "{all} 回");
    }

    #[test]
    fn text_combine_values_in_every_spelling() {
        let resolve = |css: &str| {
            let css = StyleSheet::parse(css);
            let style = css.resolve_path(&[elem("body", None), elem("p", None)], &ctx());
            (style.text_combine_upright, style.text_combine_max_digits)
        };
        for value in [
            "text-combine-upright: all",
            "-epub-text-combine: horizontal",
            "-webkit-text-combine: horizontal",
            "-epub-text-combine-horizontal: all",
            "text-combine-upright: all; -epub-text-combine: horizontal",
            "-epub-text-combine: horizontal; text-combine-upright: all",
            "-epub-text-combine: HORIZONTAL !important",
            "-epub-text-combine: horizontal 2",
            "-epub-text-combine: horizontal 4",
            "-webkit-text-combine: horizontal 2",
            "-epub-text-combine: horizontal  10",
        ] {
            assert_eq!(
                resolve(&format!("p {{ {value} }}")),
                (true, None),
                "{value}"
            );
        }
        for value in [
            "-epub-text-combine: none",
            "-webkit-text-combine: none",
            "text-combine-upright: none",
            "text-combine-upright: all; -epub-text-combine: none",
            "text-combine-upright: sideways",
            // `horizontal` は、接頭辞のない書き方では読まない。
            "text-combine-upright: horizontal",
            "text-combine-upright: horizontal 2",
            "text-combine: horizontal",
            "-epub-text-combine: horizontal x",
            "-epub-text-combine: horizontal -1",
            "-epub-text-combine: horizontal 2.5",
            "-epub-text-combine: horizontal 2 3",
            "-epub-text-combine: none 2",
        ] {
            assert_eq!(
                resolve(&format!("p {{ {value} }}")),
                (false, None),
                "{value}"
            );
        }
        for (value, digits) in [
            ("text-combine-upright: digits 2", 2),
            ("text-combine-upright: digits 3", 3),
            ("text-combine-upright: digits 4", 4),
            ("text-combine-upright: digits", 2),
            ("text-combine-upright: digits 9", 4),
            ("text-combine-upright: digits 1", 2),
            (
                "-epub-text-combine: horizontal; text-combine-upright: digits 3",
                3,
            ),
        ] {
            assert_eq!(
                resolve(&format!("p {{ {value} }}")),
                (true, Some(digits)),
                "{value}"
            );
        }
        // あとの `all` は、前の `digits N` の桁数の制限を外す。
        assert_eq!(
            resolve("p { text-combine-upright: digits 3; -epub-text-combine: horizontal }"),
            (true, None)
        );
    }

    #[test]
    fn inheritance_and_relative_units() {
        let css = StyleSheet::parse(
            "body { font-size: 0.9em; color: #333; line-height: 1.7; }
             div { font-size: 2em; }
             p { font-size: 50%; text-indent: 1rem; }",
        );
        let path = vec![elem("body", None), elem("div", None), elem("p", None)];
        let style = css.resolve_path(&path, &ctx());
        // 40 * 0.9 * 2 * 0.5 = 36
        assert_eq!(style.font_size, 36.0);
        assert_eq!(style.color, [51, 51, 51, 255]);
        assert_eq!(style.line_height, Some(LineHeight::Number(1.7)));
        assert_eq!(style.text_indent, Some(40.0));
    }

    #[test]
    fn important_and_inline_style() {
        let css = StyleSheet::parse("p { color: red !important; } .x { color: blue; }");
        let mut p = elem("p", Some("x"));
        p.set_style(Some("color: green".to_string()));
        let path = vec![elem("body", None), p];
        assert_eq!(css.resolve_path(&path, &ctx()).color, [255, 0, 0, 255]);

        let css = StyleSheet::parse("p { color: red; }");
        let path = vec![elem("body", None), {
            let mut p = elem("p", None);
            p.set_style(Some("color: green".to_string()));
            p
        }];
        assert_eq!(css.resolve_path(&path, &ctx()).color, [0, 128, 0, 255]);
    }

    #[test]
    fn only_references_are_mapped() {
        let map = |css: &str| map_urls(css, true, |url| Some(format!("/d/{url}"))).into_owned();
        assert_eq!(map("@import \"a\";"), "@import \"/d/a\";");
        assert_eq!(map("@importx \"a\";"), "@importx \"a\";");
        let namespace = "@namespace svg url(http://www.w3.org/2000/svg);";
        assert_eq!(map(namespace), namespace);
        assert_eq!(
            map(&format!("{namespace} p {{ a: url(b) }}")),
            format!("{namespace} p {{ a: url(\"/d/b\") }}")
        );
    }

    #[test]
    fn font_face_and_align_float_emphasis() {
        let css = StyleSheet::parse(
            "@font-face { font-family: 'My Font'; src: url(fonts/my.ttf) format('truetype'); font-weight: bold; }
             .c { text-align: center; }
             img.f { float: right; width: 30%; }
             .k { text-emphasis: filled sesame; }",
        );
        assert_eq!(css.font_faces.len(), 1);
        assert_eq!(css.font_faces[0].family, "My Font");
        assert_eq!(css.font_faces[0].src, "fonts/my.ttf");
        assert_eq!(css.font_faces[0].weight, Some(700));

        let path = vec![elem("body", None), elem("p", Some("c"))];
        assert_eq!(
            css.resolve_path(&path, &ctx()).text_align,
            TextAlign::Center
        );
        let path = vec![elem("body", None), elem("p", None), elem("img", Some("f"))];
        let style = css.resolve_path(&path, &ctx());
        assert_eq!(style.float, Float::Right);
        assert!(style.width.is_some());
        let path = vec![elem("body", None), elem("span", Some("k"))];
        assert!(css.resolve_path(&path, &ctx()).text_emphasis);
    }

    #[test]
    fn ua_heading_size_and_bold() {
        let css = StyleSheet::parse("");
        let path = vec![elem("body", None), elem("h1", None)];
        let style = css.resolve_path(&path, &ctx());
        assert_eq!(style.font_size, 60.0);
        assert_eq!(style.font_weight, 700);
    }

    #[test]
    fn layer_scope_nesting_and_container_style() {
        // Layer order beats source order; unlayered beats
        // layered; !important reverses layer order.
        let css = StyleSheet::parse(
            "@layer base, theme;
             @layer theme { p { color: blue; } }
             @layer base { p { color: red; } }",
        );
        let path = vec![elem("body", None), elem("p", None)];
        assert_eq!(css.resolve_path(&path, &ctx()).color, [0, 0, 255, 255]);
        let css = StyleSheet::parse("@layer base { p { color: red; } } p { color: green; }");
        assert_eq!(css.resolve_path(&path, &ctx()).color, [0, 128, 0, 255]);
        let css = StyleSheet::parse(
            "@layer base, theme;
             @layer theme { p { color: blue !important; } }
             @layer base { p { color: red !important; } }",
        );
        assert_eq!(css.resolve_path(&path, &ctx()).color, [255, 0, 0, 255]);

        // @scope: only inside the root, not past the limit;
        // nearer scope wins at equal specificity.
        let css = StyleSheet::parse(
            "@scope (.card) to (.inner) { p { color: red; } :scope { color: blue; } }
             @scope (.outer) { p { color: green; } }",
        );
        let path = vec![
            elem("body", None),
            elem("div", Some("outer")),
            elem("div", Some("card")),
            elem("p", None),
        ];
        assert_eq!(css.resolve_path(&path, &ctx()).color, [255, 0, 0, 255]);
        let path = vec![
            elem("body", None),
            elem("div", Some("card")),
            elem("div", Some("inner")),
            elem("p", None),
        ];
        assert_ne!(css.resolve_path(&path, &ctx()).color, [255, 0, 0, 255]);
        let path = vec![elem("body", None), elem("div", Some("card"))];
        assert_eq!(css.resolve_path(&path, &ctx()).color, [0, 0, 255, 255]);

        // Nesting: & and implicit descendant, nested @media.
        let css = StyleSheet::parse(
            ".card { color: red; & p { color: blue; } > span { color: green; }
                    @media (min-width: 100px) { color: purple; } }",
        );
        let path = vec![
            elem("body", None),
            elem("div", Some("card")),
            elem("p", None),
        ];
        assert_eq!(css.resolve_path(&path, &ctx()).color, [0, 0, 255, 255]);
        let path = vec![elem("body", None), elem("div", Some("card"))];
        assert_eq!(css.resolve_path(&path, &ctx()).color, [128, 0, 128, 255]);

        // Container style query against inherited custom prop.
        let css = StyleSheet::parse(
            ".card { --theme: dark; }
             @container style(--theme: dark) { p { color: white; } }",
        );
        let path = vec![
            elem("body", None),
            elem("div", Some("card")),
            elem("p", None),
        ];
        assert_eq!(css.resolve_path(&path, &ctx()).color, [255, 255, 255, 255]);
    }

    #[test]
    fn namespace_selectors_match_by_uri() {
        let css = StyleSheet::parse(
            "@namespace epub url(http://www.idpf.org/2007/ops);
             @namespace svg url(http://www.w3.org/2000/svg);
             [epub|type=\"footnote\"] { color: red; }
             a { color: green; }
             svg|a { color: blue; }",
        );
        let mut aside = elem("aside", None);
        aside.set_epub_type(Some("footnote".to_string()));
        aside.set_attrs(vec![("epub:type".to_string(), "footnote".to_string())]);
        aside.set_attr_namespaces(vec![(
            "epub:type".to_string(),
            "http://www.idpf.org/2007/ops".to_string(),
        )]);
        let path = vec![elem("body", None), aside];
        assert_eq!(css.resolve_path(&path, &ctx()).color, [255, 0, 0, 255]);
        let mut svg_a = elem("a", None);
        svg_a.set_namespace(Some("http://www.w3.org/2000/svg".to_string()));
        let path = vec![elem("body", None), svg_a];
        assert_eq!(css.resolve_path(&path, &ctx()).color, [0, 0, 255, 255]);
        let mut xhtml_a = elem("a", None);
        xhtml_a.set_namespace(Some("http://www.w3.org/1999/xhtml".to_string()));
        let path = vec![elem("body", None), xhtml_a];
        assert_eq!(css.resolve_path(&path, &ctx()).color, [0, 128, 0, 255]);
    }

    #[test]
    fn epub_aliases_emphasis_and_logical_properties() {
        let css = StyleSheet::parse(
            "p { -epub-text-combine-horizontal: all; -epub-line-break: strict;
                 -epub-text-emphasis-style: open circle;
                 -epub-text-emphasis-color: red;
                 -epub-text-emphasis-position: under left;
                 text-transform: -epub-fullwidth; orphans: 3; widows: 4;
                 tab-size: 4; inline-size: 200px; float: inline-end;
                 border-inline-start: 2px solid blue; }
             div { writing-mode: vertical-rl; inline-size: 300px; }
             span[hidden] { color: red; }",
        );
        let path = vec![elem("body", None), elem("p", None)];
        let style = css.resolve_path(&path, &ctx());
        assert!(style.text_combine_upright);
        assert_eq!(style.line_break, LineBreak::Strict);
        assert!(style.text_emphasis);
        assert_eq!(style.emphasis_mark.as_deref(), Some("○"));
        assert_eq!(style.emphasis_color, Some([255, 0, 0, 255]));
        assert!(style.emphasis_under);
        assert_eq!(style.text_transform, TextTransform::FullWidth);
        assert_eq!((style.orphans, style.widows), (3, 4));
        assert_eq!(style.tab_size, 4.0);
        assert_eq!(style.width, Some(200.0));
        assert_eq!(style.float, Float::Right);
        assert_eq!(style.border_widths[3], 2.0);
        let path = vec![elem("body", None), elem("div", None)];
        let style = css.resolve_path(&path, &ctx());
        assert_eq!(style.height, Some(300.0));
        // UA [hidden] hides, author rule can override colour only.
        let mut span = elem("span", None);
        span.set_attrs(vec![("hidden".to_string(), String::new())]);
        let path = vec![elem("body", None), span];
        assert!(css.resolve_path(&path, &ctx()).display_none);
    }

    #[test]
    fn lab_d50_lh_units_and_static_media() {
        let css = StyleSheet::parse(
            "p { color: lab(100% 0 0); background-color: lab(0% 0 0);
                 line-height: 2; margin-top: 1lh; margin-bottom: 0.5rlh;
                 transform: rotateY(60deg); }
             @media (scripting: none) and (overflow-block: paged) {
                 p { text-indent: 1em; }
             }
             @supports font-format(woff2) { p { letter-spacing: 1px; } }
             @supports font-tech(color-COLRv1) { p { letter-spacing: 9px; } }",
        );
        let path = vec![elem("body", None), elem("p", None)];
        let style = css.resolve_path(&path, &ctx());
        assert_eq!(style.color, [255, 255, 255, 255]);
        assert_eq!(style.background_color, Some([0, 0, 0, 255]));
        // 1lh = font-size (40) x line-height (2); rlh uses root.
        assert_eq!(style.margin_top, 80.0);
        assert_eq!(style.margin_bottom, 36.0);
        assert_eq!(style.text_indent, Some(40.0));
        assert_eq!(style.letter_spacing, 1.0);
        assert_eq!(style.transform.len(), 1);
    }

    #[test]
    fn font_face_metric_descriptors_are_read_as_ratios() {
        let metrics = |descriptors: &str| {
            let css = format!("@font-face {{ font-family: a; src: url(a); {descriptors} }}");
            StyleSheet::font_faces_of(&css).remove(0).metrics
        };
        assert_eq!(metrics(""), [None; 4]);
        assert_eq!(
            metrics(
                "size-adjust: 50%; ascent-override: 120%; descent-override: 0%; \
                 line-gap-override: normal"
            ),
            [Some(0.5), Some(1.2), Some(0.0), None]
        );
        assert_eq!(
            metrics("size-adjust: -1%; ascent-override: 12px; descent-override: inf%"),
            [None; 4]
        );
    }

    #[test]
    fn a_unicode_range_descriptor_keeps_every_item_up_to_the_limit() {
        let face = |value: &str| {
            let css =
                format!("@font-face {{ font-family: a; src: url(a); unicode-range: {value} }}");
            StyleSheet::font_faces_of(&css).remove(0).unicode_ranges
        };
        let many: Vec<String> = (0..300).map(|i| format!("U+{:X}", 0x100 + i)).collect();
        assert_eq!(face(&many.join(", ")).len(), 300);
        assert_eq!(face("u+41, U+4??, U+100-1FF").len(), 3);
        // 1 つでも文法に合わない項目があれば、記述子ごと無い物にする。
        for value in [
            "U+41, x",
            "U+41,",
            "U+42-41",
            "U+110000",
            "U+1??????",
            "U+4?4",
            "U++41",
            "U+41-5?",
        ] {
            assert_eq!(face(value), [], "{value}");
        }
    }

    #[test]
    fn font_face_unicode_range_and_display() {
        let css = StyleSheet::parse(
            "@font-face { font-family: Sub; src: url(sub.woff2);
                          unicode-range: U+0041-005A, U+4??;
                          font-display: swap; font-stretch: 75% 125%; }
             p { font-family: Sub, serif; }",
        );
        assert_eq!(css.font_faces.len(), 1);
        let face = &css.font_faces[0];
        assert_eq!(face.unicode_ranges, vec![(0x41, 0x5A), (0x400, 0x4FF)]);
        assert_eq!(face.display.as_deref(), Some("swap"));
        assert_eq!(face.stretch, Some((75.0, 125.0)));
        let path = vec![elem("body", None), elem("p", None)];
        assert_eq!(
            css.resolve_path(&path, &ctx()).font_family.as_deref(),
            Some("Sub, serif")
        );
    }

    /// 並びにはほかの総称の語を書いたまま残す。引用符で囲んだ同じ名前は、引用符を残して区別する。
    #[test]
    fn other_generic_family_words_stay_in_the_list_as_written() {
        // 読み方は本の字体があるかで変わるので、並びには書いた語のまま残る。
        for (value, families) in [
            ("ui-serif", Some("ui-serif")),
            ("math, emoji, A", Some("math, emoji, A")),
            (
                "\"system-ui\", 'emoji', 'B C'",
                Some("\"system-ui\", \"emoji\", B C"),
            ),
        ] {
            let style = style_with(&format!("font-family: {value}"));
            assert_eq!(style.font_family.as_deref(), families, "{value}");
        }
        for (value, family) in [
            ("12px system-ui", Some("system-ui")),
            ("12px/1.5 A, \"B C\", serif", Some("A, B C, serif")),
            (
                "12px emoji, ui-monospace, A",
                Some("emoji, ui-monospace, A"),
            ),
            ("12px \"system-ui\"", Some("\"system-ui\"")),
        ] {
            let style = style_with(&format!("font: {value}"));
            assert_eq!(style.font_family.as_deref(), family, "{value}");
        }
    }

    /// 値を 1 つのプロパティに書いた `p` の、計算済みのスタイル。
    /// 一番上の背景の層。層が無ければ初期値。
    fn top_background(style: &ComputedStyle) -> BackgroundLayer<'_> {
        style
            .backgrounds
            .as_deref()
            .and_then(|b| b.layer(0))
            .unwrap_or(BackgroundLayer {
                picture: &BackgroundPicture::None,
                size: None,
                position: BoxPosition::TOP_LEFT,
                repeat: BackgroundRepeat::BOTH,
                clip: BackgroundBox::Border,
                origin: BackgroundBox::Padding,
                blend: None,
            })
    }

    fn top_url(style: &ComputedStyle) -> Option<&str> {
        match top_background(style).picture {
            BackgroundPicture::Url(url) => Some(url),
            _ => None,
        }
    }

    #[test]
    fn css_wide_keywords_reach_the_border_shorthand() {
        let css = StyleSheet::parse(
            "div { border: 3px solid red; } \
             p.a { border: inherit; } \
             p.b { border: 5px solid; border: initial; } \
             p.c { border: 5px solid; border: unset; } \
             p.d { border: 5px solid; border: revert; }",
        );
        let width = |class: &str| {
            let path = vec![
                elem("body", None),
                elem("div", None),
                elem("p", Some(class)),
            ];
            css.resolve_path(&path, &ctx()).border_width
        };
        assert_eq!(width("a"), 3.0);
        for class in ["b", "c", "d"] {
            assert_eq!(width(class), 0.0, "{class}");
        }
    }

    #[test]
    fn a_background_shorthand_keeps_the_blend_modes() {
        for background in ["url(a.png), red", "red", "none"] {
            let style = style_with(&format!(
                "background-blend-mode: multiply; background: {background}"
            ));
            let backgrounds = style.backgrounds.as_deref().expect("a blend mode");
            assert_eq!(backgrounds.blends.len(), 1, "{background}");
        }
        assert!(style_with("background: #fff").backgrounds.is_none());
    }

    #[test]
    fn blend_modes_and_positions_follow_the_lists() {
        let style = style_with(
            "background-image: url(a.png), url(a.png), url(a.png); \
             background-blend-mode: multiply, normal; \
             background-position: right; background-position: left, bogus;",
        );
        let backgrounds = style.backgrounds.as_deref().expect("layers");
        let layers: Vec<_> = (0..).map_while(|at| backgrounds.layer(at)).collect();
        let blends: Vec<_> = layers.iter().map(|l| l.blend.is_some()).collect();
        assert_eq!(blends, [true, false, true]);
        // 読めない値のある並びは、宣言ごと捨てる。
        assert!(layers.iter().all(|l| l.position.fx == 1.0));
    }

    #[test]
    fn background_values_are_read_per_layer_and_repeated_when_short() {
        let style = style_with(
            "background-size: cover; background-position: right, left; \
             background-repeat: no-repeat, repeat-x; \
             background-image: url(a.png), linear-gradient(red, blue), none, url(b.png)",
        );
        let backgrounds = style.backgrounds.as_deref().expect("layers");
        let layers: Vec<_> = (0..).map_while(|at| backgrounds.layer(at)).collect();
        assert_eq!(layers.len(), 4);
        assert!(matches!(layers[0].picture, BackgroundPicture::Url(u) if u == "a.png"));
        assert!(matches!(layers[1].picture, BackgroundPicture::Gradient(_)));
        assert_eq!(*layers[2].picture, BackgroundPicture::None);
        assert!(layers.iter().all(|l| l.size == Some(BackgroundSize::Cover)));
        let fx: Vec<_> = layers.iter().map(|l| l.position.fx).collect();
        assert_eq!(fx, [1.0, 0.0, 1.0, 0.0]);
        assert_eq!(Some(layers[2].repeat), BackgroundRepeat::parse("no-repeat"));
        assert_eq!(Some(layers[3].repeat), BackgroundRepeat::parse("repeat-x"));
    }

    #[test]
    fn background_layers_are_capped() {
        let many = vec!["url(a.png)"; MAX_BACKGROUND_LAYERS + 5].join(", ");
        for declaration in ["background", "background-image"] {
            let style = style_with(&format!("{declaration}: {many}"));
            let backgrounds = style.backgrounds.as_deref().expect("layers");
            assert_eq!(backgrounds.pictures.len(), MAX_BACKGROUND_LAYERS);
        }
    }

    #[test]
    fn css_wide_keywords_reach_each_background_list() {
        let css = StyleSheet::parse(
            "div { background: url(a.png) right / cover no-repeat; } \
             p { background-image: inherit; background-size: inherit; }",
        );
        let path = vec![elem("body", None), elem("div", None), elem("p", None)];
        let style = css.resolve_path(&path, &ctx());
        assert_eq!(top_url(&style), Some("a.png"));
        assert_eq!(top_background(&style).size, Some(BackgroundSize::Cover));
        assert_eq!(top_background(&style).repeat, BackgroundRepeat::BOTH);
        let dropped = style_with("background: url(a.png); background-image: initial");
        assert!(!dropped.has_background_picture());
    }

    fn style_with(decls: &str) -> ComputedStyle {
        let css = StyleSheet::parse(&format!("p {{ {decls} }}"));
        let path = vec![elem("body", None), elem("p", None)];
        css.resolve_path(&path, &ctx())
    }

    #[test]
    fn each_table_value_of_display_is_told_apart() {
        for (value, display) in [
            ("table", Display::Table),
            ("inline-table", Display::InlineTable),
            ("table-row-group", Display::TableRowGroup),
            ("table-header-group", Display::TableHeaderGroup),
            ("table-footer-group", Display::TableFooterGroup),
            ("table-row", Display::TableRow),
            ("table-cell", Display::TableCell),
            ("table-column-group", Display::TableColumnGroup),
            ("table-column", Display::TableColumn),
            ("table-caption", Display::TableCaption),
        ] {
            assert_eq!(style_with(&format!("display: {value}")).display, display);
            let css = StyleSheet::parse(&format!(
                "@supports (display: {value}) {{ p {{ text-indent: 1px }} }}"
            ));
            let path = vec![elem("body", None), elem("p", None)];
            assert_eq!(
                css.resolve_path(&path, &ctx()).text_indent,
                Some(1.0),
                "{value}"
            );
        }
    }

    #[test]
    fn table_elements_get_their_display_from_the_default_sheet() {
        let css = StyleSheet::parse("");
        for (tag, display) in [
            ("table", Display::Table),
            ("thead", Display::TableHeaderGroup),
            ("tbody", Display::TableRowGroup),
            ("tfoot", Display::TableFooterGroup),
            ("tr", Display::TableRow),
            ("td", Display::TableCell),
            ("th", Display::TableCell),
            ("caption", Display::TableCaption),
            ("col", Display::TableColumn),
            ("colgroup", Display::TableColumnGroup),
        ] {
            let path = vec![elem("body", None), elem(tag, None)];
            assert_eq!(css.resolve_path(&path, &ctx()).display, display, "{tag}");
        }
        let book = StyleSheet::parse("table { display: block }");
        let path = vec![elem("body", None), elem("table", None)];
        assert_eq!(book.resolve_path(&path, &ctx()).display, Display::Block);
    }

    #[test]
    fn a_shift_outside_a_table_does_not_reach_into_its_cells() {
        let css = StyleSheet::parse(".up { vertical-align: super }");
        let mut path = vec![
            elem("body", None),
            elem("span", Some("up")),
            elem("span", None),
        ];
        assert!(css.resolve_path(&path, &ctx()).baseline_shift != 0.0);
        for tag in ["table", "tr", "td", "th", "caption"] {
            path = vec![
                elem("body", None),
                elem("span", Some("up")),
                elem(tag, None),
            ];
            assert_eq!(css.resolve_path(&path, &ctx()).baseline_shift, 0.0, "{tag}");
        }
        path = vec![elem("body", None), elem("td", None), elem("sub", None)];
        let in_cell = css.resolve_path(&path, &ctx()).baseline_shift;
        path = vec![elem("body", None), elem("p", None), elem("sub", None)];
        assert_eq!(in_cell, css.resolve_path(&path, &ctx()).baseline_shift);
    }

    #[test]
    fn rows_and_columns_are_not_skipped_by_content_visibility() {
        let css = StyleSheet::parse("* { content-visibility: hidden }");
        for tag in ["tr", "tbody", "col"] {
            let path = vec![elem("body", None), elem(tag, None)];
            assert!(!css.resolve_path(&path, &ctx()).content_hidden, "{tag}");
        }
        for value in ["table-row", "table-row-group", "table-column"] {
            let css = StyleSheet::parse(&format!(
                "div {{ display: {value}; content-visibility: hidden }}"
            ));
            let path = vec![elem("body", None), elem("div", None)];
            assert!(!css.resolve_path(&path, &ctx()).content_hidden, "{value}");
        }
        for tag in ["table", "td", "th", "caption", "div"] {
            let css = StyleSheet::parse(&format!("{tag} {{ content-visibility: hidden }}"));
            let path = vec![elem("div", None), elem(tag, None)];
            assert!(css.resolve_path(&path, &ctx()).content_hidden, "{tag}");
        }
    }

    #[test]
    fn text_decoration_resets_what_it_does_not_say() {
        let style = style_with("text-decoration: underline dotted red 2px");
        assert!(style.underline);
        assert_eq!(style.decoration_style, Some(DecorationStyle::Dotted));
        assert_eq!(style.decoration_color, Some([255, 0, 0, 255]));
        assert_eq!(style.decoration_thickness, Some(2.0));
        let style =
            style_with("text-decoration: underline wavy red 2px; text-decoration: line-through");
        assert_eq!((style.underline, style.line_through), (false, true));
        assert_eq!(style.decoration_style, None);
        assert_eq!(style.decoration_color, None);
        assert_eq!(style.decoration_thickness, None);
        let style = style_with("text-decoration: underline wavy red; text-decoration: none");
        assert_eq!(style.decoration_style, None);
        assert_eq!(style.decoration_color, None);
        let style = style_with("text-decoration-line: underline; text-decoration-line: overline");
        assert_eq!((style.underline, style.overline), (false, true));
        let css = StyleSheet::parse(
            "body { text-decoration: underline dashed } p { text-decoration: line-through }",
        );
        let style = css.resolve_path(&[elem("body", None), elem("p", None)], &ctx());
        assert_eq!((style.underline, style.line_through), (true, true));
        assert_eq!(style.decoration_style, Some(DecorationStyle::Dashed));
    }

    #[test]
    fn font_shorthand_resets_what_it_does_not_say() {
        let style = style_with(
            "font-style: italic; font-weight: bold; line-height: 3; font-variant: small-caps; \
             font-stretch: condensed; font: 20px serif",
        );
        assert!(!style.italic && !style.small_caps);
        assert_eq!(style.font_weight, 400);
        assert_eq!(style.line_height, None);
        assert_eq!(style.font_stretch, 100.0);
        let style = style_with("font: italic bolder condensed 20px/2 serif");
        assert!(style.italic);
        assert_eq!(style.font_weight, 700);
        assert_eq!(style.font_stretch, 75.0);
        assert_eq!(style.line_height, Some(LineHeight::Number(2.0)));
    }

    #[test]
    fn background_shorthand_resets_what_it_does_not_say() {
        let style =
            style_with("background-color: red; background-image: url(a.png); background: none");
        assert_eq!(style.background_color, None);
        assert!(!style.has_background_picture());
        let style = style_with(
            "background-repeat: no-repeat; background-size: cover; \
             background-position: right bottom; background: url(b.png)",
        );
        let initial = style_with("");
        assert_eq!(
            top_background(&style).repeat,
            top_background(&initial).repeat
        );
        assert_eq!(top_background(&style).size, top_background(&initial).size);
        assert_eq!(
            top_background(&style).position,
            top_background(&initial).position
        );
        let style = style_with(
            "background: url(a.png) no-repeat left top, url(b.png) repeat-x left bottom, red",
        );
        assert_eq!(top_url(&style), Some("a.png"));
        assert_eq!(top_background(&style).position, BoxPosition::TOP_LEFT);
        assert_eq!(
            Some(top_background(&style).repeat),
            BackgroundRepeat::parse("no-repeat")
        );
        assert_eq!(style.background_color, Some([255, 0, 0, 255]));
        let style = style_with("background: url(b.png) right bottom / contain no-repeat");
        let bottom_right = BoxPosition {
            fx: 1.0,
            fy: 1.0,
            px: 0.0,
            py: 0.0,
        };
        assert_eq!(top_background(&style).position, bottom_right);
        assert_eq!(
            Some(top_background(&style).repeat),
            BackgroundRepeat::parse("no-repeat")
        );
        assert_eq!(
            top_background(&style).size,
            Some(BackgroundSize::parse("contain"))
        );
    }

    #[test]
    fn list_style_shorthand_reads_type_position_and_image() {
        let style = style_with("list-style-type: square; list-style: inside");
        assert_eq!(style.list_style_type.as_deref(), Some("disc"));
        assert_eq!(
            style.list_style_position,
            ListStylePosition::parse("inside")
        );
        let style = style_with("list-style: url(m.png) cjk-decimal");
        assert!(style.list_style_image.is_some());
        assert_eq!(style.list_style_type.as_deref(), Some("cjk-decimal"));
        let style = style_with("list-style-image: url(m.png); list-style: none");
        assert_eq!(style.list_style_image, None);
        assert_eq!(style.list_style_type.as_deref(), Some("none"));
    }

    #[test]
    fn line_and_column_shorthands_reset_what_they_do_not_say() {
        let style = style_with("outline-color: red; outline: 1px solid");
        assert_eq!(style.outline_color, None);
        let style = style_with("column-count: 3; columns: 10em");
        assert_eq!(style.column_count, None);
        let style = style_with("column-width: 10em; columns: 2");
        assert_eq!(style.column_width, None);
        let style = style_with("border-image: url(a.png) 30% round; border: 1px solid");
        assert_eq!(style.border_image_source, None);
        let style = style_with("text-align-last: right; text-align: center");
        assert_eq!(style.text_align_last, None);
        let style = style_with("gap: 10px 20px");
        assert_eq!(style.column_gap, Some(20.0));
        let style = style_with("text-emphasis: filled sesame; text-emphasis: red");
        assert!(!style.text_emphasis);
        let style = style_with("text-emphasis: red sesame");
        assert!(style.text_emphasis);
        assert_eq!(style.emphasis_color, Some([255, 0, 0, 255]));
        let style = style_with("font-variant-numeric: oldstyle-nums; font-variant: small-caps");
        assert!(style.small_caps && style.font_variant_numeric.is_empty());
    }

    #[test]
    fn flex_and_grid_shorthands_reset_what_they_do_not_say() {
        let flex = |s: &ComputedStyle| (s.flex_grow, s.flex_shrink, s.flex_basis);
        assert_eq!(flex(&style_with("flex: auto")), (1.0, 1.0, None));
        assert_eq!(flex(&style_with("flex: 10px")), (1.0, 1.0, Some(10.0)));
        assert_eq!(
            flex(&style_with("flex-basis: 100px; flex: 2")),
            (2.0, 1.0, Some(0.0))
        );
        assert_eq!(flex(&style_with("flex: 2 3 0")), (2.0, 3.0, Some(0.0)));
        assert_eq!(flex(&style_with("flex: 2; flex: none")), (0.0, 0.0, None));
        let style = style_with("flex-direction: column; flex-wrap: wrap; flex-flow: wrap");
        assert_eq!(style.flex_direction, FlexDirection::Row);
        let style = style_with("flex-wrap: wrap; flex-flow: column");
        assert!(!style.flex_wrap);
        let style = style_with("grid-column: 1 / 4; grid-column: 2");
        assert_eq!(
            (
                style.grid_column_start,
                style.grid_column_end,
                style.grid_column_span
            ),
            (Some(2), None, 1)
        );
        let style = style_with("grid-template-areas: \"a\"; grid-template: 10px 20px / 30px");
        assert_eq!(style.grid_template_rows.len(), 2);
        assert_eq!(style.grid_template_columns.len(), 1);
        assert!(style.grid_template_areas.is_empty());
        let style = style_with("grid: 10px 20px / 1fr 2fr");
        assert_eq!(style.grid_template_rows.len(), 2);
        assert_eq!(style.grid_template_columns.len(), 2);
    }

    #[test]
    fn grid_with_auto_flow_drops_the_template_written_before() {
        let style = style_with("grid-template: 10px 20px / 30px; grid: auto-flow / 1fr");
        assert!(style.grid_template_rows.is_empty());
        assert!(style.grid_template_columns.is_empty());
    }

    #[test]
    fn text_decoration_of_a_child_keeps_the_lines_of_its_ancestors() {
        let css = StyleSheet::parse(
            "body { text-decoration: underline wavy red 3px } \
             p { text-decoration: none } span { text-decoration: line-through }",
        );
        for tag in ["p", "span"] {
            let style = css.resolve_path(&[elem("body", None), elem(tag, None)], &ctx());
            assert!(style.underline, "{tag}");
            assert_eq!(style.line_through, tag == "span");
            assert_eq!(style.decoration_style, Some(DecorationStyle::parse("wavy")));
            assert_eq!(style.decoration_color, parse_color("red"));
            assert_eq!(style.decoration_thickness, Some(3.0));
        }
    }

    #[test]
    fn list_style_keeps_the_case_of_a_counter_style_name() {
        let style = style_with("list-style: inside MyMarks");
        assert_eq!(style.list_style_type.as_deref(), Some("MyMarks"));
        let style = style_with("list-style-type: MyMarks");
        assert_eq!(style.list_style_type.as_deref(), Some("MyMarks"));
        let style = style_with("list-style: Upper-Roman");
        assert_eq!(style.list_style_type.as_deref(), Some("upper-roman"));
        let style = style_with("list-style: none inside");
        assert_eq!(style.list_style_type.as_deref(), Some("none"));
        assert_eq!(
            style.list_style_position,
            ListStylePosition::parse("inside")
        );
    }

    #[test]
    fn border_shorthands_keep_the_line_style() {
        use LineStyle::{Dashed, Dotted, Double, Solid};
        assert_eq!(
            style_with("border: 3px dashed").border_styles,
            [Some(Dashed); 4]
        );
        assert_eq!(
            style_with("border: dotted 1px red").border_styles,
            [Some(Dotted); 4]
        );
        assert_eq!(
            style_with("border-block-start: 3px double").border_styles,
            [Some(Double), None, None, None]
        );
        assert_eq!(
            style_with("border-left: 2px solid").border_styles,
            [None, None, None, Some(Solid)]
        );
        // 一括指定は、書かなかった線の種類を初期値に戻す。
        for later in ["border: 2px", "border-top: 2px"] {
            let style = style_with(&format!("border-style: dashed; {later}"));
            assert_eq!(style.border_styles[0], Some(LineStyle::None), "{later}");
        }
        assert_eq!(
            style_with("outline: 2px dashed").outline_style,
            Some(Dashed)
        );
        assert_eq!(
            style_with("column-rule: 2px dotted").column_rule_style,
            Some(Dotted)
        );
        let ruled = style_with("column-rule-style: dashed");
        assert_eq!(ruled.column_rule, Some((3.0, None)));
        assert_eq!(ruled.column_rule_style, Some(Dashed));
    }

    /// 幅を書かない線は `medium`（3px）。書いた幅は、種類を後で指定しても、`none` にしてから
    /// 戻しても保つ。
    #[test]
    fn a_line_without_a_width_is_medium() {
        for css in [
            "border: solid red",
            "border-style: solid",
            "border-left: solid; border-style: solid",
            "border: none; border-style: solid",
        ] {
            assert_eq!(style_with(css).border_widths, [3.0; 4], "{css}");
        }
        for css in [
            "border-width: 5px; border-style: none; border-style: solid",
            "border-style: solid; border-width: 5px",
            "border: 5px solid; border-style: solid",
        ] {
            assert_eq!(style_with(css).border_widths, [5.0; 4], "{css}");
        }
        assert_eq!(
            style_with("border-width: 0; border-style: solid").border_widths,
            [0.0; 4]
        );
        assert_eq!(style_with("outline: solid").outline_width, 3.0);
        for (word, px) in [("thin", 1.0), ("medium", 3.0), ("thick", 5.0)] {
            for css in [
                format!("border-style: solid; border-width: {word}"),
                format!("border-style: solid; border-top-width: {word}; border-right-width: {word}; border-bottom-width: {word}; border-left-width: {word}"),
                format!("border: {word} solid"),
            ] {
                assert_eq!(style_with(&css).border_widths, [px; 4], "{css}");
            }
            let outline = format!("outline-style: solid; outline-width: {word}");
            assert_eq!(style_with(&outline).outline_width, px, "{outline}");
        }
        assert_eq!(style_with("outline-style: solid").outline_width, 3.0);
        assert_eq!(
            style_with("outline-width: 5px; outline: solid").outline_width,
            3.0
        );
        assert_eq!(
            style_with("outline-width: 5px; outline-style: solid").outline_width,
            5.0
        );
        assert_eq!(
            style_with("column-rule: solid").column_rule,
            Some((3.0, None))
        );
        assert_eq!(
            style_with("column-rule-style: solid; column-rule-width: 0").column_rule,
            None
        );
        assert_eq!(style_with("column-rule-width: 2px").column_rule, None);
    }

    /// 一括指定は書かなかった値を初期値に戻し、知らない語のある宣言は捨てる。
    #[test]
    fn line_shorthands_reset_what_they_leave_out() {
        let style = style_with("border-color: red; border: 1px solid");
        assert_eq!(style.border_colors, [None; 4]);

        // 辺ごとの一括指定の色は、その辺だけに付く。
        let style = style_with("border: 1px solid; border-left: 4px solid red");
        assert_eq!(style.border_colors[..3], [None; 3]);
        assert_eq!(style.border_colors[3], Some([255, 0, 0, 255]));

        // 幅だけを書いた線は引かない (種類の初期値は none)。
        assert_eq!(style_with("border-width: 2px").border_width, 0.0);
        assert_eq!(style_with("border-left-width: 2px").border_widths, [0.0; 4]);
        assert_eq!(style_with("outline-width: 2px").outline_width, 0.0);
        assert_eq!(style_with("outline: 2px red").outline_width, 0.0);
        assert_eq!(style_with("outline: 2px solid").outline_width, 2.0);

        // 種類を書かない一括指定は線を引かない。後から種類を書けば引く。
        assert_eq!(style_with("border: 2px red").border_width, 0.0);
        assert_eq!(
            style_with("border: 2px; border-style: solid").border_widths,
            [2.0; 4]
        );
        assert_eq!(style_with("border-style: hidden").border_width, 0.0);

        for bad in ["border: 4px wavy red", "border-style: solid wavy"] {
            let style = style_with(&format!("border: 1px dashed; {bad}"));
            assert_eq!(style.border_widths, [1.0; 4], "{bad}");
            assert_eq!(style.border_styles, [Some(LineStyle::Dashed); 4], "{bad}");
        }

        let red = style_with("column-rule-color: red; column-rule-style: solid").column_rule;
        assert_eq!(red.and_then(|rule| rule.1), Some([255, 0, 0, 255]));
        assert_eq!(style_with("column-rule: 2px red").column_rule, None);
        assert_eq!(
            style_with("column-rule: 2px red; column-rule-style: solid").column_rule,
            Some((2.0, Some([255, 0, 0, 255])))
        );
        assert_eq!(
            style_with("column-rule: 2px red").column_rule_style,
            Some(LineStyle::None)
        );
    }

    #[test]
    fn keyword_properties_are_typed_and_start_from_the_initial_value() {
        let initial = style_with("");
        assert_eq!(initial.box_sizing, BoxSizing::ContentBox);
        assert_eq!(initial.overflow_x, Overflow::Visible);
        assert_eq!(initial.line_break, LineBreak::Auto);
        assert_eq!(initial.text_wrap, TextWrap::Wrap);
        assert_eq!(initial.justify_items, ItemAlignment::Stretch);
        assert_eq!(initial.justify_self, ItemAlignment::Auto);
        assert!(initial.backgrounds.is_none());
        assert_eq!(initial.border_image_repeat, BorderImageRepeat::Stretch);
        assert_eq!(initial.grid_auto_flow, GridAutoFlow::default());
        assert_eq!(initial.border_styles, [None; 4]);
        assert!(initial.font_variant_numeric.is_empty());

        let style = style_with(
            "box-sizing: BORDER-BOX; overflow: hidden scroll; text-overflow: ellipsis;
             caption-side: bottom; empty-cells: hide; table-layout: fixed;
             ruby-overhang: none; text-spacing-trim: space-all; font-kerning: none;
             grid-auto-flow: column dense; object-fit: scale-down;
             text-decoration-style: wavy; outline-style: dashed;
             border-style: solid none;",
        );
        assert_eq!(style.box_sizing, BoxSizing::BorderBox);
        assert_eq!(style.overflow_x, Overflow::Hidden);
        assert_eq!(style.overflow_y, Overflow::Scroll);
        assert_eq!(style.text_overflow, TextOverflow::Ellipsis);
        assert_eq!(style.caption_side, CaptionSide::Bottom);
        assert_eq!(style.empty_cells, EmptyCells::Hide);
        assert_eq!(style.table_layout, TableLayout::Fixed);
        assert_eq!(style.ruby_overhang, RubyOverhang::None);
        assert_eq!(style.text_spacing_trim, TextSpacingTrim::SpaceAll);
        assert_eq!(style.font_kerning, FontKerning::None);
        assert_eq!(
            style.grid_auto_flow,
            GridAutoFlow {
                column: true,
                dense: true
            }
        );
        assert_eq!(style.object_fit, Some(ObjectFit::ScaleDown));
        assert_eq!(style.decoration_style, Some(DecorationStyle::Wavy));
        assert_eq!(style.outline_style, Some(LineStyle::Dashed));
        assert_eq!(
            style.border_styles,
            [
                Some(LineStyle::Solid),
                Some(LineStyle::None),
                Some(LineStyle::Solid),
                Some(LineStyle::None)
            ]
        );
    }

    #[test]
    fn an_unknown_keyword_drops_the_declaration_and_keeps_the_earlier_value() {
        // 文法にない値の宣言は捨てる。前の有効な宣言（親の値や、同じ要素の前の宣言）が残る。
        let css = StyleSheet::parse(
            "div { line-break: strict; caption-side: bottom; font-kerning: none; }
             p { line-break: bogus; caption-side: nonsense; font-kerning: nonsense; }",
        );
        let path = vec![elem("body", None), elem("div", None), elem("p", None)];
        let style = css.resolve_path(&path, &ctx());
        assert_eq!(style.line_break, LineBreak::Strict);
        assert_eq!(style.font_kerning, FontKerning::None);
        assert_eq!(style.caption_side, CaptionSide::Bottom);
        let same = style_with("caption-side: bottom; caption-side: nonsense;");
        assert_eq!(same.caption_side, CaptionSide::Bottom);
    }

    #[test]
    fn a_declaration_with_an_unknown_value_leaves_the_earlier_one_in_place() {
        // 本の CSS が `white-space: pre-wrap` のあとに古い接頭辞つきの値を重ねる書き方。
        let style = style_with("white-space: pre-wrap; white-space: -moz-pre-wrap;");
        assert_eq!(style.white_space, WhiteSpace::PreWrap);
        let style = style_with(
            "text-align: center; text-align: -webkit-center;
             text-transform: uppercase; text-transform: shout;
             direction: rtl; direction: sideways;
             word-break: break-all; word-break: bogus;
             hyphens: none; hyphens: bogus;
             hanging-punctuation: first; hanging-punctuation: bogus;
             text-align-last: center; text-align-last: bogus;
             text-wrap: nowrap; text-wrap: bogus;
             font-style: italic; font-style: bogus;
             font-weight: 700; font-weight: heavy;
             font-stretch: condensed; font-stretch: bogus;
             line-height: 2; line-height: tall;
             word-spacing: 3px; word-spacing: wide;
             vertical-align: super; vertical-align: bogus;
             float: left; float: bogus;
             clear: both; clear: bogus;
             display: inline; display: -webkit-box;
             position: relative; position: bogus;
             visibility: hidden; visibility: bogus;
             z-index: 5; z-index: front;
             width: 50px; width: wide;
             height: 20px; height: tall;
             background-color: #ff0000; background-color: bogus;
             text-orientation: upright; text-orientation: bogus;
             ruby-position: under; ruby-position: bogus;
             column-span: all; column-span: bogus;
             page-break-before: always; page-break-before: bogus;
             break-inside: avoid; break-inside: bogus;
             flex-direction: column; flex-direction: bogus;
             flex-wrap: wrap; flex-wrap: bogus;
             border-collapse: collapse; border-collapse: bogus;
             isolation: isolate; isolation: bogus;
             outline-style: solid; outline-width: 4px; outline-width: bogus;",
        );
        assert_eq!(style.text_align, TextAlign::Center);
        assert_eq!(style.text_transform, TextTransform::Uppercase);
        assert!(style.direction_rtl);
        assert!(style.break_all);
        assert_eq!(style.hyphens, Some(Hyphens::None));
        assert!(style.edges.has(EdgeRules::HANG_FIRST));
        assert!(!style.edges.has(EdgeRules::HANG_END));
        assert_eq!(style.text_align_last, Some(TextAlign::Center));
        assert_eq!(style.text_wrap, TextWrap::Nowrap);
        assert!(style.italic);
        assert_eq!(style.font_weight, 700);
        assert_eq!(style.font_stretch, 75.0);
        assert_eq!(style.line_height, Some(LineHeight::Number(2.0)));
        assert_eq!(style.word_spacing, 3.0);
        assert!(style.baseline_shift > 0.0);
        assert_eq!(style.float, Float::Left);
        assert_eq!(style.clear, Clear::Both);
        assert_eq!(style.display, Display::Inline);
        assert_eq!(style.position, Position::Relative);
        assert!(style.visibility_hidden);
        assert_eq!(style.z_index, 5);
        assert_eq!(style.width, Some(50.0));
        assert_eq!(style.height, Some(20.0));
        assert_eq!(style.background_color, Some([255, 0, 0, 255]));
        assert_eq!(style.text_orientation, Some(TextOrientation::Upright));
        assert!(style.ruby_under);
        assert!(style.column_span_all);
        assert!(style.page_break_before);
        assert!(style.break_inside_avoid);
        assert_eq!(style.flex_direction, FlexDirection::Column);
        assert!(style.flex_wrap);
        assert!(style.border_collapse);
        assert!(style.isolation);
        assert_eq!(style.outline_width, 4.0);
    }

    #[test]
    fn a_shorthand_with_an_unknown_word_is_dropped_as_a_whole() {
        let style = style_with("border: 2px solid #000000; border: 5px bogus red;");
        assert_eq!(style.border_widths, [2.0; 4]);
        let style = style_with("border-style: dashed; border-style: solid wiggly;");
        assert_eq!(style.border_styles[0], Some(LineStyle::Dashed));
    }

    #[test]
    fn a_keyword_the_grammar_has_but_layout_does_not_use_is_kept_as_other() {
        // `block-start` は `caption-side` の値だが、組版は上と下しか使わない。
        let style = style_with("caption-side: bottom; caption-side: block-start;");
        assert_eq!(style.caption_side, CaptionSide::Other);
    }

    #[test]
    fn writing_mode_keeps_the_difference_between_known_and_other_values() {
        let known = style_with("writing-mode: vertical-rl;");
        assert_eq!(known.writing_mode, Some(ElementWritingMode::VerticalRl));
        assert!(known.writing_mode.is_some_and(|m| m.is_known_vertical()));
        // 古い書き方の値は文法にあるが、組版は読み分けず `Other` として持つ。
        let other = style_with("writing-mode: lr-tb;");
        assert_eq!(other.writing_mode, Some(ElementWritingMode::Other));
        assert!(!is_vertical_mode(other.writing_mode));
        // 文法にない値は捨てて、前の宣言を残す（`vertical` で始まっていても縦にしない）。
        let unknown = style_with("writing-mode: vertical-rl; writing-mode: vertical-foo;");
        assert_eq!(unknown.writing_mode, Some(ElementWritingMode::VerticalRl));
        assert_eq!(style_with("writing-mode: vertical-foo;").writing_mode, None);
    }

    #[test]
    fn the_underline_offset_auto_is_equal_to_itself_and_bad_values_are_ignored() {
        let written = style_with("text-underline-offset: auto;").text_underline_offset;
        assert_eq!(written, style_with("").text_underline_offset);
        let kept = style_with("text-underline-offset: 3px; text-underline-offset: bogus;");
        assert_eq!(kept.text_underline_offset, 3.0);
        for value in ["under under", "left right", "under bogus"] {
            let style = style_with(&format!("text-underline-position: {value};"));
            assert_eq!(style.edges.position(), 0, "{value}");
        }
        let style = style_with("text-underline-position: left under;");
        assert_eq!(style.edges.position(), EdgeRules::POSITION);
    }

    #[test]
    fn background_size_reads_lengths_and_keywords() {
        assert_eq!(
            top_background(&style_with(
                "background-image: url(a.png); background-size: cover;"
            ))
            .size,
            Some(BackgroundSize::Cover)
        );
        assert_eq!(
            top_background(&style_with(
                "background-image: url(a.png); background-size: 50% 20px;"
            ))
            .size,
            Some(BackgroundSize::Explicit {
                width: Some(SizeValue::Percent(50.0)),
                height: Some(SizeValue::Px(20.0)),
            })
        );
        assert_eq!(
            top_background(&style_with(
                "background-image: url(a.png); background-size: 30px auto;"
            ))
            .size,
            Some(BackgroundSize::Explicit {
                width: Some(SizeValue::Px(30.0)),
                height: None,
            })
        );
        // 一括指定の `/` の後ろも、キーワードは大文字小文字を区別しない。
        assert_eq!(
            top_background(&style_with("background: url(a.png) center / COVER;")).size,
            Some(BackgroundSize::Cover)
        );
    }

    #[test]
    fn font_variant_values_become_feature_lists_in_written_order() {
        let style = style_with(
            "font-variant-numeric: tabular-nums lining-nums;
             font-variant-ligatures: no-common-ligatures contextual;
             font-variant-east-asian: jis90 ruby;
             font-variant-position: super;",
        );
        assert_eq!(style.font_variant_numeric, vec![("tnum", 1), ("lnum", 1)]);
        assert_eq!(style.font_variant_ligatures, vec![("liga", 0), ("calt", 1)]);
        assert_eq!(
            style.font_variant_east_asian,
            vec![("jp90", 1), ("ruby", 1)]
        );
        assert_eq!(style.font_variant_position, FontVariantPosition::Super);
    }

    #[test]
    fn text_wrap_and_autospace_follow_the_keywords_they_contain() {
        assert_eq!(
            style_with("text-wrap: balance;").text_wrap,
            TextWrap::Balance
        );
        assert_eq!(
            style_with("text-wrap-mode: nowrap;").text_wrap,
            TextWrap::Nowrap
        );
        assert_eq!(style_with("text-wrap: stable;").text_wrap, TextWrap::Wrap);
        assert_eq!(
            style_with("text-autospace: ideograph-alpha no-autospace;").text_autospace,
            TextAutospace::NoAutospace
        );
        assert_eq!(
            style_with("text-autospace: ideograph-alpha;").text_autospace,
            TextAutospace::Other
        );
    }

    #[test]
    fn flex_alignment_words_share_one_position() {
        for (word, want) in [
            ("flex-start", ItemAlignment::Start),
            ("self-end", ItemAlignment::End),
            ("center", ItemAlignment::Center),
            ("baseline", ItemAlignment::Baseline),
            ("auto", ItemAlignment::Auto),
            ("space-evenly", ItemAlignment::Other),
        ] {
            assert_eq!(
                style_with(&format!("justify-self: {word};")).justify_self,
                want,
                "{word}"
            );
        }
        let placed = style_with("place-items: center end;");
        assert_eq!(placed.justify_items, ItemAlignment::End);
    }

    /// 本の CSS `book` に利用者のシート `user` を重ねて、`<p class="a" style=…>` を解く。
    fn with_user(book: &str, user: &str, inline: Option<&str>) -> ComputedStyle {
        let user = std::sync::Arc::new(StyleSheet::parse_user(user));
        let css = StyleSheet::parse(book).with_user(Some(user));
        let mut p = elem("p", Some("a"));
        if let Some(inline) = inline {
            p.set_style(Some(inline.to_string()));
        }
        let path = vec![elem("body", None), p];
        css.resolve_path(&path, &ctx())
    }

    /// 戻り先も `revert` なら、その前の出どころまで戻る。
    #[test]
    fn revert_goes_back_past_another_revert() {
        let user = "p { color: blue }";
        let blue = with_user("", user, None).color;
        assert_ne!(blue, with_user("", "", None).color);
        let book = "p { color: red } p { color: revert }";
        assert_eq!(with_user(book, user, Some("color: revert")).color, blue);
    }

    #[test]
    fn a_user_declaration_fills_in_what_the_book_does_not_say() {
        let style = with_user("", "p { text-indent: 2em }", None);
        assert_eq!(
            style.text_indent,
            with_user("p { text-indent: 2em }", "", None).text_indent
        );
        let style = with_user("p { text-indent: 1em }", ".a { text-indent: 3em }", None);
        let book = with_user("p { text-indent: 1em }", "", None);
        assert_eq!(style.text_indent, book.text_indent);
    }

    #[test]
    fn an_important_user_declaration_beats_the_book_and_its_inline_styles() {
        let red = with_user("p { color: red }", "", None).color;
        let green = with_user("p { color: green }", "", None).color;
        let user = "p { color: green !important }";
        for (book, inline) in [
            ("p.a { color: red !important }", None),
            ("", Some("color: red")),
            ("", Some("color: red !important")),
        ] {
            assert_eq!(
                with_user(book, user, inline).color,
                green,
                "{book} {inline:?}"
            );
        }
        assert_eq!(
            with_user("", "p { color: green }", Some("color: red")).color,
            red
        );
    }

    #[test]
    fn revert_in_the_book_goes_back_to_the_user_sheet() {
        let green = with_user("p { color: green }", "", None).color;
        let style = with_user(
            "p { color: red } .a { color: revert }",
            "p { color: green }",
            None,
        );
        assert_eq!(style.color, green);
    }

    #[test]
    fn layers_order_declarations_only_within_one_origin() {
        let red = with_user("p { color: red }", "", None).color;
        let style = with_user("@layer a { p { color: red } }", "p { color: green }", None);
        assert_eq!(style.color, red);
    }

    #[test]
    fn the_user_sheet_reads_only_style_rules_without_urls() {
        let user = std::sync::Arc::new(StyleSheet::parse_user(
            "@import url(x.css); @font-face { font-family: x; src: url(x.woff) } \
             @page { margin: 1px } p { background-image: URL(x.png); --a: url(y) } \
             @media screen { p { text-indent: 2em } }",
        ));
        assert!(user.font_faces.is_empty());
        assert!(user.page_rules.is_empty());
        assert_eq!(user.rules.len(), 1);
        let style = with_user("", "@media screen { p { text-indent: 2em } }", None);
        assert!(style.text_indent.is_some_and(|indent| indent > 0.0));
        assert!(!with_user("", "p { background-image: url(x.png) }", None).has_background_picture());
    }

    #[test]
    fn break_before_asks_for_a_page_side() {
        assert_eq!(
            style_with("break-before: left;").break_before_parity,
            Some(PageParity::Left)
        );
        assert_eq!(
            style_with("page-break-after: recto;").break_after_parity,
            Some(PageParity::Recto)
        );
        assert_eq!(style_with("break-before: page;").break_before_parity, None);
    }
}

#[cfg(test)]
mod security_tests {
    use super::*;

    /// 規則の本数の上限の後ろの `@font-face` は、全部の解析は読まず、字体だけの読みは読む。
    #[test]
    fn a_font_face_past_the_limit_of_rules_is_read_for_the_fonts() {
        let face = "@font-face { font-family: A; src: url(a.ttf) }";
        let rules = "p { color: red }".repeat(MAX_RULES + 1);
        assert_eq!(
            StyleSheet::font_faces_of(&format!("{rules}{face}")).len(),
            1
        );
        assert!(StyleSheet::parse(&format!("{rules}{face}"))
            .font_faces
            .is_empty());
        assert_eq!(
            StyleSheet::parse(&format!("{face}{rules}"))
                .font_faces
                .len(),
            1
        );
    }

    /// CSS の大きさの上限にかかる `@font-face` は、どちらの読みでも同じになる。
    #[test]
    fn a_font_face_across_the_css_limit_reads_the_same_either_way() {
        let face = "@font-face { font-family: A; src: url(a.ttf); font-weight: 700 }";
        for short in [
            0,
            1,
            2,
            10,
            face.len() / 2,
            face.len() - 1,
            face.len(),
            face.len() + 1,
        ] {
            let css = format!("{}{face}", " ".repeat(MAX_CSS_BYTES - short));
            let whole = format!("{:?}", StyleSheet::parse(&css).font_faces);
            let faces = format!("{:?}", StyleSheet::font_faces_of(&css));
            assert_eq!(faces, whole, "{short}");
        }
    }

    /// くじで並べた CSS で、`@font-face` だけを読んだ結果が、全部を解析した結果と同じになる。
    #[test]
    fn reading_only_the_font_faces_finds_what_the_whole_parser_finds() {
        // 開く字と閉じる字の片方だけの物も混ぜて、閉じない括弧、引用符、コメントを作る。
        const PIECES: &[&str] = &[
            "@font-face {",
            "@font-face{",
            "@FONT-FACE /* { */ {",
            "@font-face-x {",
            "@media screen {",
            "@media print {",
            "@supports (display: block) {",
            "@supports (display: nope) {",
            "@supports not (display: block) {",
            "@layer a {",
            "@layer a, b;",
            "@scope (.a) {",
            "@container (min-width: 1px) {",
            "@page {",
            "@import \"x.css\";",
            "@namespace svg url(x);",
            "p {",
            "& q {",
            "{",
            "}",
            "}",
            "}",
            "font-family: A;",
            "font-family: B;",
            "src: url(a.ttf);",
            "src: url(\"b}.ttf\"), url(c.ttf);",
            "font-weight: 700;",
            "unicode-range: U+41;",
            "content: \"}@font-face{\";",
            "content: '{';",
            "/* } */",
            "/*",
            "*/",
            "\"",
            "'",
            "\\{",
            "\\\"",
            "\\",
            "(",
            ")",
            ";",
            " ",
            "\n",
            "あ",
        ];
        const HEAD: &str = "@font-face { font-family: A; src: url(a.ttf); ";
        let mut state = 0x2545_f491_4f6c_dd1du64;
        let mut draw = |n: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % n as u64) as usize
        };
        let mut found = 0;
        for _ in 0..20_000 {
            let css: String = (0..draw(40))
                .map(|_| match draw(8) {
                    0 => HEAD,
                    _ => PIECES[draw(PIECES.len())],
                })
                .collect();
            let whole = format!("{:?}", StyleSheet::parse(&css).font_faces);
            let faces = StyleSheet::font_faces_of(&css);
            assert_eq!(format!("{faces:?}"), whole, "{css:?}");
            let (kept, rules) = StyleSheet::font_face_rules(&css);
            assert_eq!(format!("{kept:?}"), whole, "{css:?}");
            let again = StyleSheet::font_faces_of(&rules);
            assert_eq!(format!("{again:?}"), whole, "{css:?} {rules:?}");
            found += faces.len();
        }
        assert!(found > 300, "{found}");
    }
    use crate::html::ElemRef;

    fn elem(tag: &str, class: Option<&str>) -> ElemRef {
        let mut e = ElemRef::bare(tag);
        e.class = class.map(crate::html::Tag::from);
        e
    }

    fn ctx() -> ResolveContext<'static> {
        ResolveContext {
            root_font_size: 40.0,
            rem_font_size: 40.0,
            page_width: 1200.0,
            font_size_cap: 1200.0,
            page_height: 1600.0,
            line_height: 1.8,
            root_line_height: 1.8,
            abs_scale: 1.0,
            color_scheme: crate::ColorScheme::Light,
            match_work: None,
            media_answers: None,
            forced_vertical: None,
            setting_vertical: None,
            unmarked_vertical: false,
            turned: false,
        }
    }

    /// 章を読み、関係の一覧を全部引ける、最初の `tag` 要素を取り出す。
    fn parsed_elem(xhtml: &str, tag: &str) -> ElemRef {
        let (_, elems, _) =
            crate::html::parse_blocks_for_layout(xhtml, "c.xhtml", SelectorRelations::all(), false);
        elems
            .find_for_test(tag)
            .expect("the element is in the chapter")
    }

    fn path(tag: &str) -> Vec<ElemRef> {
        vec![ElemRef::bare(tag)]
    }

    #[test]
    fn the_default_rules_are_parsed_once_and_shared() {
        let one = StyleSheet::parse("p { color: red }");
        let other = StyleSheet::parse("div { color: blue }");
        assert_eq!(one.rules.len(), 1);
        let shared = |sheet: &StyleSheet| std::sync::Arc::clone(sheet.ua.as_ref().unwrap());
        assert!(std::sync::Arc::ptr_eq(&shared(&one), &shared(&other)));
    }

    #[test]
    fn default_rules_ignore_the_books_namespaces() {
        let weight = |css: &str| {
            StyleSheet::parse(css)
                .resolve_path(&path("h1"), &ctx())
                .font_weight
        };
        assert_eq!(weight("p { color: red }"), 700);
        assert_eq!(weight("@namespace url(urn:other);"), 700);
    }

    #[test]
    fn default_rules_do_not_reach_other_vocabularies_elements() {
        let color = |css: &str, namespace: &str| {
            let mut a = ElemRef::bare("a");
            a.set_namespace(Some(namespace.to_string()));
            StyleSheet::parse(css).resolve_path(&[a], &ctx()).color
        };
        let plain = color("", "http://www.w3.org/1999/xhtml");
        let none = StyleSheet::parse("").resolve_path(&path("p"), &ctx()).color;
        assert_ne!(plain, none);
        for css in ["p {}", "@namespace url(http://www.w3.org/1999/xhtml);"] {
            assert_eq!(color(css, "http://www.w3.org/1999/xhtml"), plain, "{css}");
            assert_eq!(color(css, "http://www.w3.org/2000/svg"), none, "{css}");
        }
    }

    /// XHTML でない語彙の本（DTBook など）でも、既定の見た目はそのまま当たる。
    #[test]
    fn default_rules_reach_elements_of_other_book_vocabularies() {
        for namespace in [
            "http://www.daisy.org/z3986/2005/dtbook/",
            "urn:not-known",
            "http://www.w3.org/1999/xhtml/",
        ] {
            let mut h1 = ElemRef::bare("h1");
            h1.set_namespace(Some(namespace.to_string()));
            let style = StyleSheet::parse("").resolve_path(&[h1], &ctx());
            assert_eq!(style.font_weight, 700, "{namespace}");
        }
        let mut a = ElemRef::bare("a");
        a.set_namespace(Some("http://www.w3.org/1998/Math/MathML".to_string()));
        let none = StyleSheet::parse("").resolve_path(&path("p"), &ctx()).color;
        assert_eq!(StyleSheet::parse("").resolve_path(&[a], &ctx()).color, none);
    }

    #[test]
    fn a_default_rule_for_a_pseudo_element_takes_effect() {
        let mut ua = StyleSheet::default();
        ua.parse_into("q::before { content: \"x\" }", Origin::Ua);
        let mut css = StyleSheet::parse("");
        css.ua = Some(std::sync::Arc::new(ua));
        let parent = ComputedStyle::default();
        let style =
            css.resolve_pseudo_with_parent(&[&ElemRef::bare("q")], &parent, &ctx(), "before");
        assert_eq!(style.and_then(|s| s.content).as_deref(), Some("\"x\""));
    }

    #[test]
    fn rules_under_one_condition_share_it() {
        let sheet = StyleSheet::parse(
            "@media screen { p { color: red } q { color: red } }
             @scope (.a) { p { color: red } q { color: red } }",
        );
        let rules = &sheet.rules;
        assert_eq!(rules.len(), 4);
        assert_eq!(rules[0].conditions.as_ptr(), rules[1].conditions.as_ptr());
        let scope = |i: usize| rules[i].scope.as_deref().map(std::ptr::from_ref);
        assert!(scope(2).is_some() && scope(2) == scope(3));
    }

    #[test]
    fn a_very_long_query_does_not_match() {
        let long = "x".repeat(5000);
        let color = |css: String| {
            StyleSheet::parse(&css)
                .resolve_path(&path("p"), &ctx())
                .color
        };
        let none = color(String::new());
        for at in [
            format!("@media screen, {long}"),
            format!("@container (min-width: 0px), {long}"),
        ] {
            assert_eq!(color(format!("{at} {{ p {{ color: red }} }}")), none);
        }
    }

    #[test]
    fn long_layer_names_keep_their_rules_and_take_bounded_room() {
        let long = "x".repeat(3000);
        let css = format!(
            "@layer {long} {{ p {{ color: red }} }} @layer b {{ p {{ color: blue }} }}
             @layer c {{ @layer {long} {{ q {{ color: red }} }} }}"
        );
        let sheet = StyleSheet::parse(&css);
        assert_eq!(sheet.rules.len(), 3);
        // 名前の無い層として順に並ぶので、後の層が勝つ。
        let blue = StyleSheet::parse("p { color: blue }").resolve_path(&path("p"), &ctx());
        assert_eq!(sheet.resolve_path(&path("p"), &ctx()).color, blue.color);
        assert!(sheet.layer_order.iter().all(|name| name.len() <= 1024));
        let many = format!("@layer {long}{} {{ }}", ".a".repeat(300));
        let stored: usize = StyleSheet::parse(&many)
            .layer_order
            .iter()
            .map(String::len)
            .sum();
        assert!(stored < 4096, "{stored}");
    }

    #[test]
    fn dotted_layer_names_are_read_in_linear_time() {
        crate::test_scaling::assert_not_quadratic("層の名前の部品の数", 16_000, |n| {
            let css = format!("@layer a{} {{ p {{ color: red }} }}", ".a".repeat(n));
            let start = crate::test_scaling::Stopwatch::start();
            let sheet = StyleSheet::parse(&css);
            let took = start.elapsed();
            assert_eq!(sheet.rules.len(), 1);
            took
        });
    }

    #[test]
    fn conditions_count_against_the_matching_work() {
        let spent = |css: &str| {
            let work = std::cell::Cell::new(100);
            let context = ResolveContext {
                match_work: Some(&work),
                ..ctx()
            };
            StyleSheet::parse(css).resolve_path(&path("p"), &context);
            100 - work.get()
        };
        // 条件が当てはまらない規則は照合まで進まないので、増える分は条件の評価。
        for under in ["@container style(--a: 1)", "@media (max-width: 1px)"] {
            assert!(spent(&format!("{under} {{ p {{ color: red }} }}")) > spent(""));
        }
    }

    #[test]
    fn a_layer_statement_places_the_parent_layer_first() {
        let color = |css: &str| {
            StyleSheet::parse(css)
                .resolve_path(&path("p"), &ctx())
                .color
        };
        // `a` は 1 行目で `c` より先に並ぶので、`c` が勝つ。
        let css = "@layer a.b; @layer a.b { p { color: red } }
                   @layer c { p { color: blue } } @layer a { p { color: red } }";
        assert_eq!(color(css), color("p { color: blue }"));
    }

    #[test]
    fn media_answers_follow_the_page_they_are_asked_about() {
        let css = StyleSheet::parse("@media (MIN-WIDTH: 1000px) { p { color: red } }");
        let red = |width: f32| {
            let context = ResolveContext {
                page_width: width,
                ..ctx()
            };
            css.resolve_path(&path("p"), &context).color == [255, 0, 0, 255]
        };
        assert!(red(1200.0) && !red(800.0) && red(1200.0));
    }

    #[test]
    fn a_query_is_read_up_to_its_ceiling() {
        let color = |len: usize| {
            let tail = "and (min-width:1px)";
            let query = format!(
                "screen{}{tail}",
                " ".repeat(len - "screen".len() - tail.len())
            );
            let css = format!("@media {query}{{ p {{ color: red }} }}");
            StyleSheet::parse(&css)
                .resolve_path(&path("p"), &ctx())
                .color
        };
        assert_eq!(color(4096), [255, 0, 0, 255]);
        assert_ne!(color(4097), [255, 0, 0, 255]);
    }

    /// 長い親の下に短い子の規則がたくさんある、ふつうの形の入れ子は 1 本も落とさない。
    #[test]
    fn many_short_rules_under_a_long_parent_are_all_read() {
        let parent = ".article .body .section .paragraph .emphasis .term .note .figure .caption x";
        for parent in [parent.to_string(), format!("{parent}, {parent}y")] {
            let children = (0..2000).fold(String::new(), |mut css, i| {
                css.push_str(&format!("& .c{i} {{color:red}}"));
                css
            });
            let sheet = StyleSheet::parse(&format!("{parent} {{ {children} }}"));
            assert_eq!(sheet.rules.len(), 2000);
        }
    }

    #[test]
    fn a_nested_rule_matches_and_weighs_as_is_of_its_parent() {
        let color = |css: &str| {
            let mut p = ElemRef::bare("p");
            p.class = Some("x".into());
            let mut outer = ElemRef::bare("div");
            outer.class = Some("a".into());
            StyleSheet::parse(css)
                .resolve_path(&[outer, p], &ctx())
                .color
        };
        let red = [255, 0, 0, 255];
        for css in [
            "p.x { color: blue } .a { & p { color: red } }",
            ".a { p { color: red } } p { color: blue }",
            ".a { > p { color: red } }",
            "#no, .a { & > p { color: red } } .a p.x { color: blue }",
            ".a { && p { color: red } } .a p { color: blue }",
            "p { &.x { color: red } } .x { color: blue }",
            "p { :not(& + q) { color: red } }",
            ".a { p { @media screen { color: red } } } p { color: blue }",
            ".a { @scope { p { color: red } } }",
        ] {
            assert_eq!(color(css), red, "{css}");
        }
    }

    #[test]
    fn nested_rules_share_their_parent() {
        let sheet = StyleSheet::parse(".a { color: red; @media screen { color: blue } }");
        assert_eq!(sheet.rules.len(), 2);
        assert_eq!(
            sheet.rules[0].selectors.as_ptr(),
            sheet.rules[1].selectors.as_ptr()
        );
    }

    #[test]
    fn nesting_does_not_multiply_the_parsed_size() {
        let refs = "&&&&&&&&";
        let mut css = "color: red".to_string();
        for _ in 0..6 {
            css = format!("{refs} {{ {css} }}");
        }
        let css = format!("p {{ {css} }}");
        assert!(StyleSheet::parse(&css).rules.is_empty());
        // 大きい親のセレクタを、中の規則が何度も使い回す形。
        let parent = ".a".repeat(50_000);
        let body = "@media screen { color: red }".repeat(200);
        let sheet = StyleSheet::parse(&format!("p{parent} {{ {body} }}"));
        assert!(sheet.rules.len() < 20, "{}", sheet.rules.len());
        // ふつうの入れ子は、今までどおり当たる。
        let nested = StyleSheet::parse(".c { & p { color: red } @media screen { color: blue } }");
        assert_eq!(nested.rules.len(), 2);
    }

    /// 回帰の見張り。クラスの列を伸ばし直す前の実装でも通る。
    #[test]
    fn many_classes_in_one_compound_are_read_in_linear_time() {
        crate::test_scaling::assert_not_quadratic("複合のクラスの数", 25_000, |n| {
            let css = format!("{} {{ color: red }}", ".a".repeat(n));
            let start = crate::test_scaling::Stopwatch::start();
            let sheet = StyleSheet::parse(&css);
            let took = start.elapsed();
            assert_eq!(sheet.rules.len(), 1);
            took
        });
    }

    #[test]
    fn rule_flood_is_capped() {
        let css = "p { color: red; }".repeat(MAX_RULES + 5000);
        let sheet = StyleSheet::parse(&css);
        assert!(sheet.rules.len() <= MAX_RULES + 16);
    }

    #[test]
    fn indexed_rules_and_pseudos_match_all_buckets() {
        let css = r#"
            * { letter-spacing: 1px; }
            p, .note { font-weight: 700; }
            #hero { color: #112233; }
            [data-k="v"] { text-decoration: underline; }
            p::before { content: ">>"; }
        "#;
        let sheet = StyleSheet::parse(css);
        assert!(sheet.has_pseudo("before"));
        assert!(!sheet.has_pseudo("after"));
        assert!(!sheet.has_pseudo("first-line"));

        let mut p = elem("p", Some("other note"));
        p.set_attrs(vec![
            ("id".to_string(), "hero".to_string()),
            ("data-k".to_string(), "v".to_string()),
        ]);
        let chain = vec![elem("body", None), p];
        let st = sheet.resolve_path(&chain, &ctx());
        assert_eq!(st.letter_spacing, 1.0);
        assert_eq!(st.font_weight, 700);
        assert_eq!(st.color, [0x11, 0x22, 0x33, 0xff]);
        assert!(st.underline);

        let via_public = sheet.resolve_pseudo(&chain, &ctx(), "before");
        let chain_refs: Vec<&ElemRef> = chain.iter().collect();
        let via_parent = sheet.resolve_pseudo_with_parent(&chain_refs, &st, &ctx(), "before");
        assert_eq!(
            via_public.as_ref().and_then(|s| s.content.as_deref()),
            Some("\">>\"")
        );
        assert_eq!(
            via_parent.as_ref().and_then(|s| s.content.as_deref()),
            via_public.as_ref().and_then(|s| s.content.as_deref())
        );
        assert!(sheet.resolve_pseudo(&chain, &ctx(), "after").is_none());
    }

    #[test]
    fn import_is_not_followed() {
        let sheet =
            StyleSheet::parse("@import url(https://example.com/evil.css); p { color: red; }");
        let style = sheet.resolve_path(&path("p"), &ctx());
        assert_eq!(style.color, [255, 0, 0, 255]);
        assert!(sheet.font_faces.is_empty());
    }

    #[test]
    fn extreme_lengths_are_rejected_or_clamped() {
        let sheet = StyleSheet::parse("p { font-size: 1e999px; line-height: 0; margin: 1e30px; }");
        let style = sheet.resolve_path(&path("p"), &ctx());
        assert!(style.font_size.is_finite() && style.font_size <= 1600.0);
        assert!(style
            .line_height
            .is_none_or(|lh| (0.0..=10.0).contains(&lh.ratio(style.font_size))));
        assert!(style.margin_top.is_finite());
        let sheet = StyleSheet::parse("p { font-size: 99999px; }");
        let style = sheet.resolve_path(&path("p"), &ctx());
        assert!(style.font_size <= 1600.0);
    }

    #[test]
    fn deeply_nested_selector_functions_are_dropped_without_overflow() {
        // 入れ子の深さに上限が無かったころは、数 KB で再帰があふれて落ちた。
        for name in ["not", "is", "where", "has"] {
            let depth = 100_000;
            let selector = format!("p:{name}(",).repeat(depth) + "a" + &")".repeat(depth);
            let sheet = StyleSheet::parse(&format!("{selector} {{ color: red; }}"));
            let style = sheet.resolve_path(&path("p"), &ctx());
            assert_ne!(style.color, [255, 0, 0, 255], "{name}");
        }
        // 深さが上限以内なら、これまでどおり効く。
        let ok = "p:is(".repeat(MAX_SELECTOR_NESTING) + "p" + &")".repeat(MAX_SELECTOR_NESTING);
        let sheet = StyleSheet::parse(&format!("{ok} {{ color: red; }}"));
        let style = sheet.resolve_path(&path("p"), &ctx());
        assert_eq!(style.color, [255, 0, 0, 255]);
        let over =
            "p:is(".repeat(MAX_SELECTOR_NESTING + 1) + "p" + &")".repeat(MAX_SELECTOR_NESTING + 1);
        let sheet = StyleSheet::parse(&format!("{over} {{ color: red; }}"));
        let style = sheet.resolve_path(&path("p"), &ctx());
        assert_ne!(style.color, [255, 0, 0, 255]);
    }

    #[test]
    fn selector_chain_is_capped() {
        let selector = "div ".repeat(MAX_SELECTOR_PARTS + 10) + "p";
        let sheet = StyleSheet::parse(&format!("{selector} {{ color: red; }}"));
        let style = sheet.resolve_path(&path("p"), &ctx());
        assert_ne!(style.color, [255, 0, 0, 255]);
    }

    #[test]
    fn media_conditions_are_evaluated() {
        // ctx is 1200x1600 portrait.
        let sheet = StyleSheet::parse(
            "@media (max-width: 600px) { p { color: red; } } \
             @media (min-width: 600px) { p { color: blue; } } \
             @media print { p { color: green; } } \
             @media screen and (orientation: portrait) { p { font-weight: bold; } } \
             @media not screen { p { font-style: italic; } }",
        );
        let style = sheet.resolve_path(&path("p"), &ctx());
        assert_eq!(style.color, [0, 0, 255, 255]);
        assert_eq!(style.font_weight, 700);
        assert!(!style.italic);
    }

    #[test]
    fn supports_conditions_are_evaluated() {
        let sheet = StyleSheet::parse(
            "@supports (display: flex) { p { color: red; } } \
             @supports (display: made-up) { p { color: blue; } } \
             @supports not (unknown-prop: 1) { p { font-weight: bold; } }",
        );
        let style = sheet.resolve_path(&path("p"), &ctx());
        assert_eq!(style.color, [255, 0, 0, 255]);
        assert_eq!(style.font_weight, 700);
    }

    #[test]
    fn flex_and_grid_properties_parse() {
        let sheet = StyleSheet::parse(
            "div { display: flex; flex-direction: column; justify-content: space-between; \
                   align-items: center; gap: 10px 20px; } \
             section { display: grid; grid-template-columns: repeat(2, 1fr) 100px; }",
        );
        let style = sheet.resolve_path(&path("div"), &ctx());
        assert_eq!(style.display, Display::Flex);
        assert_eq!(style.flex_direction, FlexDirection::Column);
        assert_eq!(style.justify_content, JustifyContent::SpaceBetween);
        assert_eq!(style.align_items, AlignItems::Center);
        assert_eq!(style.gap, (10.0, 20.0));
        let style = sheet.resolve_path(&path("section"), &ctx());
        assert_eq!(style.display, Display::Grid);
        assert_eq!(
            style.grid_template_columns,
            vec![TrackSize::Fr(1.0), TrackSize::Fr(1.0), TrackSize::Px(100.0)]
        );
    }
    #[test]
    fn attribute_and_structural_selectors() {
        let sheet = StyleSheet::parse(
            "p[data-kind='note'] { color: red; }              p[data-kind^='no'] { font-weight: bold; }              p:first-child { text-indent: 0; }              p:nth-child(2n+1) { letter-spacing: 0.1em; }              div:has(> img) { border: 1px solid black; }              h1 + p { color: blue; }              p:not(.keep) { font-style: italic; }",
        );
        let mut p = elem("p", None);
        p.set_attrs(vec![("data-kind".to_string(), "note".to_string())]);
        p.sibling_index = 0;
        p.sibling_count = 3;
        p.type_index = 0;
        p.type_count = 3;
        let style = sheet.resolve_path(&[elem("body", None), elem("div", None), p], &ctx());
        assert_eq!(style.color, [255, 0, 0, 255]);
        assert_eq!(style.font_weight, 700);
        assert_eq!(style.text_indent, Some(0.0));
        assert!(style.letter_spacing > 0.0);
        assert!(style.italic);

        // `:has(> img)`: 子に画像を持つ `div`。関係の一覧は、章の木から引く。
        let div = parsed_elem("<div><img src=\"a.png\"/></div>", "div");
        let style = sheet.resolve_path(&[elem("body", None), div], &ctx());
        assert!(style.border_width > 0.0);

        // Adjacent sibling.
        let p = parsed_elem("<h1>t</h1><p class=\"keep\">x</p>", "p");
        let style = sheet.resolve_path(&[elem("body", None), p], &ctx());
        assert_eq!(style.color, [0, 0, 255, 255]);
        assert!(!style.italic);
    }

    #[test]
    fn length_expressions_split_at_the_last_top_level_operator() {
        let ctx = ctx();
        let px = |v: &str| parse_length(v, 10.0, &ctx);
        for (value, expected) in [
            ("calc(10px - 3px - 2px)", Some(5.0)),
            ("calc(2px + 3px * 4)", Some(14.0)),
            ("calc((2px + 3px) * 4)", Some(20.0)),
            ("calc(24px / 2 / 3)", Some(4.0)),
            ("CALC(2EM + 1PX)", Some(21.0)),
            ("max(calc(1em - 4px), -2px)", Some(6.0)),
            ("-3px", Some(-3.0)),
            ("calc(１px + 2px)", None),
            ("calc(2px +)", None),
        ] {
            assert_eq!(px(value), expected, "{value}");
        }
    }

    #[test]
    fn calc_var_and_colour_functions() {
        let sheet = StyleSheet::parse(
            ":root { --accent: #b03060; --pad: calc(0.5em + 10px); }              p { color: var(--accent); padding: var(--pad);                  width: calc(100% - 200px);                  background-color: color-mix(in srgb, red 50%, blue); }              span { color: hsl(120 100% 25%); }              em { color: oklch(0.7 0.1 180); }",
        );
        let style = sheet.resolve_path(&path("p"), &ctx());
        assert_eq!(style.color, [0xb0, 0x30, 0x60, 255]);
        assert_eq!(style.padding_sides, [30.0; 4]);
        assert_eq!(style.width, Some(1000.0));
        let bg = style.background_color.expect("color-mix");
        assert!(bg[0] > 100 && bg[2] > 100, "purple-ish: {bg:?}");
        let style = sheet.resolve_path(&path("span"), &ctx());
        assert_eq!(style.color, [0, 128, 0, 255]);
        let style = sheet.resolve_path(&path("em"), &ctx());
        assert!(
            style.color[1] > style.color[0],
            "teal-ish: {:?}",
            style.color
        );
    }

    #[test]
    fn paint_properties_parse() {
        let sheet = StyleSheet::parse(
            "div { position: relative; left: 10px; z-index: 3;                    transform: rotate(5deg) scale(0.9);                    background: linear-gradient(90deg, red, blue);                    box-shadow: 4px 6px 12px rgba(0,0,0,0.4), inset 0 0 8px #000;                    filter: sepia(0.5) blur(2px);                    clip-path: circle(40% at 50% 50%);                    outline: 3px dashed red; outline-offset: 4px; }",
        );
        let style = sheet.resolve_path(&path("div"), &ctx());
        assert_eq!(style.position, Position::Relative);
        assert_eq!(style.inset[3], Some(10.0));
        assert_eq!(style.z_index, 3);
        assert_eq!(style.transform.len(), 2);
        let backgrounds = style.backgrounds.as_deref().expect("layers");
        assert!(matches!(
            backgrounds.pictures[..],
            [BackgroundPicture::Gradient(_)]
        ));
        assert_eq!(style.box_shadow.len(), 2);
        assert!(style.box_shadow[1].inset);
        assert_eq!(style.filter.len(), 2);
        assert!(style.clip_path.is_some());
        assert_eq!(style.outline_width, 3.0);
        assert_eq!(style.outline_offset, 4.0);
    }

    #[test]
    fn counter_styles_and_pseudo_content() {
        let sheet = StyleSheet::parse(
            "@counter-style circled { system: cyclic;                symbols: '①' '②' '③'; suffix: ' '; }              .c { counter-reset: item; }              .c p { counter-increment: item; }              .c p::before { content: counter(item, circled); }",
        );
        assert_eq!(
            format_counter_named(2, "circled", sheet.counter_styles.get("circled")),
            "②"
        );
        assert_eq!(format_counter_named(3, "lower-roman", None), "iii");
        assert_eq!(format_counter_named(2, "hiragana", None), "い");
        let p = elem("p", None);
        let pseudo = sheet
            .resolve_pseudo(
                &[elem("body", None), elem("div", Some("c")), p],
                &ctx(),
                "before",
            )
            .expect("::before style");
        assert_eq!(pseudo.content.as_deref(), Some("counter(item, circled)"));
    }
}

/// Public wrapper for layout's generated-content handling.
pub fn split_value_tokens_pub(v: &str) -> Vec<String> {
    split_value_tokens(v)
}

/// Strip surrounding quotes and CSS escapes from a string token.
pub fn unquote_pub(token: &str) -> String {
    let t = token.trim();
    let inner = if (t.starts_with('"') && t.ends_with('"') && t.len() >= 2)
        || (t.starts_with('\'') && t.ends_with('\'') && t.len() >= 2)
    {
        &t[1..t.len() - 1]
    } else {
        t
    };
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some(n) if n.is_ascii_hexdigit() => {
                    let mut hex = String::new();
                    hex.push(n);
                    for _ in 0..5 {
                        match chars.clone().next() {
                            Some(h) if h.is_ascii_hexdigit() => {
                                hex.push(h);
                                chars.next();
                            }
                            _ => break,
                        }
                    }
                    if let Some(ch) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                        out.push(ch);
                    }
                }
                Some(n) => out.push(n),
                None => {}
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Format a counter by style name: `@counter-style` definitions
/// first, then the built-in systems.
pub fn format_counter_named(value: i64, name: &str, custom: Option<&CounterStyle>) -> String {
    if let Some(style) = custom {
        let in_range = style
            .range
            .map(|(lo, hi)| value >= lo && value <= hi)
            .unwrap_or(true);
        if in_range {
            return format_counter(style, value);
        }
        if let Some(fallback) = &style.fallback {
            return format_counter_named(value, fallback, None);
        }
        return value.to_string();
    }
    match name {
        "decimal" => value.to_string(),
        "decimal-leading-zero" => {
            if value < 0 {
                format!("-{:02}", value.unsigned_abs())
            } else {
                format!("{value:02}")
            }
        }
        "lower-alpha" | "lower-latin" | "upper-alpha" | "upper-latin" => {
            if value <= 0 {
                return value.to_string();
            }
            let upper = name.starts_with("upper");
            let mut n = value as u64;
            let mut out = String::new();
            while n > 0 {
                n -= 1;
                let c = (b'a' + (n % 26) as u8) as char;
                out.push(if upper { c.to_ascii_uppercase() } else { c });
                n /= 26;
            }
            out.chars().rev().collect()
        }
        "lower-roman" | "upper-roman" => {
            if !(1..=3999).contains(&value) {
                return value.to_string();
            }
            let table = [
                (1000, "m"),
                (900, "cm"),
                (500, "d"),
                (400, "cd"),
                (100, "c"),
                (90, "xc"),
                (50, "l"),
                (40, "xl"),
                (10, "x"),
                (9, "ix"),
                (5, "v"),
                (4, "iv"),
                (1, "i"),
            ];
            let mut n = value;
            let mut out = String::new();
            for (v, numeral) in table {
                while n >= v {
                    out.push_str(numeral);
                    n -= v;
                }
            }
            if name.starts_with("upper") {
                out.to_ascii_uppercase()
            } else {
                out
            }
        }
        "hiragana" | "hiragana-iroha" | "katakana" | "katakana-iroha" => {
            let kana: Vec<char> = match name {
                "hiragana" => "あいうえおかきくけこさしすせそたちつてとなにぬねのはひふへほまみむめもやゆよらりるれろわをん".chars().collect(),
                "katakana" => "アイウエオカキクケコサシスセソタチツテトナニヌネノハヒフヘホマミムメモヤユヨラリルレロワヲン".chars().collect(),
                "hiragana-iroha" => "いろはにほへとちりぬるをわかよたれそつねならむうゐのおくやまけふこえてあさきゆめみしゑひもせす".chars().collect(),
                _ => "イロハニホヘトチリヌルヲワカヨタレソツネナラムウヰノオクヤマケフコエテアサキユメミシエヒモセス".chars().collect(),
            };
            if value <= 0 {
                return value.to_string();
            }
            let base = kana.len() as u64;
            let mut n = value as u64;
            let mut out = String::new();
            while n > 0 {
                n -= 1;
                out.push(kana[(n % base) as usize]);
                n /= base;
            }
            out.chars().rev().collect()
        }
        "cjk-decimal" => {
            const DIGITS: [char; 10] = ['〇', '一', '二', '三', '四', '五', '六', '七', '八', '九'];
            if value < 0 {
                return value.to_string();
            }
            value
                .to_string()
                .chars()
                .map(|c| DIGITS[c.to_digit(10).unwrap_or(0) as usize])
                .collect()
        }
        "disc" => "•".to_string(),
        "circle" => "◦".to_string(),
        "square" => "▪".to_string(),
        "none" => String::new(),
        _ => value.to_string(),
    }
}

#[cfg(test)]
pub(crate) mod probe_tests {
    use super::*;

    fn with_env<T>(run: impl FnOnce(&DeclEnv<'_>, &ComputedStyle) -> T) -> T {
        let sheet = StyleSheet::default();
        let ctx = ResolveContext {
            root_font_size: 16.0,
            rem_font_size: 16.0,
            page_width: 600.0,
            page_height: 800.0,
            font_size_cap: 800.0,
            line_height: 1.8,
            root_line_height: 1.8,
            abs_scale: 1.0,
            color_scheme: crate::ColorScheme::Light,
            match_work: None,
            media_answers: None,
            forced_vertical: None,
            setting_vertical: None,
            unmarked_vertical: false,
            turned: false,
        };
        let parent = ComputedStyle::default();
        let env = DeclEnv {
            em: 16.0,
            parent_font: 16.0,
            ctx: &ctx,
            parent: &parent,
            parent_lh: 1.8,
            sheet: &sheet,
            flow: None,
        };
        let initial = ComputedStyle {
            font_size: 16.0,
            text_indent: Some(0.0),
            ..ComputedStyle::default()
        };
        run(&env, &initial)
    }

    /// `later` が、先に当てた `earlier` の跡を残さないか。
    pub(crate) fn erases(name: &str, earlier: &str, later: &str) -> bool {
        with_env(|env, initial| {
            let mut both = initial.clone();
            apply_declaration(&mut both, name, earlier, env);
            apply_declaration(&mut both, name, later, env);
            let mut alone = initial.clone();
            apply_declaration(&mut alone, name, later, env);
            format!("{both:?}") == format!("{alone:?}")
        })
    }

    /// 当てる前に物理の名前に読み替えるので、比べに来ない名前。
    fn is_logical(name: &str) -> bool {
        ["margin-", "padding-", "border-", "inset-"]
            .iter()
            .any(|group| {
                name.strip_prefix(group)
                    .is_some_and(|rest| rest.starts_with("block") || rest.starts_with("inline"))
            })
    }

    /// `style` の性質 `name` を初期値に戻す。
    fn reset(style: &mut ComputedStyle, name: &str, initial: &ComputedStyle, env: &DeclEnv<'_>) {
        // `initial` を読まない当て方の性質は、初期値を書いて戻す。
        const INITIALS: &[(&str, &str)] = &[
            ("grid-auto-columns", "auto"),
            ("grid-auto-rows", "auto"),
            ("ruby-align", "space-around"),
        ];
        // `text-emphasis` のまとめ書きは、形と色だけを決める。表の写しは印の位置も戻すので、
        // 中身の 2 つを戻す。
        if name == "text-emphasis" {
            for longhand in ["text-emphasis-style", "text-emphasis-color"] {
                wide::apply(style, longhand, wide::Wide::Initial, initial, initial);
            }
            return;
        }
        if let Some((_, value)) = INITIALS.iter().find(|(known, _)| *known == name) {
            apply_declaration(style, name, value, env);
        } else if !wide::apply(style, name, wide::Wide::Initial, initial, initial) {
            apply_declaration(style, name, "initial", env);
        }
    }

    /// 読めない値が指定を変える当て方は、前の値を消すものに限る。足し込む当て方や、一部だけを
    /// 消す当て方が入ると、効いていない宣言を勝ちと言ってしまう。性質が前に持っていた値が残るかは、
    /// その性質を初期値に戻してから当てた結果と比べて見る。戻し方が欄の一部にしか届かない性質が
    /// あるので、比べる指定に自分の名前がある性質は、その値を先に当てた結果とも比べる。
    #[test]
    fn an_unread_value_that_changes_a_style_erases_the_earlier_one() {
        let probes = super::parse_decls(explain::PROBE_DECLS);
        let mut wrong: Vec<&str> = SUPPORTED_PROPERTIES
            .iter()
            .copied()
            .filter(|name| !is_logical(name))
            .filter(|name| {
                let own = probes.iter().find(|(probe, _, _)| &**probe == *name);
                with_env(|env, initial| {
                    let set = probe_base(initial, env);
                    let mut over_set = (*set).clone();
                    apply_declaration(&mut over_set, name, UNREAD, env);
                    let mut over_reset = (*set).clone();
                    reset(&mut over_reset, name, initial, env);
                    apply_declaration(&mut over_reset, name, UNREAD, env);
                    format!("{over_set:?}") != format!("{set:?}")
                        && (format!("{over_set:?}") != format!("{over_reset:?}")
                            || own.is_some_and(|(_, value, _)| !erases(name, value, UNREAD)))
                })
            })
            .collect();
        wrong.sort_unstable();
        // `column-gap` は `KEEPS_EARLIER` で扱う。残りの 3 つは前の値に足す当て方で、跡は書き込む
        // 先が決まらない名前として扱い、勝ちを言わない。
        assert_eq!(wrong, ["column-gap", "rotate", "scale", "translate"]);
        for name in ["translate", "rotate", "scale"] {
            assert!(explain::written(name).iter().all(|w| !w.certain), "{name}");
        }
    }

    /// 比べる指定は、扱う性質の全部が初期値でない。性質を足した時の抜けを見つける。
    #[test]
    fn the_probe_base_sets_every_supported_property() {
        with_env(|env, initial| {
            let set = probe_base(initial, env);
            let before = format!("{set:?}");
            let missing: Vec<&str> = SUPPORTED_PROPERTIES
                .iter()
                .copied()
                // `font-size` は読み方で確かめ、`background-attachment` は組版が読まないので、
                // 比べる指定を持たない。
                .filter(|name| !["font-size", "background-attachment"].contains(name))
                .filter(|name| !is_logical(name))
                .filter(|name| {
                    let mut back = (*set).clone();
                    reset(&mut back, name, initial, env);
                    format!("{back:?}") == before
                })
                .collect();
            assert_eq!(missing, Vec::<&str>::new());
        });
    }
}
