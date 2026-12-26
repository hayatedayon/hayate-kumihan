//! SVG の上限が、実際の時間とふつうの図の両方に合っているかを調べる。
//!
//! 手元では、環境変数で量を増やして回す（release で測る）。
//! - `KUMIHAN_SVG_SEEDS=2000 KUMIHAN_SVG_SLOW_MS=2000`: 乱数の SVG を作り、遅いものの種を出す。
//! - `KUMIHAN_SVG_SEED=123`: その種の SVG を 1 つだけ組んで描き、本文と時間を出す。
//! - `KUMIHAN_SVG_MARGIN=1`: ふつうの図を何倍まで大きくしても描けるかを出す。
//!
//! メモリの最大は過程ごとの値なので、種ごとに見るときは種を外から 1 つずつ回す
//! （`for s in …; do KUMIHAN_SVG_SEED=$s cargo test … -- --nocapture; done`）。
//!
//! 遅い種を見つけたら、本文を小さくして `svg_expand.rs` のテストに固定する。

use std::fmt::Write as _;
use std::time::Instant;

use hayate_kumihan::display::DisplayItem;
use hayate_kumihan::{Book, Chapter, Engine, Layout, LayoutSettings};
use hayate_kumihan_render_tiny_skia::{RenderOptions, Renderer};

/// `svg` を置いた章を組んで描く。図が置けて、組版も描画器も何も知らせなかったかを返す。
fn show(svg: &str) -> bool {
    show_at(svg, 1.0)
}

fn show_at(svg: &str, scale: f32) -> bool {
    let start = Instant::now();
    let layout = layout_of(svg);
    let shown = std::env::var_os("KUMIHAN_SVG_SEED").is_some();
    if shown {
        println!("layout {:?}", start.elapsed());
    }
    let mut renderer = Renderer::new();
    let mut placed = false;
    let mut clean = layout.warnings.is_empty();
    let start = Instant::now();
    for page in &layout.pages {
        placed |= page
            .items()
            .iter()
            .any(|item| matches!(item, DisplayItem::Image(_)));
        let rendered = renderer.render(page, &RenderOptions::new(scale)).unwrap();
        clean &= rendered.report().is_clean();
    }
    if shown {
        println!(
            "render {:?}, warnings {:?}",
            start.elapsed(),
            layout.warnings
        );
    }
    placed && clean
}

/// `svg` を置いた章を組んだ結果。
fn layout_of(svg: &str) -> Layout {
    layout_with(svg, "<img src=\"a.svg\"/>")
}

fn layout_with(svg: &str, content: &str) -> Layout {
    let mut book = Book::default();
    book.insert_image("OEBPS/a.svg".to_string(), svg.as_bytes().to_vec());
    let mut chapter = Chapter::default();
    chapter.href = "OEBPS/chap1.xhtml".to_string();
    chapter.xhtml = format!("<html><body>{content}</body></html>");
    chapter.linear = true;
    book.chapters = vec![chapter];
    let mut engine = Engine::new();
    let mut settings = LayoutSettings::default();
    settings.font_family = engine
        .load_user_font_bytes(include_bytes!(
            "../../kumihan/tests/fonts/HayateTestSerif.ttf"
        ))
        .expect("test font")
        .families
        .remove(0);
    settings.page_width = 300.0;
    settings.page_height = 400.0;
    engine.session(book).unwrap().layout(&settings).unwrap()
}

#[test]
fn a_drawing_that_paints_over_itself_is_drawn_smaller_not_refused() {
    // 塗る面積が多く、節の重さもある図。元の大きさでは、1 枚が予算 1 つ分を超える。
    let body = "<rect width='1000' height='1000'/>".repeat(1_700)
        + &"<rect width='1' height='1'/>".repeat(60_000);
    let layout = layout_of(&format!(
        "<svg xmlns='http://www.w3.org/2000/svg' width='1000' height='1000'>{body}</svg>"
    ));
    assert!(layout.warnings.is_empty(), "{:?}", layout.warnings);
    let image = layout
        .pages
        .iter()
        .flat_map(|page| page.items())
        .find_map(|item| match item {
            DisplayItem::Image(image) => Some(image.image()),
            _ => None,
        })
        .expect("image");
    assert_eq!((image.width(), image.height()), (1000, 1000));
    let pixels = image.decode().unwrap();
    assert!(
        (250..1000).contains(&pixels.width()),
        "width {}",
        pixels.width()
    );
    // 出来上がりの画素と中身の解析を除けば、1 枚は予算 1 つ分に収まる。
    assert!(image.decode_cost(1000, 1000) < (512 + 80) << 20);
}

