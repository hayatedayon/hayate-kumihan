//! SVG を解析する前に、参照を辿ると要素がいくつになるかを数える。
//!
//! usvg は `<use>` が指す先を写して木を作り、`clip-path`・`mask`・`pattern`・`marker` などの
//! 中身を使う側の数（`marker` は頂点の数）だけ作り直す。解析は途中で止められないので、
//! 小さい SVG がメモリと時間を使い切らないように、XML を読んだだけの段階で数える。
//! 数え方は多めに倒してある（使わない参照を数えることはあるが、少なく数えない）。
//! 循環を切る形と、参照先を覚える条件は usvg 0.51 の中身に合わせてあるので、usvg を
//! 上げるときは読み直す。

use std::collections::hash_map::Entry;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use resvg::usvg::roxmltree::{Document, Error, Node, NodeId, ParsingOptions};

/// 読む節の数の上限。実体参照で増える分も止める（usvg の木の上限と同じ）。
const MAX_XML_NODES: u32 = 1_000_000;
/// タグごとの属性の数の 2 乗の合計の上限。XML の読み込みは、属性の名前の重なりを総当たりで
/// 調べる（1 つのタグなら 8 千個ほどまで）。
const MAX_ATTRIBUTE_PAIRS: u64 = 1 << 26;
/// 名前空間の宣言の数の上限。XML の読み込みは、宣言のある要素ごとに、外の宣言を写す。
const MAX_NAMESPACES: usize = 5_000;
/// 名前空間の宣言の数と属性の数の積の上限。接頭辞のある名前は、宣言を順に探す。
const MAX_NAMESPACE_LOOKUPS: u64 = 1 << 29;
/// 実体参照を展開した後の量の見積もりの上限。
const MAX_ENTITY_BYTES: u64 = 32 * 1024 * 1024;
/// 実体の宣言の数の上限。
const MAX_ENTITIES: usize = 1_000;
/// 数える手間の上限（参照を辿った辺の数と、覚える組の数）。超える SVG は数え切らずに断る。
const MAX_EDGES: usize = 1_000_000;
const MAX_STATES: usize = 200_000;
/// 1 つの要素の参照、受け継ぐ参照、入れ子の参照先の数の上限。
const MAX_REFERENCES: usize = 64;
/// 要素の入れ子の上限（usvg が読む深さと同じ）。
const MAX_DEPTH: u32 = 256;
/// 「`style` 要素の数 × 規則の数」の上限。CSS の読み込みは、要素ごとに全部の規則を並べ直す。
const MAX_STYLE_SORTS: u64 = 30_000_000;
/// CSS の規則の数の上限（`,` と `{` の数で多めに見積もる）。
const MAX_CSS_RULES: u64 = 50_000;
/// CSS の読み込みが作る指定の数の上限。セレクタの並び `a,b,c{…}` は、セレクタごとに指定を
/// 写すので、「セレクタの並びの長さ」と「`:` の数」の積で多めに見積もる（[`selector_list`]）。
const MAX_CSS_DECLARATIONS: u64 = 4_000_000;
/// CSS と `style` 属性の文ごとの「長さ × 区切りの数」の合計の上限（[`css_scan`]）。
const MAX_CSS_SCAN: u64 = 1 << 32;
/// `use` が写す `style` 属性は、この値で割った手間を `bytes` に足して数える。
const SCAN_PER_BYTE: u64 = 128;
/// セレクタを要素に当てる手間の上限（子孫結合子は、親を辿り直す回数も数える）。
const MAX_SELECTOR_STEPS: u64 = 50_000_000;
/// 要素に当たった指定 1 つを usvg が写す量（値のバイト数は別に足す）。
const DECLARATION_BYTES: u64 = 32;
/// `use` の循環を調べるのに読む要素の数の上限（usvg も `use` ごとに指す先を読む）。
const MAX_USE_SCAN: u64 = 50_000_000;
/// 使う側で作り直さない参照先は、要素を増やさない。ただし結果が空なら usvg は毎回読み直すので、
/// 指すたびに、辿る先の要素 1 つをこのバイト数として数える。
const SHARED_ELEMENT_BYTES: u64 = 8;
/// グラデーションの色の止まり 1 つを写す量。usvg は塗る図形ごとに止まりの表を写す。
const STOP_BYTES: u64 = 32;
const XLINK: &str = "http://www.w3.org/1999/xlink";
const SVG: &str = "http://www.w3.org/2000/svg";

/// 参照を辿った後の量。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Expanded {
    /// 要素の数。
    pub elements: u64,
    /// 属性の値と字の中身のバイト数と、使う側ごとに写す量。
    pub bytes: u64,
    /// `<text>` の中の、空白を除いた字の数。
    pub chars: u64,
    /// CSS のセレクタを当てる手間。
    steps: u64,
    /// `bytes` のうち、作り直さない参照先を読み直す分。
    reread: u64,
    /// CSS を読む手間の重み（バイト）。開くときと描くときに 1 回ずつ払う。全体にだけ入る。
    pub css_cost: u64,
}

/// 「長さ × 区切りの数」をこの値で割って、描く重さのバイトにする（2^32 が 1 秒ほど）。
const SCAN_PER_WORK: u64 = 8;
/// 「`style` 要素の数 × 規則の数」1 つの、描く重さのバイト。
const SORT_WORK: u64 = 16;
/// セレクタを要素に当てる手間 1 つの、描く重さのバイト（上限いっぱいで 0.4 秒ほど）。
const STEP_WORK: u64 = 4;

impl Expanded {
    fn add(&mut self, other: Self, times: u64) {
        self.elements = self
            .elements
            .saturating_add(other.elements.saturating_mul(times));
        self.bytes = self.bytes.saturating_add(other.bytes.saturating_mul(times));
        self.chars = self.chars.saturating_add(other.chars.saturating_mul(times));
        self.steps = self.steps.saturating_add(other.steps.saturating_mul(times));
        self.reread = self
            .reread
            .saturating_add(other.reread.saturating_mul(times));
    }

    /// 作り直さない参照先を `times` 回指す。結果が空なら、その回数だけ読み直される。
    fn add_reread(&mut self, target: Self, times: u64) {
        let bytes = target
            .elements
            .saturating_mul(SHARED_ELEMENT_BYTES)
            .saturating_add(target.reread)
            .saturating_mul(times);
        self.bytes = self.bytes.saturating_add(bytes);
        self.reread = self.reread.saturating_add(bytes);
    }
}

/// 数えられなかった理由。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CountError {
    /// XML として読めない（usvg も読めない）。
    Unreadable,
    /// 数える手間や読む量の上限を超えたか、usvg が飛ばすと確かめられない循環がある。
    TooComplex,
}

/// CSS を読む手間の見積もり。simplecss は、値の終わりや読めない字に当たるたびに、その位置の
/// 行と桁を文の頭から数え直すので、手間は「長さ × 値や語の区切りの数」に比例する。
/// 引用符の中、括弧の中、注釈の中では数え直さないので、区切りに数えない（閉じた対は 1 つと
/// 数える）。字が続く `+`・`-`・`.` は、語の一部として読むので数えない。`{`・`}` を含む所は、
/// simplecss が塊の切れ目を先に読んで中として扱わないことがあるので、そのまま数える。
fn css_scan(text: &str) -> u64 {
    let bytes = text.as_bytes();
    // 閉じる字が無いと分かった範囲の終わり。同じ範囲を探し直さない。
    let mut blocked = [0usize; 4];
    let (mut marks, mut i) = (0u64, 0);
    while i < bytes.len() {
        let byte = bytes[i];
        let (kind, from) = match byte {
            b'"' => (0, i + 1),
            b'\'' => (1, i + 1),
            b'(' => (2, i + 1),
            b'/' if bytes.get(i + 1) == Some(&b'*') => (3, i + 2),
            _ => {
                let in_word = matches!(byte, b'+' | b'-' | b'.')
                    && bytes
                        .get(i + 1)
                        .is_some_and(|&next| next.is_ascii_alphabetic() || next == b'_');
                if !in_word && (byte.is_ascii_whitespace() || b";:,{})#+-.%/*!@".contains(&byte)) {
                    marks += 1;
                }
                i += 1;
                continue;
            }
        };
        if i >= blocked[kind] {
            let mut at = from;
            while at < bytes.len() {
                let found = bytes[at];
                let closes = match kind {
                    // 直前が `\` の引用符では閉じない（simplecss と同じ）。
                    0 | 1 => found == byte && (at == from || bytes[at - 1] != b'\\'),
                    2 => found == b')',
                    _ => found == b'*' && bytes.get(at + 1) == Some(&b'/'),
                };
                if closes || matches!(found, b'{' | b'}') {
                    break;
                }
                at += 1;
            }
            if at < bytes.len() && !matches!(bytes[at], b'{' | b'}') {
                marks += 1;
                i = at + if kind == 3 { 2 } else { 1 };
                continue;
            }
            blocked[kind] = at;
        }
        marks += 1;
        i += 1;
    }
    (bytes.len() as u64).saturating_mul(marks)
}

