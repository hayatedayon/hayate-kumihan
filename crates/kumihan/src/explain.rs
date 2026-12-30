//! Where the style of a character or an image came from: the answer of
//! [`BookSession::explain_style`](crate::BookSession::explain_style).

use std::collections::{BTreeMap, BTreeSet};

use crate::css::explain::{self as trace, Candidate, ElementRecord, Outcome, Slot};
use crate::css::ComputedStyle;
use crate::html::ElemRef;
use crate::BookPosition;

/// What to explain. Made from a [`BookPosition`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ExplainTarget {
    /// A character, or with
    /// [`object_index`](BookPosition::object_index) an image or a rule, in the
    /// book.
    Position(BookPosition),
}

impl From<BookPosition> for ExplainTarget {
    fn from(position: BookPosition) -> Self {
        Self::Position(position)
    }
}

/// How to explain.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct ExplainOptions {
    /// The CSS properties to explain, in the order of the answer. Names are
    /// matched without regard to case or surrounding space, except custom
    /// properties (`--name`), whose case matters. Empty means every property
    /// some declaration wrote. More than 64 names is an error.
    pub properties: Vec<String>,
    /// 勝った宣言だけのシートを作る試験が、`var()` の解決に要る独自の性質も跡に入れる。
    #[cfg(test)]
    pub(crate) every_custom_property: bool,
}

impl ExplainOptions {
    /// 説明する性質の上限。
    pub(crate) const MAX_PROPERTIES: usize = 64;

    /// Explains every property.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a property to explain.
    pub fn property(mut self, name: impl Into<String>) -> Self {
        self.properties.push(name.into());
        self
    }
}

/// Where the style of one element came from.
///
/// The answer is what the cascade decided. The page may differ: layout can
/// change sizes later, and the font that draws a character can differ from the
/// `font-family` that won (the reader's font settings and the default style of
/// elements such as `code` are applied outside the cascade). When the
/// settings force a writing direction, the names of sides are those of the
/// declarations as written, while `computed` gives the values after turning.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct StyleExplanation {
    element_path: Vec<ElementStep>,
    properties: Vec<PropertyTrace>,
    truncated: bool,
}

impl StyleExplanation {
    /// The elements from the root to the explained one.
    pub fn element_path(&self) -> &[ElementStep] {
        &self.element_path
    }

    /// One entry for each property: in name order, or in the order of
    /// [`ExplainOptions::properties`].
    ///
    /// Without requested names, custom properties (`--name`) are left out, and
    /// so are properties that only `all` wrote.
    pub fn properties(&self) -> &[PropertyTrace] {
        &self.properties
    }

    /// Whether limits on the numbers kept left some declarations or
    /// properties out. When an element of the path has more declarations than
    /// are kept, the weaker ones are left out and no winner is told for what
    /// that element declares
    /// ([`PropertyTrace::is_winner_unknown`]).
    pub fn is_truncated(&self) -> bool {
        self.truncated
    }
}

/// One element of the path from the root.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ElementStep {
    tag: String,
    id: Option<String>,
    classes: Vec<String>,
}

impl ElementStep {
    pub(crate) fn new(elem: &ElemRef) -> Self {
        Self {
            tag: trace::clip(&elem.tag),
            id: elem.id.as_deref().map(trace::clip),
            classes: elem
                .class
                .as_deref()
                .map(|c| c.split_whitespace().map(trace::clip).collect())
                .unwrap_or_default(),
        }
    }

    /// The element name.
    pub fn tag(&self) -> &str {
        &self.tag
    }

    /// The `id` attribute.
    pub fn id(&self) -> Option<&str> {
        self.id.as_deref()
    }

    /// The words of the `class` attribute.
    pub fn classes(&self) -> &[String] {
        &self.classes
    }
}

/// Where the value of one property came from.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct PropertyTrace {
    name: String,
    computed: Option<String>,
    winner: Option<StyleDeclaration>,
    overridden: Vec<StyleDeclaration>,
    inherited_from: Option<usize>,
    unknown: bool,
}

