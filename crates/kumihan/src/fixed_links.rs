//! 画像のページの絵に重ねるリンクを、SVG の `a` から拾う。
//!
//! 位置は描く絵に対する割合（左上が 0、右下が 1）で持ち、置いた矩形へ掛けて使う。

use crate::fixed_layout::PictureLink;
use crate::html::{decode_entities, resolve_link, Base};
use crate::layout::{declares_transform, SvgDrawn, TextArea, MAX_SVG_BYTES, MAX_SVG_ELEMENTS};
use crate::xml_text::XmlText;
use quick_xml::events::{BytesStart, Event};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

/// 1 ページから拾うリンクの数の上限。
pub(crate) const MAX_PICTURE_LINKS: usize = 256;

/// 2 次元のアフィン変換 `[a b c d e f]`（SVG の `matrix` の並び）。
#[derive(Clone, Copy)]
struct Affine([f32; 6]);

impl Affine {
    const IDENTITY: Self = Self([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);

    fn then(self, inner: Self) -> Self {
        let [a, b, c, d, e, f] = self.0;
        let [g, h, i, j, k, l] = inner.0;
        Self([
            a * g + c * h,
            b * g + d * h,
            a * i + c * j,
            b * i + d * j,
            a * k + c * l + e,
            b * k + d * l + f,
        ])
    }

    fn apply(self, x: f32, y: f32) -> (f32, f32) {
        let [a, b, c, d, e, f] = self.0;
        (a * x + c * y + e, b * x + d * y + f)
    }
}

/// 左・上・右・下を囲む箱。
#[derive(Clone, Copy)]
struct Bounds([f32; 4]);

impl Bounds {
    const EMPTY: Self = Self([f32::INFINITY, f32::INFINITY, -f32::INFINITY, -f32::INFINITY]);

    fn add(&mut self, x: f32, y: f32) {
        if x.is_finite() && y.is_finite() {
            let [x0, y0, x1, y1] = self.0;
            self.0 = [x0.min(x), y0.min(y), x1.max(x), y1.max(y)];
        }
    }
}

fn attr(e: &BytesStart<'_>, name: &str) -> Option<String> {
    e.attributes()
        .flatten()
        .find(|a| a.key.as_ref() == name)
        .map(|a| decode_entities(&a.value))
}

fn local_name(name: &str) -> &str {
    name.rsplit_once(':').map_or(name, |(_, local)| local)
}

fn skip_separators(bytes: &[u8], at: &mut usize) {
    while bytes
        .get(*at)
        .is_some_and(|b| b.is_ascii_whitespace() || *b == b',')
    {
        *at += 1;
    }
}

/// SVG の数の並びの次の数。区切りは空白とコンマで、符号と 2 つ目の小数点も次の数の始まりになる。
/// 読めないときは `None` で、`at` は区切りの後ろに残る。
fn read_number(text: &str, at: &mut usize) -> Option<f32> {
    let bytes = text.as_bytes();
    skip_separators(bytes, at);
    let digits = |mut i: usize| {
        while bytes.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        i
    };
    let signed = |i: usize| i + usize::from(matches!(bytes.get(i), Some(b'+' | b'-')));
    let mut end = digits(signed(*at));
    if bytes.get(end) == Some(&b'.') {
        end = digits(end + 1);
    }
    // `e` は、後ろに数字が続くときだけ指数（`em` は単位）。
    if matches!(bytes.get(end), Some(b'e' | b'E')) {
        let power = signed(end + 1);
        if bytes.get(power).is_some_and(u8::is_ascii_digit) {
            end = digits(power);
        }
    }
    let number = text.get(*at..end)?.parse().ok()?;
    *at = end;
    Some(number)
}

/// 数の並び（単位の `px` は落とす）。2 つ目の値は、残らず読めたか。
fn numbers(value: &str) -> (Vec<f32>, bool) {
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(number) = read_number(value, &mut at) {
        found.push(number);
        if value[at..].starts_with("px") {
            at += 2;
        }
    }
    (found, at == value.len())
}

/// `transform` の値。知らない指定や読めない所があれば `None`。
fn transform(value: &str) -> Option<Affine> {
    let mut matrix = Affine::IDENTITY;
    let mut rest = value;
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == ',');
        if rest.is_empty() {
            return Some(matrix);
        }
        let (name, after) = rest.split_once('(')?;
        let (args, after) = after.split_once(')')?;
        rest = after;
        let (v, complete) = numbers(args);
        if !complete {
            return None;
        }
        let next = match (name.trim(), &v[..]) {
            ("matrix", &[a, b, c, d, e, f]) => Affine([a, b, c, d, e, f]),
            ("translate", &[x]) => Affine([1.0, 0.0, 0.0, 1.0, x, 0.0]),
            ("translate", &[x, y]) => Affine([1.0, 0.0, 0.0, 1.0, x, y]),
            ("scale", &[s]) => Affine([s, 0.0, 0.0, s, 0.0, 0.0]),
            ("scale", &[x, y]) => Affine([x, 0.0, 0.0, y, 0.0, 0.0]),
            ("skewX", &[deg]) => Affine([1.0, 0.0, deg.to_radians().tan(), 1.0, 0.0, 0.0]),
            ("skewY", &[deg]) => Affine([1.0, deg.to_radians().tan(), 0.0, 1.0, 0.0, 0.0]),
            ("rotate", &[deg, ref center @ ..]) if matches!(center.len(), 0 | 2) => {
                let (sin, cos) = deg.to_radians().sin_cos();
                let (x, y) = match center {
                    &[x, y] => (x, y),
                    _ => (0.0, 0.0),
                };
                Affine([
                    cos,
                    sin,
                    -sin,
                    cos,
                    x - cos * x + sin * y,
                    y - sin * x - cos * y,
                ])
            }
            _ => return None,
        };
        matrix = matrix.then(next);
    }
}

/// 要素の中の座標を外の座標に移す変換。移し方が分からない指定（CSS の `transform` など）が
/// あれば `None`。
fn placed(e: &BytesStart<'_>, parent: Affine) -> Option<Affine> {
    let css = attr(e, "style").is_some_and(|v| v.to_ascii_lowercase().contains("transform"));
    if css || attr(e, "transform-origin").is_some() {
        return None;
    }
    match attr(e, "transform") {
        Some(value) => Some(parent.then(transform(&value)?)),
        None => Some(parent),
    }
}

