<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/logo-dark.svg">
    <img src="docs/logo.svg" height="88" alt="Hayate Kumihan">
  </picture>
</h1>

hayate-kumihan is a Rust library that typesets Japanese books into a form that can be drawn on a screen.
It opens many formats, including EPUB, Aozora Bunko, PDF and MOBI, and typesets them into vertical or horizontal pages.
The result is a display list of glyphs, rectangles, images and link hit areas, and it does not depend on how you draw it.
It does not use a WebView, and it does not reach out to the network.

The public API will change until 0.2.0 is released.

[日本語](README.md) | **English**

[Features](#features) · [Supported formats](#supported-formats) · [Usage](#usage) · [Project page](https://hayatedayon.github.io/hayate-kumihan/en/) · [Development](#development)

## Features

- It typesets vertical and horizontal text, line-breaking rules (kinsoku), ruby, tate-chu-yoko, emphasis dots, multiple columns, tables, flex and grid, MathML and SVG. Formulas longer than a line are split at operators.
- It typesets English words inside vertical text sideways (yokodaoshi).
- Long words in Latin script are split at line ends according to the book's CSS `hyphens`. Automatic hyphenation uses the bundled patterns for American English, for words in English books and ASCII words in Japanese, Chinese and Korean books, and the `hyphenation` field of `LayoutSettings` chooses what happens to books that do not set it.
- To split words of other languages, pass `HyphenationPatterns`, made from TeX hyphenation patterns and exception words, to `Engine::set_hyphenation` (the bundled English patterns are left out when the `hyphenation-en` feature is off).
- Thai, Lao, Khmer and Burmese lines break at dictionary word boundaries when you add the `complex-scripts` feature (without it they break between any two grapheme clusters).
- Where a book sets the CSS `line-break: anywhere`, a line can break between any two characters as long as no grapheme cluster is split.
- A word too long for a line, such as a URL or a hash, is kept on the page: it wraps after a `/` or breaks between letters, unless the book forbids wrapping (`white-space: nowrap` and the like).
- Justified lines (`text-align: justify`) reach the end of the line, except the last line of a paragraph and a line before a forced break (unless `text-align-last` or `justify-all` asks for it), so a line with few words gets wide spaces (a line with no place to add space, such as a single word, is left as it is).
- As the key for saving bookmarks and notes, you can use `BookFingerprint`, which is made from the contents of the file without opening the book (rewriting the file can change the value).
- It provides the features a reading app relies on, such as full-text search, spread and progress calculations, and the ability to express a position with an EPUB CFI. Turn on `readings` in `SearchOptions` to search a book by its ruby readings too.
- A layout can be cancelled from another thread, and you can receive its progress chapter by chapter (`layout_with` and the other `_with` methods).
- Drawing can be cancelled from another thread too (`RenderOptions::with_cancel_token`).
- When you only need the total page count or the text range of each page, `BookSession::paginate` finds them without keeping the contents of the pages.
- To show a chapter page by page, take its pages one at a time from `BookSession::chapter_pages`. For now the first call lays out the whole chapter, so it takes the time and memory of one chapter.
- `linear="no"` chapters (such as notes) are left out of the book's flow and of search by default. Pass `NonLinear::InFlow` in the `non_linear` field of `LayoutSettings` and `SearchOptions` to put every chapter in the flow, in spine order, and in search.
- It also ships a reference renderer that draws display lists (tiny-skia) and a CLI for checking.

## Supported formats

- EPUB 2 and 3 (including fixed layout and multiple renditions), and Aozora Bunko text.
  Aozora Bunko text (a `.txt`, or a `.zip` holding one text and its illustrations) is read with the same conversion as Hayate Reader. You can use notes for ruby, headings, indentation, line measure, emphasis dots and rules, tate-chu-yoko, warichu, framed blocks, kaeri-ten and okurigana, gaiji and illustrations.
- MOBI, AZW, AZW3, PRC, PalmDOC PDB, and DRM-free KFX.
- HTML, Markdown, FB2, reStructuredText, Org, AsciiDoc and TeX.
- PDF (text extraction, and drawing of images and vector graphics), RTF, DOCX, ODT and XPS.
- CBZ and CB7 comics.

A book with DRM is rejected with an error, without being decrypted.
CBR and DjVu cannot be opened, and a file of either kind is rejected with an unsupported-format error.
An AVIF image inside an EPUB or another book is read only for its dimensions and is not drawn.
An `<img>` source that starts with `//` or a known scheme such as `http:`, `file:` or `tel:` is treated as a URL outside the book and is not drawn, even when the book has a file of that name.
An image written as a `data:` URL, in `<img>`, a CSS background and elsewhere, is drawn in the same formats and under the same limits as a file of the book.
The `data:` images of one book may take up to 256 MiB once decoded, and an image over that is not drawn and is reported in `warnings`.
When the `src` of an `<img>` is a `data:` URL and its `data-src` names an image in the book, the image of `data-src` is drawn.
`ChapterImage::bytes` gives the content of an image that `Book::chapter_images` lists.
To draw yourself, `ImageHandle::encoded` gives the file behind an image and `ImageHandle::decode_scaled` gives pixels that fit a size you ask for.
When an image cannot be used, the `warnings` of the layout hold `ImageUnreadable`.
When an SVG is left out because it is over a limit, `warnings` holds `LimitReached(Limit::Svg)`; when only its text is left out, it holds `LimitReached(Limit::SvgText)`.

## Usage

This example opens a book, typesets it into pages, and draws one page to a PNG.

```rust
use hayate_kumihan::{Engine, LayoutSettings};
use hayate_kumihan_render_tiny_skia::{RenderOptions, Renderer};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("{}", hayate_kumihan::BookFingerprint::of_path("book.epub")?);
    let book = hayate_kumihan::open("book.epub")?;
    println!("{} ({} chapters)", book.title(), book.chapters().len());

    let engine = Engine::new();
    let mut session = engine.session(&book)?;
    let pages = session.layout(&LayoutSettings::default())?.pages;
    let mut renderer = Renderer::new();
    let drawn = renderer.render(&pages[0], &RenderOptions::new(1.0))?;
    drawn.pixmap().save_png("page.png")?;
    Ok(())
}
```

The argument of `RenderOptions::new` is the scale, the number of pixels in which one CSS px of the page is drawn.
The lengths of `LayoutSettings` stay in CSS px on every screen, and on a screen with more pixels you raise only this scale and do not multiply the lengths of the settings by it.

Examples for each kind of use are in `crates/render-tiny-skia/examples/`; run one with, for example, `cargo run -p hayate-kumihan-render-tiny-skia --example render_page`.
Fourteen examples read a book.
For what goes on the screen, `render_page` draws horizontal and vertical text, `reading_app` turns pages and saves the reading position, `search_and_select` searches and selects a range, `selection` selects words and sentences from a point on the screen, `navigate` follows the table of contents, links and notes, and `fixed_layout` shows fixed-layout books.
Besides these, `book_info` reads the metadata and cover, `library_scan` goes through a folder of books, `extract_text` takes the text out of a book, `read_aloud` is for reading aloud, and `export_svg` writes a page as SVG.
`progress` jumps with a slider and shows how far along the reader is, `two_pages` puts two pages of a reflowable book side by side, and `narration` follows a recorded reading.
Without arguments they run on a short book that the example builds itself.
To try your own book, give a file such as an EPUB after `--` (a folder of books for `library_scan`).
`html_card` draws HTML or plain text as one picture without a book, and takes the font to set it in with `--font` after `--`.

The default settings are a page of 600×800, a font size of 21 and no margin of its own: a side takes the margin of the book's `@page`, or 45 where the book gives none. A margin set with `LayoutSettings::margin` or a per-side field beats `@page`. Margins given through the `page` property, named `@page` rules and `:first` are supported as well. `:left` and `:right` take effect when `LayoutSettings::first_page_side` gives the side of the first page of a chapter. To widen only the binding margin of a spread, widen both side margins and move each page outwards with `Page::translate`.
Besides assigning its fields, you can build `LayoutSettings` by chaining the `with_*` methods, and `normalized` tells you the value used for a number outside its range.
A reader's own preferences, such as more space between paragraphs or no backgrounds, can be given as a CSS user stylesheet in `LayoutSettings::user_css`. A normal declaration takes effect only where the book's CSS says nothing, so add `!important` to one that should beat the book. The sheet's `@import`, `@font-face`, `@page`, the `page` property and declarations with `url()` are not read, and `validate` rejects a sheet longer than 256 KiB.
With `LayoutSettings::color_scheme` set to `ColorScheme::Dark`, pages are laid out with the dark colours that a book or a style sheet gives in `@media (prefers-color-scheme: dark)`. The setting also chooses the colours a book writes with `light-dark()` and the pictures it gives in the `media` attribute of a `source` in a `picture`. To darken a book that has no dark rules, set `background_color`, and `text_color` with `override_css_color` set to `true`; these colours win over the colours of the book.
With a font name in `LayoutSettings::latin_font_family`, Latin letters and digits are set in that font wherever the book names no font or `serif`. Setting `override_css_font_family` to `true` uses your font instead of the book's `font-family`; a `font-family` of your own stylesheet still applies, monospace text stays monospace, and fonts embedded in the book are used only for characters your font lacks.
On a device with little memory, the limits used while laying out can be lowered with `max_pages`, `max_display_items` and `max_user_font_bytes` of `EngineBuilder`.
Line heights follow the `line-height` of each element of the book. Where there is none, the pitch comes from `body`, or is 1.8 times the font size (1.9 in vertical writing).
Setting `LayoutSettings::line_pitch` gives every line that pitch; with `line_pitch_mode` set to `LinePitchMode::Base`, it replaces only the line height of `body`, and other elements keep their proportion to it.
Lines in table cells and in floated boxes do not read the `line-height` of elements yet.
The font size corresponds to the CSS `medium`, and the font size, line pitch, indent and letter spacing that a book writes in `px` or `pt` are multiplied by this value divided by 16.
Lengths written in `em`, `rem` or `%`, and the lengths of margins, widths, borders and images, are not multiplied by this scale.
The pixels of an image, SVG included, are made when a page is drawn, not when it is typeset.
If you write your own renderer, make the pixels of an SVG by passing the size on screen to `decode_at`, and reuse them under `cache_key` and that size.
`ImageHandle::decode` of a raster image of a book also makes the pixels on every call, so keep them in the same way.
The pixels you get may be smaller than the size you asked for, so read their width and height.
A renderer that draws characters as paths instead of pixels gets the outline of a glyph from `Fonts::glyph_outline` and fills it where `Glyph::outline_transform` puts it on the page.
A glyph made of colour layers or a bitmap has no outline and gives `GlyphError::NoOutline`, so draw it with the pixels of `Fonts::glyph_image`.
To draw colour-layer glyphs with paths and fills too, take the clip and fill steps from `Fonts::glyph_paint` and put them on the page with `Glyph::paint_transform`.
The reference renderer keeps the pixels; empty them with `clear_image_cache` when you close a book.
Call `preload` to make the images of the next page before it is drawn.
To make them on another thread without making the drawing wait, call `plan_preload`, `PreloadPlan::decode` and `keep_preloaded` in turn.
An image left out because of the limit of one drawing may appear in the next one.
An SVG with many shapes or characters can also be put off to the next drawing by this limit.
SVG pixels are kept for each size, so stretch the previous picture while the reader is pinch-zooming.
A raster image shown at half of its size or less is kept as shrunk pixels.
When zooming in needs more pixels, the image is decoded again, which takes time.
The reference renderer mixes pixels to draw an image smoothly, whether it is drawn smaller or larger than it is.
An image for which CSS `image-rendering` is `pixelated` or `crisp-edges` keeps the shape of its pixels, only where it is enlarged.
A photograph with an EXIF orientation is placed turned as it says; where CSS `image-orientation: none` applies, it is placed as the file stores it.
The crates are not published on crates.io yet, so `cargo add` cannot install them.
The library uses the fonts of the OS, and you can add more with `load_user_font_file`.
In an environment with no fonts at all, it skips typesetting and `layout` returns an `ErrorKind::NoFonts` error.
A chapter with characters that no usable font has is reported as `GlyphsMissing` in `warnings`.
Formula dimensions depend on the math fonts available, so the same book can break into pages differently from one environment to another.
To check before opening a book whether the fonts of the OS and those you added have the characters, use `Engine::covers`.
Each format has its own Cargo feature, and the features enabled by default are `epub` for EPUB, `aozora` for Aozora Bunko text and telling a `.zip` apart, `comic` for CBZ and CBT comics, `svg` for SVG, and `regex` for regular-expression search.
The `color-glyphs` feature, with which `glyph_image` draws colour-layer glyphs (`COLR` versions 0 and 1) in colour, is enabled by default.
Without this feature, a colour-layer glyph is drawn from its one-colour outline, and a glyph without an outline cannot be drawn.
`color-glyphs` draws with `tiny-skia`, so `tiny-skia` is a dependency while this feature is enabled, even with `svg` turned off.
You can open MOBI (`mobi`), KFX (`kfx`), FB2 (`fb2`), PDF (`pdf`), CB7 (`cb7`), DOCX and the like (`documents`), HTML files and the like (`web`), and Markdown and the like (`markup`) by adding the feature to `features` in `Cargo.toml`, and you can open every format by adding `full`.
If you try to open a format whose feature is not enabled, you get an unsupported-format error (`ErrorKind::Unsupported`) that names the feature.
With the `serde` feature you can save layout settings and positions in a book as JSON or the like, and read them back.
A book's bibliographic facts (`BookInfo`) and highlights (`Highlight`) are saved and read back in the same way, while results such as search hits, notes and reading progress can only be written out.
Run the `library_scan` example with `--features serde` to write the facts of the books it finds to JSON and read them back.
The saved shape may change between versions of the library, but what an earlier version saved can still be read.
If the way the library counts the characters of a book changes, a position number can point somewhere else, so for bookmarks that are kept for a long time an EPUB CFI made with `Book::cfi_for_position` is a better choice.
`cfi`, `notes` and `media_overlay` work without `epub`, so a build with `aozora` and without `epub` still has EPUB CFI.
You can run the checking CLI with `cargo run -p hayate-kumihan-cli -- book.epub page.png`.
The checking CLI enables `full`, so it opens every format.

To typeset HTML or plain text as a single page, call `Engine::layout_html` or `Engine::layout_text` without opening a book.
The returned page belongs to no book, so when you need selection or text positions, make a book and a session as before.

To make a book from the XHTML of chapters or from image pages without opening a file, use `BookBuilder`.
The CSS given to `common_css` applies to every chapter, and a style sheet added with `stylesheet` applies only to the chapters that load its path.

```rust
use hayate_kumihan::{BookBuilder, Engine, LayoutSettings, TocItem};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let chapter = "<html><body><h1 id=\"start\">Start</h1><p>Text.</p></body></html>";
    let book = BookBuilder::new()
        .title("Guide")
        .language("en")
        .common_css("body { line-height: 1.8 }")
        .chapter_html("1.xhtml", chapter)
        .toc_entry(TocItem::new("Start", "1.xhtml#start"))
        .build()?;
    let mut session = Engine::new().session(&book)?;
    let pages = session.layout(&LayoutSettings::default())?.pages;
    println!("{} pages", pages.len());
    Ok(())
}
```

The lines of a laid-out page are read in order with `Page::lines`, and from a point or a position in the book `line_at_point` and `line_of` find a line and `caret_rect` the place to draw a caret.
Inside a ligature such as `fi` the caret stands between the letters, and the character under a point and a selected range are taken letter by letter.
These are for a screen that shows a book: there is nothing for editing text (inserting or deleting characters, or laying out again only the part that changed).

### Updating from an earlier version

The `line-height` of each element now sets the height of its lines, so without a `line_pitch` the line heights and page breaks of books that specify it change.
Set `line_pitch` to keep the earlier spacing.
If you draw the display list yourself, also draw the line around the characters, `Glyph::effects().stroke` (without it, some books have characters with a transparent fill that cannot be seen).
`Fonts::glyph_stroke_image` makes the pixels of the line; a renderer that draws paths traces the outline from `Fonts::glyph_outline` with a line of `stroke.width` with round joins in `stroke.color`, and puts it over or under the fill as `stroke.order` says.
Speech no longer reads the text under `aria-hidden="true"` by default.
To read it, set the new `SpeechOptions::include_aria_hidden` to true.

## Platforms

What CI checks, and how the library is used, differ by platform.

| Platform | Checked in CI | Fonts | Opening a book | Layout threads |
| --- | --- | --- | --- | --- |
| Linux | tests | the fonts of the OS and fonts you add | `open` or `open_bytes` | several |
| Windows, macOS | library tests and the baseline comparison | the fonts of the OS and fonts you add | `open` or `open_bytes` | several |
| `wasm32-unknown-unknown` | type checks, and a trial run in Node that lays out and draws a book | only fonts you add as bytes with `load_user_font_bytes` | `open_bytes` | the calling thread only |
| Android, iOS | type checks only; running is not checked | | | |

Running in a browser is not checked.
A `wasm32-unknown-unknown` module imports `wasm-bindgen` functions through its dependencies, so build it with `wasm-bindgen`, or load it with functions that fail when called.
The language of the OS cannot be read there either, so for a book that is not in Japanese and does not state its language, set it in `default_language` of `LayoutSettings`.
There are no bindings for C, Swift or other languages in 0.2.0.

## Crates

- `hayate-kumihan` (`crates/kumihan`) is the library itself, which opens and typesets books.
- `hayate-kumihan-render-tiny-skia` (`crates/render-tiny-skia`) is a reference renderer that draws display lists with tiny-skia.
  Its public types include types of tiny-skia, so a new major version of tiny-skia is a breaking change of this crate (the pixels can also be read as bytes).
- `hayate-kumihan-cli` (`crates/cli`) is a CLI for checking that turns the typeset result into a PNG, and it is not part of the library.

## Rust version

You need Rust 1.96 or later.

## Safety measures

A book is treated as untrusted input.
To prepare for a crafted book, the library sets limits on the number of zip entries, the number of chapters, the size after extraction, the size of images, the number of typeset elements and so on, and it stops at the limit or returns an error.
At the public entry points it catches panics and turns them into an `ErrorKind::Panicked` error, so they never unwind into the caller.
If your program is built with `panic = "abort"`, panics cannot be caught, so a panic at a public entry point ends the process.
It does not reach out to the network, does not read files outside the book (from SVG, for example), and does not run scripts.
The list of threats and measures is in [crates/kumihan/docs/security.md](crates/kumihan/docs/security.md), and the list of EPUB coverage is in [crates/kumihan/docs/epub-coverage.md](crates/kumihan/docs/epub-coverage.md).

## Development

[CONTRIBUTING.md](CONTRIBUTING.md) covers building from source, the check commands, the layout of the crates, the CI jobs, and how to build the project page (`site/`).
The rules for agents are in [AGENTS.md](AGENTS.md), and the steps for releases and commits are in the [release guide](docs/en/RELEASING.md).

## Contributing

Please report bugs and request features through [Issues](https://github.com/hayatedayon/hayate-kumihan/issues/new).
Information about books that typeset badly is also welcome.
We accept pull requests with code changes from collaborators only.
See [CONTRIBUTING.md](CONTRIBUTING.md) for details.

## License

It is available under the MIT License. The text is in [LICENSE](LICENSE).

`hayate-kumihan` bundles hyphenation patterns for American English; their copyright notice and terms are in [THIRD-PARTY-NOTICES.md](crates/kumihan/THIRD-PARTY-NOTICES.md).

The name, crate names, and logo of Hayate Kumihan are not covered by the MIT License. If you distribute a modified version, change the name, crate names, and logo. If you only use this library as a dependency, you do not need to change anything. See [TRADEMARKS.md](TRADEMARKS.md) for the full terms.
