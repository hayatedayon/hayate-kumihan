//! 見本が共に使う物：引数の読み方、引数が無いときに使う本、ページの書き出し。
//! 見本を自分のプログラムに写すときは、[`Args::open`] を `hayate_kumihan::open` に置き換える。

use std::error::Error;
use std::io::{Cursor, Write as _};
use std::path::PathBuf;

use hayate_kumihan::{open_bytes, Book, Engine, Format, LayoutSettings, Page};
use hayate_kumihan_render_tiny_skia::{RenderOptions, Renderer};

pub type Result<T> = std::result::Result<T, Box<dyn Error>>;

/// `[本] [--font 字体ファイル] [--out 書き出し先]`
pub struct Args {
    pub book: Option<PathBuf>,
    pub font: Option<PathBuf>,
    pub out: PathBuf,
}

impl Args {
    pub fn from_env() -> Result<Self> {
        let mut args = Self {
            book: None,
            font: None,
            out: std::env::temp_dir().join("hayate-kumihan-examples"),
        };
        let mut rest = std::env::args_os().skip(1);
        while let Some(arg) = rest.next() {
            if arg == "--font" {
                args.font = Some(rest.next().ok_or("--font needs a file")?.into());
            } else if arg == "--out" {
                args.out = rest.next().ok_or("--out needs a folder")?.into();
            } else {
                args.book = Some(arg.into());
            }
        }
        Ok(args)
    }

    /// 引数の本を開く。引数が無ければ、ここで作る短い本を開く。
    pub fn open(&self) -> Result<Book> {
        Ok(match &self.book {
            Some(path) => hayate_kumihan::open(path)?,
            None => open_bytes(&epub()?, Format::Epub)?,
        })
    }

    /// 組版の入り口と設定。`--font` があれば、OS の字体の代わりにその字体で組む。
    pub fn engine(&self) -> Result<(Engine, LayoutSettings)> {
        let settings = LayoutSettings::default();
        let Some(font) = &self.font else {
            return Ok((Engine::new(), settings));
        };
        let mut engine = Engine::builder().system_fonts(false).build();
        let loaded = engine.load_user_font_file(font)?;
        let family = loaded.families.into_iter().next();
        let family = family.ok_or("the font has no family name")?;
        Ok((engine, settings.with_font_family(family)))
    }

    /// 1 ページを描いて、書き出し先に PNG で書く。
    pub fn save(&self, renderer: &mut Renderer, page: &Page, name: &str) -> Result<()> {
        std::fs::create_dir_all(&self.out)?;
        let path = self.out.join(name);
        let drawn = renderer.render(page, &RenderOptions::new(1.0))?;
        drawn.pixmap().save_png(&path)?;
        println!("wrote {}", path.display());
        Ok(())
    }
}

const CONTAINER: &str = r#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="book.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#;

const OPF: &str = r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:identifier id="id">urn:example:sample</dc:identifier><dc:title>見本の本</dc:title><dc:creator>見本の著者</dc:creator><dc:language>ja</dc:language></metadata><manifest><item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/><item id="cover" href="cover.png" media-type="image/png" properties="cover-image"/><item id="c1" href="c1.xhtml" media-type="application/xhtml+xml"/><item id="c2" href="c2.xhtml" media-type="application/xhtml+xml" media-overlay="o2"/><item id="o2" href="c2.smil" media-type="application/smil+xml"/></manifest><spine><itemref idref="c1"/><itemref idref="c2"/></spine></package>"#;

const NAV: &str = r#"<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops"><head><title>目次</title></head><body><nav epub:type="toc"><ol><li><a href="c1.xhtml">一　朝</a></li><li><a href="c2.xhtml">二　夕</a></li></ol></nav></body></html>"#;

fn chapter(body: &str) -> String {
    format!(
        r#"<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops" xml:lang="ja"><head><title>t</title></head><body>{body}</body></html>"#
    )
}

/// 夕の章の段落に、録音の 0 秒から 3 秒を当てる。録音のファイルは入れていない。
const SMIL: &str = r#"<smil xmlns="http://www.w3.org/ns/SMIL" version="3.0"><body><par><text src="c2.xhtml#p1"/><audio src="c2.mp3" clipBegin="0s" clipEnd="3s"/></par></body></smil>"#;

/// 2 章の EPUB。ルビ、注、章へのリンク、表紙、2 章目の読み上げの録音の指定を持つ。
pub fn epub() -> Result<Vec<u8>> {
    let paragraph =
        "<p>朝の<ruby>空<rt>そら</rt></ruby>に鳥が来て、長く鳴いていた。</p>".repeat(20);
    let first = chapter(&format!(
        r##"<h1>一　朝</h1><p>これは見本の本である<a epub:type="noteref" href="#n1">※1</a>。<a href="c2.xhtml">夕の章</a>もある。</p>{paragraph}<aside epub:type="footnote" id="n1"><p>注の文である。</p></aside>"##
    ));
    let second = chapter(r#"<h1>二　夕</h1><p id="p1">空が赤くなると、鳥は山へ行った。</p>"#);
    let mut cover = tiny_skia::Pixmap::new(60, 80).ok_or("no pixmap")?;
    cover.fill(tiny_skia::Color::from_rgba8(40, 70, 120, 255));
    let band = tiny_skia::Rect::from_xywh(0.0, 16.0, 60.0, 20.0).ok_or("no rect")?;
    let mut paint = tiny_skia::Paint::default();
    paint.set_color_rgba8(240, 230, 200, 255);
    cover.fill_rect(band, &paint, tiny_skia::Transform::identity(), None);

    let files: [(&str, Vec<u8>); 8] = [
        ("mimetype", b"application/epub+zip".to_vec()),
        ("META-INF/container.xml", CONTAINER.into()),
        ("book.opf", OPF.into()),
        ("nav.xhtml", NAV.into()),
        ("cover.png", cover.encode_png()?),
        ("c1.xhtml", first.into_bytes()),
        ("c2.xhtml", second.into_bytes()),
        ("c2.smil", SMIL.into()),
    ];
    zip_epub(&files)
}

/// ファイルの名前と中身の並びを、圧縮しない ZIP にする。
pub fn zip_epub(files: &[(&str, Vec<u8>)]) -> Result<Vec<u8>> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let stored =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, bytes) in files {
        zip.start_file(name, stored)?;
        zip.write_all(bytes)?;
    }
    Ok(zip.finish()?.into_inner())
}