/// 要素 `name` とその中が画面に出ないか。
pub(crate) fn hides(name: &str, e: &BytesStart<'_>) -> bool {
    matches!(
        name,
        "head"
            | "script"
            | "style"
            | "title"
            | "desc"
            | "metadata"
            | "noscript"
            | "audio"
            | "video"
            | "object"
    ) || attr(e, "hidden").is_some()
        || attr(e, "style").is_some_and(|style| {
            let style: String = style
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect::<String>()
                .to_ascii_lowercase();
            style.contains("display:none") || style.contains("visibility:hidden")
        })
}

/// [`hides`] の SVG の中の要素の版。SVG では表示の指定を属性でも書く（`style` に同じ性質の
/// 指定があれば、そちらが勝つ）。
pub(crate) fn hides_in_svg(name: &str, e: &BytesStart<'_>) -> bool {
    let declared = |property: &str| {
        attr(e, "style").is_some_and(|style| style.to_ascii_lowercase().contains(property))
    };
    let is = |attribute: &str, value: &str| {
        attr(e, attribute).is_some_and(|found| found.trim().eq_ignore_ascii_case(value))
    };
    hides(name, e)
        || (is("display", "none") && !declared("display"))
        || ((is("visibility", "hidden") || is("visibility", "collapse")) && !declared("visibility"))
}

/// 要素の `visibility` の指定が隠すか。指定が無ければ `None`。`style` の指定が属性に勝つ。
fn visibility_hides(e: &BytesStart<'_>) -> Option<bool> {
    let styled = attr(e, "style").and_then(|style| {
        style.split(';').rev().find_map(|declaration| {
            let (property, value) = declaration.split_once(':')?;
            property
                .trim()
                .eq_ignore_ascii_case("visibility")
                .then(|| value.trim().to_ascii_lowercase())
        })
    });
    let value = styled.or_else(|| attr(e, "visibility").map(|v| v.trim().to_ascii_lowercase()))?;
    if value.starts_with("visible") {
        Some(false)
    } else {
        (value.starts_with("hidden") || value.starts_with("collapse")).then_some(true)
    }
}

/// SVG の中の要素 `name` を、中身ごと拾わないか。`visibility` は子が戻せるので、ここでは見ない。
fn leaves_out(name: &str, e: &BytesStart<'_>) -> bool {
    let styled = attr(e, "style").map(|style| {
        style
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>()
            .to_ascii_lowercase()
    });
    matches!(
        name,
        "head"
            | "script"
            | "style"
            | "title"
            | "desc"
            | "metadata"
            | "noscript"
            | "audio"
            | "video"
            | "object"
    ) || attr(e, "hidden").is_some()
        || match &styled {
            Some(style) if style.contains("display:") => style.contains("display:none"),
            _ => attr(e, "display").is_some_and(|v| v.trim().eq_ignore_ascii_case("none")),
        }
}

/// 属性の長さ。`%` は `whole` に掛ける。無いか読めなければ `None`。
fn size_of(e: &BytesStart<'_>, name: &str, whole: f32) -> Option<f32> {
    length(&attr(e, name)?, whole)
}

/// `image` の箱（左・上・幅・高さ）。大きさの指定が無ければ `full` の幅と高さ。
fn image_box(e: &BytesStart<'_>, full: [f32; 2]) -> [f32; 4] {
    let at = |name: &str, whole: f32| size_of(e, name, whole).unwrap_or(0.0);
    let size = |name: &str, whole: f32| {
        size_of(e, name, whole)
            .filter(|&v| v > 0.0)
            .unwrap_or(whole)
    };
    [
        at("x", full[0]),
        at("y", full[1]),
        size("width", full[0]),
        size("height", full[1]),
    ]
}

/// 弧の囲む箱の、左上と右下。`from` と `to` は弧の両端、`radius` は指定の半径、`turn` は軸の
/// 傾き（度）。半径が両端に届かないときは、SVG の仕様のとおりに広げる。
fn arc_box(
    from: (f32, f32),
    to: (f32, f32),
    radius: (f32, f32),
    turn: f32,
    large: bool,
    sweep: bool,
) -> [(f32, f32); 2] {
    use std::f32::consts::{PI, TAU};
    let mut out = [
        (from.0.min(to.0), from.1.min(to.1)),
        (from.0.max(to.0), from.1.max(to.1)),
    ];
    let (mut rx, mut ry) = (radius.0.abs(), radius.1.abs());
    // 半径が 0 の弧は直線で、両端が同じ弧は描かない。
    if rx == 0.0 || ry == 0.0 || from == to {
        return out;
    }
    let (sin, cos) = turn.to_radians().sin_cos();
    let (dx, dy) = ((from.0 - to.0) / 2.0, (from.1 - to.1) / 2.0);
    let (x, y) = (cos * dx + sin * dy, -sin * dx + cos * dy);
    let reach = (x / rx).powi(2) + (y / ry).powi(2);
    if reach > 1.0 {
        rx *= reach.sqrt();
        ry *= reach.sqrt();
    }
    let den = (rx * y).powi(2) + (ry * x).powi(2);
    let mut scale = (((rx * ry).powi(2) - den) / den).max(0.0).sqrt();
    if large == sweep {
        scale = -scale;
    }
    let (ax, ay) = (scale * rx * y / ry, -scale * ry * x / rx);
    let cx = cos * ax - sin * ay + (from.0 + to.0) / 2.0;
    let cy = sin * ax + cos * ay + (from.1 + to.1) / 2.0;
    let begin = ((y - ay) / ry).atan2((x - ax) / rx);
    let mut span = ((-y - ay) / ry).atan2((-x - ax) / rx) - begin;
    if !sweep && span > 0.0 {
        span -= TAU;
    } else if sweep && span < 0.0 {
        span += TAU;
    }
    // 左右と上下の端になる角度のうち、弧が通る物を足す。
    let flat = (-ry * sin).atan2(rx * cos);
    let upright = (ry * cos).atan2(rx * sin);
    for angle in [flat, flat + PI, upright, upright + PI] {
        let ahead = if span >= 0.0 {
            angle - begin
        } else {
            begin - angle
        };
        if ahead.rem_euclid(TAU) <= span.abs() {
            let (s, c) = angle.sin_cos();
            let px = cx + rx * cos * c - ry * sin * s;
            let py = cy + rx * sin * c + ry * cos * s;
            out = [
                (out[0].0.min(px), out[0].1.min(py)),
                (out[1].0.max(px), out[1].1.max(py)),
            ];
        }
    }
    out
}