#[test]
fn a_size_of_another_ratio_is_held_to_the_same_least_area() {
    let body = "<rect width='1000' height='1000'/>".repeat(1_700)
        + &"<rect width='1' height='1'/>".repeat(60_000);
    let layout = layout_of(&format!(
        "<svg xmlns='http://www.w3.org/2000/svg' width='1000' height='1000'>{body}</svg>"
    ));
    let image = layout
        .pages
        .iter()
        .flat_map(|page| page.items())
        .find_map(|item| match item {
            DisplayItem::Image(image) => Some(image.image()),
            _ => None,
        })
        .expect("image");
    let intrinsic = image.decode().unwrap();
    let most = u64::from(intrinsic.width()) * u64::from(intrinsic.height());
    // 幅を 4 倍、高さを 4 分の 1 にしても、塗る面積は増えない。
    let wide = image.decode_at(4000, 250).unwrap();
    let area = u64::from(wide.width()) * u64::from(wide.height());
    assert!(area <= most.max(1_000 * 1_000 / 16), "{area} {most}");
}

#[test]
fn a_mask_drawn_smaller_is_counted() {
    let body = "<rect width='1000' height='1000'/>".repeat(1_700)
        + &"<rect width='1' height='1'/>".repeat(60_000);
    let svg =
        format!("<svg xmlns='http://www.w3.org/2000/svg' width='1000' height='1000'>{body}</svg>");
    let layout = layout_with(
        &svg,
        "<div style=\"width:100px;height:60px;background:#369;mask-image:url(a.svg)\">a</div>",
    );
    let options = RenderOptions::new(1.0);
    let drawn = Renderer::new().render(&layout.pages[0], &options).unwrap();
    assert_eq!(drawn.report().images_shrunk(), 1, "{:?}", drawn.report());
}

/// 依存を足さないための、小さい乱数（xorshift）。
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, limit: u64) -> u64 {
        self.next() % limit.max(1)
    }

    fn one_in(&mut self, chance: u64) -> bool {
        self.below(chance) == 0
    }

    /// 1 から `most` までの、桁がそろって出る数。
    fn size(&mut self, most: u64) -> u64 {
        let bits = 64 - most.leading_zeros() as u64;
        let bit = self.below(bits);
        (1 + self.below(1 << bit) + (1 << bit) - 1).min(most)
    }

    fn pick<'a>(&mut self, list: &[&'a str]) -> &'a str {
        list[self.below(list.len() as u64) as usize]
    }
}

/// 1×1 の PNG。
const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M/wHwAF/gL+3MxZ5wAAAABJRU5ErkJggg==";

