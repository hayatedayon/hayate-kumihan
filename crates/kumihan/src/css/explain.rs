//! 1 つの要素のカスケードの跡。組版は記録しない（記録の引数が `None` の呼び出し）。

use super::{charge_match_work, finish_step, parse_color, tier, valid, wide};
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};

use super::{
    is_font_size_keyword, parse_font_size, parse_length, parse_length_or_auto, parse_line_height,
    parse_selector, parse_text_indent, selector_matches, selector_pseudo_element, split_top_level,
    split_value_tokens, strip_comments_with, within_css_limit, DeclEnv, MatchCtx, Origin, ParseCtx,
    Rule, MAX_SELECTORS_PER_RULE, NESTING_FLOOR, NESTING_PER_SOURCE_BYTE, UA_CSS,
};
use super::{
    ComputedStyle, Declaration, Display, ElemRef, ElementWritingMode, MatchedDecl, ResolveContext,
    StyleSheet, TextAlign,
};

/// 跡に残す宣言の数の上限。要素 1 つ分。
pub(crate) const MAX_CANDIDATES: usize = 4096;
/// 跡に残す文字列の長さの上限（字）。
pub(crate) const MAX_TEXT: usize = 256;

/// 宣言が出たシート。`order` はそのシートの中の規則の番号。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Slot {
    Ua,
    Main,
    User,
    /// HTML の属性から作った宣言。
    Attribute,
    /// `style` 属性。
    Inline,
}

/// 当たった宣言 1 つ。
#[derive(Debug, Clone)]
pub(crate) struct Candidate {
    pub slot: Slot,
    pub order: usize,
    pub tier: u8,
    pub specificity: (u32, u32, u32),
    /// 書かれた名前と値。`var()` を解く前の値。
    pub name: String,
    pub value: String,
    /// シートの規則から来た宣言の、規則の見分け方。
    pub rule: Option<RuleRef>,
    /// 読み直して集めた規則の文。
    pub text: Option<Arc<RuleText>>,
    /// 宣言のあるシートと行。
    pub href: Option<String>,
    pub line: Option<u32>,
}

/// 読み直して集めた規則が同じ規則かを確かめる値と、当たったセレクタ。
#[derive(Debug, Clone)]
pub(crate) struct RuleRef {
    /// 規則のセレクタの何番目が当たったか。
    pub selector: Option<usize>,
    /// シートの規則の数。
    pub sheet_rules: usize,
    /// 規則の宣言の指紋。
    pub fingerprint: u64,
}

/// 規則の文。
#[derive(Debug, Default)]
pub(crate) struct RuleText {
    /// 同じ前置きの規則は分け合う。言わないときは空。
    pub selectors: Arc<[String]>,
    pub layer: Option<String>,
    pub conditions: Vec<String>,
    pub scoped: bool,
    pub fingerprint: u64,
    /// 規則があるシートの部分の番号と、その部分の中の始まりのバイトの位置。
    pub part: usize,
    pub offset: Option<usize>,
}

/// 取り消しを聞く口。
#[derive(Default, Clone, Copy)]
pub(crate) struct Cancel<'c>(pub Option<&'c dyn Fn() -> bool>);

impl std::fmt::Debug for Cancel<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Cancel")
    }
}

/// 当てる所で宣言がどうなったか。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// 当てた。`inherit` は `inherit`（と `unset` で継ぐ性質）のとき。
    Applied {
        inherit: bool,
    },
    Invalid,
    /// 設定が決めるので読まない。
    SettingDecides,
    /// 色を書けない性質の `light-dark()`。
    NotAColour,
    /// 当てる側が値を読んだと言えない。
    Unclear,
    /// `revert` した。値は `to` 番目の候補の宣言がくれた。
    Reverted {
        to: usize,
    },
}

/// 当てた宣言の 1 回分。論理の名前は、読み替えた後の物理の名前。
#[derive(Debug, Clone)]
pub(crate) struct Event {
    pub candidate: usize,
    pub property: String,
    pub outcome: Outcome,
}

#[derive(Debug, Default)]
pub(crate) struct ElementRecord<'c> {
    /// 呼び出しが取り消されたか。宣言を確かめる回りで見る。
    pub cancel: Cancel<'c>,
    pub candidates: Vec<Candidate>,
    pub events: Vec<Event>,
    /// 当てる並びの何番目が、`candidates` の何番目か。並びから外した宣言は抜ける。
    live: Vec<usize>,
    pub truncated: bool,
}

impl Candidate {
    pub(crate) fn is_important(&self) -> bool {
        matches!(
            self.tier,
            tier::BOOK_IMPORTANT | tier::INLINE_IMPORTANT | tier::USER_IMPORTANT
        )
    }

    pub(crate) fn is_user_agent(&self) -> bool {
        self.tier == tier::UA
    }
}