/// `d` の通る点と制御点。囲む箱は実際の線より広いことがある。
fn path_points(d: &str, mut add: impl FnMut(f32, f32)) {
    let bytes = d.as_bytes();
    let mut at = 0;
    let mut command = b' ';
    let (mut x, mut y, mut start) = (0.0f32, 0.0f32, (0.0f32, 0.0f32));
    let next = |at: &mut usize| read_number(d, at);
    while at < bytes.len() {
        let b = bytes[at];
        if b.is_ascii_alphabetic() {
            command = b;
            at += 1;
            if command.eq_ignore_ascii_case(&b'z') {
                (x, y) = start;
                continue;
            }
        } else if b.is_ascii_whitespace() || b == b',' {
            at += 1;
            continue;
        }
        let relative = command.is_ascii_lowercase();
        let (ox, oy) = if relative { (x, y) } else { (0.0, 0.0) };
        match command.to_ascii_uppercase() {
            b'M' | b'L' | b'T' => {
                let (Some(a), Some(b)) = (next(&mut at), next(&mut at)) else {
                    return;
                };
                (x, y) = (ox + a, oy + b);
                add(x, y);
                if command.eq_ignore_ascii_case(&b'M') {
                    start = (x, y);
                    command = if relative { b'l' } else { b'L' };
                }
            }
            b'H' => {
                let Some(a) = next(&mut at) else { return };
                x = ox + a;
                add(x, y);
            }
            b'V' => {
                let Some(a) = next(&mut at) else { return };
                y = oy + a;
                add(x, y);
            }
            c @ (b'C' | b'S' | b'Q') => {
                for _ in 0..if c == b'C' { 3 } else { 2 } {
                    let (Some(a), Some(b)) = (next(&mut at), next(&mut at)) else {
                        return;
                    };
                    (x, y) = (ox + a, oy + b);
                    add(x, y);
                }
            }
            b'A' => {
                let (Some(rx), Some(ry), Some(turn)) =
                    (next(&mut at), next(&mut at), next(&mut at))
                else {
                    return;
                };
                // 2 つの旗は 1 字ずつで、区切りを書かなくてもよい。
                let flag = |at: &mut usize| -> Option<bool> {
                    skip_separators(bytes, at);
                    let set = match bytes.get(*at)? {
                        b'0' => false,
                        b'1' => true,
                        _ => return None,
                    };
                    *at += 1;
                    Some(set)
                };
                let (Some(large), Some(sweep)) = (flag(&mut at), flag(&mut at)) else {
                    return;
                };
                let (Some(a), Some(b)) = (next(&mut at), next(&mut at)) else {
                    return;
                };
                let to = (ox + a, oy + b);
                let [low, high] = arc_box((x, y), to, (rx, ry), turn, large, sweep);
                // 軸に沿った箱の四隅を足すので、回す変換があっても箱から出ない。
                add(low.0, low.1);
                add(high.0, low.1);
                add(low.0, high.1);
                add(high.0, high.1);
                (x, y) = to;
            }
            _ => return,
        }
    }
}

/// 図形の要素の通る点を、`matrix` で移して箱に足す。`full` は `%` の基準の幅と高さ。
fn add_shape(e: &BytesStart<'_>, name: &str, matrix: Affine, full: [f32; 2], bounds: &mut Bounds) {
    let mut add = |x: f32, y: f32| {
        let (x, y) = matrix.apply(x, y);
        bounds.add(x, y);
    };
    let [width, height] = full;
    let across = |name: &str| size_of(e, name, width).unwrap_or(0.0);
    let down = |name: &str| size_of(e, name, height).unwrap_or(0.0);
    let mut corners = |[x, y, w, h]: [f32; 4]| {
        if w > 0.0 && h > 0.0 {
            add(x, y);
            add(x + w, y);
            add(x, y + h);
            add(x + w, y + h);
        }
    };
    match name {
        "rect" => corners([across("x"), down("y"), across("width"), down("height")]),
        "image" => corners(image_box(e, full)),
        "circle" => {
            let r = size_of(e, "r", width.hypot(height) / 2f32.sqrt()).unwrap_or(0.0);
            corners([across("cx") - r, down("cy") - r, 2.0 * r, 2.0 * r]);
        }
        "ellipse" => {
            let (rx, ry) = (across("rx"), down("ry"));
            corners([across("cx") - rx, down("cy") - ry, 2.0 * rx, 2.0 * ry]);
        }
        "line" => {
            add(across("x1"), down("y1"));
            add(across("x2"), down("y2"));
        }
        "polygon" | "polyline" => {
            let (points, _) = numbers(&attr(e, "points").unwrap_or_default());
            for &[x, y] in points.as_chunks::<2>().0 {
                add(x, y);
            }
        }
        "path" => path_points(&attr(e, "d").unwrap_or_default(), add),
        _ => {}
    }
}

/// `preserveAspectRatio` のとおりに、`size` を `area`（左・上・幅・高さ）に収めた矩形。
fn fit(area: [f32; 4], size: (f32, f32), ratio: Option<&str>) -> [f32; 4] {
    let mut words = ratio.unwrap_or("").split_whitespace().peekable();
    words.next_if_eq(&"defer");
    let align = words.next().unwrap_or("xMidYMid");
    let [x, y, w, h] = area;
    if align == "none" || !(size.0 > 0.0 && size.1 > 0.0) {
        return area;
    }
    let (across, down) = (w / size.0, h / size.1);
    let scale = match words.next() {
        Some("slice") => across.max(down),
        _ => across.min(down),
    };
    let part = |min: &str, max: &str| {
        if align.contains(min) {
            0.0
        } else if align.contains(max) {
            1.0
        } else {
            0.5
        }
    };
    let (inner_w, inner_h) = (size.0 * scale, size.1 * scale);
    [
        x + (w - inner_w) * part("xMin", "xMax"),
        y + (h - inner_h) * part("YMin", "YMax"),
        inner_w,
        inner_h,
    ]
}