/// 段ごとの要素を組み合わせた SVG。
fn random_svg(seed: u64) -> String {
    let r = &mut Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let side = r.size(4000).max(10);
    let mut defs = String::new();
    let mut body = String::new();

    let cell = r.size(20_000);
    let zoom = r.pick(&["1", "1", "3", "40"]);
    let _ = write!(
        defs,
        "<pattern id='pat' patternUnits='userSpaceOnUse' width='{cell}' height='{cell}' \
         patternTransform='scale({zoom})'><path d='M0 0L{cell} {cell}' stroke='black'/></pattern>\
         <pattern id='box' width='0.5' height='0.5'><rect width='9' height='9' fill='url(#pat)'/>\
         </pattern>"
    );
    // 中の画像（1×1 の PNG）と、実体と、名前空間の宣言。
    let pictures =
        format!("<image width='{side}' height='{side}' href='data:image/png;base64,{PNG}'/>")
            .repeat(r.below(4) as usize);
    let entity = "字".repeat(r.size(200) as usize);
    let entities = "&e;".repeat(r.below(20) as usize);
    let namespaces: String = (0..r.size(300))
        .map(|i| format!(" xmlns:n{i}='u{i}'"))
        .collect();
    defs.push_str("<linearGradient id='g0'><stop offset='0'/><stop offset='1'/></linearGradient>");
    let chain = r.size(2000);
    for i in 1..=chain {
        let _ = write!(defs, "<linearGradient id='g{i}' href='#g{}'/>", i - 1);
    }
    let blur = r.size(200);
    let primitive = match r.below(4) {
        0 => format!("<feGaussianBlur stdDeviation='{blur}'/>"),
        1 => format!("<feMorphology radius='{blur}'/>"),
        2 => format!("<feTurbulence numOctaves='{blur}'/>"),
        _ => "<feOffset dx='1'/>".repeat(blur as usize),
    };
    let _ = write!(defs, "<filter id='f'>{primitive}</filter>");
    let inside = "<rect width='9' height='9'/>".repeat(r.size(300) as usize);
    let units = r.pick(&["userSpaceOnUse", "objectBoundingBox"]);
    let _ = write!(
        defs,
        "<clipPath id='c' clipPathUnits='{units}'>{inside}</clipPath>\
         <mask id='m' maskContentUnits='{units}'>{inside}</mask>\
         <marker id='k' markerWidth='9' markerHeight='9'>{inside}</marker>\
         <g id='u'>{inside}</g>"
    );
    let fan = r.size(20);
    for level in 1..=r.below(5) {
        let from = if level == 1 {
            "u".to_string()
        } else {
            format!("u{}", level - 1)
        };
        let uses = format!("<use href='#{from}'/>").repeat(fan as usize);
        let _ = write!(defs, "<g id='u{level}'>{uses}</g>");
    }

    let mut css = String::new();
    // 半分の種は、1 枚の中でセレクタの形を混ぜる。
    let mixed = r.one_in(2);
    let mut form = r.below(7);
    let length = r.size(100) as usize;
    let rules = r.size(3000);
    for i in 0..rules {
        if mixed {
            form = r.below(7);
        }
        let selector = match form {
            0 => format!(".a{}", i % 50),
            1 => format!("rect{}", ".a1".repeat(length)),
            2 => vec!["g"; length].join(">") + ">rect",
            3 => vec!["rect"; length].join("+"),
            4 => vec!["g"; length.min(6)].join(" ") + " rect",
            5 => format!("*[class*=a{}]", i % 50),
            _ => "rect:first-child".to_string(),
        };
        // 後ろの 4 つは、CSS の読み手が位置を数え直す形。
        let value = r.pick(&[
            "rgb(1,2,3)",
            "url(#pat)",
            "url(#g1)",
            "red",
            "1+a",
            "1.5.a",
            "1(x)",
            "#+a",
        ]);
        let _ = write!(css, "{selector}{{fill:{value}}}");
        if css.len() > 400_000 {
            break;
        }
    }
    // 規則を分けて持つ `style` 要素。
    let sheets = "<style>.z{fill:rgb(1,2,3)}</style>".repeat(r.size(2000) as usize);

    let class = "a1 ".repeat(r.size(30) as usize);
    let paint = r.pick(&["url(#pat)", "url(#box)", "url(#g1)", "red", "none"]);
    let style = r.pick(&[
        "",
        "",
        " style='fill:rgb(1,2,3);stroke:#123;opacity:0.5'",
        " transform='scale(30)'",
    ]);
    let steps = "l9 9l-9 0".repeat(r.size(40) as usize);
    let extra = r.pick(&[
        "",
        " clip-path='url(#c)'",
        " mask='url(#m)'",
        " filter='url(#f)'",
        " stroke='black' stroke-dasharray='0.001'",
        " stroke='url(#pat)' stroke-width='9'",
        " marker-mid='url(#k)'",
        " mask='url(#m)' clip-path='url(#c)'",
    ]);
    let shapes = r.size(20_000);
    let extra_on = r.size(shapes);
    for i in 0..shapes {
        let on = if i < extra_on { extra } else { "" };
        let _ = write!(
            body,
            "<path class='{class}' fill='{paint}'{style}{on} d='M{} {}{steps}z'/>",
            i % side,
            i / 7 % side
        );
        if body.len() > 600_000 {
            break;
        }
    }
    if r.one_in(2) {
        let _ = write!(
            body,
            "<use href='#u{}'/>",
            if r.one_in(2) { "" } else { "1" }
        );
        body.push_str(&"<use href='#u'/>".repeat(r.size(3000) as usize));
    }
    if r.one_in(2) {
        let letters = "字".repeat(r.size(30_000) as usize);
        let spans = "<tspan text-decoration='underline'>字</tspan>".repeat(r.size(500) as usize);
        let _ = write!(body, "<text y='20' fill='{paint}'>{letters}{spans}</text>");
    }
    if r.one_in(3) {
        let attributes: String = (0..r.size(9000)).map(|i| format!("x{i}='' ")).collect();
        let _ = write!(body, "<g {attributes}/>");
    }
    let depth = r.size(250) as usize;
    format!(
        "<!DOCTYPE svg [<!ENTITY e \"{}\">]>\
         <svg xmlns='http://www.w3.org/2000/svg'{namespaces} width='{side}' height='{side}'>\
         <style>{css}</style>{sheets}<defs>{defs}</defs>{pictures}<text y='40'>{entities}</text>{}{body}{}</svg>",
        entity,
        "<g>".repeat(depth),
        "</g>".repeat(depth)
    )
}