/// 1 つの規則の集まりに並ぶセレクタの数の上限（多めの見積もり）。
fn selector_list(styles: &[String]) -> u64 {
    // セレクタの並びの中の字が `{` を持てるのは、属性の条件の引用符と注釈だけ。あれば、
    // 文の全部の `,` を 1 つの並びと数える。
    let braced_comment = |style: &str| {
        let mut clear = 0;
        style.match_indices("/*").any(|(at, _)| {
            let from = at + 2;
            if from < clear {
                return false;
            }
            let rest = &style[from..];
            let inside = &rest[..rest.find("*/").unwrap_or(rest.len())];
            clear = from + inside.len();
            inside.contains('{')
        })
    };
    let split = !styles
        .iter()
        .any(|style| style.contains('[') || braced_comment(style));
    let commas = |text: &str| text.bytes().filter(|&byte| byte == b',').count() as u64;
    1 + if split {
        styles
            .iter()
            .flat_map(|style| style.split('{'))
            .map(commas)
            .max()
            .unwrap_or(0)
    } else {
        styles.iter().map(|style| commas(style)).sum()
    }
}

/// `<!ENTITY` で宣言した実体を展開すると、何バイトになりうるか（多めの見積もり）。
/// 実体の中の参照は、XML の読み込みが合わせて 254 回までにする。
fn entity_bytes(text: &str) -> u64 {
    if text.matches("<!ENTITY").nth(MAX_ENTITIES).is_some() {
        return u64::MAX;
    }
    let mut longest = 0u64;
    let mut inside = 0u64;
    for (at, _) in text.match_indices("<!ENTITY") {
        let rest = &text[at..];
        let Some(open) = rest.find(['"', '\'']) else {
            break;
        };
        let quote = char::from(rest.as_bytes()[open]);
        let value = &rest[open + 1..];
        let value = &value[..value.find(quote).unwrap_or(value.len())];
        // 中にタグのある実体は、下の属性や名前空間の数え方をすり抜けるので、読まない。
        if value.contains('<') {
            return u64::MAX;
        }
        longest = longest.max(value.len() as u64);
        inside += u64::from(value.contains('&'));
    }
    if longest == 0 {
        return 0;
    }
    // 値の中の参照は、何度も展開される。
    (text.matches('&').count() as u64)
        .saturating_mul(longest)
        .saturating_mul(if inside > 0 { 255 } else { 1 })
}

/// `<` で始まる断片の、タグの中の属性の数（`=` で数える）。属性の値に `<` は書けないので、
/// 1 つのタグは 1 つの断片に収まる。引用符の外の `>` より後ろは字なので数えない。
fn attributes_of(tag: &str) -> u64 {
    let mut quote = None;
    let mut count = 0;
    for byte in tag.bytes() {
        match quote {
            Some(open) if byte == open => quote = None,
            Some(_) => {}
            None => match byte {
                b'"' | b'\'' => quote = Some(byte),
                b'=' => count += 1,
                b'>' => break,
                _ => {}
            },
        }
    }
    count
}

/// `bytes` の XML を、大きさの上限を付けて読む。usvg にもこの結果を渡す。
pub(super) fn read(bytes: &[u8]) -> Result<Document<'_>, CountError> {
    let text = std::str::from_utf8(bytes).map_err(|_| CountError::Unreadable)?;
    if entity_bytes(text) > MAX_ENTITY_BYTES {
        return Err(CountError::TooComplex);
    }
    let mut pairs = 0u64;
    let mut attributes = 0u64;
    for count in text.split('<').map(attributes_of) {
        attributes = attributes.saturating_add(count);
        pairs = pairs.saturating_add(count.saturating_mul(count));
    }
    let namespaces = text.matches("xmlns").count();
    if pairs > MAX_ATTRIBUTE_PAIRS
        || namespaces > MAX_NAMESPACES
        || attributes.saturating_mul(namespaces as u64) > MAX_NAMESPACE_LOOKUPS
    {
        return Err(CountError::TooComplex);
    }
    let options = ParsingOptions {
        allow_dtd: true,
        nodes_limit: MAX_XML_NODES,
        ..Default::default()
    };
    Document::parse_with_options(text, options).map_err(|error| match error {
        Error::NodesLimitReached => CountError::TooComplex,
        _ => CountError::Unreadable,
    })
}

/// 子へ受け継がれる指定。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Slot {
    Fill,
    Stroke,
    MarkerStart,
    MarkerMid,
    MarkerEnd,
}

type Refs = Arc<BTreeSet<(Slot, u32)>>;

#[derive(Clone, Default, PartialEq, Eq, Hash)]
struct Context {
    in_text: bool,
    refs: Refs,
    /// いま中身を辿っている参照先。ここへ戻る参照は、usvg が切るので辿らない。
    within: Arc<BTreeSet<u32>>,
}

/// CSS のセレクタを、usvg と同じ当て方で当てる。
struct Selected<'a, 'input>(Node<'a, 'input>);

impl simplecss::Element for Selected<'_, '_> {
    fn parent_element(&self) -> Option<Self> {
        self.0.parent_element().map(Selected)
    }

    fn prev_sibling_element(&self) -> Option<Self> {
        self.0.prev_sibling_element().map(Selected)
    }

    fn has_local_name(&self, local_name: &str) -> bool {
        self.0.tag_name().name() == local_name
    }

    fn attribute_matches(&self, local_name: &str, operator: simplecss::AttributeOperator) -> bool {
        self.0
            .attribute(local_name)
            .is_some_and(|value| operator.matches(value))
    }

    fn pseudo_class_matches(&self, class: simplecss::PseudoClass) -> bool {
        matches!(class, simplecss::PseudoClass::FirstChild)
            && self.0.prev_sibling_element().is_none()
    }
}

/// 値の中の `url(#…)` の指す `id` のすべて。多すぎる値は、読み切らずに断る。
fn url_targets(value: &str) -> Result<Vec<&str>, CountError> {
    let mut targets = Vec::new();
    for (count, (at, _)) in value.match_indices("url(").enumerate() {
        if count == MAX_REFERENCES {
            return Err(CountError::TooComplex);
        }
        let rest = value[at + 4..]
            .trim_start()
            .trim_start_matches(['"', '\''])
            .trim_start();
        let Some(id) = rest.strip_prefix('#') else {
            continue;
        };
        let Some(end) = id.find([')', '"', '\'']) else {
            break;
        };
        targets.push(id[..end].trim_end());
    }
    Ok(targets)
}

/// 指定 1 つが指す参照（指定の名前と、指す先のある `id`）を `found` に足す。
fn add<'a>(
    found: &mut BTreeSet<(&'a str, &'a str)>,
    name: &'a str,
    value: &'a str,
    ids: &Ids<'a, '_>,
) -> Result<(), CountError> {
    if REFERENCES.contains(&name) {
        for id in url_targets(value)? {
            if ids.contains_key(id) {
                found.insert((name, id));
            }
        }
    }
    if found.len() > MAX_REFERENCES {
        return Err(CountError::TooComplex);
    }
    Ok(())
}