/// 長さを CSS の px にする。`whole` は `%` の基準。読めない単位は `None`。
fn length(value: &str, whole: f32) -> Option<f32> {
    let value = value.trim();
    let split = value
        .find(|c: char| c.is_ascii_alphabetic() && !matches!(c, 'e' | 'E') || c == '%')
        .unwrap_or(value.len());
    let (number, unit) = value.split_at(split);
    let number: f32 = number.parse().ok()?;
    let scale = match unit {
        "" | "px" => 1.0,
        "%" => whole / 100.0,
        "pt" => 4.0 / 3.0,
        "pc" => 16.0,
        "in" => 96.0,
        "cm" => 96.0 / 2.54,
        "mm" => 96.0 / 25.4,
        _ => return None,
    };
    Some(number * scale)
}

/// SVG そのものを絵にしたとき、絵の全体が `viewBox` の座標のどこに当たるか。`size` は絵の大きさ。
/// 片方の辺だけを書いた SVG の、もう片方の決め方は描く側にあるので、ここでは持たない。
fn whole_frame(root: &BytesStart<'_>, view_box: [f32; 4], size: (f32, f32)) -> Option<[f32; 4]> {
    let [vx, vy, vw, vh] = view_box;
    let (width, height) = size;
    if !(vw > 0.0 && vh > 0.0 && width > 0.0 && height > 0.0) {
        return None;
    }
    // 絵の中で `viewBox` が描かれる矩形（絵の座標）。
    let ratio = attr(root, "preserveAspectRatio");
    let [x, y, w, h] = fit([0.0, 0.0, width, height], (vw, vh), ratio.as_deref());
    let (across, down) = (vw / w, vh / h);
    Some([
        vx - x * across,
        vy - y * down,
        width * across,
        height * down,
    ])
}

/// SVG の中で、絵がどこに描かれるか（`viewBox` の座標の左・上・幅・高さ）。
pub(crate) enum Picture<'a> {
    /// SVG そのものが絵。大きさは、描く側が決めた値（か、その同じ比の値）。`in_units` は、
    /// それが絵の中の座標の単位の値か。画素数は絵を縮めた後の値なので違う。
    Whole { size: (f32, f32), in_units: bool },
    /// `href` を指す `image` が絵。大きさは絵の画素数。
    Image {
        href: &'a str,
        width: u32,
        height: u32,
    },
}

/// `markup` の中の SVG の `a` を、絵に対する割合の矩形にする。`from` は `href` を解く元の場所で、
/// `base` はその章の `<base href>`。位置の決まらない所（入れ子の `svg`、描かない要素、知らない
/// 変換）にある `a` は拾わない。終わりの札が合わないなど、読み切れない SVG のリンクは 1 つも
/// 返さない。
///
/// 絵を指定したときに、その `image` が `markup` に無ければ `None`。`image` があっても位置が
/// 決まらない（描かない要素の中だけにある、回して置く）ときは、空の列。描く側が開かない大きさの
/// SVG と、取り消した後も `None`。
pub(crate) fn svg_links(
    markup: &str,
    from: &str,
    base: Option<&Base>,
    picture: Picture<'_>,
) -> Option<Vec<PictureLink>> {
    anchor_areas(markup, Some(from), base, picture, &[])
}

/// 章の本文に書かれた `<svg>` の中の `a` を、絵に対する割合の矩形にする。行き先は書かれたままで、
/// 置く章に合わせて [`resolve_area`] で解く。`texts` は、`id` の付いた `text` の矩形。
pub(crate) fn inline_links(markup: &str, drawn: &SvgDrawn) -> Vec<PictureLink> {
    let whole = Picture::Whole {
        size: drawn.size,
        in_units: true,
    };
    anchor_areas(markup, None, None, whole, &drawn.texts).unwrap_or_default()
}

/// [`inline_links`] の行き先を、章の場所と `<base href>` で解く。解いて空なら `None`。
pub(crate) fn resolve_area(
    link: &PictureLink,
    from: &str,
    base: Option<&Base>,
) -> Option<PictureLink> {
    let based = match base {
        Some(base) => base.attribute("href", &link.href, true),
        None => Cow::Borrowed(link.href.as_str()),
    };
    let href = resolve_link(from, &based);
    (!href.is_empty()).then_some(PictureLink {
        area: link.area,
        href,
    })
}

/// `mark_texts` が、本で使われていない名前を探す回数。
const MAX_PREFIX_TRIES: usize = 4;

