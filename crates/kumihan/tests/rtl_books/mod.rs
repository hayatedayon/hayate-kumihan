//! 右から左の合成の本。アラビア文字・ヘブライ文字の短い文だけでできた小さな EPUB を、テストの中で作る。
//!
//! 本の字体の一覧は先頭の 1 つだけが本文に効くので、アラビア文字・ヘブライ文字の語には
//! `class="ar"`・`class="he"` を付けて字体を選ぶ。
//! 字体は本に埋め込む（`fonts/rtl/` の `HayateTestArabic`・`HayateTestHebrew`、縦書きの本だけ
//! `HayateTestSerif` も）。本は字体を持ち歩くので、システムの字体に頼らず、確認用の CLI でも同じ字で組める。
//! `kumihan` と `render-tiny-skia` のテストが、同じファイルを `#[path]` で読む。
//!
//! 並びの正しさはまだ確かめない（今は行ごとに鏡に映して描かれる）。ここの本は、
//! 開けて・組めて・描けて・落ちないことを確かめるための入力で、並びの期待を持たない。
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
    lang: &'static str,
    /// `writing-mode` の値（縦書きの本だけ `vertical-rl`）。
    mode: &'static str,
    /// 本に埋め込む字体: (CSS の family, ファイル名, 中身)。
    fonts: &'static [(&'static str, &'static str, &'static [u8])],
    body: String,
}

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
            fonts: &[AR, HE],
            body: [
                "<p dir=\"rtl\" lang=\"he\" class=\"he\">(שלום [עולם] {טוב}) ושוב (שלום)</p>",
                "<p dir=\"rtl\" lang=\"ar\" class=\"ar\">(مرحبا «بالعالم» [اليوم]) و(كتاب)</p>",
                "<p dir=\"rtl\" lang=\"he\" class=\"he\">שלום (world) עולם, \"שלום\" ו־'עולם'.</p>",
                "<p dir=\"ltr\">(left <span lang=\"he\" class=\"he\">(שלום)</span> right) [<span lang=\"ar\" class=\"ar\">[مرحبا]</span>]</p>",
                "<p dir=\"rtl\" lang=\"he\" class=\"he\">&lt;תג&gt; (((עמוק))) ]הפוך[ )סוגר(</p>",
            ]
            .concat(),
        },
        Spec {
            name: "rtl-nested",
            lang: "he",
            mode: "horizontal-tb",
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
            fonts: &[AR, HE],
            body: format!(
                "<p dir=\"rtl\" lang=\"he\" class=\"he\">{hebrew_long}</p><p dir=\"rtl\" lang=\"ar\" class=\"ar\">{arabic_long}</p><p dir=\"rtl\" lang=\"he\" class=\"he\" style=\"text-align:justify\">{hebrew_long}</p>"
            ),
        },
        Spec {
            name: "rtl-in-vertical-japanese",
            lang: "ja",
            mode: "vertical-rl",
            fonts: &[JA, AR, HE],
            body: [
                "<p>縦書きの本文の中に、右から左へ書く語が入る。例えば「<span lang=\"he\" class=\"he\">שלום</span>」はヘブライ語、「<span lang=\"ar\" class=\"ar\">مرحبا</span>」はアラビア語である。</p>",
                "<p>数字の 2024 や、英語の words も、同じ行に入る。<span lang=\"he\" class=\"he\">זהו משפט קצר בעברית</span>が続く。</p>",
            ]
            .concat(),
        },
    ]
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
    let css = format!(
        "{font_faces}html {{ writing-mode: {}; }}\nbody {{ font-family: {families}; }}\n.ar {{ font-family: \"HayateTestArabic\"; }}\n.he {{ font-family: \"HayateTestHebrew\"; }}\n",
        spec.mode
    );
    let xhtml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><html xmlns=\"http://www.w3.org/1999/xhtml\" lang=\"{}\"><head><title>{}</title><link rel=\"stylesheet\" type=\"text/css\" href=\"style.css\"/></head><body>{}</body></html>",
        spec.lang, spec.name, spec.body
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
        "<?xml version=\"1.0\"?><package xmlns=\"http://www.idpf.org/2007/opf\" version=\"3.0\" unique-identifier=\"id\"><metadata xmlns:dc=\"http://purl.org/dc/elements/1.1/\"><dc:identifier id=\"id\">{name}</dc:identifier><dc:title>{name}</dc:title><dc:language>{lang}</dc:language></metadata><manifest><item id=\"c1\" href=\"c1.xhtml\" media-type=\"application/xhtml+xml\"/><item id=\"css\" href=\"style.css\" media-type=\"text/css\"/>{font_items}</manifest><spine><itemref idref=\"c1\"/></spine></package>",
        name = xml_escape_attr(spec.name),
        lang = spec.lang,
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
        zip.finish().unwrap();
    }
    buf
}