pub(crate) fn clip(text: &str) -> String {
    match text.char_indices().nth(MAX_TEXT) {
        Some((end, _)) => text[..end].to_string(),
        None => text.to_string(),
    }
}

impl ElementRecord<'_> {
    /// 当てる並びの `at` 番目を控えているか。控えない宣言は、読んだかを確かめない。
    pub(super) fn keeps(&self, at: usize) -> bool {
        self.live.get(at).is_some_and(|&at| at != usize::MAX)
    }

    pub(super) fn cancelled(&self) -> bool {
        self.cancel.0.is_some_and(|cancelled| cancelled())
    }

    /// 並べ終えた宣言を、その順で控える。並びは弱い順なので、上限を超える時は、呼ぶ側が弱い方を
    /// `keep` でなくする。
    pub(super) fn candidate(&mut self, decl: &MatchedDecl<'_>, slot: Slot, keep: bool) {
        if !keep || self.candidates.len() >= MAX_CANDIDATES {
            self.truncated = true;
            self.live.push(usize::MAX);
            return;
        }
        self.live.push(self.candidates.len());
        self.candidates.push(Candidate {
            slot,
            order: decl.4,
            tier: decl.0,
            specificity: decl.2,
            name: clip(&decl.5),
            value: clip(&decl.6),
            rule: None,
            text: None,
            href: None,
            line: None,
        });
    }

    /// 当てる並びの `at` 番目を、`property` として記録する。
    pub(super) fn event(&mut self, at: usize, property: &str, outcome: Outcome) {
        let Some(&candidate) = self.live.get(at).filter(|&&at| at != usize::MAX) else {
            return;
        };
        if self.events.len() >= MAX_CANDIDATES {
            self.truncated = true;
            return;
        }
        self.events.push(Event {
            candidate,
            // 名前は切らない。切ると、頭が同じ長い独自の性質が 1 つにまとまる。宣言の名前の長さは
            // CSS の大きさで止まる。
            property: property.to_string(),
            outcome,
        });
    }

    /// 当てる並びの `at` 番目が `from` 番目の宣言へ戻ったことを記録する。
    pub(super) fn reverted(&mut self, at: usize, from: usize, property: &str) {
        let to = self.live.get(from).copied().unwrap_or(usize::MAX);
        // 戻り先が控えの外なら、どの宣言の値かを言えない。
        let outcome = if to == usize::MAX {
            Outcome::Unclear
        } else {
            Outcome::Reverted { to }
        };
        self.event(at, property, outcome);
    }

    /// 並びから `keep` でない宣言を外す前に呼ぶ。外す宣言は `outcome` で記録する。
    pub(super) fn drop_decls(
        &mut self,
        keep: &[bool],
        matched: &[MatchedDecl<'_>],
        outcome: Outcome,
    ) {
        for (at, decl) in matched.iter().enumerate() {
            if !keep[at] {
                self.event(at, &decl.5, outcome);
            }
        }
        let mut at = 0;
        self.live.retain(|_| {
            at += 1;
            keep.get(at - 1).copied().unwrap_or(true)
        });
    }
}

impl StyleSheet {
    /// [`StyleSheet::resolve_step`] と同じ結果と、その要素の宣言の跡。
    pub(crate) fn resolve_step_recorded<'c>(
        &self,
        path: &[&ElemRef],
        parent: &ComputedStyle,
        ctx: &ResolveContext,
        is_root: bool,
        fingerprints: &mut HashMap<(Slot, usize), u64>,
        cancel: Cancel<'c>,
    ) -> (ComputedStyle, ElementRecord<'c>) {
        let mut record = ElementRecord {
            cancel,
            ..ElementRecord::default()
        };
        let style =
            self.resolve_element_pseudo(path, parent, ctx, is_root, None, Some(&mut record));
        let style = finish_step(style);
        // 同じ規則の宣言は同じ答えになるので、規則ごとに 1 回だけ調べる。宣言ごとに調べると、
        // セレクタも宣言も多い規則で、照合の仕事量がその積になる。
        let mut rules: HashMap<(Slot, usize), Option<RuleRef>> = HashMap::new();
        for candidate in &mut record.candidates {
            candidate.rule = rules
                .entry((candidate.slot, candidate.order))
                .or_insert_with(|| self.rule_ref(candidate, path, ctx, fingerprints))
                .clone();
        }
        (style, record)
    }

    fn rule_ref(
        &self,
        candidate: &Candidate,
        path: &[&ElemRef],
        ctx: &ResolveContext,
        fingerprints: &mut HashMap<(Slot, usize), u64>,
    ) -> Option<RuleRef> {
        let sheet = match candidate.slot {
            Slot::Ua => self.ua.as_deref()?,
            Slot::Main => self,
            Slot::User => self.user.as_deref()?,
            Slot::Attribute | Slot::Inline => return None,
        };
        let rule = sheet.rules.get(candidate.order)?;
        let scope_index = match rule.scope {
            Some(_) => Some(sheet.scope_root_index(rule, path, ctx)?),
            None => None,
        };
        let mctx = MatchCtx {
            namespaces: &sheet.namespaces,
            scope_index,
            ua: rule.origin == Origin::Ua,
            work: ctx.match_work,
        };
        let selector = rule.selectors.iter().position(|selector| {
            // 照合せずに飛ばすセレクタも、仕事に数える。
            charge_match_work(ctx.match_work)
                && selector_pseudo_element(selector).is_none()
                && selector.specificity == candidate.specificity
                && selector_matches(selector, path, mctx)
        });
        Some(RuleRef {
            selector,
            sheet_rules: sheet.rules.len(),
            // 指紋は宣言の全部を数えるので、規則ごとに鎖の全部で 1 回にする。
            fingerprint: *fingerprints
                .entry((candidate.slot, candidate.order))
                .or_insert_with(|| fingerprint(&rule.decls, false)),
        })
    }
}