/// 字の矩形を要る `svg` の字面なら、`id` の無い `text` に `id` を足した写し。
pub(crate) fn mark_texts(markup: &str) -> (Cow<'_, str>, HashSet<String>) {
    let mut reader = quick_xml::Reader::from_str(markup);
    reader.config_mut().check_end_names = false;
    let mut marked = String::new();
    let mut copied = 0;
    let mut count = 0;
    let mut linked = HashSet::new();
    // 開いている `text` の `id`。
    let mut text: Option<String> = None;
    // 本の `id` と同じ名前にしない。名前を探すたびに字面の全体を読むので、回数を限り、
    // どれも使われていれば印を付けない。
    let mut prefix = String::from("knh-text-");
    let mut tries = 0;
    while markup.contains(&prefix) {
        tries += 1;
        if tries == MAX_PREFIX_TRIES || crate::cancel::is_cancelled() {
            return (Cow::Borrowed(markup), linked);
        }
        prefix.insert(prefix.len() - 1, 'x');
    }
    loop {
        if crate::cancel::is_cancelled() {
            return (Cow::Borrowed(markup), HashSet::new());
        }
        match reader.read_event() {
            Ok(Event::Empty(e)) if local_name(e.name().as_ref()) == "a" => {
                linked.extend(text.clone());
            }
            Ok(Event::End(e)) if local_name(e.name().as_ref()) == "text" => text = None,
            Ok(Event::Start(e)) => {
                let name = e.name();
                let full = name.as_ref();
                if local_name(full) == "a" {
                    linked.extend(text.clone());
                }
                if local_name(full) != "text" {
                    continue;
                }
                if let Some(id) = attr(&e, "id") {
                    text = Some(id);
                    continue;
                }
                // 開きの札は `<`・中身・`>` の順なので、名前の直後はここ。
                let at = reader.buffer_position() as usize - e.len() - 1 + full.len();
                let Some(before) = markup.get(copied..at) else {
                    break;
                };
                marked.push_str(before);
                let id = format!("{prefix}{count}");
                marked.push_str(&format!(" id=\"{id}\""));
                text = Some(id);
                copied = at;
                count += 1;
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    if count == 0 {
        return (Cow::Borrowed(markup), linked);
    }
    marked.push_str(&markup[copied..]);
    (Cow::Owned(marked), linked)
}

/// 字の矩形を引く鍵。
#[derive(Eq, Hash)]
struct TextId<'a>(std::borrow::Cow<'a, str>);

impl PartialEq for TextId<'_> {
    fn eq(&self, other: &Self) -> bool {
        #[cfg(test)]
        ID_COMPARISONS.with(|n| n.set(n.get() + 1));
        self.0 == other.0
    }
}

#[cfg(test)]
thread_local! {
    /// テストが、字の矩形を引くときの比べの回数を数える。
    static ID_COMPARISONS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

fn join(a: Option<[f32; 4]>, b: Option<[f32; 4]>) -> Option<[f32; 4]> {
    match (a, b) {
        (Some(a), Some(b)) => Some([
            a[0].min(b[0]),
            a[1].min(b[1]),
            a[2].max(b[2]),
            a[3].max(b[3]),
        ]),
        (a, b) => a.or(b),
    }
}

/// 読んでいる途中の `text`。
struct OpenText<'a> {
    depth: usize,
    drawn: &'a TextArea,
    /// この中で開いた `a` の番号。
    inside: Vec<usize>,
    /// 空白でない字と、その字が入る `a` の番号。
    chars: Vec<(char, Option<usize>)>,
    /// 開いている、字にしない要素の数。
    other: usize,
    /// 描く側と字の数え方がずれうる形がある。
    unsure: bool,
}

/// 中の字を描く要素。
fn holds_letters(name: &str) -> bool {
    matches!(local_name(name), "tspan" | "a" | "textPath")
}

impl OpenText<'_> {
    /// 置いた字を本文の字と順に突き合わせ、`a` と並びごとの矩形にする。順も中身も合わなければ
    /// `None`。右から左の字は置く順が本文と違うので、初めから分けない。
    fn split(&self) -> Option<Vec<(usize, [f32; 4])>> {
        if self.unsure || !self.drawn.linked {
            return None;
        }
        // 並びが 1 つだけで `a` も 1 つだけなら、字を突き合わせずに全体を付ける。
        if self.drawn.letters.is_empty() {
            let mut links = self.chars.iter().filter_map(|c| c.1);
            let Some(only) = links.next() else {
                return Some(Vec::new());
            };
            return links
                .all(|at| at == only)
                .then(|| vec![(only, self.drawn.area)]);
        }
        let right_to_left = |c| {
            matches!(c, '\u{590}'..='\u{8ff}' | '\u{fb1d}'..='\u{fdff}' | '\u{fe70}'..='\u{feff}'
                | '\u{10800}'..='\u{10fff}' | '\u{1e800}'..='\u{1efff}')
        };
        if self.chars.iter().any(|&(c, _)| right_to_left(c)) {
            return None;
        }
        let mut chars = self.chars.iter();
        let mut areas: Vec<(usize, [f32; 4])> = Vec::new();
        // 直前の矩形を作った並びと `a`。
        let mut last = None;
        for letter in &self.drawn.letters {
            let mut link = None;
            let text = self.drawn.written.get(letter.text.clone())?;
            for (i, c) in text.chars().filter(|c| !c.is_whitespace()).enumerate() {
                let &(written, at) = chars.next()?;
                if written != c {
                    return None;
                }
                if i == 0 {
                    link = at.map(|at| (letter.run, at));
                }
            }
            if text.chars().all(char::is_whitespace) {
                continue;
            }
            match (link, areas.last_mut()) {
                (Some((_, at)), Some(area)) if last == link => {
                    debug_assert_eq!(area.0, at);
                    area.1 = join(Some(area.1), Some(letter.area))?;
                }
                (Some((_, at)), _) => areas.push((at, letter.area)),
                (None, _) => {}
            }
            last = link;
        }
        chars.next().is_none().then_some(areas)
    }
}

/// `areas` の最初の矩形に `area` を含める。
fn widen(areas: &mut Vec<[f32; 4]>, area: [f32; 4]) {
    match areas.first_mut() {
        Some(first) => *first = join(Some(*first), Some(area)).unwrap_or(area),
        None => areas.push(area),
    }
}