/// 参照の指定の名前。
const REFERENCES: [&str; 9] = [
    "fill",
    "stroke",
    "marker",
    "marker-start",
    "marker-mid",
    "marker-end",
    "clip-path",
    "mask",
    "filter",
];

/// `href` の指す先を usvg が辿る要素（`use` は別に扱う。グラデーションは止まりの数だけ数える）。
const LINKING: [&str; 5] = ["tref", "textPath", "pattern", "filter", "feImage"];

fn slots(property: &str) -> &'static [Slot] {
    match property {
        "fill" => &[Slot::Fill],
        "stroke" => &[Slot::Stroke],
        "marker-start" => &[Slot::MarkerStart],
        "marker-mid" => &[Slot::MarkerMid],
        "marker-end" => &[Slot::MarkerEnd],
        "marker" => &[Slot::MarkerStart, Slot::MarkerMid, Slot::MarkerEnd],
        _ => &[],
    }
}

/// `path` の `d` や `points` に書かれた数の数。
fn numbers(text: &str) -> u64 {
    let bytes = text.as_bytes();
    let (mut count, mut i) = (0u64, 0);
    while i < bytes.len() {
        if !matches!(bytes[i], b'0'..=b'9' | b'.' | b'+' | b'-') {
            i += 1;
            continue;
        }
        count += 1;
        let (mut dot, mut exponent) = (bytes[i] == b'.', false);
        i += 1;
        while i < bytes.len() {
            match bytes[i] {
                b'0'..=b'9' => {}
                b'.' if !dot && !exponent => dot = true,
                b'e' | b'E' if !exponent => {
                    exponent = true;
                    if matches!(bytes.get(i + 1), Some(b'+' | b'-')) {
                        i += 1;
                    }
                }
                _ => break,
            }
            i += 1;
        }
    }
    count
}

/// 矢印（`marker`）を置く頂点の数（多めの見積もり）。usvg は曲線に直した後の区切りごとに置く。
fn vertices(node: Node<'_, '_>) -> u64 {
    match node.tag_name().name() {
        // `H`・`V` は数 1 つで頂点 1 つ、円弧は数 7 つほどで曲線 4 つまでになる。
        "path" => node.attribute("d").map_or(0, |d| {
            let per = if d.contains(['h', 'v', 'H', 'V', 'a', 'A']) {
                1
            } else {
                2
            };
            numbers(d) / per + d.matches(['z', 'Z']).count() as u64 + 1
        }),
        "polyline" | "polygon" => node.attribute("points").map_or(0, |p| numbers(p) / 2 + 1),
        "line" => 2,
        _ => 9,
    }
}

fn is_shape(tag: &str) -> bool {
    matches!(
        tag,
        "path"
            | "rect"
            | "circle"
            | "ellipse"
            | "line"
            | "polyline"
            | "polygon"
            | "text"
            | "tspan"
            | "textPath"
            | "tref"
    )
}

fn is_gradient(node: Node<'_, '_>) -> bool {
    matches!(node.tag_name().name(), "linearGradient" | "radialGradient")
}

/// 使う側ごとに作り直さない参照先。利用者の座標で書いた `clipPath`・`mask`・`pattern` は、
/// usvg が `id` で覚える。
fn is_shared(target: Node<'_, '_>) -> bool {
    let user = |name| target.attribute(name) == Some("userSpaceOnUse");
    let not_box = |name| target.attribute(name) != Some("objectBoundingBox");
    match target.tag_name().name() {
        "clipPath" => not_box("clipPathUnits"),
        "mask" => user("maskUnits") && not_box("maskContentUnits"),
        // `href` の先が中身の単位を決めることがあるので、`href` があれば作り直すと数える。
        "pattern" => {
            user("patternUnits")
                && not_box("patternContentUnits")
                && target.attributes().all(|a| a.name() != "href")
        }
        _ => false,
    }
}

/// `id` の指す要素。同じ `id` が 2 つ以上あると、usvg は指し方によって最初か最後を使う。
#[derive(Clone, Copy)]
struct Named<'a, 'input> {
    first: Node<'a, 'input>,
    last: Node<'a, 'input>,
}

impl<'a, 'input> Named<'a, 'input> {
    fn each(self) -> impl Iterator<Item = Node<'a, 'input>> {
        [
            Some(self.first),
            (self.first != self.last).then_some(self.last),
        ]
        .into_iter()
        .flatten()
    }
}

type Ids<'a, 'input> = HashMap<&'a str, Named<'a, 'input>>;

/// `use` の指す先（usvg と同じ読み方。名前空間の無い `href` を `xlink:href` より先に読み、
/// 同じ `id` は最初の要素を使う）。
fn used<'a, 'input>(node: Node<'a, 'input>, ids: &Ids<'a, 'input>) -> Option<Node<'a, 'input>> {
    let href = |namespace: Option<&str>| {
        node.attributes()
            .find(|a| a.name() == "href" && a.namespace() == namespace)
    };
    let value = href(None).or_else(|| href(Some(XLINK)))?.value();
    let id = value.trim().strip_prefix('#')?;
    ids.get(id).map(|named| named.first)
}

/// 要素ごとに 1 回だけ読む中身。同じ要素を何度辿っても、読み直さない。
struct Element<'a, 'input> {
    /// 指す先のある参照（指定の名前と `id`）。
    found: Vec<(&'a str, &'a str)>,
    /// `use` が写す要素。
    copies: Option<Node<'a, 'input>>,
    /// 写さないが、usvg が 1 つ作る要素の数。
    extra: u64,
    steps: u64,
    bytes: u64,
    /// 空白を除いた字の数。`<text>` の中のときだけ数に入れる。
    chars: u64,
    vertices: u64,
    /// この要素より下に受け継がれる塗りと矢印の参照（置かれた場所のとおり）。
    placed: Refs,
}

/// 要素の指定する参照。指定の書き方（属性・`style`・CSS）はどれも数える。
/// 当たった規則の指定を写す量は `bytes`、当てる手間は `steps` に足す。`steps` が上限を
/// 超える前に、当てるのをやめる。
#[allow(clippy::too_many_arguments)]
fn references<'a>(
    node: Node<'a, '_>,
    depth: u32,
    lengths: Lengths,
    rules: &[Rule<'_, 'a>],
    ids: &Ids<'a, '_>,
    bytes: &mut u64,
    steps: &mut u64,
    spent: &mut u64,
) -> Result<Vec<(&'a str, &'a str)>, CountError> {
    let mut found = BTreeSet::new();
    let mut linked = None;
    for attribute in node.attributes() {
        let (name, value) = (attribute.name(), attribute.value());
        if name == "style" {
            for declaration in simplecss::DeclarationTokenizer::from(value) {
                add(&mut found, declaration.name, declaration.value, ids)?;
            }
        } else if name == "href" && LINKING.contains(&node.tag_name().name()) {
            if let Some(id) = value.trim().strip_prefix('#') {
                if ids.contains_key(id) {
                    linked = Some(id);
                }
            }
        } else {
            add(&mut found, name, value, ids)?;
        }
    }
    let selected = Selected(node);
    // 当てる前に手間を足し、上限を超えるなら当てない。
    let mut charge = |cost: u64| {
        *steps = steps.saturating_add(cost);
        *spent = spent.saturating_add(cost);
        if *spent > MAX_SELECTOR_STEPS {
            return Err(CountError::TooComplex);
        }
        Ok(())
    };
    for rule in rules {
        let gap = if rule.siblings {
            1 + lengths.gap / 8
        } else {
            1
        };
        let whole = rule.all.cost(lengths).saturating_mul(gap);
        let matching = match &rule.last {
            Some(last) => {
                charge(rule.end.cost(lengths).saturating_mul(gap))?;
                let ends = last.matches(&selected);
                if ends {
                    charge(whole.saturating_mul(climbs(depth, rule.descendants)))?;
                }
                ends
            }
            None => {
                charge(whole)?;
                true
            }
        };
        if matching && rule.selector.matches(&selected) {
            *bytes = bytes.saturating_add(rule.weight);
            found.extend(rule.targets.iter().copied());
            if found.len() > MAX_REFERENCES {
                return Err(CountError::TooComplex);
            }
        }
    }
    found.extend(linked.map(|id| ("href", id)));
    Ok(found.into_iter().collect())
}