/// 各まとめ書き `cases` が書き込む性質が、[`written`] に並んでいることを確かめる。`names` は
/// 調べる性質に足す名前。
#[cfg(test)]
pub(crate) fn assert_longhands_cover(cases: &[(&str, &str)], names: &[String]) {
    use super::{apply_declaration, DeclEnv};
    const OTHERS: &[&str] = &[
        "color",
        "line-height",
        "text-indent",
        "width",
        "height",
        "position",
        "z-index",
        "font-kerning",
        "font-feature-settings",
        "font-variation-settings",
        "font-size-adjust",
        "font-stretch",
        "border-collapse",
        "border-spacing",
        "outline-offset",
        "background-blend-mode",
        "text-emphasis-position",
        "text-underline-offset",
        "text-underline-position",
        "column-span",
        "order",
        "align-items",
        "paint-order",
        "text-fill-color",
    ];
    const BASE: &str = "color: blue; line-height: 3; text-indent: 7px; width: 7px; height: 7px; \
        position: relative; z-index: 7; font-kerning: none; font-feature-settings: 'liga' 0; \
        font-variation-settings: 'wght' 500; font-size-adjust: 0.7; font-stretch: condensed; \
        font-style: italic; font-weight: 900; font-family: fantasy; font-variant-caps: all-small-caps; \
        font-variant-numeric: tabular-nums; font-variant-ligatures: none; \
        font-variant-position: super; font-variant-east-asian: ruby; \
        font-variant-alternates: historical-forms; margin: 7px; padding: 7px; \
        border: 7px dashed blue; border-radius: 7px; border-image: url(b.png) 7 space; \
        outline: 7px dashed blue; outline-offset: 7px; column-rule: 7px dashed blue; \
        columns: 7 70px; list-style: decimal outside url(b.png); \
        text-decoration: overline dotted blue 7px; text-emphasis: open circle blue; \
        text-emphasis-position: under; text-underline-offset: 7px; text-underline-position: under; \
        background: url(b.png) repeat-x 7px 7px / 7px 7px content-box padding-box blue; \
        background-blend-mode: multiply; inset: 7px; overflow: scroll; gap: 7px; flex: 7 7 7px; \
        flex-flow: row-reverse wrap-reverse; -webkit-text-stroke: 7px blue; \
        mask: url(b.png); mask-mode: alpha; border-collapse: collapse; border-spacing: 7px; \
        column-span: all; order: 7; align-items: flex-end; paint-order: stroke; \
        text-fill-color: red";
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
    let mut base = ComputedStyle::default();
    for (name, value, _) in super::parse_decls(BASE) {
        apply_declaration(&mut base, &name, &value, &env);
    }
    for &(shorthand, value) in cases {
        let mut after = base.clone();
        apply_declaration(&mut after, shorthand, value, &env);
        assert_ne!(format!("{after:?}"), format!("{base:?}"), "{shorthand}");
        let listed: Vec<&str> = written(shorthand).iter().map(|w| w.name).collect();
        for name in names
            .iter()
            .map(String::as_str)
            .chain(OTHERS.iter().copied())
        {
            let mut restored = after.clone();
            wide::apply(&mut restored, name, wide::Wide::Inherit, &base, &base);
            assert!(
                listed.contains(&name) || format!("{restored:?}") == format!("{after:?}"),
                "{shorthand} writes {name}"
            );
        }
    }
}