fn anchor_areas(
    markup: &str,
    // `None` は、行き先を解かずに書かれたまま返す。
    from: Option<&str>,
    base: Option<&Base>,
    picture: Picture<'_>,
    texts: &[(String, TextArea)],
) -> Option<Vec<PictureLink>> {
    if markup.len() > MAX_SVG_BYTES
        || markup.bytes().filter(|&b| b == b'<').count() > MAX_SVG_ELEMENTS
    {
        return None;
    }
    let based = |value: String, link: bool| match base {
        Some(base) => match base.attribute("href", &value, link) {
            Cow::Owned(changed) => changed,
            Cow::Borrowed(_) => value,
        },
        None => value,
    };
    let href_of = |e: &BytesStart<'_>| attr(e, "href").or_else(|| attr(e, "xlink:href"));
    let mut reader = quick_xml::Reader::from_str(markup);
    reader.config_mut().check_end_names = false;
    let mut view_box = None;
    let mut root: Option<BytesStart<'static>> = None;
    // 絵の箱（左・上・幅・高さ）。
    let mut frame: Option<[f32; 4]> = None;
    // 絵の `image` はあるが、位置が決まらない。
    let mut unplaced = false;
    let mut broken = false;
    let lettering: HashMap<TextId<'_>, &TextArea> = texts
        .iter()
        .rev()
        .map(|(id, area)| (TextId(id.as_str().into()), area))
        .collect();
    // `text` の字を読む。実体の宣言は文書の頭にある。
    let mut xml = XmlText::default();
    let mut chunk = String::new();
    // 開いている要素の名前と、中の座標を移す変換と、`visibility` で隠れているか。
    let mut open: Vec<(String, Affine, bool)> = Vec::new();
    // 中の物を拾わない要素の、開いた深さ。
    let mut skipped: Vec<usize> = Vec::new();
    // 開いている `a` の、`found` の中の番号と開いた深さ。
    let mut anchors: Vec<(usize, usize)> = Vec::new();
    // `a` の行き先と図形を囲む箱。開いた順なので、重なる所は後ろが上。
    let mut found: Vec<(String, Bounds)> = Vec::new();
    // `found` の番号ごとの、字の矩形（絵に対する割合）。
    let mut lettered: Vec<Vec<[f32; 4]>> = Vec::new();
    // 開いている `text`。
    let mut text: Option<OpenText<'_>> = None;
    loop {
        if crate::cancel::is_cancelled() {
            return None;
        }
        let (e, empty) = match reader.read_event() {
            Ok(Event::Start(e)) => (e, false),
            Ok(Event::Empty(e)) => (e, true),
            Ok(Event::End(e)) => {
                match open.pop() {
                    Some((name, ..)) if name == e.name().as_ref() => {}
                    _ => {
                        broken = true;
                        break;
                    }
                }
                let depth = open.len();
                if skipped.last() == Some(&depth) {
                    skipped.pop();
                }
                if anchors.last().is_some_and(|a| a.1 == depth) {
                    anchors.pop();
                }
                if let Some(inside) = text.as_mut().filter(|t| t.depth < depth) {
                    inside.other -= usize::from(!holds_letters(e.name().as_ref()));
                }
                if text.as_ref().is_some_and(|t| t.depth == depth) {
                    if let Some(done) = text.take().filter(|t| !t.inside.is_empty()) {
                        match (done.split(), &done.inside[..]) {
                            (Some(areas), _) => {
                                for (at, area) in areas {
                                    lettered[at].push(area);
                                }
                            }
                            // 分けられず `a` が 1 つなら、`text` の全体。
                            (None, &[only]) => widen(&mut lettered[only], done.drawn.area),
                            (None, _) => {}
                        }
                    }
                }
                continue;
            }
            Ok(Event::Eof) => break,
            Err(_) => {
                broken = true;
                break;
            }
            Ok(event) => {
                let inside = text.as_mut().filter(|t| t.drawn.linked);
                // 実体の宣言は、字を読まない間も覚える。
                if inside.is_none() && !matches!(event, Event::DocType(_)) {
                    continue;
                }
                chunk.clear();
                let letters = xml.push(&mut chunk, &event);
                let Some(inside) = inside else {
                    continue;
                };
                // 描く側が字にしない要素（`title` など）と、描かない要素の字は数えない。
                if letters && skipped.is_empty() && inside.other == 0 {
                    let link = anchors
                        .last()
                        .filter(|a| a.1 > inside.depth && !open.last().is_some_and(|o| o.2))
                        .map(|a| a.0);
                    let shown = chunk.chars().filter(|c| !c.is_whitespace());
                    inside.chars.extend(shown.map(|c| (c, link)));
                }
                continue;
            }
        };
        let full_name = e.name().as_ref().to_owned();
        let name = local_name(&full_name);
        let parent = open.last().map_or(Affine::IDENTITY, |o| o.1);
        // 本文の `svg` 要素の CSS の `transform` は、置いた箱に掛かる（絵の中身からは外してある）。
        let boxed = from.is_none()
            && name == "svg"
            && root.is_none()
            && attr(&e, "style").is_some_and(|style| declares_transform(&style));
        let own = if boxed {
            Some(parent)
        } else {
            placed(&e, parent)
        };
        // 入れ子の `svg` は座標を変える。
        let inner = name == "svg" && root.is_some();
        if name == "svg" && root.is_none() {
            view_box = attr(&e, "viewBox")
                .map(|v| numbers(&v).0)
                .and_then(|v| <[f32; 4]>::try_from(v).ok())
                .or_else(|| {
                    let side = |name: &str| length(&attr(&e, name)?, 0.0);
                    Some([0.0, 0.0, side("width")?, side("height")?])
                });
            root = Some(e.to_owned());
        }
        let skip = inner
            || own.is_none()
            || leaves_out(name, &e)
            || matches!(
                name,
                "defs" | "clipPath" | "mask" | "pattern" | "marker" | "symbol"
            );
        let skipping = skip || !skipped.is_empty();
        // 子は `visibility:visible` で、親の隠した指定を戻せる。
        let hidden = visibility_hides(&e).unwrap_or_else(|| open.last().is_some_and(|o| o.2));
        let own = own.unwrap_or(parent);
        let size = match picture {
            Picture::Image { width, height, .. } => [width as f32, height as f32],
            Picture::Whole { size, .. } => [size.0, size.1],
        };
        let full = view_box.map_or(size, |v: [f32; 4]| [v[2], v[3]]);
        if let Picture::Image { href, .. } = picture {
            let target = (name == "image").then(|| href_of(&e)).flatten();
            if frame.is_none()
                && target.is_some_and(|t| {
                    resolve_link(from.unwrap_or_default(), &based(t, false)) == href
                })
            {
                let ratio = attr(&e, "preserveAspectRatio");
                let [left, top, w, h] =
                    fit(image_box(&e, full), (size[0], size[1]), ratio.as_deref());
                let Affine([a, b, c, d, x, y]) = own;
                if !skipping && !hidden && b == 0.0 && c == 0.0 && a > 0.0 && d > 0.0 {
                    frame = Some([a * left + x, d * top + y, a * w, d * h]);
                } else {
                    unplaced = true;
                }
            }
        }
        if !skipping && !hidden {
            if let Some(&(at, _)) = anchors.last() {
                add_shape(&e, name, own, full, &mut found[at].1);
            }
        }
        if empty {
            continue;
        }
        let depth = open.len();
        if skip {
            skipped.push(depth);
        }
        if name == "text" && !skipping && !hidden && !texts.is_empty() {
            let id = attr(&e, "id");
            let found_area = id.and_then(|id| lettering.get(&TextId(id.into())).copied());
            if let Some(drawn) = found_area {
                if let Some(&(at, _)) = anchors.last() {
                    widen(&mut lettered[at], drawn.area);
                }
                text = Some(OpenText {
                    depth,
                    drawn,
                    inside: Vec::new(),
                    chars: Vec::new(),
                    other: 0,
                    unsure: false,
                });
            }
        }
        if let Some(inside) = text.as_mut().filter(|t| t.depth < depth) {
            // 描く側と字の数え方がずれうる形（別の名前空間の要素、`tref`）は、字ごとに分けない。
            inside.unsure |=
                name == "tref" || full_name.contains(':') || attr(&e, "xmlns").is_some();
            inside.other += usize::from(!empty && !holds_letters(&full_name));
        }
        if name == "a" && !skipping && found.len() < MAX_PICTURE_LINKS {
            let href = href_of(&e)
                .map(|h| match from {
                    Some(from) => resolve_link(from, &based(h, true)),
                    None => h,
                })
                .filter(|h| !h.is_empty());
            if let Some(href) = href {
                if let Some(text) = text.as_mut() {
                    text.inside.push(found.len());
                }
                anchors.push((found.len(), depth));
                found.push((href, Bounds::EMPTY));
                lettered.push(Vec::new());
            }
        }
        open.push((full_name, own, hidden));
    }
    if broken {
        found.clear();
    }
    let frame = match picture {
        Picture::Whole { size, in_units } => {
            // `viewBox` も大きさも書いていない SVG は、座標の単位の大きさが分かるときだけ、
            // それを座標の枠にする。
            let Some(view_box) =
                view_box.or_else(|| in_units.then_some([0.0, 0.0, size.0, size.1]))
            else {
                return Some(Vec::new());
            };
            whole_frame(root.as_ref()?, view_box, size)?
        }
        Picture::Image { .. } => match frame {
            Some(frame) => frame,
            None => return unplaced.then(Vec::new),
        },
    };
    let [left, top, width, height] = frame;
    if !(width > 0.0 && height > 0.0) {
        return Some(Vec::new());
    }
    let mut areas: Vec<(String, Vec<[f32; 4]>)> = found
        .into_iter()
        .zip(lettered)
        .map(|((href, Bounds([x0, y0, x1, y1])), mut letters)| {
            let shapes = (x0 <= x1 && y0 <= y1).then(|| {
                [
                    ((x0 - left) / width).clamp(0.0, 1.0),
                    ((y0 - top) / height).clamp(0.0, 1.0),
                    ((x1 - left) / width).clamp(0.0, 1.0),
                    ((y1 - top) / height).clamp(0.0, 1.0),
                ]
            });
            if let Some(shapes) = shapes {
                widen(&mut letters, shapes);
            }
            letters.retain(|area| area[2] > area[0] && area[3] > area[1]);
            (href, letters)
        })
        .filter(|(_, letters)| !letters.is_empty())
        .collect();
    // 矩形の数の上限。どの `a` にも 1 つは残し、残りを前の `a` から配る。
    let mut spare = MAX_PICTURE_LINKS.saturating_sub(areas.len());
    for (_, letters) in &mut areas {
        let more = (letters.len() - 1).min(spare);
        spare -= more;
        letters.truncate(1 + more);
    }
    Some(
        areas
            .into_iter()
            .flat_map(|(href, letters)| {
                letters.into_iter().map(move |area| PictureLink {
                    area,
                    href: href.clone(),
                })
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_child_that_shows_itself_again_is_linked() {
        let inside = r#"<g visibility="hidden"><a href="b"><rect width="10" height="10" visibility="visible"/><rect x="50" width="10" height="10"/></a></g>"#;
        near(&square(inside), [0.0, 0.0, 0.1, 0.1]);
        assert!(square(
            r#"<g style="visibility:hidden"><a href="b"><rect width="10" height="10"/></a></g>"#
        )
        .is_empty());
    }

    #[test]
    fn the_added_ids_are_not_ids_of_the_book() {
        let marked = mark_texts(r#"<svg><g id="knh-text-0"/><text>a</text></svg>"#).0;
        assert_eq!(marked.matches(r#"id="knh-text-0""#).count(), 1, "{marked}");
        assert!(marked.contains(r#"<text id="knh-textx-0">"#), "{marked}");
    }

    #[test]
    fn the_search_for_a_free_id_prefix_is_bounded() {
        let taken: String = (0..MAX_PREFIX_TRIES)
            .map(|x| format!("<g id=\"knh-text{}-0\"/>", "x".repeat(x)))
            .collect();
        let markup = format!("<svg>{taken}<text>a</text></svg>");
        assert!(matches!(mark_texts(&markup).0, Cow::Borrowed(_)));
    }

    #[test]
    fn marking_texts_stops_when_cancelled() {
        let token = crate::CancelToken::new();
        token.cancel();
        let _watch = crate::cancel::watch(Some(&token));
        let markup = "<svg><text>a</text></svg>";
        assert!(matches!(mark_texts(markup).0, Cow::Borrowed(_)));
    }

    #[test]
    fn the_areas_of_texts_are_looked_up_without_scanning() {
        let count = 200;
        let markup = format!(
            "<svg viewBox=\"0 0 10 10\" width=\"10\" height=\"10\"><a href=\"x\">{}</a></svg>",
            (0..count)
                .map(|i| format!("<text id=\"none-{i}\"></text>"))
                .collect::<String>()
        );
        let texts: Vec<(String, TextArea)> = (0..count)
            .map(|i| {
                let area = TextArea {
                    area: [0.0, 0.0, 1.0, 1.0],
                    linked: false,
                    letters: Vec::new(),
                    written: String::new(),
                };
                (format!("t{i}"), area)
            })
            .collect();
        ID_COMPARISONS.with(|n| n.set(0));
        let drawn = SvgDrawn {
            size: (10.0, 10.0),
            texts,
            linked: Default::default(),
        };
        inline_links(&markup, &drawn);
        let compared = ID_COMPARISONS.with(std::cell::Cell::get);
        assert!(compared <= 2 * count, "{compared}");
    }

    /// 根の `width`・`height`（無ければ `viewBox` の辺）の大きさで描く SVG。
    fn whole(markup: &str) -> Picture<'static> {
        let tag = markup.split('>').next().unwrap_or_default();
        let value = |name: &str| {
            let (_, rest) = tag.split_once(&format!(" {name}=\""))?;
            rest.split('"').next()
        };
        let view = value("viewBox").map(|v| numbers(v).0).unwrap_or_default();
        let side = |name: &str, at: usize| {
            let whole = view.get(at).copied().unwrap_or(0.0);
            value(name).and_then(|v| length(v, whole)).unwrap_or(whole)
        };
        Picture::Whole {
            size: (side("width", 2), side("height", 3)),
            in_units: true,
        }
    }

    fn areas(markup: &str) -> Vec<[f32; 4]> {
        svg_links(markup, "a.svg", None, whole(markup))
            .unwrap_or_default()
            .into_iter()
            .map(|link| link.area)
            .collect()
    }

    fn near(found: &[[f32; 4]], wanted: [f32; 4]) {
        assert_eq!(found.len(), 1, "{found:?}");
        let gap = found[0].iter().zip(wanted).map(|(a, b)| (a - b).abs());
        assert!(gap.fold(0.0, f32::max) < 1e-4, "{found:?} {wanted:?}");
    }

    #[test]
    fn the_box_of_an_arc_holds_only_the_drawn_part() {
        let quarter = r#"<svg viewBox="0 0 400 400"><a href="b"><path d="M100 100A100 100 0 0 1 200 200"/></a></svg>"#;
        near(&areas(quarter), [0.25, 0.25, 0.5, 0.5]);
    }

    #[test]
    fn a_picture_with_its_own_size_places_the_view_box_as_the_ratio_says() {
        let svg = |attrs: &str| {
            format!(
                r#"<svg viewBox="0 0 400 800" {attrs}><a href="b"><rect width="400" height="800"/></a></svg>"#
            )
        };
        near(
            &areas(&svg(r#"width="800" height="800""#)),
            [0.25, 0.0, 0.75, 1.0],
        );
        near(
            &areas(&svg(
                r#"width="800" height="800" preserveAspectRatio="xMaxYMid""#,
            )),
            [0.5, 0.0, 1.0, 1.0],
        );
        near(
            &areas(&svg(
                r#"width="800" height="800" preserveAspectRatio="none""#,
            )),
            [0.0, 0.0, 1.0, 1.0],
        );
        near(
            &areas(&svg(r#"width="100%" height="100%""#)),
            [0.0, 0.0, 1.0, 1.0],
        );
    }

    fn square(inner: &str) -> Vec<[f32; 4]> {
        areas(&format!(r#"<svg viewBox="0 0 100 100">{inner}</svg>"#))
    }

    #[test]
    fn an_image_in_a_link_fills_the_box_it_is_drawn_in() {
        near(
            &square(r#"<a href="b"><image width="100%" height="100%"/></a>"#),
            [0.0, 0.0, 1.0, 1.0],
        );
        near(&square(r#"<a href="b"><image/></a>"#), [0.0, 0.0, 1.0, 1.0]);
    }

    #[test]
    fn numbers_may_follow_each_other_without_a_separator() {
        near(
            &square(
                r#"<a href="b" transform="translate(60+10)"><rect width="10" height="10"/></a>"#,
            ),
            [0.6, 0.1, 0.7, 0.2],
        );
        near(
            &square(
                r#"<a href="b" transform="matrix(1 0 0-1 0+50)"><rect width="10" height="10"/></a>"#,
            ),
            [0.0, 0.4, 0.1, 0.5],
        );
        near(
            &square(r#"<a href="b"><polygon points="10+10 30+10 30+40"/></a>"#),
            [0.1, 0.1, 0.3, 0.4],
        );
        near(
            &square(r#"<a href="b"><path d="M.1.1L3e1+40"/></a>"#),
            [0.001, 0.001, 0.3, 0.4],
        );
    }

    #[test]
    fn a_skewed_link_moves_with_its_shapes() {
        near(
            &square(r#"<a href="b" transform="skewX(45)"><rect width="10" height="10"/></a>"#),
            [0.0, 0.0, 0.2, 0.1],
        );
        near(
            &square(r#"<a href="b" transform="skewY(45)"><rect width="10" height="10"/></a>"#),
            [0.0, 0.0, 0.1, 0.2],
        );
    }

    #[test]
    fn a_link_that_is_not_drawn_where_it_can_be_told_is_left_out() {
        for attribute in [
            r#"transform="perspective(1)""#,
            r#"transform="translate(1,2,3)""#,
            r#"transform="scale(2) junk""#,
            r#"style="transform: rotate(3deg)""#,
            r#"style="display: none""#,
            r#"visibility="x" style="visibility:hidden""#,
            r#"hidden="hidden""#,
        ] {
            let link = format!(r#"<a href="b" {attribute}><rect width="10" height="10"/></a>"#);
            assert!(square(&link).is_empty(), "{attribute}");
            let group =
                format!(r#"<g {attribute}><a href="b"><rect width="10" height="10"/></a></g>"#);
            assert!(square(&group).is_empty(), "{attribute}");
        }
    }

    #[test]
    fn a_link_hidden_by_an_attribute_is_left_out() {
        let rect = r#"<rect width="10" height="10"/>"#;
        for attribute in [
            r#"display="none""#,
            r#"visibility="hidden""#,
            r#"visibility="collapse""#,
        ] {
            let link = format!(r#"<a href="b" {attribute}>{rect}</a>"#);
            assert!(square(&link).is_empty(), "{attribute}");
            let group = format!(r#"<g {attribute}><a href="b">{rect}</a></g>"#);
            assert!(square(&group).is_empty(), "{attribute}");
        }
        // `style` の指定は属性より強い。
        let shown = format!(r#"<a href="b" display="none" style="display:inline">{rect}</a>"#);
        assert_eq!(square(&shown).len(), 1);
    }

    #[test]
    fn a_broken_svg_has_no_links() {
        let link = r#"<a href="b"><rect width="10" height="10"/></a>"#;
        for broken in [
            format!("<g></g></g>{link}"),
            format!("{link}</g>"),
            format!("{link}<g></rect>"),
            format!("{link}<!-- "),
        ] {
            assert!(square(&broken).is_empty(), "{broken}");
        }
    }

    #[test]
    fn a_link_inside_a_link_wins_over_it() {
        let found = svg_links(
            r#"<svg viewBox="0 0 100 100"><a href="outer"><rect width="50" height="50"/><a href="inner"><rect width="10" height="10"/></a></a></svg>"#,
            "a.svg",
            None,
            Picture::Whole {
                size: (100.0, 100.0),
                in_units: true,
            },
        )
        .unwrap_or_default();
        let order: Vec<&str> = found.iter().map(|link| link.href.as_str()).collect();
        assert_eq!(order, ["outer", "inner"]);
    }

    #[test]
    fn an_svg_too_large_to_draw_is_not_read() {
        let many = "<g/>".repeat(crate::layout::MAX_SVG_ELEMENTS);
        assert!(square(&format!(
            r#"<a href="b"><rect width="10" height="10"/></a>{many}"#
        ))
        .is_empty());
    }
}