fn number(name: &str) -> Option<u64> {
    std::env::var(name).ok()?.parse().ok()
}

#[test]
fn random_drawings_are_opened_and_drawn_in_bounded_time() {
    if let Some(seed) = number("KUMIHAN_SVG_SEED") {
        let svg = random_svg(seed);
        let start = Instant::now();
        let clean = show_at(&svg, scale(seed));
        println!(
            "seed {seed}: {} bytes, {clean}, {:?}, peak {:?} KiB",
            svg.len(),
            start.elapsed(),
            peak_memory()
        );
        if let Ok(path) = std::env::var("KUMIHAN_SVG_OUT") {
            std::fs::write(path, &svg).unwrap();
        }
        return;
    }
    let seeds = number("KUMIHAN_SVG_SEEDS").unwrap_or(12);
    // CI の機械と debug の組み立ての遅さを見込み、止まらないことだけを確かめる。
    let slow = u128::from(number("KUMIHAN_SVG_SLOW_MS").unwrap_or(120_000));
    let mut late = Vec::new();
    for seed in 0..seeds {
        let svg = random_svg(seed);
        let start = Instant::now();
        let clean = show_at(&svg, scale(seed));
        let took = start.elapsed().as_millis();
        if took > slow {
            println!("seed {seed}: {} bytes, clean {clean}, {took} ms", svg.len());
            late.push(seed);
        }
    }
    // 1 つの過程で全部の種を回すので、最大は全体の値になる。
    println!("peak {:?} KiB", peak_memory());
    assert!(late.is_empty(), "slow seeds: {late:?}");
}

/// 描く倍率も種で変える。
fn scale(seed: u64) -> f32 {
    [1.0, 1.0, 2.0, 4.0][seed as usize % 4]
}

/// この過程が使ったメモリの最大。分からない OS では `None`。
fn peak_memory() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status
        .lines()
        .find_map(|line| line.strip_prefix("VmHWM:"))?;
    line.split_whitespace().next()?.parse().ok()
}

fn svg(body: &str) -> String {
    format!("<svg xmlns='http://www.w3.org/2000/svg' width='400' height='400'>{body}</svg>")
}

/// ふつうの図。`n` 倍の大きさで作る。
type Drawing = fn(usize) -> String;