impl PropertyTrace {
    /// The property name. Shorthands are not listed: their declarations appear
    /// under each longhand, and logical names under the physical side.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The value the cascade computed, or `None` for a property not listed
    /// here.
    ///
    /// - `color`: `#rrggbbaa`.
    /// - `font-size`, `text-indent`, `margin-*`, `padding-*`: pixels, such as
    ///   `12px`. `margin-*` and `padding-*` are not answered as percentages.
    /// - `line-height`: a ratio to the font size, such as `1.5`, or `normal`.
    /// - `font-weight`: a number from 1 to 1000.
    /// - `font-family`: the family list as written.
    /// - `font-style`, `display`, `writing-mode`, `text-align`: the keyword.
    pub fn computed(&self) -> Option<&str> {
        self.computed.as_deref()
    }

    /// The declaration that gave the value: the strongest one that was applied.
    /// For an inherited property it is the one on the ancestor. A `revert`
    /// reports the earlier declaration it went back to, and the `revert`
    /// itself is in [`overridden`](Self::overridden). `None` when no
    /// declaration wrote the property, or when it
    /// [cannot be told](Self::is_winner_unknown).
    pub fn winner(&self) -> Option<&StyleDeclaration> {
        self.winner.as_ref()
    }

    /// The declarations that did not give the value, strongest first. Those
    /// that were not read ([`StyleDeclaration::ignored`]) are among them, so
    /// the first can be stronger than the winner.
    pub fn overridden(&self) -> &[StyleDeclaration] {
        &self.overridden
    }

    /// For a value taken from an ancestor, the ancestor's index in
    /// [`StyleExplanation::element_path`].
    pub fn inherited_from(&self) -> Option<usize> {
        self.inherited_from
    }

    /// Whether the winner cannot be told: the last declaration that could have
    /// set the value does not say which properties it writes (for example
    /// `inline-size`, whose side depends on the writing direction), the layout
    /// cannot be said to have read its value, or the name is a shorthand.
    /// [`overridden`](Self::overridden) then lists every declaration that could
    /// have set it.
    pub fn is_winner_unknown(&self) -> bool {
        self.unknown
    }
}

/// One declaration.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct StyleDeclaration {
    origin: StyleOrigin,
    selector: Option<String>,
    href: Option<String>,
    line: Option<u32>,
    specificity: (u32, u32, u32),
    important: bool,
    value: String,
    written_name: String,
    layer: Option<String>,
    conditions: Vec<String>,
    scoped: bool,
    ignored: Option<IgnoredReason>,
}

impl StyleDeclaration {
    /// Where the declaration is from.
    pub fn origin(&self) -> StyleOrigin {
        self.origin
    }

    /// The matching selector with the highest specificity, cut after 256
    /// characters. A nested rule reads with its parent written into it. `None`
    /// for `style` and other attributes.
    pub fn selector(&self) -> Option<&str> {
        self.selector.as_deref()
    }

    /// The path in the book of the style sheet, or of the chapter document for
    /// a `<style>` element. `None` for the default and the reader's style
    /// sheets, and when the source could not be told.
    pub fn href(&self) -> Option<&str> {
        self.href.as_deref()
    }

    /// The line, counted from 1, where the rule begins: in the style sheet, or
    /// for a `<style>` element in the chapter document. A nested rule without
    /// its own place reports the line of the rule around it. For the reader's
    /// style sheet, a line of [`LayoutSettings::user_css`](crate::LayoutSettings::user_css).
    pub fn line(&self) -> Option<u32> {
        self.line
    }

    /// The specificity of the selector: ids, classes and elements. All zero for
    /// `style` and other attributes.
    pub fn specificity(&self) -> (u32, u32, u32) {
        self.specificity
    }

    /// Whether it is `!important`.
    pub fn is_important(&self) -> bool {
        self.important
    }

    /// The value as written, before `var()` is replaced, cut after 256
    /// characters.
    pub fn value(&self) -> &str {
        &self.value
    }

    /// The name as written, such as a shorthand or a logical name. Vendor
    /// prefixes that the library reads as the plain name are not kept.
    pub fn written_name(&self) -> &str {
        &self.written_name
    }

    /// The `@layer` name.
    pub fn layer(&self) -> Option<&str> {
        self.layer.as_deref()
    }