/// `refs` に、この要素の指定する塗りと矢印の参照を足したもの。
fn inherit(refs: &Refs, found: &[(&str, &str)], ids: &Ids<'_, '_>) -> Result<Refs, CountError> {
    let mut below = Arc::clone(refs);
    for &(property, id) in found {
        if let Some(named) = ids.get(id) {
            for &slot in slots(property) {
                for target in named.each() {
                    if !below.contains(&(slot, target.id().get())) {
                        Arc::make_mut(&mut below).insert((slot, target.id().get()));
                    }
                }
            }
        }
    }
    if below.len() > MAX_REFERENCES {
        return Err(CountError::TooComplex);
    }
    Ok(below)
}

/// グラデーション 1 つを写す量。止まりは `href` の先から借りることがある。
fn gradient_bytes(
    gradient: Node<'_, '_>,
    ids: &Ids<'_, '_>,
    stops_of: &mut HashMap<NodeId, u64>,
) -> u64 {
    let mut bytes = STOP_BYTES;
    let mut at = Some(gradient);
    for _ in 0..MAX_REFERENCES {
        let Some(node) = at else {
            break;
        };
        // 子の多い先を多くのグラデーションが指しても、子は 1 回だけ読む。
        let stops = *stops_of.entry(node.id()).or_insert_with(|| {
            node.children()
                .filter(|child| child.tag_name().name() == "stop")
                .count() as u64
        });
        bytes = bytes.saturating_add(stops * STOP_BYTES);
        at = used(node, ids).filter(|&next| is_gradient(next) && next != node);
    }
    bytes
}

/// CSS の規則 1 つ。
struct Rule<'s, 'a> {
    selector: &'s simplecss::Selector<'a>,
    /// 指す参照。
    targets: BTreeSet<(&'a str, &'a str)>,
    /// 当たった要素ごとに写す量。
    weight: u64,
    /// 子孫結合子の数。
    descendants: u64,
    /// 全部のまとまりと、その右端のまとまりの条件。
    all: Conditions,
    end: Conditions,
    /// `+` か `:` があり、前の兄弟まで読む。
    siblings: bool,
    /// 結合子があるときの、右端のまとまり。これに当たる要素だけが残りを調べる。
    last: Option<simplecss::Selector<'s>>,
}

/// セレクタの条件の数。simplecss は、当たり続ける要素ではつながりと条件を順に全部調べる。
#[derive(Clone, Copy, Default)]
struct Conditions {
    /// まとまりの数。
    compounds: u64,
    /// クラスと `id` と擬似クラスの条件の数。
    named: u64,
    /// 属性の条件の数。
    attributes: u64,
}

impl Conditions {
    fn of(text: &str) -> Self {
        // 書き戻した字では、クラスは `[class~='a']`、`id` は `[id='a']` になる。
        let count = |mark: &str| text.matches(mark).count() as u64;
        let named = count("[class~=") + count("[id=");
        Self {
            compounds: 1 + count(" ") + count(">") + count("+"),
            named: named + count(":"),
            attributes: count("[").saturating_sub(named),
        }
    }

    /// 要素 1 つに当てる手間。長い値を持つ要素では、条件 1 つの手間も長さに比例する。
    fn cost(self, lengths: Lengths) -> u64 {
        let conditions = self
            .named
            .saturating_mul(1 + lengths.classes / 4 + lengths.names / 64)
            .saturating_add(self.attributes.saturating_mul(1 + lengths.values / 64));
        conditions.max(1).saturating_add(self.compounds - 1)
    }
}

/// 要素と、その祖先と、それぞれの兄弟が持つ値の長さの上限。
#[derive(Clone, Copy, Default)]
struct Lengths {
    /// `class` と `id` の長さ。
    names: u64,
    /// `class` に並ぶ名前の数。クラスの条件は、並びを順に比べる。
    classes: u64,
    /// どれかの属性。
    values: u64,
    /// 兄弟の間の、要素でない節の数。
    gap: u64,
}

impl Lengths {
    fn widen(&mut self, other: Self) {
        self.names = self.names.max(other.names);
        self.classes = self.classes.max(other.classes);
        self.values = self.values.max(other.values);
        self.gap = self.gap.max(other.gap);
    }

    /// `node` 1 つの分。
    fn of(node: Node<'_, '_>) -> Self {
        let length = |name| node.attribute(name).map_or(0, |v: &str| v.len() as u64);
        Self {
            names: length("class") + length("id"),
            classes: node
                .attribute("class")
                .map_or(0, |v| v.split_whitespace().count() as u64),
            values: node
                .attributes()
                .map(|a| a.value().len() as u64)
                .max()
                .unwrap_or(0),
            gap: std::iter::successors(node.prev_sibling(), Node::prev_sibling)
                .take_while(|before| !before.is_element())
                .count() as u64,
        }
    }
}

/// 深さ `depth` の要素で、子孫結合子 `k` 個の規則が親を辿り直す回数の上限。
fn climbs(depth: u32, k: u64) -> u64 {
    let ancestors = u64::from(depth.saturating_sub(1));
    let mut ways = 1u64;
    let mut total = 1u64;
    for chosen in 1..=k.min(ancestors) {
        ways = ways.saturating_mul(ancestors - chosen + 1) / chosen;
        total = total.saturating_add(ways);
    }
    total
}

struct State {
    own: Expanded,
    edges: Vec<(usize, u64, bool)>,
    total: Option<Expanded>,
}

/// 読んだ SVG を、参照を辿って数える。
/// 取り消されていれば数えるのをやめる。結果は使われないので、超えたのと同じに返す。
fn stop_if_cancelled() -> Result<(), CountError> {
    if crate::cancel::is_cancelled() {
        Err(CountError::TooComplex)
    } else {
        Ok(())
    }
}