/// アイコンを 1 枚にまとめたもの。`symbol` ごとに `style` を持つ。
fn icon_sheet(n: usize) -> String {
    let mut body = String::new();
    for i in 0..200 * n {
        let _ = write!(
            body,
            "<symbol id='i{i}' viewBox='0 0 24 24'><style>.s{i}{{fill:rgb(1,2,3)}}</style>\
             <path class='s{i}' d='M2 2h20v20h-20zM6 6l12 12'/></symbol>\
             <use href='#i{i}' x='{}' y='{}' width='24' height='24'/>",
            i % 16 * 24,
            i / 16 * 24
        );
    }
    svg(&body)
}

/// 字体を base64 で埋め込んだ書き出し。
fn embedded_font(n: usize) -> String {
    let font = "Ab3+/dEfGh".repeat(100_000 * n);
    svg(&format!(
        "<style>@font-face{{font-family:a;src:url(data:font/woff2;base64,{font})}}\
         .t{{font-family:a;font-size:12px}}</style><text class='t' y='20'>図の見出し</text>"
    ))
}

/// 図表の道具が書き出す形（箱、矢印、字、クラス）。
fn diagram(n: usize) -> String {
    let mut body = String::from(
        "<style>.node rect{fill:#ececff;stroke:#9370db}.node>text{font-size:8px}\
         .edge{fill:none;stroke:#333}g.node+path{stroke-width:1px}</style>\
         <defs><marker id='a' markerWidth='8' markerHeight='8' refX='8' refY='4'>\
         <path d='M0 0L8 4L0 8z'/></marker></defs>",
    );
    for i in 0..300 * n {
        let (x, y) = (i % 10 * 40, i / 10 % 40 * 10);
        let _ = write!(
            body,
            "<g class='node'><rect x='{x}' y='{y}' width='30' height='8' rx='2'/>\
             <text x='{x}' y='{}'>node {i}</text></g>\
             <path class='edge' marker-end='url(#a)' d='M{x} {y}C{x} {y} 9 9 {} {}'/>",
            y + 8,
            x + 30,
            y + 4
        );
    }
    svg(&body)
}

/// 長い path（地図の海岸線のような形）。
fn long_path(n: usize) -> String {
    let steps = "l1.5 -0.5l-0.5 1.5".repeat(10_000 * n);
    svg(&format!(
        "<path fill='none' stroke='black' d='M200 200{steps}'/>"
    ))
}

/// `rgb()` と字体の並びの多い CSS。
fn styled(n: usize) -> String {
    let rules: String = (0..600 * n)
        .map(|i| format!(".st{i}{{fill:rgb(1,2,3);stroke:rgb(4,5,6);font-family:'A B',serif}}"))
        .collect();
    let shapes: String = (0..1_000)
        .map(|i| format!("<rect class='st{}' width='4' height='4'/>", i % 600))
        .collect();
    svg(&format!("<style>{rules}</style>{shapes}"))
}

#[test]
fn ordinary_drawings_are_drawn_with_room_to_spare() {
    let drawings: [(&str, Drawing); 5] = [
        ("icon sheet", icon_sheet),
        ("embedded font", embedded_font),
        ("diagram", diagram),
        ("long path", long_path),
        ("style sheet", styled),
    ];
    for (name, drawing) in drawings {
        assert!(show(&drawing(1)), "{name}");
        // 上限に近い形は、倍の大きさでも描けることを固定する。
        if matches!(name, "icon sheet" | "style sheet") {
            assert!(show(&drawing(4)), "{name} 4x");
        }
        if number("KUMIHAN_SVG_MARGIN").is_some() {
            let mut times = 1;
            while times < 64 && show(&drawing(times * 2)) {
                times *= 2;
            }
            // 描けた最大の倍と、描けなかった倍の間を詰める。
            let (mut low, mut high) = (times, times * 2);
            while times < 64 && high - low > 1.max(low / 8) {
                let middle = (low + high) / 2;
                if show(&drawing(middle)) {
                    low = middle;
                } else {
                    high = middle;
                }
            }
            println!("margin {name}: {low}x ({} bytes)", drawing(low).len());
        }
    }
}