#[cfg(test)]
impl StyleSheet {
    /// `keep` にある宣言（シート、規則の番号、名前、値）だけを残した写し。
    pub(crate) fn with_only(
        &self,
        keep: &std::collections::HashSet<(u8, usize, String, String)>,
    ) -> StyleSheet {
        fn retain(
            sheet: &mut StyleSheet,
            slot: Slot,
            keep: &std::collections::HashSet<(u8, usize, String, String)>,
        ) {
            for (order, rule) in sheet.rules.iter_mut().enumerate() {
                let mut decls = std::mem::take(&mut rule.decls).into_vec();
                decls.retain(|d| keep.contains(&(slot as u8, order, clip(&d.0), clip(&d.1))));
                rule.decls = decls.into_boxed_slice();
            }
        }
        let mut sheet = self.clone();
        retain(&mut sheet, Slot::Main, keep);
        for (part, slot) in [(&mut sheet.ua, Slot::Ua), (&mut sheet.user, Slot::User)] {
            if let Some(part) = part {
                retain(Arc::make_mut(part), slot, keep);
            }
        }
        sheet
    }
}

/// 読み直して規則の文を集めるシートの 1 部分。組版がシートを作る順に並べる。
#[derive(Debug, Clone, Copy)]
pub(crate) enum Part<'a> {
    Ua,
    Book(&'a str),
    User(&'a str),
}

/// 規則の文を集めた結果。
pub(crate) struct RuleTexts {
    /// 読み直したシートの規則の数。
    pub rules: usize,
    pub found: HashMap<usize, Arc<RuleText>>,
}

/// `parts` を読み直して、番号が `wanted` の規則の文を集める。
pub(crate) fn rule_texts(
    parts: &[Part<'_>],
    wanted: HashSet<usize>,
    cancelled: &dyn Fn() -> bool,
) -> RuleTexts {
    let shared = Arc::new(Shared {
        wanted,
        found: Mutex::new(HashMap::new()),
        left: AtomicUsize::new(MAX_WRITTEN_BYTES),
    });
    let mut sheet = StyleSheet::default();
    for (at, part) in parts.iter().enumerate() {
        if cancelled() {
            break;
        }
        let (css, origin) = match *part {
            Part::Ua => (UA_CSS, Origin::Ua),
            Part::Book(css) => (within_css_limit(css), Origin::Book),
            Part::User(css) => (css, Origin::User),
        };
        sheet.parse_collecting(css, origin, at, &shared);
    }
    let found = shared
        .found
        .lock()
        .map(|mut found| std::mem::take(&mut *found))
        .unwrap_or_default();
    RuleTexts {
        rules: sheet.rules.len(),
        found,
    }
}

/// 宣言の名前と値の指紋。利用者のシートは解析の後に `page` の宣言を抜くので、`drop_page` で
/// 抜いた形を数える。
fn fingerprint(decls: &[Declaration], drop_page: bool) -> u64 {
    let mut hasher = DefaultHasher::new();
    for (property, value, important, _) in decls {
        if drop_page && property.eq_ignore_ascii_case("page") {
            continue;
        }
        (&**property, &**value, important).hash(&mut hasher);
    }
    hasher.finish()
}

#[derive(Debug)]
struct Shared {
    wanted: HashSet<usize>,
    found: Mutex<HashMap<usize, Arc<RuleText>>>,
    /// 入れ子のセレクタの文に、この後使える長さ。
    left: AtomicUsize,
}

/// 親を書き写したセレクタ 1 つの文の長さの上限（バイト）。超える規則はセレクタを言わない。
const MAX_WRITTEN: usize = 8 * 1024;
/// 1 回の読み直しで作るセレクタの文の合計の上限（バイト）。
const MAX_WRITTEN_BYTES: usize = 4 * 1024 * 1024;

/// スタイルの規則の前置きと、その外の規則。文は、要る規則の分だけ作る。
#[derive(Debug)]
struct Nest {
    prelude: Box<str>,
    parent: Option<Arc<Nest>>,
    written: OnceLock<Option<Arc<[String]>>>,
}

impl Nest {
    /// 親を書き写したセレクタの文。長すぎるときは `None`。
    fn written(&self, left: &AtomicUsize) -> Option<&Arc<[String]>> {
        self.written
            .get_or_init(|| {
                let parents = match &self.parent {
                    Some(parent) => &parent.written(left)?[..],
                    None => &[],
                };
                let joined: usize = parents.iter().map(|p| p.len() + 2).sum();
                let mut out = Vec::new();
                for part in split_top_level(&self.prelude, ',')
                    .into_iter()
                    .take(MAX_SELECTORS_PER_RULE)
                {
                    let part = part.trim();
                    // 作る前に、長さの見積もりで止める。
                    let places = part.matches('&').count().max(1);
                    let length = part.len().saturating_add(places.saturating_mul(joined + 6));
                    if !parents.is_empty() && length > MAX_WRITTEN {
                        return None;
                    }
                    // 読み直しは 1 本の筋なので、読んで書くだけでよい。
                    left.store(left.load(Relaxed).checked_sub(length)?, Relaxed);
                    let written = nested_text(parents, part);
                    if parse_selector(&written, None).is_some() {
                        out.push(written);
                    }
                }
                Some(out.into())
            })
            .as_ref()
    }
}

/// 読み直しの途中の、規則を囲む文。
#[derive(Debug)]
pub(super) struct Collecting {
    shared: Arc<Shared>,
    nest: Option<Arc<Nest>>,
    conditions: Vec<String>,
    /// 読んでいる部分の番号と、その文の始まりの番地と長さ。
    part: usize,
    text: (usize, usize),
    /// 読んでいる規則の始まり。
    offset: Option<usize>,
}

impl Collecting {
    pub(super) fn rule(&self, order: usize, ctx: &ParseCtx, rule: &Rule) {
        if !self.shared.wanted.contains(&order) {
            return;
        }
        let text = RuleText {
            selectors: self
                .nest
                .as_ref()
                .and_then(|nest| nest.written(&self.shared.left))
                .cloned()
                .unwrap_or_default(),
            layer: ctx
                .layer_name
                .as_deref()
                .filter(|name| !name.contains('\0'))
                .map(clip),
            conditions: self.conditions.clone(),
            scoped: ctx.scope.is_some(),
            fingerprint: fingerprint(&rule.decls, rule.origin == Origin::User),
            part: self.part,
            offset: self.offset,
        };
        if let Ok(mut found) = self.shared.found.lock() {
            found.insert(order, Arc::new(text));
        }
    }
}

/// `@media` などの中に入る。
pub(super) fn enter_at_rule(collecting: &mut Option<Arc<Collecting>>, name: &str, rest: &str) {
    if let Some(now) = collecting {
        let mut conditions = now.conditions.clone();
        conditions.push(clip(&format!("@{name} {rest}")));
        *collecting = Some(Arc::new(Collecting {
            shared: Arc::clone(&now.shared),
            nest: now.nest.clone(),
            conditions,
            part: now.part,
            text: now.text,
            offset: now.offset,
        }));
    }
}

/// スタイルの規則の中に入る。入れ子の子は、親を書き写した形にする。
pub(super) fn enter_style_rule(collecting: &mut Option<Arc<Collecting>>, prelude: &str) {
    let Some(now) = collecting else { return };
    let nest = Arc::new(Nest {
        prelude: prelude.into(),
        parent: now.nest.clone(),
        written: OnceLock::new(),
    });
    let (start, len) = now.text;
    let offset = (prelude.as_ptr() as usize)
        .checked_sub(start)
        .filter(|&at| at < len);
    *collecting = Some(Arc::new(Collecting {
        shared: Arc::clone(&now.shared),
        nest: Some(nest),
        conditions: now.conditions.clone(),
        part: now.part,
        text: now.text,
        offset,
    }));
}

/// 入れ子の子のセレクタ `part` に、親のセレクタ `parents` を書き写した文。
fn nested_text(parents: &[String], part: &str) -> String {
    let all = match parents {
        [] => return part.to_string(),
        [one] => format!(":is({one})"),
        many => format!(":is({})", many.join(", ")),
    };
    // 親が 1 つなら、子の始まりには親の文をそのまま置ける。
    let head = match parents {
        [one] => one,
        _ => &all,
    };
    let mut out = String::with_capacity(part.len() + head.len());
    let mut quote = None;
    let mut nested = false;
    for (at, c) in part.char_indices() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c == '&' => {
                out.push_str(if at == 0 { head } else { &all });
                nested = true;
                continue;
            }
            None => {}
        }
        out.push(c);
    }
    if nested {
        out
    } else {
        format!("{head} {part}")
    }
}