pub(super) fn count(document: &Document<'_>) -> Result<Expanded, CountError> {
    let mut ids: Ids = HashMap::new();
    let mut styles = Vec::new();
    let elements_in_order: Vec<Node> = document
        .descendants()
        .filter(|node| node.is_element())
        .collect();
    for &node in &elements_in_order {
        if let Some(id) = node.attribute("id") {
            ids.entry(id)
                .and_modify(|named| named.last = node)
                .or_insert(Named {
                    first: node,
                    last: node,
                });
        }
        if node.tag_name().name() == "style" {
            styles.push(
                node.children()
                    .filter_map(|child| child.text())
                    .collect::<String>(),
            );
        }
    }
    // CSS の読み込みは途中で止められないので、作られる量を先に見積もる。
    let count_of = |mark| {
        styles
            .iter()
            .map(|style| style.matches(mark).count() as u64)
            .sum::<u64>()
    };
    let rules = count_of(',') + count_of('{');
    // `style` 属性も usvg が同じ読み方をするので、合わせて数える。
    let written_once = styles
        .iter()
        .map(String::as_str)
        .chain(
            elements_in_order
                .iter()
                .filter_map(|n| n.attribute("style")),
        )
        .fold(0u64, |sum, text| sum.saturating_add(css_scan(text)));
    if written_once > MAX_CSS_SCAN
        || rules > MAX_CSS_RULES
        || (styles.len() as u64).saturating_mul(rules) > MAX_STYLE_SORTS
        || selector_list(&styles).saturating_mul(count_of(':')) > MAX_CSS_DECLARATIONS
    {
        return Err(CountError::TooComplex);
    }
    let css_cost = (written_once / SCAN_PER_WORK).saturating_add(
        (styles.len() as u64)
            .saturating_mul(rules)
            .saturating_mul(SORT_WORK),
    );
    let mut depths: HashMap<NodeId, u32> = HashMap::new();
    for &node in &elements_in_order {
        let depth = node
            .parent_element()
            .and_then(|parent| depths.get(&parent.id()))
            .map_or(1, |&above| above + 1);
        if depth > MAX_DEPTH {
            return Err(CountError::TooComplex);
        }
        depths.insert(node.id(), depth);
    }
    // 兄弟の組ごとの長さを集めてから、祖先の分を重ねる。
    let parent_of = |node: Node| node.parent().map(|parent| parent.id());
    let mut groups: HashMap<Option<NodeId>, Lengths> = HashMap::new();
    for &node in &elements_in_order {
        groups
            .entry(parent_of(node))
            .or_default()
            .widen(Lengths::of(node));
    }
    let mut lengths_of: HashMap<NodeId, Lengths> = HashMap::new();
    for &node in &elements_in_order {
        let mut lengths = groups.get(&parent_of(node)).copied().unwrap_or_default();
        if let Some(above) = parent_of(node).and_then(|id| lengths_of.get(&id)) {
            lengths.widen(*above);
        }
        lengths_of.insert(node.id(), lengths);
    }
    let mut sheet = simplecss::StyleSheet::new();
    for style in &styles {
        sheet.parse_more(style);
    }
    let matches = (sheet.rules.len() as u64).saturating_mul(elements_in_order.len() as u64);
    if matches > MAX_SELECTOR_STEPS {
        return Err(CountError::TooComplex);
    }
    // セレクタを書き戻した字から、子孫結合子の数と右端の条件を読む。
    let written: Vec<String> = sheet
        .rules
        .iter()
        .map(|rule| {
            rule.selector
                .to_string()
                .replace(" > ", ">")
                .replace(" + ", "+")
        })
        .collect();
    let mut rules: Vec<Rule> = Vec::new();
    for (rule, text) in sheet.rules.iter().zip(&written) {
        stop_if_cancelled()?;
        let mut targets = BTreeSet::new();
        let mut weight = 0u64;
        for declaration in &rule.declarations {
            add(&mut targets, declaration.name, declaration.value, &ids)?;
            weight = weight.saturating_add(DECLARATION_BYTES + declaration.value.len() as u64);
        }
        let descendants = text.matches(' ').count() as u64;
        let all = Conditions::of(text);
        // 条件の値に切れ目の字や引用符があると右端を切り出せないので、どの要素も残りを
        // 調べると数える。
        let plain = text.matches('\'').count() == 2 * text.matches("='").count()
            && text
                .split('\'')
                .skip(1)
                .step_by(2)
                .all(|value| !value.contains([' ', '>', '+']));
        let ending = if plain {
            text.rsplit([' ', '>', '+']).next().unwrap_or_default()
        } else {
            "*"
        };
        let last = (all.compounds > 1).then(|| {
            simplecss::Selector::parse(ending).or_else(|| simplecss::Selector::parse("*"))
        });
        rules.push(Rule {
            selector: &rule.selector,
            targets,
            weight,
            descendants,
            all,
            end: Conditions::of(ending),
            siblings: text.contains(['+', ':']),
            last: last.flatten(),
        });
    }

    // 中の節の数（字と注釈も、usvg が読み直す手間になる）。
    let mut sizes: HashMap<NodeId, u64> = HashMap::new();
    let nodes: Vec<Node> = document.descendants().collect();
    for node in nodes.iter().rev() {
        let size = sizes.entry(node.id()).or_default();
        *size += 1;
        let size = *size;
        if let Some(parent) = node.parent() {
            *sizes.entry(parent.id()).or_default() += size;
        }
    }
    let size_of = |node: Node| sizes.get(&node.id()).copied().unwrap_or(1);

    // `use` の先の中にある `use` の指す先。
    let mut targets_in: HashMap<NodeId, HashSet<NodeId>> = HashMap::new();
    let mut scanned = 0u64;
    let empty = Refs::default();
    let mut elements: HashMap<NodeId, Element> = HashMap::new();
    let mut spent = 0u64;
    for &node in &elements_in_order {
        let above = node
            .parent_element()
            .and_then(|parent| elements.get(&parent.id()))
            .map_or(&empty, |parent| &parent.placed);
        let (mut bytes, mut steps) = (0u64, 0u64);
        let depth = depths.get(&node.id()).copied().unwrap_or(1);
        let lengths = lengths_of.get(&node.id()).copied().unwrap_or_default();
        let found = references(
            node, depth, lengths, &rules, &ids, &mut bytes, &mut steps, &mut spent,
        )?;
        let placed = inherit(above, &found, &ids)?;
        for attribute in node.attributes() {
            bytes = bytes.saturating_add(attribute.value().len() as u64);
        }
        if let Some(style) = node.attribute("style") {
            bytes = bytes.saturating_add(css_scan(style) / SCAN_PER_BYTE);
        }
        let mut chars = 0u64;
        for text in node
            .children()
            .filter(|child| child.is_text())
            .filter_map(|child| child.text())
        {
            bytes = bytes.saturating_add(text.len() as u64);
            chars =
                chars.saturating_add(text.chars().filter(|c| !c.is_whitespace()).count() as u64);
        }
        let (mut copies, mut extra) = (None, 0);
        if node.tag_name().name() == "use" {
            if let Some(link) = used(node, &ids) {
                let inside = match targets_in.entry(link.id()) {
                    Entry::Occupied(entry) => entry.into_mut(),
                    Entry::Vacant(entry) => {
                        scanned = scanned.saturating_add(size_of(link));
                        if scanned > MAX_USE_SCAN {
                            return Err(CountError::TooComplex);
                        }
                        let targets = link
                            .descendants()
                            .skip(1)
                            .filter(|n| n.has_tag_name((SVG, "use")))
                            .filter_map(|n| used(n, &ids))
                            .map(|n| n.id())
                            .collect();
                        entry.insert(targets)
                    }
                };
                // usvg は、自分を指す形と、中の `use` が指し返す形を飛ばす。
                // 指し合う 2 つの `use` は、2 つ目を飛ばす。
                if link.tag_name().name() == "use" && used(link, &ids) == Some(node) {
                    extra = 1;
                } else if link != node
                    && !inside.contains(&node.id())
                    && !inside.contains(&link.id())
                {
                    copies = Some(link);
                    // usvg は展開のたびに、指す先の中を読み直して循環を調べる。
                    bytes = bytes.saturating_add(size_of(link));
                }
            }
        }
        elements.insert(
            node.id(),
            Element {
                found,
                copies,
                extra,
                steps,
                bytes,
                chars,
                vertices: vertices(node),
                placed,
            },
        );
    }

    // `context-fill` があれば、矢印の中身は指した図形の塗りを写す。
    let context_paint = document.input_text().contains("context-");
    // 参照先の中身は、置かれた場所の親から指定を受け継ぐ。
    let outside = |target: Node, within: &Arc<BTreeSet<u32>>| {
        let refs = target
            .parent_element()
            .and_then(|parent| elements.get(&parent.id()))
            .map_or_else(Refs::default, |parent| Arc::clone(&parent.placed));
        Context {
            in_text: false,
            refs,
            within: entered(within, target),
        }
    };

    let mut gradients: HashMap<NodeId, u64> = HashMap::new();
    let mut stops_of: HashMap<NodeId, u64> = HashMap::new();
    let mut index = HashMap::new();
    let mut states: Vec<State> = Vec::new();
    let mut edges = 0usize;
    // 深い入れ子でスタックがあふれないように、再帰で辿らない。
    let root = (document.root_element(), Context::default());
    index.insert((root.0.id(), root.1.clone()), 0);
    states.push(State {
        own: Expanded::default(),
        edges: Vec::new(),
        total: None,
    });
    let mut stack: Vec<(Node, Context, usize)> = vec![(root.0, root.1, 0)];
    let mut visited = vec![false];
    while let Some(&(node, ref context, at)) = stack.last() {
        stop_if_cancelled()?;
        if visited[at] {
            stack.pop();
            if states[at].total.is_none() {
                let mut total = states[at].own;
                for &(child, times, reread) in &states[at].edges {
                    if let Some(value) = states[child].total {
                        if reread {
                            total.add_reread(value, times);
                        } else {
                            total.add(value, times);
                        }
                    }
                }
                states[at].total = Some(total);
            }
            continue;
        }
        visited[at] = true;
        let context = context.clone();
        let tag = node.tag_name().name();
        let Some(element) = elements.get(&node.id()) else {
            continue;
        };
        let in_text = context.in_text || tag == "text";
        let mut own = Expanded {
            elements: 1 + element.extra,
            bytes: element.bytes,
            chars: if in_text { element.chars } else { 0 },
            steps: element.steps,
            reread: 0,
            css_cost: 0,
        };
        let below = Context {
            in_text,
            refs: inherit(&context.refs, &element.found, &ids)?,
            within: Arc::clone(&context.within),
        };

        // 辿る先と、その回数と、作り直さない参照先か。
        let mut next: Vec<(Node, Context, u64, bool)> = node
            .children()
            .filter(|child| child.is_element())
            .map(|child| (child, below.clone(), 1, false))
            .collect();
        next.extend(element.copies.map(|link| (link, below.clone(), 1, false)));
        for &(property, id) in &element.found {
            for target in ids.get(id).into_iter().flat_map(|named| named.each()) {
                if context.within.contains(&target.id().get()) {
                    continue;
                }
                match property {
                    // `pattern`・`filter` の型、`feImage`、`textPath` の先は、指す側の指定を受け継ぐ。
                    "href" => {
                        let mut into = below.clone();
                        into.within = entered(&below.within, target);
                        next.push((target, into, 1, false));
                    }
                    "clip-path" | "mask" | "filter" => {
                        let into = outside(target, &context.within);
                        next.push((target, into, 1, is_shared(target)));
                    }
                    _ => {}
                }
            }
        }
        if is_shape(tag) {
            for &(slot, id) in below.refs.iter() {
                if context.within.contains(&id) {
                    continue;
                }
                let Some(target) = document.get_node(NodeId::new(id)) else {
                    continue;
                };
                if is_gradient(target) {
                    let fixed = target.attribute("gradientUnits") == Some("userSpaceOnUse");
                    if !fixed || context_paint {
                        let bytes = *gradients
                            .entry(target.id())
                            .or_insert_with(|| gradient_bytes(target, &ids, &mut stops_of));
                        own.bytes = own.bytes.saturating_add(bytes);
                    }
                    continue;
                }
                // 塗りと線は `pattern`、矢印は `marker` の中身だけを usvg が作る。
                let drawn = match slot {
                    Slot::Fill | Slot::Stroke => "pattern",
                    _ => "marker",
                };
                if target.tag_name().name() != drawn {
                    continue;
                }
                let shared = is_shared(target) && !context_paint;
                let mut into = outside(target, &context.within);
                let times = match slot {
                    Slot::Fill | Slot::Stroke => 1,
                    Slot::MarkerStart | Slot::MarkerEnd => 1,
                    Slot::MarkerMid => element.vertices,
                };
                if context_paint && !matches!(slot, Slot::Fill | Slot::Stroke) {
                    let paints = below
                        .refs
                        .iter()
                        .filter(|(slot, _)| matches!(slot, Slot::Fill | Slot::Stroke));
                    Arc::make_mut(&mut into.refs).extend(paints.copied());
                }
                next.push((target, into, times, shared));
            }
        }

        edges = edges.saturating_add(next.len());
        if edges > MAX_EDGES {
            return Err(CountError::TooComplex);
        }
        let mut linked = Vec::with_capacity(next.len());
        for (child, context, times, reread) in next {
            if context.within.len() > MAX_REFERENCES || context.refs.len() > MAX_REFERENCES {
                return Err(CountError::TooComplex);
            }
            let key = (child.id(), context.clone());
            let child_at = match index.get(&key) {
                Some(&child_at) => child_at,
                None => {
                    let child_at = states.len();
                    if child_at >= MAX_STATES {
                        return Err(CountError::TooComplex);
                    }
                    index.insert(key, child_at);
                    states.push(State {
                        own: Expanded::default(),
                        edges: Vec::new(),
                        total: None,
                    });
                    visited.push(false);
                    child_at
                }
            };
            linked.push((child_at, times, reread));
            // 数えている途中の組へ戻る辺は、usvg が切ると確かめられない循環。
            if visited[child_at] && states[child_at].total.is_none() {
                return Err(CountError::TooComplex);
            }
            if !visited[child_at] {
                stack.push((child, context, child_at));
            }
        }
        states[at].own = own;
        states[at].edges = linked;
    }
    let mut total = states[0].total.unwrap_or_default();
    // `use` の写しにも、CSS は当て直される。
    if total.steps > MAX_SELECTOR_STEPS {
        return Err(CountError::TooComplex);
    }
    total.css_cost = css_cost.saturating_add(total.steps.saturating_mul(STEP_WORK));
    Ok(total)
}