    /// The `@media` and `@supports` rules around the declaration.
    pub fn conditions(&self) -> &[String] {
        &self.conditions
    }

    /// Whether it is inside `@scope`.
    pub fn is_scoped(&self) -> bool {
        self.scoped
    }

    /// Why the value of this declaration did not become the value of the
    /// property, or `None` if it was applied or there is no reason to give
    /// (including a declaration the layout cannot be said to have read).
    pub fn ignored(&self) -> Option<IgnoredReason> {
        self.ignored
    }
}

/// Where a declaration is from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum StyleOrigin {
    /// The default style sheet.
    UserAgent,
    /// The reader's style sheet
    /// ([`LayoutSettings::user_css`](crate::LayoutSettings::user_css)).
    UserCss,
    /// The book's style sheets.
    Book,
    /// The `style` attribute.
    Inline,
    /// HTML attributes such as `width` and `align`.
    Attribute,
}

/// Why a declaration was not used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum IgnoredReason {
    /// The value cannot be read.
    InvalidValue,
    /// The layout settings decide it.
    SettingDecides,
    /// `light-dark()` in a property that takes no colour.
    NotAColour,
    /// A `revert` that went back to an earlier declaration, which is the
    /// winner. Not an error. `revert-layer` does not go back: the layout reads
    /// it as `unset`.
    Reverted,
}

/// 性質の宣言を、根から引き継いだ状態。
#[derive(Debug)]
struct Carried {
    depth: usize,
    winner: Option<Kept>,
    overridden: Vec<Kept>,
    inherit_from: Option<usize>,
    unknown: bool,
    inherited: Option<bool>,
}

/// 残す宣言 1 つ。
#[derive(Debug, Clone)]
struct Kept {
    candidate: Candidate,
    ignored: Option<IgnoredReason>,
}

/// 勝てなかった宣言を残す数（性質ごと）。
const MAX_OVERRIDDEN: usize = 64;

/// 1 つの段で跡を取る性質の数の上限。
const MAX_TRACED: usize = 256;

/// 鎖の全部で持つ性質の数の上限。
const MAX_CARRIED: usize = 512;

/// 鎖の全部で持つ、勝てなかった宣言の数の上限。
const MAX_KEPT: usize = 4096;

/// 根から順に段の跡を畳んだ、説明の元。段の記録は畳んだら捨てる。
#[derive(Debug, Default)]
pub(crate) struct Folded {
    /// 頼まれた性質の名前（代表の名前）。
    names: Vec<String>,
    steps: Vec<ElementStep>,
    carried: BTreeMap<String, Carried>,
    style: Option<ComputedStyle>,
    truncated: bool,
    /// どれかの段と、最後の段で、宣言の控えが切れたか。
    cut: bool,
    cut_leaf: bool,
    /// 上限で落とした性質の名前と、最後に落とした段、継ぐか。
    left_out: BTreeMap<String, (usize, Option<bool>)>,
    #[cfg(test)]
    every_custom_property: bool,
}

/// 頼まれた名前を、比べる形にする。
fn requested(name: &str) -> String {
    let name = name.trim();
    if name.starts_with("--") {
        name.to_string()
    } else {
        name.to_ascii_lowercase()
    }
}

/// 段の中で、ある性質を書き込む宣言 1 つ。
#[derive(Clone, Copy)]
struct Here {
    candidate: usize,
    outcome: Outcome,
    certain: bool,
}

impl Folded {
    pub(crate) fn new(options: &ExplainOptions) -> Self {
        Self {
            names: options
                .properties
                .iter()
                .map(|name| trace::canonical(&requested(name)).to_string())
                .collect(),
            #[cfg(test)]
            every_custom_property: options.every_custom_property,
            ..Self::default()
        }
    }