impl StyleSheet {
    fn parse_collecting(&mut self, css: &str, origin: Origin, part: usize, shared: &Arc<Shared>) {
        let cleaned = strip_comments_with(css, true);
        self.nesting_left = cleaned
            .len()
            .saturating_mul(NESTING_PER_SOURCE_BYTE)
            .saturating_add(NESTING_FLOOR);
        let ctx = ParseCtx {
            collect: Some(Arc::new(Collecting {
                shared: Arc::clone(shared),
                nest: None,
                conditions: Vec::new(),
                part,
                text: (cleaned.as_ptr() as usize, cleaned.len()),
                offset: None,
            })),
            ..ParseCtx::default()
        };
        self.parse_block(&cleaned, origin, 0, &ctx);
    }
}

/// 性質の値を文にする。対象の外の性質は `None`。
pub(crate) fn computed_text(style: &ComputedStyle, property: &str) -> Option<String> {
    let px = |v: f32| format!("{v}px");
    let text = match property {
        "font-size" => px(style.font_size),
        "line-height" => match style.line_height {
            None => "normal".to_string(),
            Some(lh) => format!("{}", lh.ratio(style.font_size)),
        },
        "font-family" => style.font_family.clone()?,
        "font-weight" => style.font_weight.to_string(),
        "font-style" => if style.italic { "italic" } else { "normal" }.to_string(),
        "color" => {
            let [r, g, b, a] = style.color;
            format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
        }
        "display" => if style.display_none {
            "none"
        } else {
            match style.display {
                Display::Block => "block",
                Display::Inline => "inline",
                Display::InlineBlock => "inline-block",
                Display::Contents => "contents",
                Display::Flex => "flex",
                Display::InlineFlex => "inline-flex",
                Display::Grid => "grid",
                Display::InlineGrid => "inline-grid",
                Display::Table => "table",
                Display::ListItem => "list-item",
                Display::InlineTable => "inline-table",
                Display::TableRowGroup => "table-row-group",
                Display::TableHeaderGroup => "table-header-group",
                Display::TableFooterGroup => "table-footer-group",
                Display::TableRow => "table-row",
                Display::TableCell => "table-cell",
                Display::TableColumnGroup => "table-column-group",
                _ => return None,
            }
        }
        .to_string(),
        "writing-mode" => match style.writing_mode? {
            ElementWritingMode::HorizontalTb => "horizontal-tb",
            ElementWritingMode::VerticalRl => "vertical-rl",
            ElementWritingMode::VerticalLr => "vertical-lr",
            ElementWritingMode::SidewaysRl => "sideways-rl",
            ElementWritingMode::SidewaysLr => "sideways-lr",
            _ => return None,
        }
        .to_string(),
        "text-align" => match style.text_align {
            TextAlign::Start => "start",
            TextAlign::Center => "center",
            TextAlign::End => "end",
            TextAlign::Justify => "justify",
            _ => return None,
        }
        .to_string(),
        "text-indent" => px(style.text_indent?),
        "margin-top" => px(style.margin_top),
        "margin-bottom" => px(style.margin_bottom),
        "margin-left" => px(style.margin_left),
        "margin-right" => px(style.margin_right),
        "padding-top" => px(style.padding_sides[0]),
        "padding-right" => px(style.padding_sides[1]),
        "padding-bottom" => px(style.padding_sides[2]),
        "padding-left" => px(style.padding_sides[3]),
        _ => return None,
    };
    Some(clip(&text))
}