/// `within` に `target` を足したもの。
fn entered(within: &Arc<BTreeSet<u32>>, target: Node<'_, '_>) -> Arc<BTreeSet<u32>> {
    let mut within = Arc::clone(within);
    Arc::make_mut(&mut within).insert(target.id().get());
    within
}

#[cfg(test)]
mod tests {
    use super::*;

    fn count_of(bytes: &[u8]) -> Result<Expanded, CountError> {
        count(&read(bytes)?)
    }

    fn counted(body: &str) -> Expanded {
        let svg = format!(
            "<svg xmlns='http://www.w3.org/2000/svg' xmlns:xlink='http://www.w3.org/1999/xlink'>{body}</svg>"
        );
        count_of(svg.as_bytes()).unwrap()
    }

    /// `limit` を超える量になる（数え切らずに断るか、数えた量が超える）。
    fn over(text: &str) -> bool {
        match count_of(text.as_bytes()) {
            Err(error) => error == CountError::TooComplex,
            Ok(counted) => counted.bytes > 32 * 1024 * 1024,
        }
    }

    #[test]
    fn a_selector_list_times_its_declarations_has_a_limit() {
        let selectors = vec!["a"; 2000].join(",");
        let css = format!("<style>{selectors}{{{}}}</style>", "x:1;".repeat(2500));
        assert_eq!(count_of(svg(&css).as_bytes()), Err(CountError::TooComplex));
    }

    #[test]
    fn declarations_given_to_every_element_are_counted() {
        let many = format!(
            "<style>*{{{}}}</style>{}",
            "x:1;".repeat(200),
            "<g/>".repeat(10_000)
        );
        let long = format!(
            "<style>*{{fill:{}}}</style>{}",
            "a".repeat(100_000),
            "<g/>".repeat(1000)
        );
        assert!(over(&svg(&many)));
        assert!(over(&svg(&long)));
    }

    #[test]
    fn selectors_that_search_back_through_ancestors_have_a_limit() {
        let deep = format!("{}<rect/>{}", "<g>".repeat(100), "</g>".repeat(100));
        let body = format!("<style>x g g g g g rect{{fill:red}}</style>{deep}");
        assert_eq!(count_of(svg(&body).as_bytes()), Err(CountError::TooComplex));
        let nested = format!("{}{}", "<g>".repeat(300), "</g>".repeat(300));
        assert_eq!(
            count_of(svg(&nested).as_bytes()),
            Err(CountError::TooComplex)
        );
    }

    #[test]
    fn what_an_empty_target_is_read_again_for_is_counted() {
        for (outer, inner, attribute) in [
            (
                "<clipPath id='c' clipPathUnits='userSpaceOnUse'>",
                "</clipPath>",
                "clip-path",
            ),
            (
                "<mask id='c' maskUnits='userSpaceOnUse' maskContentUnits='userSpaceOnUse'>",
                "</mask>",
                "mask",
            ),
        ] {
            let body = format!(
                "<clipPath id='d' clipPathUnits='objectBoundingBox'>{}</clipPath>\
                 {outer}<rect {attribute}='url(#d)'/>{inner}{}",
                "<g/>".repeat(3000),
                format!("<rect {attribute}='url(#c)'/>").repeat(3000)
            );
            // `attribute` の指す先が同じ種類になるように、中の参照先は `clipPath` にする。
            let body = body.replace("<rect mask='url(#d)'/>", "<rect clip-path='url(#d)'/>");
            assert!(over(&svg(&body)), "{attribute}");
        }
    }