    /// 次の段の跡を畳む。
    pub(crate) fn fold(&mut self, step: ElementStep, style: ComputedStyle, record: &ElementRecord) {
        let depth = self.steps.len();
        self.steps.push(step);
        self.style = Some(style);
        self.truncated |= record.truncated;
        self.cut_leaf = record.truncated;
        self.cut |= record.truncated;
        let mut here: BTreeMap<String, (Option<bool>, Vec<Here>)> = BTreeMap::new();
        let mut all = Vec::new();
        // 上限で落とした性質の名前と、継ぐか。
        let mut left_out: BTreeMap<String, Option<bool>> = BTreeMap::new();
        // 頼まれた名前、持っている名前、残りの順に通して、上限で落とす物を後ろにする。
        let asked: BTreeSet<&str> = self.names.iter().map(String::as_str).collect();
        let mut events: Vec<_> = record
            .events
            .iter()
            .map(|event| {
                let written = trace::written(&event.property);
                let rank = if written.iter().any(|w| asked.contains(w.name)) {
                    0
                } else if written.iter().any(|w| self.carried.contains_key(w.name)) {
                    1
                } else {
                    2
                };
                (rank, event, written)
            })
            .collect();
        events.sort_by_key(|(rank, ..)| *rank);
        for (_, event, names) in events {
            if event.property == "all" {
                all.push(Here {
                    candidate: event.candidate,
                    outcome: match event.outcome {
                        // `all` は親の値を取らずに戻す。
                        Outcome::Applied { .. } => Outcome::Applied { inherit: false },
                        other => other,
                    },
                    certain: true,
                });
                continue;
            }
            for written in names {
                if written.name.starts_with('\0')
                    || (written.name.starts_with("--") && !self.traces_custom(written.name))
                {
                    continue;
                }
                if !here.contains_key(written.name) && here.len() >= MAX_TRACED {
                    left_out.insert(written.name.to_string(), written.inherited);
                    continue;
                }
                here.entry(written.name.to_string())
                    .or_insert_with(|| (written.inherited, Vec::new()))
                    .1
                    .push(Here {
                        candidate: event.candidate,
                        outcome: event.outcome,
                        certain: written.certain,
                    });
            }
        }
        // 継がない性質は、段ごとに始めから決め直す。継ぐか分からない性質は残す。
        self.carried.retain(|_, c| c.inherited != Some(false));
        // 性質ごとに残る数より多い `all` は、弱い方から外す。
        all.sort_by_key(|event| event.candidate);
        if all.len() > MAX_OVERRIDDEN + 1 {
            all.drain(..all.len() - MAX_OVERRIDDEN - 1);
            self.truncated = true;
        }
        // `all` は、字の大きさと独自の性質のほかの全部を戻す。
        if !all.is_empty() {
            let known = self
                .carried
                .keys()
                .chain(&self.names)
                .filter(|name| !trace::is_shorthand(name));
            for name in known {
                here.entry(name.clone())
                    .or_insert_with(|| (Some(trace::is_inherited(name)), Vec::new()));
            }
            for (name, (_, events)) in &mut here {
                if name != "font-size" && !name.starts_with("--") {
                    events.extend_from_slice(&all);
                }
            }
        }
        let cut = self.cut;
        // 鎖の全部で持つ数の上限は、頼まれていない性質で数える。
        let mut others = self
            .carried
            .keys()
            .filter(|name| !self.names.contains(name))
            .count();
        let mut kept: usize = self.carried.values().map(|c| c.overridden.len()).sum();
        for (name, (inherited, mut events)) in here {
            if events.is_empty() {
                continue;
            }
            if !self.carried.contains_key(&name) && !self.names.contains(&name) {
                if others >= MAX_CARRIED {
                    left_out.insert(name, inherited);
                    continue;
                }
                others += 1;
            }
            let left_before = self.left_out.contains_key(&name);
            // 宣言の番号は、カスケードの順。
            events.sort_by_key(|event| std::cmp::Reverse(event.candidate));
            let decisive = events.iter().copied().find(|event| {
                matches!(
                    event.outcome,
                    Outcome::Applied { .. } | Outcome::Reverted { .. } | Outcome::Unclear
                )
            });
            // 書き込む先か、当てる側が読んだかが分からないときは、勝ちを言わない。`revert` は
            // 戻り先の宣言も読めていること。
            let sure = decisive.is_some_and(|event| {
                event.certain
                    && match event.outcome {
                        Outcome::Unclear => false,
                        Outcome::Reverted { to } => events.iter().any(|earlier| {
                            earlier.candidate == to
                                && matches!(earlier.outcome, Outcome::Applied { .. })
                        }),
                        _ => true,
                    }
            });
            // 勝ちの候補の番号と、親の値を取ったか。
            let (winner, inherit) = match decisive.filter(|_| sure) {
                Some(Here {
                    candidate,
                    outcome: Outcome::Applied { inherit },
                    ..
                }) => (Some(candidate), inherit),
                Some(Here {
                    outcome: Outcome::Reverted { to },
                    ..
                }) => (Some(to), false),
                _ => (None, false),
            };
            let unknown = decisive.is_some() && !sure;
            let room = MAX_KEPT.saturating_sub(kept).min(MAX_OVERRIDDEN);
            let mut losers: Vec<Kept> = Vec::new();
            for event in &events {
                if Some(event.candidate) == winner {
                    continue;
                }
                if losers.len() >= room {
                    self.truncated = true;
                    break;
                }
                losers.push(Kept {
                    candidate: record.candidates[event.candidate].clone(),
                    ignored: ignored(event.outcome),
                });
            }
            kept += losers.len();
            let above = self.carried.get(&name).map(|c| c.depth);
            match decisive {
                Some(_) => {
                    self.carried.insert(
                        name,
                        Carried {
                            depth,
                            winner: winner.map(|at| Kept {
                                candidate: record.candidates[at].clone(),
                                ignored: None,
                            }),
                            overridden: losers,
                            inherit_from: inherit.then(|| above.or(depth.checked_sub(1))).flatten(),
                            unknown,
                            inherited,
                        },
                    );
                }
                // 当てた宣言が無い段は、継いだ結果を変えない。
                None => {
                    let entry = self.carried.entry(name).or_insert_with(|| Carried {
                        depth,
                        winner: None,
                        overridden: Vec::new(),
                        inherit_from: None,
                        unknown: inherited != Some(false) && (cut || left_before),
                        inherited,
                    });
                    losers.append(&mut entry.overridden);
                    losers.truncate(MAX_OVERRIDDEN);
                    entry.overridden = losers;
                }
            }
        }
        // 落とした宣言が勝ちを持つかもしれない性質は、控えが切れた段と同じに扱う。
        if record.truncated {
            self.forget_winners(depth, |_| true);
        } else if !left_out.is_empty() {
            self.forget_winners(depth, |name| left_out.contains_key(name));
        }
        self.truncated |= !left_out.is_empty();
        for (name, inherited) in left_out {
            self.left_out.insert(name, (depth, inherited));
        }
    }