/// 親から継ぐ性質か。当てる側の表に無い性質は `false`。
pub(crate) fn is_inherited(property: &str) -> bool {
    property.starts_with("--") || wide::row(property).is_some_and(|row| row.inherited)
}

/// 宣言が書き込むプロパティ 1 つ。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Written<'a> {
    pub name: &'a str,
    /// 親から継ぐか。分からなければ `None`。
    pub inherited: Option<bool>,
    /// この宣言が書き込むと言えるか。言えないなら、勝ちは分からない。
    pub certain: bool,
}

/// 別の書き方を代表の名前にする。
pub(crate) fn canonical(property: &str) -> &str {
    wide::row(property).map_or(property, |row| row.name)
}

/// `property` の宣言が書き込むプロパティ。`all` は呼ぶ側が扱う。
pub(crate) fn written(property: &str) -> Vec<Written<'_>> {
    let mut out = Vec::new();
    expand(property, &mut out);
    out
}

fn expand<'a>(property: &'a str, out: &mut Vec<Written<'a>>) {
    if property.starts_with("--") {
        out.push(Written {
            name: property,
            inherited: Some(true),
            certain: true,
        });
        return;
    }
    match wide::row(property) {
        Some(row) if !row.longhands.is_empty() => {
            for longhand in row.longhands {
                expand(longhand, out);
            }
        }
        Some(row) => out.push(Written {
            name: row.name,
            inherited: Some(row.inherited),
            certain: true,
        }),
        None if wide::longhand_without_row(property) => out.push(Written {
            name: property,
            inherited: Some(false),
            certain: true,
        }),
        None => {
            let may = wide::may_write(property);
            for name in may.iter().copied().chain([property]) {
                out.push(Written {
                    name,
                    inherited: wide::row(name).map(|row| row.inherited),
                    certain: false,
                });
            }
        }
    }
}

/// まとめ書きの名前か。
pub(crate) fn is_shorthand(property: &str) -> bool {
    property == "all" || wide::row(property).is_some_and(|row| !row.longhands.is_empty())
}