    #[test]
    fn ordinary_style_sheets_are_within_the_limits() {
        let classes: String = (0..300)
            .map(|i| format!(".st{i},.sh{i}{{fill:rgb(1,2,3);stroke:#000;stroke-width:2}}"))
            .collect();
        let body = format!(
            "<style>{classes}svg g path{{stroke-linecap:round}}</style><g><g>{}</g></g>",
            "<path class='st1' d='M0 0L1 1'/>".repeat(20_000)
        );
        let counted = count_of(svg(&body).as_bytes()).unwrap();
        assert!(counted.bytes < 16 * 1024 * 1024, "{}", counted.bytes);
    }

    #[test]
    fn two_uses_that_point_at_each_other_are_counted() {
        let body = "<use id='a' href='#b'/><use id='b' href='#a'/><rect/>";
        assert!(count_of(svg(body).as_bytes()).unwrap().elements < 10);
    }

    #[test]
    fn many_inherited_references_on_many_shapes_stop_at_the_limit() {
        let patterns: String = (0..60)
            .map(|i| format!("<pattern id='p{i}'><rect/></pattern>"))
            .collect();
        let open: String = (0..60).map(|i| format!("<g fill='url(#p{i})'>")).collect();
        let body = format!(
            "<defs>{patterns}</defs>{open}{}{}",
            "<rect/>".repeat(90_000),
            "</g>".repeat(60)
        );
        assert_eq!(count_of(svg(&body).as_bytes()), Err(CountError::TooComplex));
    }

    #[test]
    fn values_that_would_be_read_many_times_are_refused() {
        let urls = svg(&format!("<rect fill='{}'/>", "url(#a) ".repeat(100_000)));
        let entities = format!(
            "<!DOCTYPE svg [{}]>{}",
            "<!ENTITY ".repeat(100_000),
            svg("")
        );
        for text in [urls, entities] {
            assert_eq!(count_of(text.as_bytes()), Err(CountError::TooComplex));
        }
    }

    #[test]
    fn a_fill_that_names_neither_a_paint_nor_a_marker_is_not_expanded() {
        let inside = "<g/>".repeat(100);
        let body = format!(
            "<defs><g id='g'>{inside}</g></defs>{}",
            "<rect fill='url(#g)' stroke='url(#g)' marker-end='url(#g)'/>".repeat(100)
        );
        assert!(counted(&body).elements < 500);
    }

    #[test]
    fn what_xml_reading_compares_one_by_one_has_a_limit() {
        let attributes: String = (0..30_000).map(|i| format!("a{i}='' ")).collect();
        assert!(over(&svg(&format!("<g {attributes}/>"))));
        let namespaces: String = (0..6_000).map(|i| format!("xmlns:a{i}='u' ")).collect();
        assert!(over(&svg(&format!("<g {namespaces}/>"))));
        let namespaces: String = (0..4_000).map(|i| format!("xmlns:a{i}='u{i}' ")).collect();
        let element: String = (0..50).map(|i| format!("a3999:x{i}='' ")).collect();
        let elements = format!("<g {element}/>").repeat(3_000);
        assert!(over(&svg(&format!("<g {namespaces}>{elements}</g>"))));
        assert!(over(&format!(
            "<!DOCTYPE svg [<!ENTITY a '<g/>'>]>{}",
            svg("&a;")
        )));
    }

    #[test]
    fn long_chains_and_long_compounds_are_counted_by_their_length() {
        let deep = |selector: &str, rules: usize| {
            format!(
                "<style>{}</style>{}{}{}",
                format!("{selector}{{x:y}}").repeat(rules),
                "<g>".repeat(200),
                "<rect class='a'/>".repeat(2_000),
                "</g>".repeat(200)
            )
        };
        let chain = vec!["g"; 200].join(">") + ">rect";
        assert!(over(&svg(&deep(&chain, 150))));
        assert!(over(&svg(&deep(&format!("rect{}", ".a".repeat(400)), 70))));
        // 1 つの規則の手間は少なくても、同じ形が並べば上限を超える。
        let row = format!(
            "<style>{}</style>{}",
            format!("{}{{x:y}}", vec!["rect"; 400].join("+")).repeat(4),
            "<rect/>".repeat(40_000)
        );
        assert!(over(&svg(&row)));
    }

    #[test]
    fn ordinary_combinators_are_within_the_limits() {
        let rules: String = (0..200)
            .map(|i| {
                format!(".a{i}.b{i}{{fill:red}}g>path.c{i}{{fill:red}}rect+rect.d{i}{{fill:red}}")
            })
            .collect();
        let body = format!(
            "<style>{rules}</style><g>{}</g>",
            "<path class='a1 b1' d='M0 0L1 1'/>".repeat(20_000)
        );
        assert!(count_of(svg(&body).as_bytes()).is_ok());
    }

    #[test]
    fn an_embedded_font_and_colours_written_with_commas_are_within_the_limits() {
        let font = "Ab3+/dEfGh".repeat(100_000);
        let colours: String = (0..1_500)
            .map(|i| format!(".c{i}{{fill:rgb(1,2,3);stroke:rgb(4,5,6)}}"))
            .collect();
        let body = format!(
            "<style>@font-face{{font-family:a;src:url(data:font/woff2;base64,{font})}}</style>\
             <style>{colours}</style><rect class='c1'/>"
        );
        assert!(count_of(svg(&body).as_bytes()).is_ok());
    }

    #[test]
    fn many_style_elements_of_icons_are_within_the_limits() {
        let icons = "<symbol><style>.a{fill:red}</style><rect class='a'/></symbol>".repeat(500);
        assert!(count_of(svg(&icons).as_bytes()).is_ok());
    }

    #[test]
    fn equal_signs_in_characters_are_not_attributes() {
        let body = format!(
            "<style>/* {0} */</style><text x='1'>{0}</text>",
            "=".repeat(10_000)
        );
        assert!(count_of(svg(&body).as_bytes()).is_ok());
    }

    #[test]
    fn each_name_of_a_long_class_list_is_weighed() {
        let rules = ".a{x:y}".repeat(3_000);
        let shapes = format!("<rect class='{}'/>", "a ".repeat(30)).repeat(4_000);
        assert!(over(&svg(&format!("<style>{rules}</style>{shapes}"))));
    }

    #[test]
    fn a_condition_whose_value_looks_like_a_combinator_is_still_applied() {
        let pattern = "<pattern id='p'><g/><g/><g/></pattern>";
        let shapes = "<g><rect x=\"' >a'\"/></g>".repeat(100);
        for selector in ["g>rect[x=\"' >a'\"]", "g rect[x]", "g>rect"] {
            let body = format!("<style>{selector}{{fill:url(#p)}}</style>{pattern}{shapes}");
            assert!(counted(&body).elements > 500, "{selector}");
        }
    }

    #[test]
    fn each_place_that_css_is_scanned_again_has_a_mark() {
        let marks = |shape: &str| {
            let text = shape.repeat(100);
            css_scan(&text) / text.len() as u64
        };
        // simplecss が 1 回数え直す最小の形。区切りが 1 つ以上ないと、手間を少なく見積もる。
        for shape in [
            " 1+a", " 1.5.a", " 1''", " 1(x)", " 1/**/", "#+a", " a:1;", " 1",
        ] {
            assert!(marks(shape) >= 100, "{shape:?}: {}", marks(shape));
        }
        // 語の一部の字は数えず、閉じた対は 1 つと数える（多く数えすぎない）。
        for shape in ["-a", ".a", "a-b", "+_"] {
            assert_eq!(marks(shape), 0, "{shape:?}");
        }
        for shape in ["''", "a(x)", "/**/"] {
            assert_eq!(marks(shape), 100, "{shape:?}");
        }
    }

    #[test]
    fn long_css_that_is_scanned_again_for_each_value_has_a_limit() {
        // simplecss は値を読み終えるたびに、その位置を文の頭から数え直す。
        let values = "1 ".repeat(60_000);
        assert!(over(&svg(&format!("<style>a{{b:{values}}}</style>"))));
        assert!(over(&svg(&format!("<rect style='b:{values}'/>"))));
        let values = "1 ".repeat(20_000);
        let used = "<use href='#r'/>".repeat(100);
        let body = format!("<defs><rect id='r' style='b:{values}'/></defs>{used}");
        assert!(counted(&body).bytes > 32 * 1024 * 1024);
    }

