//! 右から左の合成の本。アラビア文字・ヘブライ文字の短い文だけでできた小さな EPUB を、テストの中で作る。
//!
//! 本の字体の一覧は先頭の 1 つだけが本文に効くので、アラビア文字・ヘブライ文字の語には
//! `class="ar"`・`class="he"` を付けて字体を選ぶ。
//! 字体は本に埋め込む（`fonts/rtl/` の `HayateTestArabic`・`HayateTestHebrew`、縦書きの本だけ
//! `HayateTestSerif` も）。本は字体を持ち歩くので、システムの字体に頼らず、確認用の CLI でも同じ字で組める。
//! `kumihan` と `render-tiny-skia` のテストが、同じファイルを `#[path]` で読む。
//!
//! ここは本だけを持つ。開けて・組めて・描けて・落ちないことは `rtl_fixtures.rs`、
//! 行ごとの並びの期待は `rtl_order.rs` が確かめる。
#![allow(dead_code)]

use std::io::Write;

const ARABIC_FONT: &[u8] = include_bytes!("../fonts/rtl/HayateTestArabic.ttf");
const HEBREW_FONT: &[u8] = include_bytes!("../fonts/rtl/HayateTestHebrew.ttf");
const SERIF_FONT: &[u8] = include_bytes!("../fonts/HayateTestSerif.ttf");

/// 合成の本 1 冊。
pub struct RtlBook {
    /// 画像やログに使う名前。
    pub name: &'static str,
    /// EPUB のバイト列。
    pub epub: Vec<u8>,
}

struct Spec {
    name: &'static str,
    /// `dc:language` と章の `lang`。空なら書かない。
    lang: &'static str,
    /// `writing-mode` の値。空なら書かない。
    mode: &'static str,
    /// `spine` の `page-progression-direction`。空なら書かない。
    progression: &'static str,
    /// 本に入れる画像（`images/dot.png`）を持つか。
    image: bool,
    /// 本に埋め込む字体: (CSS の family, ファイル名, 中身)。
    fonts: &'static [(&'static str, &'static str, &'static [u8])],
    body: String,
}

/// 8x8 の灰色の PNG。
const DOT_PNG: &[u8] = b"\x89\x50\x4e\x47\x0d\x0a\x1a\x0a\x00\x00\x00\x0d\x49\x48\x44\x52\x00\x00\x00\x08\x00\x00\x00\x08\x08\x00\x00\x00\x00\xe1\x64\xe1\x57\x00\x00\x00\x0e\x49\x44\x41\x54\x78\x9c\x63\x70\x80\x02\x06\xca\x18\x00\x40\x66\x10\x01\x1a\xd8\xdd\xd4\x00\x00\x00\x00\x49\x45\x4e\x44\xae\x42\x60\x82";

const AR: (&str, &str, &[u8]) = ("HayateTestArabic", "HayateTestArabic.ttf", ARABIC_FONT);
const HE: (&str, &str, &[u8]) = ("HayateTestHebrew", "HayateTestHebrew.ttf", HEBREW_FONT);
const JA: (&str, &str, &[u8]) = ("HayateTestSerif", "HayateTestSerif.ttf", SERIF_FONT);

/// 合成の本を全部作る。
pub fn books() -> Vec<RtlBook> {
    specs()
        .into_iter()
        .map(|spec| RtlBook {
            name: spec.name,
            epub: epub(&spec),
        })
        .collect()
}