/// 当てる所で値を読めるか。`computed()` が答える性質は、検査が通しても当てる側が読まない値が
/// あるので、当てる側と同じ読み方でも確かめる。検査だけでは分からない性質は `None`。
pub(super) fn reads(property: &str, value: &str, env: &DeclEnv<'_>) -> Option<bool> {
    let DeclEnv {
        em,
        parent_font,
        ctx,
        ..
    } = *env;
    if property.starts_with("--") {
        return Some(true);
    }
    // 色の値は、当てる所でパーサーが読めないと何もしない。
    if property == "color" && !value.trim().eq_ignore_ascii_case("currentcolor") {
        return Some(wide::parse(value).is_some() || parse_color(value.trim()).is_some());
    }
    if !valid::is_valid(property, value, em, ctx) {
        return Some(false);
    }
    let tokens = || split_value_tokens(value).into_iter();
    Some(match property {
        "font-size" => parse_font_size(value, parent_font, ctx).is_some(),
        "font" => tokens().any(|token| {
            let size = token.split('/').next().unwrap_or("").to_ascii_lowercase();
            is_font_size_keyword(&size)
                || (size.starts_with(|c: char| c.is_ascii_digit())
                    && parse_length(&size, parent_font, ctx).is_some())
        }),
        "line-height" => {
            value.eq_ignore_ascii_case("normal") || parse_line_height(value, em, env).is_some()
        }
        "text-indent" => parse_text_indent(value, em, ctx).is_some(),
        "margin" => tokens().any(|t| parse_length_or_auto(&t, em, ctx).is_some()),
        "margin-top" | "margin-right" | "margin-bottom" | "margin-left" => {
            parse_length_or_auto(value, em, ctx).is_some()
        }
        "padding" => tokens().any(|t| parse_length(&t, em, ctx).is_some()),
        "padding-top" | "padding-right" | "padding-bottom" | "padding-left" => {
            parse_length(value, em, ctx).is_some()
        }
        _ => return None,
    })
}

/// [`reads`] が答えない性質を、当てた結果で確かめるときの、初期値でない指定。
pub(super) const PROBE_DECLS: &str = "font-size: 37px; font-family: fantasy; \
    font-weight: 900; font-style: italic; color: blue; background: url(b.png) repeat-x 7px 7px; \
    background-color: blue; text-indent: 7px; margin: 7px; margin-block-start: 7px; \
    padding: 7px; line-height: 3; text-align: right; text-combine-upright: all; \
    text-emphasis: open circle blue; text-emphasis-position: under left; orphans: 7; widows: 7; \
    tab-size: 7; text-spacing-trim: space-all; text-autospace: no-autospace; \
    ruby-merge: merge; ruby-overhang: none; ruby-position: under; initial-letter: 3; \
    column-span: all; column-rule: 7px dashed blue; hyphenate-character: '~'; \
    hyphenate-limit-chars: 9 4 4; hyphenate-limit-lines: 3; text-wrap: balance; \
    letter-spacing: 7px; hyphens: auto; float: right; clear: both; width: 7px; height: 7px; \
    min-width: 7px; max-width: 77px; min-height: 7px; max-height: 77px; \
    text-decoration: overline dotted blue 7px; border: 7px dashed blue; border-radius: 7px; \
    column-count: 7; column-width: 70px; column-gap: 7px; display: inline-block; \
    visibility: hidden; content-visibility: hidden; opacity: 0.5; text-transform: uppercase; \
    white-space: pre; word-break: break-all; overflow-wrap: anywhere; vertical-align: super; \
    list-style: square inside url(b.png); page-break-before: always; page-break-after: always; \
    page-break-inside: avoid; break-before: page; break-after: page; break-inside: avoid; \
    direction: rtl; unicode-bidi: bidi-override; font-variant: small-caps; \
    font-variant-numeric: tabular-nums; font-variant-ligatures: none; \
    font-variant-position: super; font-variant-east-asian: ruby; \
    font-variant-alternates: historical-forms; object-fit: cover; object-position: 7px 7px; \
    writing-mode: vertical-rl; text-orientation: upright; image-orientation: none; \
    image-rendering: pixelated; flex-flow: column-reverse wrap-reverse; \
    justify-content: flex-end; align-items: flex-end; align-self: flex-end; \
    align-content: flex-end; gap: 7px; flex: 7 7 7px; order: 7; \
    grid-template-columns: 7px 7px; grid-template-rows: 7px 7px; grid-column: 2 / 3; \
    grid-row: 2 / 3; grid-auto-flow: column; content: 'x'; position: relative; inset: 7px; \
    z-index: 7; transform: rotate(7deg); transform-origin: 7px 7px; box-shadow: 7px 7px blue; \
    text-shadow: 7px 7px blue; text-fill-color: red; -webkit-text-stroke: 7px blue; \
    paint-order: stroke; background-image: url(b.png); background-size: 7px 7px; \
    background-position: 7px 7px; background-repeat: space; background-clip: content-box; \
    background-origin: content-box; \
    outline: 7px dashed blue; outline-offset: 7px; border-image: url(b.png) 7 space; \
    border-image-width: 7; border-image-outset: 7; filter: blur(7px); \
    backdrop-filter: blur(7px); mix-blend-mode: multiply; background-blend-mode: multiply; \
    isolation: isolate; box-decoration-break: clone; clip-path: circle(7px); \
    mask: url(b.png); mask-mode: luminance; box-sizing: border-box; overflow: scroll; \
    aspect-ratio: 7 / 3; text-overflow: ellipsis; line-break: strict; \
    text-justify: inter-character; text-align-last: right; hanging-punctuation: first; \
    word-spacing: 7px; font-feature-settings: 'liga' 0; font-kerning: none; \
    font-stretch: condensed; font-variation-settings: 'wght' 500; quotes: '<' '>'; \
    counter-reset: a 7; counter-increment: a 7; counter-set: a 7; caption-side: bottom; \
    empty-cells: hide; table-layout: fixed; border-collapse: collapse; border-spacing: 7px; \
    justify-items: end; justify-self: end; grid-auto-columns: 7px; grid-auto-rows: 7px; \
    ruby-align: start; page: probe; accent-color: red; caret-color: red; \
    color-scheme: dark; font-optical-sizing: none; text-decoration-skip-ink: none; \
    text-underline-offset: 7px; text-underline-position: under; font-size-adjust: 0.7";

