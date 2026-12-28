//! HTML の表の属性を CSS の宣言にする（CSS Tables 3 の 10.1、HTML の見た目の指定）。

use crate::html::ElemRef;

/// 宣言の並び（プロパティ、値）。作者の出どころで詳細度 0 として当てる。
pub(super) type Hints = Vec<(&'static str, String)>;

const GREY: &str = "rgb(128, 128, 128)";

/// `path` の末尾の要素の属性（`cellpadding`・`border`・`rules` は祖先の表の属性）から宣言を作る。
pub(super) fn table_hints(path: &[&ElemRef]) -> Hints {
    let mut out = Hints::new();
    let Some(elem) = path.last() else {
        return out;
    };
    // 表の要素の名前はどれも `t` か `c` で始まる。
    if !elem.tag.starts_with(['t', 'c']) {
        return out;
    }
    match elem.tag.as_str() {
        "table" => table(elem, &mut out),
        "col" => dimension(elem, "width", &mut out),
        "colgroup" => {
            dimension(elem, "width", &mut out);
            if table_rules(path) == Some(Rules::Groups) {
                out.push(("border-left", "1px solid".into()));
                out.push(("border-right", "1px solid".into()));
            }
        }
        "thead" | "tbody" | "tfoot" => {
            align(elem, &mut out);
            color(elem, &mut out);
            valign(elem, &mut out);
            if table_rules(path) == Some(Rules::Groups) {
                out.push(("border-top", "1px solid".into()));
                out.push(("border-bottom", "1px solid".into()));
            }
        }
        "tr" => {
            align(elem, &mut out);
            color(elem, &mut out);
            valign(elem, &mut out);
            dimension(elem, "height", &mut out);
        }
        "td" | "th" => cell(path, elem, &mut out),
        _ => {}
    }
    out
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Rules {
    All,
    Rows,
    Cols,
    Groups,
    None,
}

fn rules(table: &ElemRef) -> Option<Rules> {
    let value = table.attr("rules")?;
    [
        ("all", Rules::All),
        ("rows", Rules::Rows),
        ("cols", Rules::Cols),
        ("groups", Rules::Groups),
        ("none", Rules::None),
    ]
    .into_iter()
    .find(|(name, _)| value.eq_ignore_ascii_case(name))
    .map(|(_, rules)| rules)
}

/// `path` の末尾の要素を持つ、いちばん近い表。
fn owner<'a>(path: &[&'a ElemRef]) -> Option<&'a ElemRef> {
    path.iter()
        .rev()
        .skip(1)
        .find(|e| e.tag == "table")
        .copied()
}

fn table_rules(path: &[&ElemRef]) -> Option<Rules> {
    owner(path).and_then(rules)
}

/// 整数の px（`"3"`・`"3px"` の先頭の数字）。
fn pixels(value: &str) -> Option<u32> {
    let value = value.trim();
    let end = value
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(value.len());
    value[..end].parse().ok()
}

/// HTML の寸法の値（`"50%"` か `"120"`）。0 は指定しない。
fn dimension_value(value: &str) -> Option<String> {
    let value = value.trim();
    let end = value
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(value.len());
    let number: f32 = value[..end].parse().ok()?;
    if !(number > 0.0 && number.is_finite()) {
        return None;
    }
    let unit = if value[end..].starts_with('%') {
        "%"
    } else {
        "px"
    };
    Some(format!("{number}{unit}"))
}

fn dimension(elem: &ElemRef, name: &'static str, out: &mut Hints) {
    if let Some(value) = elem.attr(name).and_then(dimension_value) {
        out.push((name, value));
    }
}

fn align(elem: &ElemRef, out: &mut Hints) {
    let Some(value) = elem.attr("align") else {
        return;
    };
    for name in ["left", "right", "center", "justify"] {
        if value.trim().eq_ignore_ascii_case(name) {
            out.push(("text-align", name.into()));
        }
    }
}