    #[test]
    fn css_rules_times_elements_has_a_limit() {
        let css = ".a { fill: red }".repeat(10_000);
        let body = format!("<style>{css}</style>{}", "<g/>".repeat(10_000));
        assert_eq!(count_of(svg(&body).as_bytes()), Err(CountError::TooComplex));
    }

    #[test]
    fn what_a_use_points_at_is_counted_each_time() {
        let body = "<defs><g id='a'><rect/><rect/></g>\
                    <g id='b'><use href='#a'/><use xlink:href='#a'/></g></defs><use href='#b'/>";
        // svg・defs・g#a（3）・g#b（1 + use 2 つ × 4）・use（1 + g#b の 9）。
        assert_eq!(counted(body).elements, 1 + 1 + 3 + 9 + 10);
    }

    #[test]
    fn a_marker_is_counted_at_every_vertex() {
        let body = "<marker id='m'><rect/><rect/></marker>\
                    <g marker-mid='url(#m)'><path d='M0 0 1 1 2 2 3 3'/></g>";
        // svg・marker（3）・g・path と、頂点 5 つ分の marker。
        assert_eq!(counted(body).elements, 1 + 3 + 1 + 1 + 5 * 3);
    }

    #[test]
    fn what_a_target_inherits_where_it_is_written_is_counted() {
        let body = "<g fill='url(#q)'><pattern id='p'><rect/><rect/></pattern></g>\
                    <pattern id='q'><g/></pattern><rect fill='url(#p)'/>";
        // p の中の 2 つの rect は、外側の `g` の q を塗りに使う。
        assert_eq!(
            counted(body).elements,
            1 + (1 + 3 + 2 * 2) + 2 + (1 + 3 + 2 * 2)
        );
    }

    #[test]
    fn a_repeated_id_is_read_as_usvg_reads_it() {
        // `use` は最初の要素を写し、`url()` はどちらを使うこともある。
        let groups = "<defs><g id='a'/><g id='a'><rect/><rect/></g></defs><use href='#a'/>";
        assert_eq!(counted(groups).elements, 1 + 1 + 1 + 3 + 1 + 1);
        let patterns = "<defs><pattern id='a'/><pattern id='a'><rect/><rect/></pattern></defs>\
                        <rect fill='url(#a)'/>";
        assert_eq!(counted(patterns).elements, 1 + 1 + 1 + 3 + 1 + 1 + 3);
    }

    #[test]
    fn a_pattern_named_by_css_is_counted_for_each_shape() {
        let body = "<style>.p { fill: url(#f) }</style>\
                    <pattern id='f'><rect/><rect/><rect/></pattern>\
                    <rect class='p'/><rect class='q p'/><rect class='q'/>";
        assert_eq!(counted(body).elements, 1 + 1 + 4 + 3 + 2 * 4);
    }

    #[test]
    fn a_clip_path_in_user_space_is_counted_once() {
        let clip = |units: &str| {
            format!(
                "<clipPath id='c'{units}><rect/></clipPath>\
                 <rect clip-path='url(#c)'/><rect style='clip-path: url(#c)'/>"
            )
        };
        assert_eq!(counted(&clip("")).elements, 1 + 2 + 2);
        assert_eq!(
            counted(&clip(" clipPathUnits='objectBoundingBox'")).elements,
            1 + 2 + 2 + 2 * 2
        );
    }

    #[test]
    fn only_the_characters_of_text_elements_are_counted() {
        let body = "<style>rect { fill: red }</style><title>見出し</title>\
                    <desc>long description</desc><metadata><a>data</a></metadata>\
                    <defs><text id='t'>猫 a<tspan>bc</tspan></text></defs><use href='#t'/>";
        assert_eq!(counted(body).chars, 8);
    }

    #[test]
    fn loops_that_usvg_does_not_cut_are_refused() {
        let body = "<g id='a'><use href='#b'/></g><g id='b'><use href='#a'/></g>";
        assert_eq!(count_of(svg(body).as_bytes()), Err(CountError::TooComplex));
    }

    #[test]
    fn loops_that_usvg_cuts_are_counted() {
        for body in [
            "<g id='a'><use href='#a'/><rect/></g>",
            "<clipPath id='c' clipPathUnits='objectBoundingBox'><rect clip-path='url(#c)'/></clipPath>\
             <rect clip-path='url(#c)'/>",
            "<pattern id='p'><rect fill='url(#q)'/></pattern><pattern id='q'><rect fill='url(#p)'/></pattern>\
             <rect fill='url(#p)'/>",
            "<marker id='m'><path d='M0 0L1 1' marker-end='url(#m)'/></marker><path d='M0 0L1 1' marker-end='url(#m)'/>",
        ] {
            let counted = count_of(svg(body).as_bytes()).unwrap();
            assert!(counted.elements < 40, "{body} {}", counted.elements);
        }
    }

    #[test]
    fn a_fill_on_the_root_is_not_a_loop_inside_its_own_pattern() {
        let svg = "<svg xmlns='http://www.w3.org/2000/svg' fill='url(#p)'>\
                   <pattern id='p'><rect/></pattern><rect/></svg>";
        assert!(count_of(svg.as_bytes()).is_ok());
    }

    #[test]
    fn numbers_written_without_separators_are_each_counted() {
        assert_eq!(numbers("M1-2.5.5,3e-2L4 5"), 6);
    }

    fn svg(body: &str) -> String {
        format!("<svg xmlns='http://www.w3.org/2000/svg'>{body}</svg>")
    }

    #[test]
    fn css_is_read_as_usvg_reads_it() {
        let shapes = "<rect class='a' a='x y'/>".repeat(10);
        let pattern = "<pattern id='p'><rect/><rect/><rect/></pattern>";
        let with = |style: &str| {
            count_of(svg(&format!("<style>{style}</style>{pattern}{shapes}")).as_bytes()).unwrap()
        };
        let plain = with(".a{fill:url(#p)}").elements;
        for style in [
            ".a{/*}*/fill:url(#p)}",
            ".a{fill:/*;*/url(#p)}",
            ".a{fill/**/:url(#p)}",
            "[a=\"x y\"]{fill:url(#p)}",
        ] {
            assert!(with(style).elements >= plain, "{style}");
        }
    }

    #[test]
    fn every_url_of_a_value_is_counted() {
        let body = |filter: &str| {
            format!(
                "<filter id='a'/><filter id='b'><feImage href='#g'/></filter>\
                 <g id='g'><rect/><rect/><rect/></g><rect filter='{filter}'/>"
            )
        };
        let one = count_of(svg(&body("url(#b)")).as_bytes()).unwrap();
        let two = count_of(svg(&body("url(#a) url(#b)")).as_bytes()).unwrap();
        assert!(two.elements > one.elements);
    }

    #[test]
    fn entities_that_grow_are_refused_before_they_are_read() {
        let elements = format!(
            "<!DOCTYPE svg [<!ENTITY a \"{}\">]>{}",
            "<rect/>".repeat(1000),
            svg(&"&a;".repeat(2000))
        );
        let bytes = format!(
            "<!DOCTYPE svg [<!ENTITY a \"{}\">]>{}",
            "x".repeat(100_000),
            svg(&"<rect d='&a;'/>".repeat(400))
        );
        for text in [elements, bytes] {
            assert_eq!(count_of(text.as_bytes()), Err(CountError::TooComplex));
        }
    }

    #[test]
    fn gradients_add_little_and_animation_links_are_not_followed() {
        let gradient = "<linearGradient id='s'><stop/><stop/></linearGradient>\
                        <linearGradient id='g' href='#s'/>";
        let shapes = "<rect fill='url(#g)'/>".repeat(60_000);
        let counted = count_of(svg(&format!("{gradient}{shapes}")).as_bytes()).unwrap();
        assert!(counted.elements < 70_000, "{}", counted.elements);
        let animated = "<path id='p'><animateMotion><mpath href='#p'/></animateMotion></path>\
                        <rect id='r'><set href='#r'/></rect>";
        assert!(count_of(svg(animated).as_bytes()).is_ok());
    }
}