    /// 独自の性質は、名前を頼まれた時だけ跡を取る。頼まない呼び出しは返さない。
    fn traces_custom(&self, name: &str) -> bool {
        #[cfg(test)]
        if self.every_custom_property {
            return true;
        }
        self.names.iter().any(|asked| asked == name)
    }

    /// 控えが切れた段では、落とした宣言が勝ちを持つかもしれないので、どの性質の勝ちも言わない。
    fn forget_winners(&mut self, depth: usize, forgotten: impl Fn(&str) -> bool) {
        for (name, carried) in &mut self.carried {
            if !forgotten(name) {
                continue;
            }
            if let Some(winner) = carried.winner.take() {
                carried.overridden.insert(0, winner);
                carried.overridden.truncate(MAX_OVERRIDDEN);
            }
            carried.inherit_from = None;
            carried.unknown = true;
            // 値がどの宣言から来たかは言えないが、この段を通って来る。下の段の `inherit` は、
            // この段から継いだと答える。
            carried.depth = depth;
        }
    }

    /// 残した宣言の全部。文とシートの行を付けるのに使う。
    pub(crate) fn candidates_mut(&mut self) -> Vec<&mut Candidate> {
        self.carried
            .values_mut()
            .flat_map(|c| c.winner.iter_mut().chain(&mut c.overridden))
            .map(|kept| &mut kept.candidate)
            .collect()
    }

    /// 指した要素で、どれかの性質に値をくれた宣言。勝ちが分からない性質は、書き込みうる宣言の全部。
    #[cfg(test)]
    pub(crate) fn winners(&self) -> impl Iterator<Item = &Candidate> {
        self.carried
            .values()
            .flat_map(|c| {
                let all = c.unknown.then_some(&c.overridden);
                c.winner.iter().chain(all.into_iter().flatten())
            })
            .map(|kept| &kept.candidate)
    }