/// `bgcolor`。`#` の無い 6 桁・3 桁の 16 進も色として読む。
fn color(elem: &ElemRef, out: &mut Hints) {
    let Some(value) = elem.attr("bgcolor") else {
        return;
    };
    let value = value.trim();
    let bare = matches!(value.len(), 3 | 6) && value.bytes().all(|b| b.is_ascii_hexdigit());
    out.push((
        "background-color",
        if bare {
            format!("#{value}")
        } else {
            value.to_string()
        },
    ));
}

fn valign(elem: &ElemRef, out: &mut Hints) {
    let Some(value) = elem.attr("valign") else {
        return;
    };
    for name in ["top", "middle", "bottom", "baseline"] {
        if value.trim().eq_ignore_ascii_case(name) {
            out.push(("vertical-align", name.into()));
        }
    }
}

fn table(elem: &ElemRef, out: &mut Hints) {
    dimension(elem, "width", out);
    dimension(elem, "height", out);
    // `left` と `right` の回り込みは無いので、`right` は終わりの側へ寄せるだけにする。
    if let Some(value) = elem.attr("align") {
        if value.trim().eq_ignore_ascii_case("center") {
            out.push(("margin-inline", "auto".into()));
        } else if value.trim().eq_ignore_ascii_case("right") {
            out.push(("margin-left", "auto".into()));
        }
    }
    color(elem, out);
    if let Some(spacing) = elem.attr("cellspacing").and_then(pixels) {
        out.push(("border-spacing", format!("{spacing}px")));
    }
    let frame = elem.attr("frame").map(|v| v.to_ascii_lowercase());
    // 値ごとの、線を消す辺（上・下・左・右）。
    let hidden = frame.as_deref().and_then(|frame| {
        Some(match frame {
            "box" | "border" => [false; 4],
            "above" => [false, true, true, true],
            "below" => [true, false, true, true],
            "hsides" => [false, false, true, true],
            "vsides" => [true, true, false, false],
            "lhs" => [true, true, false, true],
            "rhs" => [true, true, true, false],
            "void" => [true; 4],
            _ => return None,
        })
    });
    let border = elem.attr("border").map(|v| pixels(v).unwrap_or(1));
    if let Some(width) = border.filter(|w| *w > 0) {
        out.push(("border", format!("{width}px outset {GREY}")));
    }
    if let Some(hidden) = hidden {
        if border.is_none() {
            out.push(("border", "1px outset".into()));
        }
        for (side, hidden) in ["top", "bottom", "left", "right"].into_iter().zip(hidden) {
            let style = if hidden { "hidden" } else { "outset" };
            let name = match side {
                "top" => "border-top-style",
                "bottom" => "border-bottom-style",
                "left" => "border-left-style",
                _ => "border-right-style",
            };
            out.push((name, style.into()));
        }
    }
    if rules(elem).is_some() {
        out.push(("border-collapse", "collapse".into()));
        if hidden.is_none() && border.is_none() {
            out.push(("border-style", "hidden".into()));
        }
    }
}

fn cell(path: &[&ElemRef], elem: &ElemRef, out: &mut Hints) {
    dimension(elem, "width", out);
    dimension(elem, "height", out);
    align(elem, out);
    valign(elem, out);
    color(elem, out);
    if elem.attr("nowrap").is_some() {
        out.push(("white-space", "nowrap".into()));
    }
    let Some(table) = owner(path) else {
        return;
    };
    if let Some(padding) = table.attr("cellpadding").and_then(pixels) {
        out.push(("padding", format!("{padding}px")));
    }
    if table
        .attr("border")
        .is_some_and(|v| pixels(v).unwrap_or(1) > 0)
    {
        out.push(("border", format!("1px inset {GREY}")));
    }
    match rules(table) {
        Some(Rules::All) => out.push(("border", "1px solid grey".into())),
        Some(Rules::Rows) => {
            out.push(("border", "1px solid grey".into()));
            out.push(("border-left-style", "none".into()));
            out.push(("border-right-style", "none".into()));
        }
        Some(Rules::Cols) => {
            out.push(("border", "1px solid grey".into()));
            out.push(("border-top-style", "none".into()));
            out.push(("border-bottom-style", "none".into()));
        }
        Some(Rules::None) => out.push(("border-style", "none".into())),
        _ => {}
    }
}