fn specs() -> Vec<Spec> {
    let hebrew_long =
        "זהו משפט ארוך בעברית שנכתב כדי שהשורה תתפצל לכמה שורות בעמוד צר, ובכל שורה יש כמה מילים. "
            .repeat(8);
    let arabic_long = "هذه جملة طويلة بالعربية كتبت لكي ينقسم السطر إلى عدة أسطر في صفحة ضيقة، وفي كل سطر عدة كلمات. "
        .repeat(8);
    vec![
        Spec {
            name: "rtl-arabic",
            lang: "ar",
            mode: "horizontal-tb",
            progression: "",
            image: false,
            fonts: &[AR],
            body: [
                "<h1 dir=\"rtl\">مرحبا بالعالم</h1>",
                "<p dir=\"rtl\">هذه جملة قصيرة بالعربية لاختبار ترتيب الحروف المتصلة.</p>",
                "<p dir=\"rtl\">لا شيء أجمل من القراءة في الصباح، والسلام على من يحب الكتب.</p>",
                "<p dir=\"rtl\">كَتَبَ الطَّالِبُ الدَّرْسَ ثُمَّ قَرَأَهُ بِصَوْتٍ عَالٍ.</p>",
                "<p dir=\"rtl\">رقم الهاتف ٠١٢٣٤٥٦٧٨٩ وعدد الصفحات ١٢٣ وسعر الكتاب ۴۵۶.</p>",
                "<p dir=\"rtl\">كــــتاب طويل وحروف ممدودة ومــــتصلة.</p>",
            ]
            .concat(),
        },
        Spec {
            name: "rtl-hebrew",
            lang: "he",
            mode: "horizontal-tb",
            progression: "",
            image: false,
            fonts: &[HE],
            body: [
                "<h1 dir=\"rtl\">שלום עולם</h1>",
                "<p dir=\"rtl\">זהו משפט קצר בעברית לבדיקת סדר האותיות.</p>",
                "<p dir=\"rtl\">ירושלים היא עיר גדולה, ובה הרבה ספרים וספריות.</p>",
                // ניקוד: שָׁלוֹם עוֹלָם
                "<p dir=\"rtl\">\u{5E9}\u{5C1}\u{5B8}\u{5DC}\u{5D5}\u{5B9}\u{5DD} \u{5E2}\u{5D5}\u{5B9}\u{5DC}\u{5B8}\u{5DD} \u{5D1}\u{5BC}\u{5B7}\u{5E1}\u{5BC}\u{5B5}\u{5E4}\u{5B6}\u{5E8}.</p>",
                "<p dir=\"rtl\">ג\u{5F3}ירפה גדולה אכלה עלים; בתאריך י\u{5F4}ב באדר נולד ילד.</p>",
            ]
            .concat(),
        },
        Spec {
            name: "rtl-mixed",
            lang: "ar",
            mode: "horizontal-tb",
            progression: "",
            image: false,
            fonts: &[AR, HE],
            body: [
                "<p dir=\"rtl\">العنوان: <span lang=\"he\" class=\"he\">ספר חדש</span> في المكتبة، وفي النهاية يقول: <span lang=\"he\" class=\"he\">שלום לכולם</span>.</p>",
                "<p dir=\"rtl\" lang=\"he\" class=\"he\">הכותרת בעברית ואחריה <span lang=\"ar\" class=\"ar\">كتاب جديد</span> וסוף המשפט.</p>",
                "<p dir=\"auto\"><span class=\"ar\">مرحبا</span> <span class=\"he\">שלום</span> <span class=\"ar\">مرحبا</span> <span class=\"he\">שלום</span> <span class=\"ar\">مرحبا</span> <span class=\"he\">שלום</span></p>",
                "<p dir=\"auto\"><span class=\"he\">שלום</span> <span class=\"ar\">مرحبا</span> <span class=\"he\">שלום</span> <span class=\"ar\">مرحبا</span></p>",
            ]
            .concat(),
        },
        Spec {
            name: "rtl-numbers-latin",
            lang: "he",
            mode: "horizontal-tb",
            progression: "",
            image: false,
            fonts: &[AR, HE],
            body: [
                "<p dir=\"rtl\" lang=\"he\" class=\"he\">בשנת 2024 המחיר היה 3.14 שקלים, והמכשיר GPS עבד מ־12:30 עד 14:45.</p>",
                "<p dir=\"rtl\" lang=\"ar\" class=\"ar\">في عام 2024 كان السعر 3.14 دولارا وكلمة HTML و GPS ظهرت.</p>",
                "<p dir=\"ltr\">The word <span lang=\"he\" class=\"he\">שלום</span> means peace, and <span lang=\"ar\" class=\"ar\">مرحبا</span> means hello (2024).</p>",
                "<p dir=\"rtl\" lang=\"he\" class=\"he\">-5% +7 $10.50 100,000 A1B2 abc.def</p>",
            ]
            .concat(),
        },
        Spec {
            name: "rtl-brackets",
            lang: "he",
            mode: "horizontal-tb",
            progression: "",
            image: false,
            fonts: &[AR, HE],
            body: [
                "<p dir=\"rtl\" lang=\"he\" class=\"he\">(שלום [עולם] {טוב}) ושוב (שלום)</p>",
                "<p dir=\"rtl\" lang=\"ar\" class=\"ar\">(مرحبا {بالعالم} [اليوم]) و(كتاب)</p>",
                "<p dir=\"rtl\" lang=\"he\" class=\"he\">שלום (world) עולם, \"שלום\" ו־'עולם'.</p>",
                "<p dir=\"ltr\">(left <span lang=\"he\" class=\"he\">(שלום)</span> right) [<span lang=\"ar\" class=\"ar\">[مرحبا]</span>]</p>",
                "<p dir=\"rtl\" lang=\"he\" class=\"he\">&lt;תג&gt; (((עמוק))) ]הפוך[ )סוגר(</p>",
                // 左から右の括弧の字形の基準。
                "<p dir=\"ltr\" class=\"he\">(a) [a] {a} &lt;a&gt;</p>",
                "<p dir=\"ltr\" class=\"ar\">{a} (a) [a]</p>",
            ]
            .concat(),
        },
        Spec {
            name: "rtl-nested",
            lang: "he",
            mode: "horizontal-tb",
            progression: "",
            image: false,
            fonts: &[AR, HE],
            body: [
                "<p dir=\"rtl\" lang=\"he\" class=\"he\">עברית <span dir=\"ltr\">English <span dir=\"rtl\">עברית פנימית</span> more</span> סוף.</p>",
                "<p dir=\"ltr\"><bdi lang=\"ar\" class=\"ar\">مرحبا</bdi> and <bdi lang=\"he\" class=\"he\">שלום</bdi> in a left-to-right paragraph.</p>",
                "<p dir=\"rtl\" lang=\"he\" class=\"he\"><bdo dir=\"ltr\">אבגד</bdo> כרגיל, <bdo dir=\"rtl\">ABC 123</bdo> הפוך.</p>",
                "<p style=\"unicode-bidi:bidi-override;direction:rtl\">ABC 123 def</p>",
                "<p dir=\"rtl\" lang=\"he\" class=\"he\" style=\"unicode-bidi:isolate\">שלום <span style=\"unicode-bidi:embed;direction:ltr\">abc <span style=\"unicode-bidi:isolate;direction:rtl\">עולם</span></span> סוף</p>",
                "<p lang=\"he\" class=\"he\">\u{202B}שלום abc\u{202C} \u{2067}עולם 123\u{2069} \u{202E}ABC\u{202C} \u{202D}אבג\u{202C}</p>",
            ]
            .concat(),
        },
        Spec {
            name: "rtl-wrap",
            lang: "he",
            mode: "horizontal-tb",
            progression: "",
            image: false,
            fonts: &[AR, HE],
            body: format!(
                "<p dir=\"rtl\" lang=\"he\" class=\"he\">{hebrew_long}</p><p dir=\"rtl\" lang=\"ar\" class=\"ar\">{arabic_long}</p><p dir=\"rtl\" lang=\"he\" class=\"he\" style=\"text-align:justify\">{hebrew_long}</p>"
            ),
        },
        Spec {
            name: "rtl-in-vertical-japanese",
            lang: "ja",
            mode: "vertical-rl",
            progression: "",
            image: false,
            fonts: &[JA, AR, HE],
            body: [
                "<p>縦書きの本文の中に、右から左へ書く語が入る。例えば「<span lang=\"he\" class=\"he\">שלום</span>」はヘブライ語、「<span lang=\"ar\" class=\"ar\">مرحبا</span>」はアラビア語である。</p>",
                "<p>数字の 2024 や、英語の words も、同じ行に入る。<span lang=\"he\" class=\"he\">זהו משפט קצר בעברית</span>が続く。</p>",
                "<p><span lang=\"he\" class=\"he\">שלום</span><span style=\"text-combine-upright:all\">12</span>日</p>",
            ]
            .concat(),
        },
        // 母音記号つきの語（記号の位置と送りを確かめる）。
        horizontal(
            "rtl-marks",
            "he",
            &[AR, HE],
            [
                // שָׁלוֹם עוֹלָם
                "<p dir=\"rtl\" class=\"he\">\u{5E9}\u{5C1}\u{5B8}\u{5DC}\u{5D5}\u{5B9}\u{5DD} \u{5E2}\u{5D5}\u{5B9}\u{5DC}\u{5B8}\u{5DD}</p>",
                // مَرْحَبًا بالعالم
                "<p dir=\"rtl\" lang=\"ar\" class=\"ar\">\u{645}\u{64E}\u{631}\u{652}\u{62D}\u{64E}\u{628}\u{64B}\u{627} \u{628}\u{627}\u{644}\u{639}\u{627}\u{644}\u{645}</p>",
            ]
            .concat(),
        ),
        // ハイフンでつなぐ語（語の途中で折り返さないことと並びを確かめる）。
        horizontal(
            "rtl-hyphenated",
            "he",
            &[HE],
            "<p dir=\"rtl\" class=\"he\">ב-2024 ה-GPS וגם ל-HTML ו־3D</p>".to_string(),
        ),
        horizontal(
            "rtl-ruby",
            "he",
            &[HE],
            "<p dir=\"rtl\" class=\"he\"><ruby>שלום<rt>peace</rt></ruby> ו<ruby>עולם<rt>עולם</rt></ruby> סוף</p>"
                .to_string(),
        ),
        // 右から左の段落の中の行内画像と縦中横。
        Spec {
            image: true,
            ..horizontal(
                "rtl-inline",
                "he",
                &[HE],
                "<p dir=\"rtl\" class=\"he\">לפני <img src=\"images/dot.png\" alt=\"\"/> אחרי <span style=\"text-combine-upright:all\">12</span> סוף</p>"
                    .to_string(),
            )
        },
        // 右から左の段落にしたラテン文字だけの文（句点が行頭の側へ回る）。
        horizontal(
            "rtl-latin-dir",
            "en",
            &[HE],
            "<p dir=\"rtl\">Hello, world.</p>".to_string(),
        ),
        // `dir` を書かないヘブライ語の本。
        horizontal(
            "rtl-no-dir",
            "he",
            &[HE],
            "<p class=\"he\">שלום, עולם (abc) 123.</p>".to_string(),
        ),
        horizontal(
            "rtl-list",
            "he",
            &[HE],
            "<ul dir=\"rtl\" class=\"he\"><li>אחד</li><li>שתיים</li></ul><ol dir=\"rtl\" class=\"he\"><li>שלוש</li><li>ארבע</li></ol>"
                .to_string(),
        ),
        horizontal(
            "rtl-table",
            "he",
            &[HE],
            "<table dir=\"rtl\" class=\"he\"><tr><td>אחד</td><td>שתיים</td></tr><tr><td>123</td><td>abc</td></tr></table>"
                .to_string(),
        ),
        // 強制の改行。`br` と `pre` の改行と U+2029 は段落を切り、U+2028 は切らない。
        horizontal(
            "rtl-breaks",
            "he",
            &[HE],
            [
                "<p dir=\"rtl\" class=\"he\">שלום abc<br/>, def</p>",
                "<pre dir=\"rtl\" class=\"he\">אבג 123\nדהו 456</pre>",
                "<p dir=\"rtl\" class=\"he\">שלום abc\u{2028}, def</p>",
                "<p dir=\"rtl\" class=\"he\">שלום abc\u{2029}, def</p>",
                // CSS が開いた分離は、次の段落の頭で開き直す。
                "<p dir=\"rtl\" class=\"he\">שלום <span dir=\"ltr\">abc עולם<br/>def עוד</span> סוף</p>",
                // 本文の制御の字の効き目は、段落の終わりで切れる。
                "<p dir=\"rtl\" class=\"he\">\u{202E}abc שלום<br/>def עולם</p>",
                // `plaintext` は段落ごとに向きを決める。
                "<p class=\"he\" style=\"unicode-bidi:plaintext\">abc שלום.<br/>שלום abc.</p>",
            ]
            .concat(),
        ),
        // 2 行以上にまたがる入れ子。
        horizontal(
            "rtl-nested-wrap",
            "he",
            &[HE],
            [
                "<p dir=\"rtl\" class=\"he\">פתיחה <span dir=\"ltr\">a long English phrase with עברית inside it that goes on for several more words here</span> סוף המשפט כאן</p>",
                "<p dir=\"rtl\" class=\"he\">אבג <bdo dir=\"ltr\">אבגדה וזחטי כלמנס עפצקר שתאבג דהוזח טיכלמ נסעפצ</bdo> סוף</p>",
            ]
            .concat(),
        ),
        // 段落の揃え（最後の行の側、字下げの側、両端揃え）。
        horizontal(
            "rtl-align",
            "he",
            &[HE],
            format!(
                "<p dir=\"rtl\" class=\"he\" style=\"text-indent:2em\">{align}</p><p dir=\"rtl\" class=\"he\" style=\"text-align:justify;text-indent:0\">{align}</p><p dir=\"rtl\" class=\"he\" style=\"text-indent:0\">שלום</p>",
                align = "זהו משפט ארוך בעברית שנכתב כדי שהשורה תתפצל לכמה שורות בעמוד צר. ".repeat(3)
            ),
        ),
        progression("rtl-progression-ar", "ar", &[AR], "<p dir=\"rtl\" class=\"ar\">مرحبا بالعالم</p>"),
        progression("rtl-progression-ja", "ja", &[JA], "<p>右から左にめくる日本語の本。</p>"),
        progression("rtl-progression-no-language", "", &[JA], "<p>右から左にめくる本。</p>"),
    ]
}