    /// 指した要素の、カスケードの結果。
    #[cfg(test)]
    pub(crate) fn style(&self) -> Option<&ComputedStyle> {
        self.style.as_ref()
    }

    /// 項目の無い性質が、上限で落とした宣言を持つかもしれないか。
    fn may_be_left_out(&self, name: &str, leaf: usize) -> bool {
        self.cut_leaf
            || (self.cut && trace::is_inherited(name))
            || self
                .left_out
                .get(name)
                .is_some_and(|&(depth, inherited)| depth == leaf || inherited != Some(false))
    }

    /// 説明を作る。
    pub(crate) fn explanation(self, options: &ExplainOptions) -> StyleExplanation {
        let leaf = self.steps.len().saturating_sub(1);
        let names: Vec<(String, String)> = if options.properties.is_empty() {
            // 独自の性質は、名前を頼んだときだけ返す。
            self.carried
                .keys()
                .filter(|name| !name.starts_with("--"))
                .map(|name| (name.clone(), name.clone()))
                .collect()
        } else {
            options
                .properties
                .iter()
                .map(|name| requested(name))
                .zip(self.names.iter().cloned())
                .collect()
        };
        let properties = names
            .into_iter()
            .map(|(asked, name)| {
                let found = self.carried.get(&name);
                let declaration = |kept: &Kept| declaration(&kept.candidate, kept.ignored);
                PropertyTrace {
                    computed: self
                        .style
                        .as_ref()
                        .and_then(|style| trace::computed_text(style, &name)),
                    winner: found.and_then(|c| c.winner.as_ref().map(declaration)),
                    overridden: found
                        .map(|c| c.overridden.iter().map(declaration).collect())
                        .unwrap_or_default(),
                    inherited_from: found.and_then(|c| {
                        c.inherit_from
                            .or((c.depth < leaf && c.winner.is_some()).then_some(c.depth))
                    }),
                    unknown: trace::is_shorthand(&name)
                        || found.map_or_else(|| self.may_be_left_out(&name, leaf), |c| c.unknown),
                    name: trace::clip(&asked),
                }
            })
            .collect();
        StyleExplanation {
            element_path: self.steps,
            properties,
            truncated: self.truncated,
        }
    }
}

fn ignored(outcome: Outcome) -> Option<IgnoredReason> {
    match outcome {
        Outcome::Applied { .. } | Outcome::Unclear => None,
        Outcome::Invalid => Some(IgnoredReason::InvalidValue),
        Outcome::SettingDecides => Some(IgnoredReason::SettingDecides),
        Outcome::NotAColour => Some(IgnoredReason::NotAColour),
        Outcome::Reverted { .. } => Some(IgnoredReason::Reverted),
    }
}

fn declaration(candidate: &Candidate, ignored: Option<IgnoredReason>) -> StyleDeclaration {
    let origin = match candidate.slot {
        Slot::Ua => StyleOrigin::UserAgent,
        Slot::User => StyleOrigin::UserCss,
        // 紙の版面の既定は、本のシートに読み込んである。
        Slot::Main if candidate.is_user_agent() => StyleOrigin::UserAgent,
        Slot::Main => StyleOrigin::Book,
        Slot::Attribute => StyleOrigin::Attribute,
        Slot::Inline => StyleOrigin::Inline,
    };
    let text = candidate.text.as_deref();
    let selector = text.and_then(|text| {
        let at = candidate.rule.as_ref()?.selector?;
        text.selectors.get(at).map(|s| trace::clip(s))
    });
    StyleDeclaration {
        origin,
        selector,
        href: candidate.href.clone(),
        line: candidate.line,
        specificity: match candidate.slot {
            Slot::Inline | Slot::Attribute => (0, 0, 0),
            _ => candidate.specificity,
        },
        important: candidate.is_important(),
        value: candidate.value.clone(),
        written_name: candidate.name.clone(),
        layer: text.and_then(|text| text.layer.clone()),
        conditions: text.map(|text| text.conditions.clone()).unwrap_or_default(),
        scoped: text.is_some_and(|text| text.scoped),
        ignored,
    }
}