#[cfg(test)]
mod tests {
    use super::*;

    /// 集め直した文を読むと、持っている規則のセレクタと同じになる。
    #[test]
    fn the_collected_selectors_read_back_as_those_of_the_rules() {
        let css = "p, div > span.a::before, #x[title~=\"a b\"] { color: red } \
                   div { & p { color: blue } > em, & + b { color: teal } h1& { color: red } } \
                   section, article { p:first-child { color: red } & .b { color: red } } \
                   @layer l { @media print { li ~ li { color: red } } } \
                   @supports (display: grid) { @scope (.s) to (.t) { img { color: red } } } \
                   q { color: red; q { color: blue } color: green }";
        let sheet = StyleSheet::parse(css);
        let all = (0..sheet.rules.len()).collect();
        let texts = rule_texts(&[Part::Book(css)], all, &|| false);
        assert_eq!(texts.rules, sheet.rules.len());
        for (order, rule) in sheet.rules.iter().enumerate() {
            let text = &texts.found[&order];
            assert_eq!(text.fingerprint, fingerprint(&rule.decls, false), "{order}");
            assert_eq!(
                text.selectors.len(),
                rule.selectors.len(),
                "{order}: {:?}",
                text.selectors
            );
            assert!(
                text.selectors.iter().all(|s| !s.contains('&')),
                "{order}: {:?}",
                text.selectors
            );
            for (written, selector) in text.selectors.iter().zip(rule.selectors.iter()) {
                let read = parse_selector(written, None).unwrap();
                assert_eq!(read.specificity, selector.specificity, "{order}: {written}");
            }
        }
    }

    /// 入れ子の子が多くても、書き写して作る文は決めた長さの内で、超える分のセレクタは言わない。
    #[test]
    fn the_written_out_selectors_are_bounded() {
        let parents: Vec<String> = (0..300).map(|i| format!("parent{i}")).collect();
        let children = "& & & & { color: blue } ".repeat(3000);
        let css = format!("{} {{ {children} }}", parents.join(","));
        let sheet = StyleSheet::parse(&css);
        let all = (0..sheet.rules.len()).collect();
        let texts = rule_texts(&[Part::Book(&css)], all, &|| false);
        let written = held(&texts);
        assert!(!texts.found.is_empty());
        assert!(written <= MAX_WRITTEN_BYTES, "{written}");
        assert!(texts.found.values().any(|text| text.selectors.is_empty()));
    }

    /// 読み直した規則が持つセレクタの文の、確保の合計。分け合う文は 1 回だけ数える。
    fn held(texts: &RuleTexts) -> usize {
        let mut seen = HashSet::new();
        texts
            .found
            .values()
            .filter(|text| seen.insert(Arc::as_ptr(&text.selectors).cast::<u8>()))
            .flat_map(|text| text.selectors.iter())
            .map(String::len)
            .sum()
    }

    /// 1 つの前置きの中の多くの規則は、セレクタの文を分け合う。
    #[test]
    fn rules_of_one_prelude_share_the_selectors() {
        let selectors: Vec<String> = (0..100).map(|i| format!("s{i}")).collect();
        let written: usize = selectors.iter().map(String::len).sum();
        let blocks = "@media all { color: blue } ".repeat(300);
        let css = format!("{} {{ {blocks} }}", selectors.join(","));
        let sheet = StyleSheet::parse(&css);
        let all = (0..sheet.rules.len()).collect();
        let texts = rule_texts(&[Part::Book(&css)], all, &|| false);
        assert!(texts.found.len() >= 300, "{}", texts.found.len());
        assert!(texts.found.values().all(|t| t.selectors.len() == 100));
        assert_eq!(held(&texts), written);
    }
}