/// 横書きの本。
fn horizontal(
    name: &'static str,
    lang: &'static str,
    fonts: &'static [(&'static str, &'static str, &'static [u8])],
    body: String,
) -> Spec {
    Spec {
        name,
        lang,
        mode: "horizontal-tb",
        progression: "",
        image: false,
        fonts,
        body,
    }
}

/// `page-progression-direction="rtl"` で、CSS に `writing-mode` を書かない本。
fn progression(
    name: &'static str,
    lang: &'static str,
    fonts: &'static [(&'static str, &'static str, &'static [u8])],
    body: &str,
) -> Spec {
    Spec {
        mode: "",
        progression: "rtl",
        ..horizontal(name, lang, fonts, body.to_string())
    }
}

fn xml_escape_attr(s: &str) -> String {
    s.replace('&', "&amp;").replace('"', "&quot;")
}

fn epub(spec: &Spec) -> Vec<u8> {
    let font_faces: String = spec
        .fonts
        .iter()
        .map(|(family, file, _)| {
            format!("@font-face {{ font-family: \"{family}\"; src: url(fonts/{file}); }}\n")
        })
        .collect();
    let families: String = spec
        .fonts
        .iter()
        .map(|(family, _, _)| format!("\"{family}\""))
        .collect::<Vec<_>>()
        .join(", ");
    let writing_mode = if spec.mode.is_empty() {
        String::new()
    } else {
        format!("html {{ writing-mode: {}; }}\n", spec.mode)
    };
    let css = format!(
        "{font_faces}{writing_mode}body {{ font-family: {families}; }}\n.ar {{ font-family: \"HayateTestArabic\"; }}\n.he {{ font-family: \"HayateTestHebrew\"; }}\n"
    );
    let lang_attr = if spec.lang.is_empty() {
        String::new()
    } else {
        format!(" lang=\"{}\"", spec.lang)
    };
    let language = if spec.lang.is_empty() {
        String::new()
    } else {
        format!("<dc:language>{}</dc:language>", spec.lang)
    };
    let progression = if spec.progression.is_empty() {
        String::new()
    } else {
        format!(" page-progression-direction=\"{}\"", spec.progression)
    };
    let image_item = if spec.image {
        "<item id=\"img\" href=\"images/dot.png\" media-type=\"image/png\"/>"
    } else {
        ""
    };
    let xhtml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><html xmlns=\"http://www.w3.org/1999/xhtml\"{lang_attr}><head><title>{}</title><link rel=\"stylesheet\" type=\"text/css\" href=\"style.css\"/></head><body>{}</body></html>",
        spec.name, spec.body
    );
    let font_items: String = spec
        .fonts
        .iter()
        .enumerate()
        .map(|(i, (_, file, _))| {
            format!("<item id=\"f{i}\" href=\"fonts/{file}\" media-type=\"font/ttf\"/>")
        })
        .collect();
    let opf = format!(
        "<?xml version=\"1.0\"?><package xmlns=\"http://www.idpf.org/2007/opf\" version=\"3.0\" unique-identifier=\"id\"><metadata xmlns:dc=\"http://purl.org/dc/elements/1.1/\"><dc:identifier id=\"id\">{name}</dc:identifier><dc:title>{name}</dc:title>{language}</metadata><manifest><item id=\"c1\" href=\"c1.xhtml\" media-type=\"application/xhtml+xml\"/><item id=\"css\" href=\"style.css\" media-type=\"text/css\"/>{font_items}{image_item}</manifest><spine{progression}><itemref idref=\"c1\"/></spine></package>",
        name = xml_escape_attr(spec.name),
    );
    const CONTAINER: &str = r#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#;
    let mut buf = Vec::new();
    {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
        let stored = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        let deflated = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        zip.start_file("mimetype", stored).unwrap();
        zip.write_all(b"application/epub+zip").unwrap();
        zip.start_file("META-INF/container.xml", deflated).unwrap();
        zip.write_all(CONTAINER.as_bytes()).unwrap();
        zip.start_file("OEBPS/content.opf", deflated).unwrap();
        zip.write_all(opf.as_bytes()).unwrap();
        zip.start_file("OEBPS/c1.xhtml", deflated).unwrap();
        zip.write_all(xhtml.as_bytes()).unwrap();
        zip.start_file("OEBPS/style.css", deflated).unwrap();
        zip.write_all(css.as_bytes()).unwrap();
        for (_, file, bytes) in spec.fonts {
            zip.start_file(format!("OEBPS/fonts/{file}"), deflated)
                .unwrap();
            zip.write_all(bytes).unwrap();
        }
        if spec.image {
            zip.start_file("OEBPS/images/dot.png", stored).unwrap();
            zip.write_all(DOT_PNG).unwrap();
        }
        zip.finish().unwrap();
    }
    buf
}
