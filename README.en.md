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

- It typesets vertical and horizontal text, line-breaking rules (kinsoku), ruby, tate-chu-yoko, emphasis dots, multiple columns, tables, flex and grid, MathML and SVG.
- It typesets English words inside vertical text sideways (yokodaoshi).
- It provides the calculations a reading app relies on, such as full-text search, character-position conversion, EPUB CFI, saving bookmarks and markers, and spread and progress calculations.
- `linear="no"` chapters (such as notes) are left out of the book's flow and of search by default. Pass `NonLinear::InFlow` in the `non_linear` field of `LayoutSettings` and `SearchOptions` to put every chapter in the flow, in spine order, and in search.
- It can export an opened book to EPUB, text, CBZ, DOCX, MOBI and PDF, and it can read OPDS catalogs.
- It also ships a reference renderer that draws display lists (tiny-skia) and a CLI for checking.

## Supported formats

- EPUB 2 and 3 (including fixed layout and multiple renditions), and Aozora Bunko text.
  Aozora Bunko text (a `.txt`, or a `.zip` holding one text and its illustrations) is read with the same conversion as Hayate Reader. You can use notes for ruby, headings, indentation, line measure, emphasis dots and rules, tate-chu-yoko, warichu, framed blocks, kaeri-ten and okurigana, gaiji and illustrations.
- MOBI, AZW, AZW3, PRC, PalmDOC PDB, and DRM-free KFX.
- HTML, Markdown, FB2, reStructuredText, Org, AsciiDoc and TeX.
- PDF (text extraction, and drawing of images and vector graphics), RTF, DOCX, ODT and XPS.
- CBZ and CB7 comics.
- Calibre libraries (`metadata.db`).

A book with DRM is rejected with an error, without being decrypted.
CBR and DjVu cannot be opened, and a file of either kind is rejected with an unsupported-format error.
An AVIF image inside an EPUB or another book is read only for its dimensions and is not drawn.

## Usage

This example opens a book, typesets it into pages, and draws one page to a PNG.

```rust
use hayate_kumihan::{Engine, LayoutSettings};
use hayate_kumihan_render_tiny_skia::Renderer;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut engine = Engine::new();
    let book = engine.open_book("book.epub")?;
    println!("{} ({} chapters)", book.title, book.chapters.len());

    let pages = engine.layout(&book, &LayoutSettings::default())?;
    let mut renderer = Renderer::new();
    let pixmap = renderer.render(&pages[0], engine.fonts())?;
    pixmap.save_png("page.png")?;
    Ok(())
}
```

The crates are not published on crates.io yet, so `cargo add` cannot install them.
The library uses the fonts of the OS, and you can add more with `load_user_font_file`.
In an environment with no fonts at all, it skips typesetting and `layout` returns an `ErrorKind::NoFonts` error.
PDF and CB7 come in through Cargo features (`pdf` and `cb7`) that are enabled by default.
If you turn them off with `default-features = false`, the dependencies shrink, and the formats you turned off fail with an unsupported-format error (`ErrorKind::Unsupported`).
You can run the checking CLI with `cargo run -p hayate-kumihan-cli -- book.epub page.png`.

## Crates

- `hayate-kumihan` (`crates/kumihan`) is the library itself, which opens and typesets books.
- `hayate-kumihan-render-tiny-skia` (`crates/render-tiny-skia`) is a reference renderer that draws display lists with tiny-skia.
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

The name, crate names, and logo of Hayate Kumihan are not covered by the MIT License. If you distribute a modified version, change the name, crate names, and logo. If you only use this library as a dependency, you do not need to change anything. See [TRADEMARKS.md](TRADEMARKS.md) for the full terms.
