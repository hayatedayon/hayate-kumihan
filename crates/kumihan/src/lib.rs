//! hayate-kumihan: Japanese typesetting for e-books and documents, without a WebView.
//!
//! Open a book, lay it out into pages of display-list items, and hand
//! the pages to any renderer (see the `hayate-kumihan-render-tiny-skia` crate
//! for a reference renderer). The library owns no window and no CLI.
//!
//! # The way through the crate
//!
//! 1. **Open** a book with [`open`] (a file) or [`open_bytes`] (bytes in
//!    memory and a [`Format`]). To choose a rendition or to lower the limit on
//!    a single-text-file book, use [`OpenOptions::open`] and
//!    [`OpenOptions::open_bytes`]. Opening needs no engine.
//! 2. **Lay it out.** Make a [`BookSession`] of the book with
//!    [`Engine::session`], then call [`BookSession::layout`] (the whole book)
//!    or [`BookSession::layout_chapter`] (one chapter, for a lazy reader).
//!    Both return a [`Layout`] of [`Page`]s, whose [`Item`]s are glyphs,
//!    rectangles and images at positions on the page, and of the
//!    [`LayoutWarning`]s of that call. The session and every page it returns
//!    borrow the fonts the book embeds, and the fonts leave the engine when
//!    the last of them is dropped.
//! 3. **Draw** the pages. This crate does not draw; the
//!    `hayate-kumihan-render-tiny-skia` crate is a reference renderer. A
//!    renderer of your own turns each glyph into an image with
//!    [`Fonts::glyph_image`] (or reads the font file with
//!    [`Fonts::font_data`]) using the [`Fonts`] of the page ([`Page::fonts`]).
//!    The lengths of a page are CSS pixels, whatever the screen is: a screen
//!    with more pixels draws the same page at a **scale**
//!    (`RenderOptions::new(scale)`, [`Fonts::glyph_image`]). The
//!    scale is applied when the page is drawn and nowhere else: do not
//!    multiply the lengths of [`LayoutSettings`] by it, and divide a point of
//!    the screen by it before you ask the page what is there.
//! 4. **Remember where the reader is** with a [`BookPosition`], which does
//!    not depend on the page size or the font size, and save it as an EPUB CFI
//!    ([`cfi`]).
//!
//! ```no_run
//! use hayate_kumihan::{open, Engine, LayoutSettings};
//!
//! let book = open("book.epub").unwrap();
//! println!("{} ({} chapters)", book.title(), book.chapters().len());
//! let engine = Engine::new();
//! let mut session = engine.session(&book).unwrap();
//! let layout = session.layout(&LayoutSettings::default()).unwrap();
//! println!("{} pages", layout.pages.len());
//! ```
//!
//! # Where a type is found
//!
//! The types to start with are at the root of the crate, and so is every type
//! that a field, a variant or a method of one of them names. The rest, and the
//! free functions for one task, are in the module of that task. A renderer
//! takes the drawing types (`Point`, `Transform`, `Gradient` and the like) from
//! [`display`], where their names do not meet those of a drawing library.
//!
//! # Errors
//!
//! Every fallible call returns [`Result`], whose error is [`Error`]: a
//! [`kind`](Error::kind) to branch on and a message for people. A call
//! fails only when it has nothing to return (a book that cannot be read,
//! no font to lay out with, a panic that was caught). When it returns a
//! result that is not complete (part of a chapter left out at a safety limit),
//! the result carries a [`LayoutWarning`] (see [`Layout::warnings`]). A malformed book, or a
//! bug in this crate, does not unwind into your program.
//!
//! A renderer outside this crate that wants to report failure in the same
//! way builds an [`Error`] with [`Error::new`].
//!
//! What a call does with something that is not in the book:
//!
//! - A call that looks something up (a page, the sentences of a chapter, the
//!   text of a range) or only computes a rectangle
//!   ([`Book::fixed_layout_width_placement`]) answers with `None` or an empty
//!   result when the chapter or page number given to it is not one of the
//!   book's.
//! - A call that lays out a chapter, or makes its CFI, gives
//!   [`ErrorKind::InvalidInput`] for a chapter number that is not one. So do
//!   the calls that read or lay out one page of a fixed-layout book
//!   ([`Book::page_thumbnail_png`], [`Book::fixed_layout_single_page`],
//!   [`BookSession::fixed_layout_single_page_typeset`],
//!   [`BookSession::fixed_layout_page_typeset`]) for a page number that is not
//!   one, and those that fit a page into a viewport for a viewport that is not
//!   positive.
//! - A value past either end of what it measures, such as a fraction of the
//!   book below 0 or above 1, or a range that runs past the end of a chapter,
//!   is brought to that end.
//! - A CFI or a regular expression that cannot be read is an error. So is a CFI
//!   that names a chapter or a place the book does not have
//!   ([`ErrorKind::NotFound`]).
//!
//! # Features
//!
//! Each format has a Cargo feature that puts its parser in the build. The
//! default is `epub`, `aozora` (Aozora Bunko and plain text, and the kind of a
//! `.zip`), `comic` (CBZ and CBT), `svg` and `regex`. The rest are off until you
//! ask for them, and `full` turns on all of them:
//!
//! - `cb7`: comic archives in 7z (the `sevenz-rust2` crate); it turns on `comic`.
//! - `pdf`: PDF (the `lopdf` crate).
//! - `mobi`: MOBI, AZW, PRC and PDB.
//! - `kfx`: KFX.
//! - `fb2`: FB2 and FBZ.
//! - `documents`: DOCX, ODT, RTF and XPS.
//! - `web`: HTML files, MHTML, WARC and WebPub.
//! - `markup`: Markdown, reStructuredText, Org, AsciiDoc and TeX.
//! - `complex-scripts`: Thai, Lao, Khmer and Burmese lines break at the word boundaries of a
//!   dictionary (the `icu_segmenter` crate) instead of between any two grapheme clusters.
//!
//! `svg` draws SVG images and the SVG in a chapter (the `resvg` crate), and
//! `regex` searches with regular expressions (the `regex` crate). The modules `cfi`, `notes` and
//! `media_overlay` work without `epub`, so a build with `aozora` and without `epub`
//! still has EPUB CFI.
//!
//! With a feature off, `Format` still has its variant and the functions still
//! exist: opening such a file is an [`ErrorKind::Unsupported`] error that names
//! the feature, drawing an SVG leaves it out, and a regular-expression search
//! returns [`ErrorKind::InvalidRegex`].
//!
//! # Threads
//!
//! Everything public is `Send + Sync`, except [`LayoutControl`]: its progress
//! function is called on the thread that called the layout method and need not
//! be `Send`. [`BookSession`] lays out with `&mut self`, so one thread uses it at
//! a time; [`Fonts`] is a shared handle (clone it),
//! so a renderer can draw pages on another thread. The fonts are behind one
//! lock, and a chapter that is laid out on the thread that called holds it for
//! the whole chapter: a glyph is not drawn while another thread lays out such a
//! chapter, and dropping the last page or session of a book waits for the
//! chapters that other sessions are laying out that way at that moment. The
//! chapters that the worker threads of a whole-book layout lay out use font
//! systems of their own and do not hold it (see [`Fonts`]).
//! A wasm target that cannot start threads lays out on the thread that called,
//! whatever the number of threads asked for.
//!
//! # Platforms
//!
//! | Target | Checked in CI | Fonts | Opening a book | Layout threads |
//! | --- | --- | --- | --- | --- |
//! | Linux | the tests | system fonts and fonts you load | [`open`] or [`open_bytes`] | several |
//! | Windows, macOS | the library tests and the baseline comparison | system fonts and fonts you load | [`open`] or [`open_bytes`] | several |
//! | `wasm32-unknown-unknown` | type checks, and a book laid out and drawn in Node | only the fonts you load as bytes ([`Engine::load_user_font_bytes`]) | [`open_bytes`] | the calling thread |
//! | Android, iOS | type checks only; running is not checked | | | |
//!
//! Running in a browser is not checked. On `wasm32-unknown-unknown` the
//! dependency tree asks the host for a few `wasm-bindgen` functions: build with
//! `wasm-bindgen`, or give the module functions that fail when called (the CI
//! run does that, and none of them is called on its path). The language of the
//! operating system is not known there, so set
//! [`LayoutSettings::default_language`] for text that is not Japanese.
//!
//! 0.2.0 has no bindings for C, Swift or other languages.

#![warn(missing_docs)]
// `unsafe` は、システムの字体のファイルを写す 1 つの関数（`fonts/system.rs` の `map_font_file`）だけ。
#![deny(unsafe_code)]
#![warn(clippy::exhaustive_structs, clippy::exhaustive_enums)]
// 形式や機能の feature を一部だけ有効にしたビルドでは、無効な feature の形式だけが使う部品は
// 使われないまま残る。使われない部品の検査は、全部を有効にした（`full`）ビルドで行う。
#![cfg_attr(not(feature = "full"), allow(dead_code, unused_imports))]

// Items that need the `zip` crate, which only the formats kept in a ZIP bring in.
macro_rules! cfg_zip {
    ($($item:item)*) => {
        $(
            #[cfg(any(
                feature = "epub",
                feature = "comic",
                feature = "aozora",
                feature = "kfx",
                feature = "fb2",
                feature = "documents",
                feature = "web"
            ))]
            $item
        )*
    };
}

// Items that need the `quick-xml` crate, which only the formats written in XML bring in.
macro_rules! cfg_xml {
    ($($item:item)*) => {
        $(
            #[cfg(any(
                feature = "epub",
                feature = "comic",
                feature = "aozora",
                feature = "fb2",
                feature = "documents"
            ))]
            $item
        )*
    };
}

mod anchor_table;
#[cfg(feature = "aozora")]
mod aozora;
pub mod assist;
#[cfg(test)]
mod attribute_tests;
#[cfg(test)]
mod blank_line_tests;
#[cfg(test)]
mod blank_range_tests;
pub mod book;
#[cfg(test)]
mod book_builder_tests;
#[cfg(all(test, any(feature = "epub", feature = "comic")))]
mod book_info_field_tests;
#[cfg(test)]
mod box_paint_tests;
#[cfg(test)]
mod break_style_tests;
pub mod cache;
mod cancel;
pub mod cfi;
mod chapter_cache;
mod chapter_fonts;
mod color;
#[cfg(feature = "comic")]
mod comic;
#[cfg(test)]
mod complex_script_tests;
pub mod contents;
mod control;
pub mod cover;
mod css;
mod data_url;
#[cfg(test)]
mod decoration_gap_tests;
// 使う形式の feature を外すと、呼ぶ所が無くなる。
#[cfg_attr(not(all(feature = "epub", feature = "web")), allow(dead_code))]
mod direction;
pub mod display;
#[cfg(feature = "documents")]
mod documents;
#[cfg(test)]
mod emphasis_tests;
#[cfg(feature = "epub")]
mod epub;
mod error;
mod explain;
#[cfg(test)]
mod explain_tests;
mod fingerprint;
pub mod fixed_layout;
#[cfg(feature = "epub")]
mod fixed_links;
mod font_order;
#[cfg(test)]
mod font_size_tests;
pub mod fonts;
pub mod formats;
pub mod glyph_paint;
#[cfg(test)]
mod glyph_position_tests;
#[cfg(test)]
mod heading_break_tests;
mod html;
#[cfg(test)]
mod hyphenation_api_tests;
mod image;
#[cfg(test)]
mod image_max_size_tests;
mod info;
#[cfg(test)]
mod justify_default_tests;
#[cfg(test)]
mod justify_fill_tests;
#[cfg(feature = "kfx")]
mod kfx;
#[cfg(test)]
mod kinsoku_table_tests;
mod latin_book;
mod layout;
#[cfg(test)]
mod lazy_hyphen_tests;
mod ligature;
#[cfg(test)]
mod ligature_tests;
#[cfg(test)]
mod line_height_tests;
#[cfg(test)]
mod line_rows_tests;
#[cfg(test)]
mod link_list_tests;
mod location;
#[cfg(test)]
mod long_attribute_tests;
#[cfg(test)]
mod mark_position_tests;
#[cfg(test)]
mod math_lines_tests;
pub mod media_overlay;
#[cfg(test)]
mod missing_glyph_tests;
#[cfg(feature = "mobi")]
mod mobi;
pub mod notes;
#[cfg(test)]
mod open_cancel_tests;
#[cfg(test)]
mod open_reader_tests;
#[cfg(all(test, feature = "epub"))]
mod open_warnings_tests;
#[cfg(test)]
mod orientation_tests;
mod overlay_data;
#[cfg(feature = "epub")]
mod package;
mod pagination;
#[cfg(feature = "pdf")]
mod pdf;
#[cfg(feature = "pdf")]
mod pdf_parse;
#[cfg(feature = "pdf")]
mod pdf_tail;
#[cfg(test)]
mod percent_box_tests;
#[cfg(all(test, feature = "epub"))]
mod picture_chapter_tests;
#[cfg(test)]
mod positioned_tests;
#[cfg(test)]
mod pre_newline_tests;
#[cfg(test)]
mod pre_wrap_tests;
pub mod reading;
mod resource;
#[cfg(test)]
mod root_element_tests;
#[cfg(all(test, feature = "epub"))]
mod rtl_spread_tests;
#[cfg(test)]
mod ruby_overhang_tests;
pub mod search;
#[cfg(all(test, feature = "serde"))]
mod serde_results_tests;
#[cfg(feature = "serde")]
mod serde_shapes;
mod session;
#[cfg(test)]
mod settings_tests;
mod sheet_cache;
pub mod speech;
mod stats;
#[cfg(feature = "serde")]
mod stored;
#[cfg(test)]
mod table_tests;
#[cfg(test)]
mod test_chapters;
#[cfg(test)]
mod test_faces;
#[cfg(test)]
mod test_scaling;
mod text_map;
#[cfg(test)]
mod test_scaling_check {
    use std::time::Duration;

    /// 道具の判定を確かめるテストなので、実際の時間は測らず、大きさ `n` に対して `n * n` ナノ秒かかったことにする（2 乗の処理）。
    /// 実時間で測ると、小さい方の測定が 1 回邪魔されただけで、線形の処理が落ちたり、2 乗の処理が通ったりする。
    fn quadratic(n: usize) -> Duration {
        Duration::from_nanos((n * n) as u64)
    }

    /// 大きさ `n` に対して `n * 400` ナノ秒かかったことにする（線形の処理）。
    fn linear(n: usize) -> Duration {
        Duration::from_nanos(n as u64 * 400)
    }

    #[test]
    #[should_panic(expected = "2 乗に近い増え方をしている")]
    fn a_quadratic_function_fails() {
        crate::test_scaling::assert_not_quadratic("2 乗の処理", 600, quadratic);
    }

    #[test]
    fn a_linear_function_passes() {
        crate::test_scaling::assert_not_quadratic("線形の処理", 20_000, linear);
    }

    /// 1 回目の小さい方だけが邪魔されると、2 乗の処理の比が上限を下回る。それだけでは通さない。
    #[test]
    #[should_panic(expected = "2 乗に近い増え方をしている")]
    fn a_quadratic_function_fails_even_if_the_first_small_runs_were_slowed() {
        let mut calls = 0;
        crate::test_scaling::assert_not_quadratic("初めだけ遅い 2 乗の処理", 600, |n| {
            calls += 1;
            // 初めの回の小さい方は、大きい方より前に呼ばれる。
            if calls <= crate::test_scaling::SIZE_FACTOR {
                quadratic(n) * 5 / 2
            } else {
                quadratic(n)
            }
        });
    }

    /// 混んだマシンで 1 回が長く経っても、決めた回数は測り直す。
    #[test]
    fn measuring_again_is_not_cut_short_by_the_elapsed_time() {
        use crate::test_scaling::keep_measuring;
        let secs = Duration::from_secs;
        assert!(keep_measuring(3, secs(5), secs(60), secs(1)));
        assert!(keep_measuring(9, secs(30), secs(120), secs(1)));
        assert!(!keep_measuring(10, secs(30), secs(120), secs(1)));
        assert!(keep_measuring(10, secs(5), secs(120), secs(1)));
        assert!(!keep_measuring(3, secs(5), secs(180), secs(1)));
        assert!(keep_measuring(2, secs(24), secs(24), secs(10)));
        assert!(!keep_measuring(3, secs(36), secs(36), secs(10)));
    }

    /// 大きい方が 10 秒を超える回が 1 回だけ外れても、それ 1 回では落とさずに測り直す。
    #[test]
    fn one_slow_round_of_a_long_measurement_is_measured_again() {
        let mut calls = 0;
        crate::test_scaling::assert_not_quadratic(
            "1 回目だけ遅い長い線形の処理",
            600,
            |n| {
                calls += 1;
                let secs = Duration::from_secs;
                // 1 回の測りは、小さい方を SIZE_FACTOR 回と、大きい方を 1 回。
                match (calls <= crate::test_scaling::SIZE_FACTOR + 1, n) {
                    (true, 600) => secs(2),
                    (true, _) => secs(20),
                    (false, 600) => secs(2),
                    (false, _) => secs(8),
                }
            },
        );
    }

    /// 長い測定の 2 乗の処理は、測り直しを数回でやめて落とす。何分も掛けない。
    #[test]
    #[should_panic(expected = "3 回測った")]
    fn a_long_quadratic_measurement_stops_after_a_few_rounds() {
        crate::test_scaling::assert_not_quadratic("長い 2 乗の処理", 600, |n| {
            Duration::from_secs(if n == 600 { 1 } else { 16 })
        });
    }

    /// ほかの処理で混んだマシンの模型。50 ミリ秒ごとの初めの 10 ミリ秒だけ CPU を 1 つ使え、
    /// 残りの 40 ミリ秒は 4 分の 1 の速さでしか進まない。`work` だけの CPU 時間がかかる処理の、経った時間を返す。
    /// 時計は測った分だけ進むので、実際の時間には頼らない。
    fn busy_machine() -> impl FnMut(Duration) -> Duration {
        const PERIOD: u64 = 50_000;
        const QUIET: u64 = 10_000;
        const SHARE: u64 = 4;
        // 単位はマイクロ秒。
        let mut clock = 0u64;
        move |work: Duration| {
            let start = clock;
            let mut left = work.as_micros() as u64;
            while left > 0 {
                let phase = clock % PERIOD;
                let (end, slow) = if phase < QUIET {
                    (QUIET, 1)
                } else {
                    (PERIOD, SHARE)
                };
                let done = left.min((end - phase) / slow);
                if done == 0 {
                    clock += end - phase;
                    continue;
                }
                left -= done;
                clock += done * slow;
            }
            Duration::from_micros(clock - start)
        }
    }

    /// Linux と Android の時計は CPU 時間なので、止まっていた時間を数えない。CPU 時間を記録しないカーネルでは確かめない。
    #[cfg(any(target_os = "linux", target_os = "android"))]
    #[test]
    fn the_stopwatch_does_not_count_waiting() {
        let recorded = std::fs::read_to_string("/proc/thread-self/schedstat")
            .is_ok_and(|stat| !stat.starts_with("0 "));
        if !recorded {
            eprintln!("このカーネルは CPU 時間を記録しないので、確かめない");
            return;
        }
        let stopwatch = crate::test_scaling::Stopwatch::start();
        std::thread::sleep(Duration::from_millis(200));
        let took = stopwatch.elapsed();
        assert!(took < Duration::from_millis(100), "{took:?}");
    }

    /// CPU を使っていた時間は数える。
    /// 混んでいると、決まった経過時間の中ではほとんど動けないので、時計が進むまで計算を続ける。
    #[test]
    fn the_stopwatch_counts_the_time_spent_computing() {
        let wall = std::time::Instant::now();
        let stopwatch = crate::test_scaling::Stopwatch::start();
        let took = loop {
            for i in 0..1_000_000u32 {
                std::hint::black_box(i);
            }
            let took = stopwatch.elapsed();
            if took >= Duration::from_millis(5) {
                break took;
            }
            assert!(
                wall.elapsed() < Duration::from_secs(60),
                "計算を続けても時計が進まない: {took:?}"
            );
        };
        // `wall` は測った区間を含むので、混んでいるほど長くなる。
        // 足す分は、カーネルが値を進める間隔で CPU 時間が長く見える分。
        assert!(
            took <= wall.elapsed() + Duration::from_millis(10),
            "{took:?}"
        );
    }

    #[test]
    fn a_clock_that_does_not_advance_is_replaced_by_the_elapsed_time() {
        use crate::test_scaling::measured;
        let at = Duration::from_secs(1);
        let ms = Duration::from_millis;
        assert_eq!(measured(Some((at, at)), ms(5)), ms(5));
        assert_eq!(measured(Some((at, at + ms(2))), ms(5)), ms(2));
        assert_eq!(measured(None, ms(5)), ms(5));
    }

    #[test]
    #[should_panic(expected = "測定が短すぎて確かめられない")]
    fn a_measurement_too_short_to_compare_fails() {
        crate::test_scaling::assert_not_quadratic("0 秒の処理", 600, |_| Duration::ZERO);
    }

    #[test]
    #[should_panic(expected = "測定が短すぎて確かめられない")]
    fn a_target_too_short_to_compare_fails() {
        crate::test_scaling::assert_within_factor(
            "0 秒の処理と物差し",
            8.0,
            || Duration::ZERO,
            || Duration::ZERO,
        );
    }

    /// 速くて 1 回目の大きさでは短すぎる線形の処理は、大きくして測り直して通る。
    #[test]
    fn a_linear_function_too_short_at_first_is_measured_larger() {
        crate::test_scaling::assert_not_quadratic("短すぎる線形の処理", 100, linear);
    }

    /// 小さいうちは線形の部分に隠れる 2 乗の処理は、短すぎる大きさの比では決めず、大きくして測って落とす。
    #[test]
    #[should_panic(expected = "2 乗に近い増え方をしている")]
    fn a_quadratic_function_too_short_at_first_fails_when_measured_larger() {
        crate::test_scaling::assert_not_quadratic("短すぎる 2 乗の処理", 100, |n| {
            linear(n) + quadratic(n)
        });
    }

    /// 速くて 1 回では短すぎる処理は、まとめて呼ぶ回数を増やして比べる。
    #[test]
    fn a_target_too_short_at_first_is_called_more_times() {
        crate::test_scaling::assert_within_factor(
            "短すぎる処理と物差し",
            4.0,
            || Duration::from_micros(200),
            || Duration::from_micros(100),
        );
    }

    #[test]
    #[should_panic(expected = "平らな入力の")]
    fn a_slow_target_too_short_at_first_still_fails() {
        crate::test_scaling::assert_within_factor(
            "短すぎる遅い処理と物差し",
            4.0,
            || Duration::from_micros(200),
            || Duration::from_micros(10),
        );
    }

    /// 短い測定だけが空いた時間に収まるマシンでも、線形の処理は通る。
    #[test]
    fn a_linear_function_passes_on_a_busy_machine() {
        let mut machine = busy_machine();
        crate::test_scaling::assert_not_quadratic(
            "混んだマシンの線形の処理",
            20_000,
            |n| machine(linear(n)),
        );
    }

    #[test]
    #[should_panic(expected = "2 乗に近い増え方をしている")]
    fn a_quadratic_function_fails_on_a_busy_machine() {
        let mut machine = busy_machine();
        crate::test_scaling::assert_not_quadratic(
            "混んだマシンの 2 乗の処理",
            4_000,
            |n| machine(quadratic(n)),
        );
    }

    /// 物差しが短くても、比べる処理と同じ長さにわたって測るので、混み方の違いが比に出ない。
    #[test]
    fn a_short_baseline_is_measured_as_long_as_the_target() {
        let machine = std::cell::RefCell::new(busy_machine());
        crate::test_scaling::assert_within_factor(
            "混んだマシンの、8 倍の仕事",
            10.0,
            || machine.borrow_mut()(Duration::from_millis(64)),
            || machine.borrow_mut()(Duration::from_millis(8)),
        );
    }
}
#[cfg(test)]
mod heading_table_tests;
#[cfg(test)]
mod hidden_tests;
#[cfg(test)]
mod html_light_tests;
#[cfg(test)]
mod html_object_tests;
#[cfg(test)]
mod html_relations_tests;
#[cfg(test)]
mod html_structure_tests;
#[cfg(test)]
mod html_test_inputs;
#[cfg(test)]
mod ruby_end_tag_tests;
#[cfg(test)]
mod ruby_space_tests;
#[cfg(test)]
mod source_newline_tests;
#[cfg(test)]
mod table_cell_block_tests;
#[cfg(test)]
mod table_whitespace_tests;
#[cfg(test)]
mod test_vectors;
mod text_decode;
#[cfg(test)]
mod text_float_tests;
#[cfg(test)]
mod text_indent_tests;
#[cfg(all(test, feature = "epub"))]
mod toc_table_tests;
#[cfg(test)]
mod vertical_space_tests;
mod whitespace;
#[cfg(test)]
mod wide_keyword_tests;
#[cfg(test)]
mod word_join_tests;
#[cfg(all(
    test,
    any(
        feature = "epub",
        feature = "comic",
        feature = "fb2",
        feature = "documents"
    )
))]
mod xml_reference_tests;
cfg_xml! {
    mod xml_text;
}

// The names a program needs first, and every type that a field or a method of
// one of them names (`tools/public-api.sh` fails when one is missing). Everything
// else is reached through its module (`hayate_kumihan::reading::spread_layout`, ...).
pub use assist::{
    A11yCell, A11yDirection, A11yLineRun, A11yMediaSource, A11yNode, A11yNodeId, A11yOptions,
    A11yRole, A11ySetPosition, A11yStyles, A11yTable, A11yText, A11yTextUnit, A11yTree,
    DictionaryLookup, HitContext, RubyReading,
};
pub use book::{
    Book, BookBuilder, BookWarning, BookWarningKind, Chapter, ChapterSpec, FractionPosition,
    LinkAction, Metadata, NonLinear, OpenOptions, TocEntry, TocItem,
};
pub use cfi::{CfiMatch, CfiResolution, ChapterCfi};
pub use color::Color;
pub use contents::{BookLink, BookStats, ChapterImage, ChapterStats, ImageSource, LinkKind};
pub use cover::CoverImage;
pub(crate) use display::DisplayItem;
#[cfg(test)]
pub(crate) use display::GlyphPlacement;
pub use display::{
    EncodedImage, Glyph, GlyphRun, GroupEffects, ImageHandle, ImagePlacement, Item, Items, Layer,
    LineBox, LinkArea, Page, Rect, RectPlacement, RectView, SelfContainedSvg,
};
pub use error::{Error, ErrorKind, Result};
pub use explain::{
    ElementStep, ExplainOptions, ExplainTarget, IgnoredReason, PropertyTrace, StyleDeclaration,
    StyleExplanation, StyleOrigin,
};
pub use fingerprint::BookFingerprint;
pub use fonts::{
    FaceInfo, FaceSource, FontData, FontId, FontWeight, Fonts, GlyphError, GlyphFlags, GlyphImage,
    GlyphImageKind, GlyphOutline, LayoutEnvironmentKey, PathCommand,
};
pub use formats::Format;
pub use glyph_paint::{GlyphPaint, GlyphPaintStep};
pub use info::{
    open_info, open_info_reader, opf_info, BookInfo, BookNavigation, ChapterInfo, Protection,
    BOOK_INFO_FORMAT,
};
pub use layout::hyphenate::HyphenationPatterns;

// Named by the types above. They can be written from the root, but the front
// page lists them apart, so that the types to start with stand out.
#[doc(no_inline)]
pub use book::{
    AccessibilityMetadata, Cover, Creator, FixedLayoutImage, FixedLayoutPage, GuideEntry,
    ImageInfo, MediaOverlay, OverlayClip, OverlayStructure, PageProgressionDirection,
    PageSpreadSide, PublicationRendition, Rendition, RenditionSpread,
};
#[doc(no_inline)]
pub use cache::{CacheError, StaleReason};
#[doc(hidden)]
pub use display::PageTurn;
#[doc(no_inline)]
pub use display::{
    BlendMode, ClipCoord, ClipPath, DecodedImage, DisplayEffects, FilterFn, FlowDirection,
    GlyphMut, GlyphOrientation, GlyphRole, Gradient, GradientKind, ImageId, ImageRendering,
    ItemMut, LeftOutImage, LinkTarget, PageFlow, PaintTile, PixelFormat, Point, Shadow, Size,
    StrokeOrder, TextStroke, Transform,
};
#[doc(no_inline)]
pub use fixed_layout::{FixedPageLayout, FixedSpread, FixedSpreadOptions};
#[doc(no_inline)]
pub use glyph_paint::{
    ColorStop, GlyphBrush, GlyphComposite, GlyphPaintFeatures, GradientSpread, LinearBrush,
    PaintColor, PorterDuff, RadialBrush, SweepBrush,
};
#[doc(no_inline)]
pub use reading::{
    DictionaryContext, PageLabel, PageLabelSource, PagePlacement, PageProgress, ReadingProgress,
};
#[doc(no_inline)]
pub use speech::{
    RubyHandling, SpeechOptions, SpeechSegment, SpeechSegments, Ssml, SsmlMark, SsmlOptions,
};

/// Open a book from a file. The format is chosen by the extension of `path`
/// ([`Format::from_path`]); an extension that is not known is an
/// [`ErrorKind::Unsupported`] error. A zip is told apart by what it holds, so
/// an EPUB renamed `.zip` still opens as an EPUB.
///
/// The failure of a malformed book is an [`Error`]; it never panics. To choose a
/// rendition of an EPUB or lower the limit on a single-text-file book, use
/// [`OpenOptions::open`].
pub fn open(path: impl AsRef<Path>) -> Result<Book> {
    OpenOptions::default().open(path)
}

/// Open a book held in memory, for hosts that get the bytes from somewhere
/// other than a file (a download, an archive, a test). The caller names the
/// [`Format`], because bytes have no extension to read it from.
///
/// The size limit for a book written as a single text file (Aozora Bunko text,
/// HTML, Markdown and the like) is 32 MiB; [`OpenOptions::max_text_bytes`] can
/// lower it. See [`OpenOptions::open_bytes`].
///
/// The book keeps none of `bytes`, so they can be dropped once this returns.
/// While it opens, the bytes and the book are both in memory. Where memory is
/// short, [`open_reader`] over a file, or over other storage that can be read
/// synchronously (it takes [`Read`](std::io::Read) and
/// [`Seek`](std::io::Seek)), does not need the whole file at once for EPUB, CBZ
/// and CB7; the other formats are read into memory first. The opened book
/// holds its chapters and images either way.
pub fn open_bytes(bytes: &[u8], format: Format) -> Result<Book> {
    OpenOptions::default().open_bytes(bytes, format)
}

/// Open a book from a reader of the given [`Format`]. See
/// [`OpenOptions::open_reader`].
pub fn open_reader<R: std::io::Read + std::io::Seek + Send + 'static>(
    reader: R,
    format: Format,
) -> Result<Book> {
    OpenOptions::default().open_reader(reader, format)
}
pub use control::{CancelToken, LayoutControl, Progress};
pub use location::{
    AnchorMatch, AnchoredPosition, BookPosition, BookRange, ChapterRange, ChapterRanges,
    CharOffset, TextRange, VALUE_FORMAT,
};
pub use notes::{
    Footnote, FootnoteList, NoteKind, NoteReference, NoteReferenceList, PreparedLinks,
};
pub use pagination::Pagination;
pub use resource::ResourceReader;
pub use search::{
    HitVisibility, SearchHit, SearchOptions, SearchResults, SearchSummary, UnreadChapter,
};
pub use session::{BookSession, ChapterPages, Layout, PageLayout, Paginated};
pub use stats::EngineStats;
/// fuzz の的の入口。fuzz のビルドのほかには無い。
#[cfg(fuzzing)]
#[doc(hidden)]
pub fn fuzz_hyphenation(data: &[u8]) {
    layout::hyphenate::fuzz(data);
}

// Names the crate's own modules reach as `crate::Name`.
#[allow(unused_imports)]
use {
    css::{
        AlignItems, Clear, ComputedStyle, Display, FlexDirection, Float, FontFace, JustifyContent,
        LineHeight, ResolveContext, StyleSheet, TextAlign, TrackSize,
    },
    display::ImageMeta,
    formats::list_epub_renditions,
    html::{
        chapter_plain_text, parse_chapter, Block, ElemRef, Inline, InlineContext, ParsedChapter,
        SemanticEntry,
    },
    text_decode::decode_text_bytes,
};

use std::collections::BTreeMap;
use std::path::Path;

/// Writing direction. `None` in [`LayoutSettings`] follows the book.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "kebab-case")
)]
#[allow(
    clippy::exhaustive_enums,
    reason = "there are only two writing directions"
)]
pub enum WritingMode {
    /// Vertical writing: lines run top to bottom, from right to left.
    Vertical,
    /// Horizontal writing: lines run left to right, from top to bottom.
    Horizontal,
}

/// What a [`line_pitch`](LayoutSettings::line_pitch) does to the `line-height`
/// of the book, for [`LayoutSettings::line_pitch_mode`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "kebab-case")
)]
#[non_exhaustive]
pub enum LinePitchMode {
    /// Every line takes `line_pitch`, and the `line-height` of elements is not
    /// read.
    #[default]
    Override,
    /// `line_pitch` stands in for the `line-height` of the `body` element, and
    /// the `line-height` of each element is scaled by the same factor. An
    /// element without one takes `line_pitch`.
    Base,
}

/// Where the engine may hyphenate a word, set in
/// [`LayoutSettings::hyphenation`].
///
/// The CSS `hyphens` property of the book applies under every value: `none`
/// never hyphenates, not even at a soft hyphen (U+00AD), and `manual` hyphenates
/// only at the soft hyphens of the book.
///
/// Automatic hyphenation uses the patterns of the word's language: the bundled
/// ones for American English (the `hyphenation-en` feature) and the ones loaded
/// with [`Engine::set_hyphenation`]. The language of a word is the nearest
/// `lang` of its elements, else the language of the book, else
/// [`default_language`](LayoutSettings::default_language), and an ASCII word in
/// Japanese, Chinese or Korean text is treated as English. Words of a language
/// with no patterns, and words of no stated language, are not hyphenated
/// automatically.
/// An element with `lang=""` or `und` has no stated language. A word that
/// several elements or small capitals split is looked up as a whole, and the
/// minimum width of a table column counts the pieces the word can be split
/// into.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "kebab-case")
)]
#[non_exhaustive]
pub enum Hyphenation {
    /// Follows the CSS of the book, and hyphenates automatically where the CSS
    /// says nothing.
    #[default]
    Auto,
    /// Follows the CSS of the book, and does not hyphenate automatically where
    /// the CSS says nothing (the initial value of CSS is `manual`).
    FollowCss,
    /// Never hyphenates automatically, not even where the CSS says `auto`. Soft
    /// hyphens in the book still apply.
    Off,
}

/// How [`BookSession::layout_chapter_scroll`] arranges a
/// chapter for scrolling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum ScrollMode {
    /// One continuous strip along the flow axis: vertical
    /// writing grows leftward (scroll horizontally), horizontal
    /// writing grows downward.
    #[default]
    Flow,
    /// Page-sized bands stacked downward in reading order, so
    /// even vertical writing scrolls vertically. Each band is
    /// one normal page; the seam between bands is a page break.
    Stacked,
}

/// The generic families of CSS whose fonts
/// [`LayoutSettings::generic_families`] chooses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "kebab-case")
)]
#[non_exhaustive]
pub enum GenericFamily {
    /// `serif`. It is the generic serif family, which is not the Mincho of the
    /// body text of Japanese, Chinese and Korean books (see
    /// [`LayoutSettings::generic_families`]).
    Serif,
    /// `sans-serif`.
    SansSerif,
    /// `monospace`.
    Monospace,
    /// `cursive`.
    Cursive,
    /// `fantasy`.
    Fantasy,
    /// `math`: the font of formulas. Text outside formulas treats it as a
    /// family that is not installed. `math` written in
    /// [`LayoutSettings::font_family`] is not this generic; it is read as the
    /// name of a family.
    Math,
}

// `generics[generic as usize]` は `ALL` の並びが列挙の並びと同じことに頼る。
const _: () = {
    let mut i = 0;
    while i < GenericFamily::ALL.len() {
        assert!(GenericFamily::ALL[i] as usize == i);
        i += 1;
    }
};

// 別のスレッドへ渡して使える型。欄を足して失わないように、コンパイル時に確かめる。
const _: () = {
    const fn send_sync<T: Send + Sync>() {}
    send_sync::<Book>();
    send_sync::<BookSession>();
    send_sync::<Engine>();
    send_sync::<Fonts>();
    send_sync::<Page>();
    send_sync::<Layout>();
    send_sync::<Pagination>();
    send_sync::<LayoutSettings>();
    send_sync::<CancelToken>();
    send_sync::<Error>();
};

impl GenericFamily {
    /// All of them, in the order of the variants.
    pub(crate) const ALL: [GenericFamily; 6] = [
        GenericFamily::Serif,
        GenericFamily::SansSerif,
        GenericFamily::Monospace,
        GenericFamily::Cursive,
        GenericFamily::Fantasy,
        GenericFamily::Math,
    ];
}

/// Which colour scheme of the book and of
/// [`LayoutSettings::user_css`] is used, set in
/// [`LayoutSettings::color_scheme`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "kebab-case")
)]
#[non_exhaustive]
pub enum ColorScheme {
    /// The colours a book gives for a light screen.
    #[default]
    Light,
    /// The colours a book gives for a dark screen.
    Dark,
}

/// The side of a page in a two-page view
/// ([`LayoutSettings::first_page_side`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "kebab-case")
)]
#[non_exhaustive]
pub enum PageSide {
    /// The left page.
    Left,
    /// The right page.
    Right,
}

/// Layout parameters.
///
/// A length is in page units, and one page unit is one CSS pixel: a font size
/// of 21 is what `font-size: 21px` means in a book's style sheet, and the
/// default page, 600 x 800, is the size of a small e-reader screen. The
/// settings describe the page, not the screen it is shown on. A screen that
/// has more pixels than that **does not change these numbers**: the page is
/// laid out once, and the renderer multiplies it by a scale when it draws (see
/// `Renderer::render` in `hayate-kumihan-render-tiny-skia`, and
/// [`Fonts::glyph_image`]). Do not multiply a length here by the scale as
/// well; the page would be laid out for a larger screen and then drawn larger
/// again, and the page breaks would change with the screen.
///
/// The default is a page of 600 x 800 with a font size of 21 and no margin of
/// its own: a side takes the margin the book's `@page` gives it, and 45 where
/// the book gives none. 600 x 800, 21 and 45 are half of each length of the
/// earlier default (1200 x 1600, 42 and 90), so the proportions of the page and
/// the number of characters in a line stay the same.
///
/// The numbers must be laid out as they are or be brought into a range: a
/// number that is not a number, or a size that is not above zero, is an
/// [`ErrorKind::InvalidInput`] error from every layout method of
/// [`BookSession`], and a number outside its range is laid out as the nearest
/// value of the range. [`LayoutSettings::validate`] checks the settings
/// without laying anything out, and lists the ranges.
///
/// # Margins and the page box
///
/// The margin of each side is the first of these that is set:
///
/// 1. its own field, such as [`margin_left`](LayoutSettings::margin_left);
/// 2. [`margin`](LayoutSettings::margin);
/// 3. the margin of that side in the book's `@page` rule, when it is above 0;
/// 4. 45.
///
/// A margin from the settings or `@page` is at most a third of the page in
/// its direction. What
/// [`max_line_length`](LayoutSettings::max_line_length) adds comes on top of
/// that, so the line is never longer than it.
///
/// So an application that wants its own margins everywhere sets `margin`, and
/// one that follows the book leaves it `None`. In `@page`, a percentage is of
/// the page width on the left and right and of the page height on the top and
/// bottom, whatever the writing mode, and `em` is the font size. A scroll
/// ([`BookSession::layout_chapter_scroll`]) reads them against the settings'
/// page, not against the long strip it sets the text on, and leaves the same
/// margins at its ends.
///
/// # Named pages and page pseudo-classes
///
/// The `page` property names the pages of a box. Where the name changes, a new
/// page starts, and `@page name` gives its margins. The name is not read inside
/// a table, a multi-column, flex or grid box, a float or a positioned box.
///
/// `@page :first` is the first page of a chapter document; a chapter that is a
/// later part of a document this library split into several has no first page.
/// `:left` and `:right` are read only with
/// [`first_page_side`](LayoutSettings::first_page_side), and `:blank` is not
/// read. Rules that match the same page combine side by side, the more
/// specific one winning: `name:first`, `name`, `:first`, `:left` and `:right`,
/// then `@page`.
///
/// A line keeps one length through the pages of one name, so that a paragraph
/// can continue onto the next page. With
/// [`first_page_side`](LayoutSettings::first_page_side), that length fits the
/// narrower of the left and the right page. A multi-column, flex or grid box
/// that goes on over pages of different heights (widths, in vertical writing)
/// is divided by the smallest of them. A `:first`, `:left` or `:right` rule sets
/// the margins across the lines as written; along the lines it only moves where
/// they start, and never so far that the margin at their end becomes smaller
/// than both the rule and the pages of the same name ask for. A scroll and the
/// text pages of a fixed layout read only the plain `@page`.
///
/// The margins only shrink the area the text is set in. The page box stays
/// `page_width` x `page_height`: a book's `vh` and `vw` and backgrounds that
/// cover the page refer to it, whatever the margins are.
///
/// There is no separate setting for the binding margin of a spread. To leave
/// more room between the two pages, pass a larger
/// [`SpreadOptions::gutter`](reading::SpreadOptions). To widen only the inner
/// margin of each page, lay out with both side margins widened by half of the
/// extra width, then move the text of each page towards the outer edge with
/// [`Page::translate`](display::Page::translate), which moves the items
/// (page number boxes included), the links and the content rectangle but not
/// the page's background. A side field replaces the book's `@page` margin of
/// that side on every page, including what the book's `:left` and `:right`
/// rules give it. To know the margins a page was set with, read
/// [`Page::content_rect`](display::Page::content_rect):
///
/// ```
/// use hayate_kumihan::LayoutSettings;
///
/// let gutter = 24.0;
/// let settings = LayoutSettings::default();
/// let outer = settings.margin.unwrap_or(45.0);
/// let settings = settings
///     .with_margin_left(outer + gutter / 2.0)
///     .with_margin_right(outer + gutter / 2.0);
/// // The text is now centred with `gutter / 2` more room on both sides.
/// // On a left page call `page.translate(-gutter / 2.0, 0.0)`, and on a
/// // right page `page.translate(gutter / 2.0, 0.0)`.
/// # let _ = settings;
/// ```
///
/// Every field has a `with_` method that sets it and returns the settings, and
/// [`normalized`](LayoutSettings::normalized) gives the values a layout uses.
/// To set an optional field back to `None`, assign to the field.
/// A [`line_pitch`](LayoutSettings::line_pitch) wins over the `line-height` of
/// [`user_css`](LayoutSettings::user_css), unless
/// [`line_pitch_mode`](LayoutSettings::line_pitch_mode) is
/// [`Base`](LinePitchMode::Base).
///
/// # Saving settings
///
/// With the `serde` feature settings can be written and read back, in a format
/// that keeps the names of the fields, such as JSON. What is written holds a
/// `format` number, the version of its shape, which this version writes as
/// [`LayoutSettings::FORMAT`]. The number is raised by every change of the
/// shape, a new field included, and settings saved with an older number can be
/// read by a newer version. Settings with no `format` number, or with a number
/// this version does not know, are an error. Under the same number, a field
/// left out takes its default value and a field this version does not have is
/// ignored. An application that cannot read saved settings can go back to the
/// default settings, or ask for the program that wrote them to be updated.
/// A number that is not finite cannot be written as JSON, so check the
/// settings with [`validate`](LayoutSettings::validate) before saving them.
///
/// Reading checks only the shape: values out of range are dealt with when the
/// settings are used, as for settings made in code (see
/// [`validate`](LayoutSettings::validate) and
/// [`normalized`](LayoutSettings::normalized)). The display list of a page is
/// not part of this: its items are not saved.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct LayoutSettings {
    /// Page width in page units (CSS pixels). The default is 600.
    ///
    /// Against the book's CSS: a base of measurement; the `@page` size of the book is not read.
    pub page_width: f32,
    /// Page height in page units (CSS pixels). The default is 800.
    ///
    /// Against the book's CSS: a base of measurement, as [`page_width`](LayoutSettings::page_width).
    pub page_height: f32,
    /// Margin on every side in page units, unless a per-side override is set.
    /// `Some` also beats the margins of the book's `@page`. With `None`, the
    /// default, a side takes the margin of the book's `@page`, and 45 where
    /// the book gives none or 0.
    ///
    /// Against the book's CSS: `Some` overrides the book, `None` follows it.
    pub margin: Option<f32>,
    /// Per-side margin overrides; `None` uses `margin`.
    ///
    /// Against the book's CSS: `Some` overrides the book, `None` follows [`margin`](LayoutSettings::margin).
    pub margin_top: Option<f32>,
    /// Right margin override.
    ///
    /// Against the book's CSS: as [`margin_top`](LayoutSettings::margin_top).
    pub margin_right: Option<f32>,
    /// Bottom margin override.
    ///
    /// Against the book's CSS: as [`margin_top`](LayoutSettings::margin_top).
    pub margin_bottom: Option<f32>,
    /// Left margin override.
    ///
    /// Against the book's CSS: as [`margin_top`](LayoutSettings::margin_top).
    pub margin_left: Option<f32>,
    /// The side of the first page of every chapter, for an application that
    /// shows two pages side by side. With `None`, the default, the `:left` and
    /// `:right` page rules of the book are not read. With `Some`, the pages of
    /// a chapter alternate from that side, `:left` and `:right` apply, and
    /// `break-before` and `break-after` with `left`, `right`, `recto` or
    /// `verso` leave a blank page where the next page is on the other side.
    ///
    /// Layout does not know the pages of the earlier chapters, so it takes
    /// every chapter to start on this side; a chapter whose first block asks for
    /// the other side begins with a blank page. A scroll and the text pages of a
    /// fixed layout ignore this field and add no blank pages.
    ///
    /// Against the book's CSS: with `Some`, the `:left` and `:right` page rules of the book apply.
    pub first_page_side: Option<PageSide>,
    /// Cap on line length (inline axis) in px. When the text
    /// area is longer, the excess is added evenly to both
    /// inline-axis margins, centring the text block.
    ///
    /// Against the book's CSS: `Some` caps the lines whatever the book says.
    pub max_line_length: Option<f32>,
    /// Base font size in page units. It is the CSS `medium`: `em` and `%`
    /// resolve against it, the keywords `xx-small` to `xxx-large` are
    /// fractions of it, and `larger`/`smaller` follow the parent. Lengths a
    /// book writes in absolute units for the size of letters (`font-size`,
    /// `line-height`, `text-indent`, `letter-spacing` and `word-spacing`, in
    /// `px`, `pt` and so on) are multiplied by this value divided by 16, so a
    /// book that asks for `16px` gets exactly this size. Margins, widths,
    /// borders and images are not scaled. Fixed-layout pages ignore it and
    /// set text at 16 in the declared page. The default is 21.
    ///
    /// It is at most the shorter side of the area left by the margins of the
    /// settings, taking 45 for a side they leave open. Where the book's
    /// `@page` asks for a wider margin than that leaves room for, the margin
    /// taken from the book is narrowed, not the font size.
    ///
    /// Against the book's CSS: a base of measurement, against which the sizes of the book are read.
    pub font_size: f32,
    /// The family of the body text: the text of a book that names no family or names `serif`. The
    /// default is `serif`, which is the Mincho family of the language of the book (see below).
    ///
    /// The value is read like the CSS `font-family` list, so it may name several families separated
    /// by commas, with or without quotes (`Yu Mincho, "Hiragino Mincho ProN", serif`). The first
    /// installed name is used (system fonts and fonts loaded into the engine; letter case is
    /// ignored). The words `serif`, `sans-serif`, `monospace`, `cursive` and `fantasy` without
    /// quotes are the generic families of CSS: the list stops at them. `serif` means the Mincho
    /// family described below (the generic serif family in a Latin book), and the other four mean
    /// what they mean in a style sheet. As in a style sheet, `ui-serif` and
    /// `fangsong` are read as `serif`, `system-ui`, `ui-sans-serif` and `ui-rounded` as
    /// `sans-serif`, and `ui-monospace` as `monospace`; `math` and `emoji` are passed over. In a
    /// style sheet of a book, a book font (`@font-face`) of one of these names that can be read is
    /// used instead. Which
    /// installed family a generic family stands for is chosen by the engine for each operating
    /// system, and chosen again when a font is loaded into the engine.
    /// [`generic_families`](LayoutSettings::generic_families) lets the application choose it.
    ///
    /// When no name of the list is installed, the engine uses the first installed Mincho family of
    /// its list for the operating system and for the region of the Han characters: the language of
    /// the book, else [`default_language`](LayoutSettings::default_language), else the language of
    /// the operating system, else Japanese. The `lang` of an element does not change the family.
    /// On Windows and macOS the list ends with the Noto Serif families of that region, so they are
    /// used only when the Mincho of the system is missing.
    /// Text whose style sheet names only families that are not installed, and no generic family, is
    /// drawn with the body family too. Where no family of that list is installed either, the text is
    /// drawn with the fallback fonts. The page breaks then differ from a machine that has the named
    /// family.
    ///
    /// A Latin book is a book in a language other than Japanese, Korean and Chinese, such as `en`
    /// or `ru`. Chinese includes Cantonese (`yue`) and Classical Chinese (`lzh`), in any script and
    /// region, and a book that names one of these languages among others is not Latin. A tag that
    /// names no language (`und`, `mul`, `mis`, `zxx` or text that is not a tag) counts as no
    /// language, and for a book that states none,
    /// [`default_language`](LayoutSettings::default_language) decides. The language of the
    /// operating system does not make a book Latin. A book whose sample is more than 20% Han
    /// characters, kana and Hangul is not Latin either (a book labelled with the wrong language).
    /// The sample is up to 4,000 letters, at most 500 from a chapter, from chapters of the reading
    /// order spread over the whole book. In a Latin book, `serif` and a list with no installed name
    /// are the generic serif family instead of the Mincho family (the Mincho family where no
    /// generic serif family is installed).
    ///
    /// Characters the first family does not have are drawn with the fallback fonts. Han characters,
    /// kana and Hangul are looked up in the Mincho families before the other fallback fonts when the
    /// text asks for a serif face. For text drawn with a family or font that its style sheet names,
    /// that is when the first generic family of its CSS `font-family` list is `serif`. For text drawn
    /// with the body family (no family, `serif`, or only names that are not installed), and for a
    /// list with no generic family, this setting decides: its first generic family is `serif`, or it
    /// has no generic family and names a Mincho family or no installed family. So with `sans-serif`
    /// or a Gothic family here, a style sheet that writes `serif` alone, or after names that are
    /// not installed, does not turn Han characters and kana into Mincho. Han characters take the
    /// Mincho of their region, kana the Japanese one and Hangul the Korean one.
    /// The families that follow the first one in a CSS list are not searched for these characters
    /// (`Georgia, "MS Gothic", serif` draws them with a Mincho family, not with `MS Gothic`).
    ///
    /// SVG text that names a family is not moved to the Mincho family: only the families the list names
    /// are made available to it, and `serif` in the list makes the Mincho family of the body
    /// available, not the generic serif family. When the body is drawn with a Mincho family, SVG
    /// text that names no family is drawn with that family too. In a Latin book, `serif` in the list
    /// makes the generic serif family available, and a body drawn with it takes the SVG text that
    /// names no family.
    ///
    /// Bold text (`font-weight` 600 and up) is drawn with a bold face; the engine never makes a face
    /// bolder by smearing or doubling it. When the family has a face at 600 or more, the nearest one is
    /// used. When it has none, a bold face of another family is used (a serif book's bold may then be a
    /// sans-serif face), so that the emphasis shows. The other families come from the engine's list of
    /// fallback families for the script and the operating system. When that list has no bold face
    /// either, the text stays in a thin face of the family (or of the list). The same holds for a
    /// monospaced family named here that has no bold face: its bold text may be drawn with a family
    /// that is not monospaced. Text lighter than 600 keeps to the nearest face of the family, even when
    /// the family has only bold faces. A character that no family of the list has is looked up in
    /// every other installed face, and that last search does not look at the language: a Han character
    /// may then be drawn in the form of another region.
    ///
    /// A name that is not installed is skipped without a warning. To tell your
    /// user, look the name up in [`Engine::available_font_families`] before
    /// laying out; names are matched without regard to ASCII case.
    ///
    /// Against the book's CSS: gives the default; a family the book names wins, unless [`override_css_font_family`](LayoutSettings::override_css_font_family) is set.
    pub font_family: String,
    /// Typeset the text in [`font_family`](LayoutSettings::font_family) instead of
    /// the families the book's `font-family` names.
    ///
    /// Lists that ask for `monospace` (as `code` and `pre` do by default) stay
    /// monospace. A font the book embeds with `@font-face` and names on the element
    /// is used only for characters your font does not have (gaiji and old
    /// character forms). Weight, slant and other font properties still follow the
    /// book, and text inside SVG images keeps its own fonts. Only the families the
    /// book asks for are dropped: a `font-family` of your own
    /// [`user_css`](LayoutSettings::user_css) still applies, and where it does,
    /// neither the book's embedded fonts nor
    /// [`latin_font_family`](LayoutSettings::latin_font_family) is used. `code` and
    /// `pre` stay monospace under a family your sheet puts on an element around
    /// them; name one on `code` or `pre` itself to change theirs.
    ///
    /// Default: `false`.
    ///
    /// Against the book's CSS: `true` overrides the families of the book.
    pub override_css_font_family: bool,
    /// The font for Latin, Greek and Cyrillic letters and for ASCII digits and
    /// symbols, where [`font_family`](LayoutSettings::font_family) is in use: text
    /// for which the book names no font or `serif`, and all text except monospace
    /// when [`override_css_font_family`](LayoutSettings::override_css_font_family)
    /// is set. Read as a `font-family` list, like `font_family`.
    ///
    /// Japanese text in a font the book names is not affected, and neither is
    /// `sans-serif` text unless `override_css_font_family` is set. In a Latin book,
    /// this font also takes the text the book asks `serif` for. It is used for list
    /// numbers, tate-chu-yoko and the letters and digits of math as well, but not
    /// for text inside SVG images.
    ///
    /// Full-width letters and digits and Roman numeral characters stay in
    /// `font_family`. Other symbols and punctuation follow their East Asian Width.
    /// Narrow and neutral ones, such as `£ © « » „`, take this font, and wide ones
    /// stay in `font_family`. Ambiguous ones, such as `“” ‘’ — – … ° × €`, follow
    /// the language of the text: they stay in `font_family` in Japanese, Chinese
    /// and Korean text (and where no language is given in a book that is not in
    /// Latin script), and take this font elsewhere. Characters this font does not
    /// have are set in `font_family`.
    ///
    /// A name that is not installed is skipped without a warning, as in
    /// `font_family`; look it up in [`Engine::available_font_families`] first.
    ///
    ///
    /// Default: `None`.
    ///
    /// Against the book's CSS: as [`font_family`](LayoutSettings::font_family).
    pub latin_font_family: Option<String>,
    /// Fonts for the generic families of CSS, chosen by the application.
    ///
    /// For each generic family, the first name of its list that is installed
    /// (system fonts and fonts loaded into the engine; letter case is ignored;
    /// fonts embedded in a book do not count) is used. For
    /// [`GenericFamily::Math`] it is the first installed name whose font has a
    /// `MATH` table; when no listed font has one, formulas use a math font of
    /// the operating system, as without this setting. A generic family that is
    /// not in the map, an empty list, and a list with no installed name stay as
    /// without this setting: `serif`, `sans-serif` and `monospace` are the
    /// default of the operating system, `cursive` and `fantasy` in the text of
    /// a book are the generic serif family, and in SVG images the default of
    /// the operating system. A name that is not installed is not an error, so
    /// one list can name the fonts of several operating systems.
    ///
    /// Each entry is one family name, not a CSS list: `"Meiryo"`, not
    /// `"'Yu Gothic', Meiryo"`. Blanks around a name are ignored, and a blank
    /// name is skipped. A name with a comma, or wrapped in quotes, is an error
    /// of [`validate`](LayoutSettings::validate).
    ///
    /// The setting belongs to one layout: sessions of one [`Engine`] can use
    /// different values at the same time. Characters the chosen family does not
    /// have are drawn with the fallback fonts, as for any family.
    ///
    /// **`serif` here is not the body font of Japanese, Chinese and Korean
    /// books.** Those are drawn with the Mincho family that
    /// [`font_family`](LayoutSettings::font_family) describes, and
    /// [`GenericFamily::Serif`] does not change it; name a Mincho family in
    /// `font_family` for that. [`GenericFamily::SansSerif`] and
    /// [`GenericFamily::Monospace`] apply to books of every language.
    /// [`GenericFamily::Serif`] is used where the generic serif family
    /// itself is used:
    ///
    /// - the body text of a Latin book (see `font_family`) with `font_family`
    ///   `serif` (the default), and `serif` in the style sheet of such a book;
    /// - `cursive` and `fantasy` in the text of a book, unless their own
    ///   family is chosen;
    /// - `serif` written in an SVG image, and, in a Latin book whose body is the
    ///   generic serif family, SVG text that names no family.
    ///
    /// A list may hold up to 32 names, each of at most 1,024 bytes. The map is
    /// part of the cache key when it has a name in it
    /// ([`LayoutSettings::pagination_key`]).
    ///
    /// ```
    /// use hayate_kumihan::{GenericFamily, LayoutSettings};
    /// let mut settings = LayoutSettings::default();
    /// settings.generic_families.insert(
    ///     GenericFamily::Monospace,
    ///     vec!["BIZ UDGothic".into(), "Consolas".into()],
    /// );
    /// ```
    ///
    /// Against the book's CSS: decides where a generic family that the book writes leads.
    pub generic_families: BTreeMap<GenericFamily, Vec<String>>,
    /// Column pitch (vertical) / line height (horizontal).
    /// `None` derives it from the `line-height` of the `body` element or a
    /// default ratio, and lets the `line-height` of each element set the
    /// height of its lines.
    ///
    /// Against the book's CSS: `Some` overrides the `line-height` of every
    /// element under [`LinePitchMode::Override`], the default, and stands in
    /// for the one of `body` under [`LinePitchMode::Base`]. `None` follows the
    /// book.
    pub line_pitch: Option<f32>,
    /// What a [`line_pitch`](LayoutSettings::line_pitch) does to the
    /// `line-height` of the book. It makes no difference while `line_pitch` is
    /// `None`.
    ///
    /// Against the book's CSS: [`LinePitchMode::Override`] replaces the
    /// `line-height` of every element, [`LinePitchMode::Base`] keeps their
    /// proportions.
    pub line_pitch_mode: LinePitchMode,
    /// Size of ruby readings. 0.5 keeps the size the book gives them.
    ///
    /// Against the book's CSS: multiplies the `font-size` of `rt` (half of the base size unless
    /// the book says otherwise) by `ruby_scale / 0.5`. There is no minimum size.
    pub ruby_scale: f32,
    /// Show ruby readings. False hides them (base text only),
    /// for readers who do not want furigana.
    ///
    /// Against the book's CSS: `false` hides the readings the book has.
    pub ruby_visible: bool,
    /// Extra letter spacing in px, added to the book's CSS
    /// `letter-spacing`. Zero keeps the book's spacing.
    ///
    /// Against the book's CSS: adds to the `letter-spacing` of the book.
    pub letter_spacing: f32,
    /// Writing direction. `None` follows the book.
    ///
    /// Against the book's CSS: `Some` overrides the direction of the book, `None` follows it.
    /// Setting the book's own direction leaves the chapters and elements that the book writes in
    /// the other direction as they are.
    pub writing_mode: Option<WritingMode>,
    /// Theme text colour (RGBA). `None` keeps the book's CSS.
    ///
    /// Against the book's CSS: gives the default, or overrides when [`override_css_color`](LayoutSettings::override_css_color) is set. Only the colour of text changes: the backgrounds of the boxes of the book stay.
    pub text_color: Option<Color>,
    /// Theme page background colour (RGBA), carried on each
    /// [`Page`] for the renderer. `None` keeps CSS/white.
    ///
    /// Against the book's CSS: `Some` overrides the background the book gives the page. The backgrounds of its boxes stay.
    pub background_color: Option<Color>,
    /// The answer to the `prefers-color-scheme` media feature, in the style
    /// sheets of the book, in [`user_css`](LayoutSettings::user_css) and in the
    /// `media` attribute of the `source` elements of a `picture`. Only layout
    /// evaluates that attribute: [`Book::chapter_images`], search and speech text pass
    /// over a `source` that has one.
    ///
    /// It also is the side that the CSS function `light-dark()` takes. CSS
    /// takes the light side where no `color-scheme` is given; this follows the
    /// reader instead. A `color-scheme` of `light` or `dark` on an element
    /// inside the `html` element fixes the side for that element and its
    /// content. The app paints the paper, so the `color-scheme` of the `html`
    /// element and `<meta name="color-scheme">` are not read, and the document
    /// as a whole always follows this setting. No `color-scheme` changes the
    /// answer of the media feature.
    ///
    /// With
    /// [`ColorScheme::Dark`], a book that has colours of its own for a dark
    /// screen is drawn with them. It does not change a book that has none:
    /// set [`text_color`](LayoutSettings::text_color) and
    /// [`background_color`](LayoutSettings::background_color) for that. As under
    /// the light scheme, `background_color` wins over the page background the
    /// book picks, and `text_color` wins over the text colours of the book
    /// when [`override_css_color`](LayoutSettings::override_css_color) is set.
    ///
    /// With [`ColorScheme::Dark`] the colours a book does not set stay as they
    /// are, so a book that only lightens its text keeps a white page until
    /// `background_color` is given. It does not choose the rendition of a book
    /// that has several. The default is [`ColorScheme::Light`].
    ///
    /// Against the book's CSS: answers the `prefers-color-scheme` media queries that the book writes.
    pub color_scheme: ColorScheme,
    /// When true, `text_color` overrides every CSS `color`
    /// (including link colour). When false, it only replaces the
    /// default colour where the book sets none.
    ///
    /// Against the book's CSS: `true` makes [`text_color`](LayoutSettings::text_color) override the book.
    pub override_css_color: bool,
    /// Whether chapters with spine `linear="no"` are laid out by
    /// [`BookSession::layout`]. The default, [`NonLinear::OutOfFlow`],
    /// leaves them out. [`NonLinear::InFlow`] lays out every
    /// chapter in spine order, like Hayate Reader. It is part of
    /// the cache key, so changing it never reuses pages laid out
    /// under the other value.
    ///
    /// Give the same value to
    /// [`Book::reading_progress`] and [`Book::position_at_fraction`], so that
    /// progress counts the chapters that are laid out.
    ///
    /// Against the book's CSS: decides how the `linear="no"` declaration of the book is used.
    pub non_linear: NonLinear,
    /// A style sheet of the reader of the book, as CSS, in the user origin of
    /// the cascade: a declaration without `!important` applies only where the book
    /// says nothing about the same property, and an `!important` one beats the
    /// book, its inline styles included. An empty string is the same as `None`.
    /// Lengths in px are scaled with the font size, as in the book's CSS.
    ///
    /// Only style rules and the at-rules around them (`@media`, `@supports`,
    /// `@layer`, `@scope`, `@container`) are read. `@import`, `@font-face`,
    /// `@page`, the `page` property and declarations with `url()` (a
    /// `background` shorthand with an image included) are ignored: load fonts with
    /// [`Engine::load_user_font_bytes`], and set the page with the fields of
    /// these settings. A `font-family` may name a family that the book's
    /// `@font-face` defines. It is not applied to the pages of a fixed layout.
    /// When [`LayoutSettings::writing_mode`] turns the book, the sides and the
    /// sizes this sheet names are those of the page as it is read.
    /// At most 256 KiB; [`LayoutSettings::validate`] refuses a longer one. Its
    /// selectors are matched out of the same allowance as the book's, and using it
    /// up is reported as [`Limit::SelectorMatching`].
    ///
    /// The sheet can hide the whole book, with `display: none` for example.
    ///
    /// ```
    /// use hayate_kumihan::LayoutSettings;
    ///
    /// let settings = LayoutSettings::default().with_user_css(
    ///     // Space between paragraphs, without the first-line indent.
    ///     "p { margin-block: 0.5em !important; text-indent: 0 !important }
    ///      /* A dark page: drop the backgrounds of the book's boxes. */
    ///      * { background-color: transparent !important }
    ///      /* Lines that are not justified, and the colour of links. */
    ///      p { text-align: start !important }
    ///      a { color: #8ab4f8 !important }",
    /// );
    /// # assert!(settings.validate().is_ok());
    /// ```
    ///
    /// Against the book's CSS: a normal declaration loses to the book's, and an `!important` one wins.
    pub user_css: Option<std::sync::Arc<str>>,
    /// The language assumed for a book that does not state one.
    ///
    /// A language other than Japanese, Korean and Chinese, such as `en`, makes such a book a Latin
    /// book, unless its sample is mostly Han characters, kana and Hangul (see
    /// [`font_family`](LayoutSettings::font_family)).
    ///
    /// It decides which region's Mincho family the body text takes when
    /// [`font_family`](LayoutSettings::font_family) is `serif` or names no
    /// installed family, and which font draws the Han characters that the body
    /// family does not have: the Japanese, Korean, Simplified Chinese,
    /// Traditional Chinese or Hong Kong form. A font you name in `font_family`
    /// that has every CJK glyph, such as `Noto Serif CJK JP`, is used as it is,
    /// so the page may look the same for any value. Kana and Hangul are not
    /// affected.
    ///
    /// The form is decided by the first of these that decides one: the
    /// language of the book, this field, the language of the operating system,
    /// and then Japanese. The language of the book is the one given to
    /// [`Book::with_language`], or else `language` and then the first 16 of
    /// `languages` in [`Book::metadata`].
    ///
    /// Give a BCP 47 tag such as `ja`, `ko`, `zh-Hans` or `zh-TW`. A value
    /// like `zh_TW.UTF-8` is read too. `None`, the default, leaves it to the
    /// language of the book and of the operating system. For the form of Han
    /// characters, a language that decides no form, such as `en`, is skipped like
    /// an absent one, and so is text that is not a tag.
    ///
    /// To change the language of a book, use [`Book::with_language`] before
    /// the book is given to [`Engine::session`]. The `language` of
    /// [`speech::SsmlOptions`] has the opposite priority: the option wins over
    /// the book.
    ///
    /// The language of the operating system is not seen when system fonts are
    /// turned off (`system_fonts(false)`), so set this field there to get
    /// anything but Japanese.
    ///
    /// The `lang` and `xml:lang` attributes inside a chapter, `<html lang>`
    /// included, decide the form for the text of that element and win over
    /// all of the above; a value that decides no form, such as `en`, or an
    /// empty one, leaves it to the enclosing element.
    /// A language on an element inside `<ruby>` (`rb`, `rt`, or an element in
    /// them) decides the form for its letters.
    ///
    /// The cache key holds what this field decides, not the tag: `zh-CN` and
    /// `zh-Hans` share a key, so do `en` and `fr`, and text that is not a tag,
    /// `und` or `zxx` is the same as `None`.
    ///
    /// Against the book's CSS: the `lang` and `xml:lang` attributes of a chapter win over it.
    pub default_language: Option<String>,
    /// Where long words may be hyphenated. The default is
    /// [`Hyphenation::Auto`].
    ///
    /// Against the book's CSS: `none` and `manual` of the book win; `Auto` and `FollowCss` give the default for a book that says nothing, and `Off` overrides `auto`.
    pub hyphenation: Hyphenation,
}

/// A safety limit on the size of a laid-out chapter.
///
/// Reaching one is reported as [`LayoutWarningKind::LimitReached`]. Most of
/// them cut the chapter (or a block) short; [`Limit::GlyphAllowance`],
/// [`Limit::MathGlyphs`], [`Limit::GlyphBounds`], [`Limit::SelectorMatching`],
/// [`Limit::StyleRules`],
/// [`Limit::TableSlots`], [`Limit::TableColumns`], [`Limit::Svg`], [`Limit::SvgText`],
/// [`Limit::CounterNames`] and [`Limit::AccessibleNames`] do not leave any of the chapter's text
/// out. Other limits are not reported; see [`LayoutWarning`]
/// for the list.
///
/// New limits may be added in a minor release, so a `match` needs a
/// wildcard arm.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "kebab-case")
)]
pub enum Limit {
    /// The cap on the display items of one chapter, or on its elements and
    /// pieces of text (1,000,000). The chapter stops before the end and its
    /// pages are the ones laid out so far.
    DisplayItems,
    /// The cap on the pages of one chapter. The chapter stops before
    /// the end and its pages are the ones laid out so far.
    Pages,
    /// The cap on the items one block can make. Only that block's
    /// text is cut short and the rest of the chapter is laid out.
    BlockItems,
    /// The allowance, set for each chapter, for the glyphs a font makes
    /// beyond one for each character. The allowance is three times the
    /// characters of the chapter's text plus 65,536 (and at most two million);
    /// an ordinary font uses a small part of it, because it makes about as many
    /// glyphs as characters. A font that makes many more (a crafted font, or a
    /// font that splits each character into many parts) uses it up.
    ///
    /// Once it is used up, a word whose glyphs would be more than its
    /// characters is not shaped with that font: the next font in the list
    /// shapes it, or, when none can, each of its characters is a missing glyph.
    /// No text is left out and the chapter is laid out in full, so a call
    /// need not do anything; only the glyphs of a few words differ from what
    /// the font would have made. The warning is given once for a chapter, and
    /// only when nothing heavier was left out ([`Limit::DisplayItems`],
    /// [`Limit::Pages`], [`Limit::BlockItems`] come first).
    GlyphAllowance,
    /// The cap on the boxes with `position: absolute` or `fixed` that one
    /// sheet of a typeset fixed-layout page places. The boxes after it stay
    /// in the flow of the text, where what runs past the sheet is not shown.
    PositionedBoxes,
    /// The limits on the glyphs that draw the shapes of MathML: the parts a
    /// stretched operator is assembled from (4,096 in one formula, 200,000 in
    /// one chapter) and the dots of slanted lines and curves. Once a limit is
    /// used up, later operators are placed without parts and later lines are
    /// drawn plainly; no text is left out and the chapter is laid out in full.
    /// The same warning is given when an `mstack` or `mlongdiv` has more than
    /// 64 rows or 64 columns and the formula is set as text.
    /// The warning is given once for a chapter.
    MathGlyphs,
    /// The limit on the work of reading the outlines of a CFF font to measure
    /// glyphs, over one chapter. A glyph that is not measured is set by a fixed
    /// rule: a formula is set as with a font that has no math table,
    /// punctuation in a font of the book is spaced as the language of the book
    /// has it, and punctuation in another font is narrowed. No text is left
    /// out and the chapter is laid out in full. The warning is given once for
    /// a chapter.
    GlyphBounds,
    /// The work allowed for matching CSS selectors in one chapter: 50 million
    /// steps, counted over the sheets of the book and
    /// [`LayoutSettings::user_css`] together. Once it is used up, the
    /// selectors not matched yet count as not matching, so part of the styling
    /// is missing; no text is left out. The warning is given once for a
    /// chapter, beside any other limit the chapter reached.
    SelectorMatching,
    /// The limits on reading the style sheets of one chapter and
    /// [`LayoutSettings::user_css`]: 10,000 style rules in a sheet, counting the
    /// built-in ones; nested rules that, with their parent selectors written
    /// out, come to more than 64 KiB plus 16 times the bytes of the sheet; and
    /// `@media` or `@container` queries longer than 4 KiB. The rules past them
    /// do not apply; no text is left out. So are the limits on a single rule:
    /// 4,096 selectors in its list, 32 compound selectors in one of them,
    /// parentheses and nesting 16 deep, and 4,096 declarations; and 640,000
    /// selectors in the rules of one sheet, together.
    /// The warning is given once for a chapter, beside any other limit the
    /// chapter reached.
    StyleRules,
    /// The limits on one SVG: its size, the elements it makes once its
    /// references (`<use>`, `marker`, `pattern` and the like) are followed,
    /// the depth of references, and the amount of filter work and dashed
    /// lines. An SVG over a limit is not drawn. The chapter is laid out in
    /// full.
    Svg,
    /// The cap of 16 on the layers of one background. The layers past it,
    /// the lower ones, are not drawn; no text is left out. Also given when
    /// the background pictures of one table take more than 131,072 items
    /// (a picture of a row or a column is one item in each of its cells, and
    /// every 16 colour stops of a gradient count as one item more): the rest
    /// of them are not drawn. The warning is given once for a chapter.
    BackgroundLayers,
    /// The cap of 1,024 on the colour stops of one gradient. The stops in
    /// the middle past it are left out; the first ones and the last one are
    /// kept. The warning is given once for a chapter, about the gradients on
    /// the pages that were laid out.
    GradientStops,
    /// The cap on the grid of one table: rows times columns, 262,144. A table
    /// over it has no lines of its own where cells meet: the borders are drawn
    /// cell by cell as with `border-collapse: separate`, and cells that span
    /// later rows may overlap those rows. No text is left out.
    TableSlots,
    /// The cap on the columns of a table row: 1,000, counting the columns that
    /// cells of the rows above still cover. The cells past it go on in another
    /// row; the accessibility tree keeps them in the row they are written in.
    /// No text is left out.
    TableColumns,
    /// The cap on the characters of the text of one SVG: 20,000, counting what
    /// references repeat. The SVG is drawn without its text, and the chapter
    /// is laid out in full. Also the cap on the copies of `@font-face` fonts
    /// with a `unicode-range` made for the text of SVG images: 256 MiB for one
    /// set of fonts. The faces past it are not used there; this is reported
    /// once for a chapter.
    SvgText,
    /// The names and descriptions that one chapter's accessibility tree builds from
    /// `aria-labelledby` and `aria-describedby` reached 4 Mi characters in total, or gathering
    /// the text of referenced elements nested in one another took about 4 million steps.
    /// Elements past the first limit get the name and description they would have without the
    /// reference; past the second, the names gathered so far are used as they are. It is reported by
    /// [`A11yTree::limits_reached`](crate::assist::A11yTree::limits_reached), not by layout.
    AccessibleNames,
    /// The cap on the bytes of the style sheets of the chapters. A chapter
    /// past it is typeset with the style sheets of the book alone. This limit
    /// and the ones below are reported in a [`BookWarning`], by the making of
    /// a book.
    CssBytes,
    /// The cap on what a `<base href>` may add to the relative references of
    /// one chapter, table of contents or HTML document: the base itself may be
    /// 1,024 bytes long after the folder of the chapter is added, and the
    /// rewritten references may grow by the length of the source plus 1 MiB in
    /// all. A base that is longer is ignored.
    ///
    /// A chapter whose text references would grow past the cap is read without
    /// its base, its `<link>` and `<style>` elements included. Everything else
    /// (the `<link>` and `<style>` elements of the other chapters, tables of
    /// contents and HTML documents) is rewritten until the cap is used up.
    ///
    /// The cap is reported both by the making of a book and by the layout of a
    /// chapter.
    BaseReferences,
    /// The cap on the bytes of the embedded fonts. Fonts past it are not
    /// used.
    FontBytes,
    /// The cap on the number of fonts that style sheets carry as `data:` URLs,
    /// counted over the whole book. Fonts past it are not read, and the book
    /// opens without them.
    DataFonts,
    /// A cap on the number of `@font-face` rules or of their ranges: 1,024
    /// rules in one style sheet, 4,096 faces in one book, and 4,096 ranges in
    /// one `unicode-range` descriptor. What is past a cap is not used.
    FontFaces,
    /// The caps on the table of contents and on the other lists of links:
    /// 10,000 entries in a list, and 32 for the level of an entry
    /// ([`TocEntry::level`]). The entries past the first are left out; the
    /// entries nested deeper than the second are kept and listed at level 32.
    TocEntries,
    /// The cap of 256 on each list of the metadata, such as the creators or
    /// the subjects, with the lists inside them (the sets of
    /// `access_mode_sufficient` and the access modes of a rendition), and of
    /// 64 on the renditions of an EPUB; and the cap on the `epub:type` values
    /// kept for a chapter ([`Chapter::semantic_types`]): 256 values of at most
    /// 128 bytes. The entries past a cap are left out, and the warning is
    /// given once for a book.
    MetadataEntries,
    /// The cap on the bytes of the pictures, where a format leaves out the
    /// ones past it rather than refuse the book.
    ImageBytes,
    /// The cap on the bytes of one file of a book: a picture, a font or a
    /// chapter larger than it is left out. A picture of a PDF page with more
    /// pixels than are read counts too.
    EntryBytes,
    /// The cap on the number of style sheets one chapter reads and on the
    /// depth of their `@import`s.
    StyleSheets,
    /// The cap on the number of read-aloud documents (media overlays), of the
    /// clips of each, and on the memory all of them together may take. What
    /// is past it is left out.
    MediaOverlays,
    /// The cap on the chapters, where a format leaves out the ones past it
    /// rather than refuse the book, and the cap of 10,000 on the parts of a web
    /// archive (MHTML or WARC), whose later parts are not read.
    Chapters,
    /// The cap on the positions of the text over the picture pages of a PDF
    /// (see [`FixedLayoutPage::has_text_positions`]): 64 MiB a book, and
    /// 200,000 runs or a million characters a page. The pages past it have no
    /// positions; no text is left out.
    ///
    /// [`FixedLayoutPage::has_text_positions`]: crate::FixedLayoutPage::has_text_positions
    TextPositions,
    /// The cap on the text that style sheets add, with the list markers, in
    /// the accessibility tree of one chapter: the same number as
    /// [`DisplayItems`](Limit::DisplayItems), counting each character and one
    /// more for each piece. The text after it is not in the tree.
    GeneratedText,
    /// A chapter used more counter names (`counter-reset`, `counter-set`, `counter-increment`)
    /// than the 64 that are kept (`list-item` is not counted), or one declaration listed more than
    /// 64. The names after those are not made, so `counter()` reads them as 0, on the screen and in
    /// the accessibility tree.
    CounterNames,
    /// The cap on what is held and read when only the facts of a book are
    /// read, as by [`open_info`]. What did not fit, such as
    /// the table of contents, is left out; opening the book with
    /// [`open`] may get it.
    InfoBytes,
}

/// What a [`LayoutWarning`] is about.
///
/// New kinds may be added in a minor release, so a `match` needs a
/// wildcard arm.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize),
    serde(rename_all = "kebab-case")
)]
pub enum LayoutWarningKind {
    /// Part of a chapter was left out at a safety limit, or (for
    /// [`Limit::GlyphAllowance`]) a font was set aside for some words, or (for
    /// [`Limit::MathGlyphs`] and [`Limit::GlyphBounds`]) shapes of formulas
    /// were drawn more plainly or glyphs were not measured, or (for
    /// [`Limit::SelectorMatching`] and [`Limit::StyleRules`]) some style rules
    /// were not applied, with no text left out. The [`Limit`] says which one;
    /// [`LayoutWarning::message`] gives the chapter and the value of the
    /// limit.
    LimitReached(Limit),
    /// A chapter could not be typeset (the typesetter panicked on
    /// it), so its place holds a single page that says so and the
    /// other chapters are laid out as usual.
    ///
    /// Every call that typesets the chapter again notes it again.
    ///
    /// [`LayoutWarning::message`] of this kind is the text of the panic. It
    /// can hold a piece of the book's content, so do not show it to the user
    /// or send it anywhere as it is.
    ChapterFailed,
    /// An image, a font or the target of a link could not be taken out of the
    /// book because it is damaged or not supported. The rest was laid out
    /// without it. A font that is taken out of the book but cannot be decoded
    /// is left out without this notice; for an image there is
    /// [`LayoutWarningKind::ImageUnreadable`]. It is also given when the text
    /// positions of a page of a fixed layout do not match its text, which
    /// leaves that page without them.
    ///
    /// [`LayoutWarning::chapter_index`] is `None` for a font, which belongs to
    /// the whole book.
    ResourceFailed,
    /// An image of the book was taken out but cannot be used: its format is not
    /// decoded, its header is damaged, or it is over a size limit (a side of
    /// 8192 pixels, 128 MiB of pixels in the form of the file). The chapter
    /// was laid out without it.
    ///
    /// Also an `<img>` that names a file the book does not hold. A URL is such
    /// a name: nothing is fetched.
    ///
    /// Also an SVG that refers to an image which will not be drawn: one that
    /// the book does not hold, one outside the book, one refused for the
    /// reasons above or by the limits on the images of an SVG, or any file
    /// named by an SVG that is a file of its own. The rest of the SVG is drawn.
    ///
    /// [`LayoutWarning::message`] names the image. For images inside an SVG it
    /// names the SVG and those of them that are named by a path or a URL; at
    /// most 16 are reported for one chapter.
    ///
    /// A raster image whose header is sound is not decoded until it is drawn,
    /// so damage further on is found by the renderer, not here. A layout
    /// restored from a [`PaginationCache`](crate::cache::PaginationCache) holds
    /// no warnings: they come when a chapter is typeset again.
    ImageUnreadable,
    /// No font that could be used has a glyph for some characters of a
    /// chapter. Each is drawn as U+FFFD, or left blank when no font has that
    /// either. [`LayoutWarning::message`] counts the different characters by
    /// script (at most 4,096 of them), so that the user can be asked to
    /// install a font for it. There is at most one notice for a chapter.
    ///
    /// [`Engine::covers`] can ask before a book is opened. Text inside SVG
    /// images is not looked at.
    ///
    /// This is not [`ErrorKind::NoFonts`], which is the error for having no
    /// font at all, so that nothing can be typeset.
    GlyphsMissing,
}

/// A notice about a layout result that was returned but is not
/// complete. A layout call returns them next to its result
/// ([`Layout::warnings`], [`PageLayout::warnings`]).
///
/// # An empty list does not mean nothing was left out
///
/// Only the limits of [`Limit`], a chapter that could not be typeset
/// ([`LayoutWarningKind::ChapterFailed`]), a part of the book that could not
/// be read ([`LayoutWarningKind::ResourceFailed`]), an image that cannot be
/// used ([`LayoutWarningKind::ImageUnreadable`]) and characters that no font
/// has ([`LayoutWarningKind::GlyphsMissing`]) are reported. These limits are
/// not reported:
///
/// - What images cost to draw. They are made into pixels when they are drawn,
///   by the renderer and within its own budget.
/// - One style sheet: it is cut at 4 MiB. Selectors nest to 16 levels and
///   elements to 256 levels.
/// - A single dashed line of an SVG with more than a million dashes. (Other
///   limits on an SVG are reported as [`Limit::Svg`] and [`Limit::SvgText`], and
///   an image inside an SVG that is left out as
///   [`LayoutWarningKind::ImageUnreadable`].)
/// - When a book is opened: the style sheets of a book (16 MiB in all and
///   64 MiB for one chapter), the number of chapters (5,000) and the length of
///   the table of contents (10,000 entries) are cut before the book is
///   returned.
/// - Fonts: a font that cannot be read, and a WOFF that fails to unpack, are
///   skipped. At most 128 `@font-face` rules are used.
///
/// The renderer has limits of its own; see its documentation.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct LayoutWarning {
    /// What the notice is about.
    pub kind: LayoutWarningKind,
    /// The chapter the notice is about, when it is about one.
    pub chapter_index: Option<usize>,
    /// A message for logs, in English.
    pub message: String,
}

impl std::fmt::Display for LayoutWarning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// A font loaded with [`Engine::load_user_font_bytes`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct LoadedFont {
    /// The family names the font provides. Set one as
    /// [`LayoutSettings::font_family`] to typeset with it.
    pub families: Vec<String>,
}

mod optional_text {
    pub trait IntoOption<T> {
        fn into_option(self) -> Option<T>;
    }
}

/// What the setters of a text that can be left unset take
/// (such as [`LayoutSettings::with_latin_font_family`] and
/// [`OpenOptions::with_password`]): the text itself, as `&str`, `String`,
/// `&String`, `Arc<str>` or `&Arc<str>`, or an `Option` of the field's type, so
/// that `None` leaves it unset. `T` is the field's type, `String` or
/// `Arc<str>`.
///
/// An `Option<&str>` is not taken: with two kinds of `Option`, the type of a
/// bare `None` could not be told. Write `saved.map(str::to_string)` for a
/// `String` field.
///
/// The trait is sealed: other types cannot implement it.
pub trait OptionalText<T>: optional_text::IntoOption<T> {}

impl<T, U: optional_text::IntoOption<T>> OptionalText<T> for U {}

macro_rules! optional_text {
    ($field:ty: $($from:ty => $convert:expr),+) => {
        $(impl optional_text::IntoOption<$field> for $from {
            fn into_option(self) -> Option<$field> {
                let convert: fn($from) -> $field = $convert;
                Some(convert(self))
            }
        })+
        impl optional_text::IntoOption<$field> for Option<$field> {
            fn into_option(self) -> Option<$field> {
                self
            }
        }
    };
}

optional_text!(String:
    &str => str::to_owned,
    String => |text| text,
    &String => Clone::clone,
    std::sync::Arc<str> => |text| String::from(&*text),
    &std::sync::Arc<str> => |text| String::from(&**text)
);
optional_text!(std::sync::Arc<str>:
    &str => |text| std::sync::Arc::from(text),
    String => std::sync::Arc::from,
    &String => |text| std::sync::Arc::from(text.as_str()),
    std::sync::Arc<str> => |text| text,
    &std::sync::Arc<str> => std::sync::Arc::clone
);

/// A highlighted char range in one chapter.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Highlight {
    /// The highlighted characters.
    pub range: ChapterRange,
    /// RGBA; alpha below 255 blends over the page background.
    pub color: Color,
}

impl Highlight {
    /// A highlight over `range`, drawn in `color` (RGBA).
    pub fn new(range: ChapterRange, color: Color) -> Self {
        Self { range, color }
    }
}

impl Default for LayoutSettings {
    fn default() -> Self {
        Self {
            page_width: 600.0,
            page_height: 800.0,
            margin: None,
            margin_top: None,
            margin_right: None,
            margin_bottom: None,
            margin_left: None,
            first_page_side: None,
            max_line_length: None,
            font_size: 21.0,
            font_family: "serif".to_string(),
            override_css_font_family: false,
            latin_font_family: None,
            generic_families: BTreeMap::new(),
            line_pitch: None,
            line_pitch_mode: LinePitchMode::Override,
            ruby_scale: 0.5,
            ruby_visible: true,
            letter_spacing: 0.0,
            writing_mode: None,
            text_color: None,
            background_color: None,
            override_css_color: false,
            non_linear: NonLinear::OutOfFlow,
            color_scheme: ColorScheme::Light,
            user_css: None,
            default_language: None,
            hyphenation: Hyphenation::Auto,
        }
    }
}

/// 設定にも本の `@page` にも余白が無い辺の余白。
pub(crate) const DEFAULT_MARGIN: f32 = 45.0;

/// 設定の欄の範囲（`LayoutSettings::validate` の doc の表と同じ）。
const MIN_PAGE_SIDE: f32 = 64.0;
const MAX_PAGE_SIDE: f32 = 16384.0;
const MIN_FONT_SIZE: f32 = 4.0;
const MAX_FONT_FAMILY_BYTES: usize = 1024;
const MAX_LANGUAGE_BYTES: usize = 1024;
const MAX_USER_CSS_BYTES: usize = 256 * 1024;
/// 総称ごとの名前の数の上限（複数の OS の字体を 1 つの並びに書ける数）と、名前の長さの上限。
const MAX_GENERIC_NAMES: usize = 32;
const MAX_GENERIC_NAME_BYTES: usize = 1024;

fn invalid_setting(field: &'static str, rule: &'static str) -> Error {
    Error::new(ErrorKind::InvalidInput, format!("{field} {rule}"))
}

impl LayoutSettings {
    /// The version of the shape in which settings are written with the
    /// `serde` feature, held in their `format` number. An application that
    /// keeps it next to saved settings can tell, before reading, settings
    /// written by a newer version of the library.
    pub const FORMAT: u32 = 1;

    /// These settings with `css` as the reader's style sheet
    /// ([`LayoutSettings::user_css`]).
    ///
    /// Takes the text (see [`OptionalText`]) or `None`.
    #[must_use]
    pub fn with_user_css(mut self, css: impl OptionalText<std::sync::Arc<str>>) -> Self {
        self.user_css = css.into_option();
        self
    }

    /// These settings with [`page_width`](LayoutSettings::page_width) set.
    #[must_use]
    pub fn with_page_width(mut self, value: f32) -> Self {
        self.page_width = value;
        self
    }

    /// These settings with [`page_height`](LayoutSettings::page_height) set.
    #[must_use]
    pub fn with_page_height(mut self, value: f32) -> Self {
        self.page_height = value;
        self
    }

    /// These settings with [`margin`](LayoutSettings::margin) set.
    #[must_use]
    pub fn with_margin(mut self, value: impl Into<Option<f32>>) -> Self {
        self.margin = value.into();
        self
    }

    /// These settings with [`margin_top`](LayoutSettings::margin_top) set.
    #[must_use]
    pub fn with_margin_top(mut self, value: impl Into<Option<f32>>) -> Self {
        self.margin_top = value.into();
        self
    }

    /// These settings with [`margin_right`](LayoutSettings::margin_right) set.
    #[must_use]
    pub fn with_margin_right(mut self, value: impl Into<Option<f32>>) -> Self {
        self.margin_right = value.into();
        self
    }

    /// These settings with [`margin_bottom`](LayoutSettings::margin_bottom) set.
    #[must_use]
    pub fn with_margin_bottom(mut self, value: impl Into<Option<f32>>) -> Self {
        self.margin_bottom = value.into();
        self
    }

    /// These settings with [`margin_left`](LayoutSettings::margin_left) set.
    #[must_use]
    pub fn with_margin_left(mut self, value: impl Into<Option<f32>>) -> Self {
        self.margin_left = value.into();
        self
    }

    /// These settings with all four side margins set, in the order of CSS.
    #[must_use]
    pub fn with_margins(
        mut self,
        top: impl Into<Option<f32>>,
        right: impl Into<Option<f32>>,
        bottom: impl Into<Option<f32>>,
        left: impl Into<Option<f32>>,
    ) -> Self {
        self.margin_top = top.into();
        self.margin_right = right.into();
        self.margin_bottom = bottom.into();
        self.margin_left = left.into();
        self
    }

    /// These settings with [`first_page_side`](LayoutSettings::first_page_side) set.
    #[must_use]
    pub fn with_first_page_side(mut self, value: impl Into<Option<PageSide>>) -> Self {
        self.first_page_side = value.into();
        self
    }

    /// These settings with [`max_line_length`](LayoutSettings::max_line_length) set.
    #[must_use]
    pub fn with_max_line_length(mut self, value: impl Into<Option<f32>>) -> Self {
        self.max_line_length = value.into();
        self
    }

    /// These settings with [`font_size`](LayoutSettings::font_size) set.
    #[must_use]
    pub fn with_font_size(mut self, value: f32) -> Self {
        self.font_size = value;
        self
    }

    /// These settings with [`font_family`](LayoutSettings::font_family) set.
    #[must_use]
    pub fn with_font_family(mut self, value: impl Into<String>) -> Self {
        self.font_family = value.into();
        self
    }

    /// These settings with [`override_css_font_family`](LayoutSettings::override_css_font_family) set.
    #[must_use]
    pub fn with_override_css_font_family(mut self, value: bool) -> Self {
        self.override_css_font_family = value;
        self
    }

    /// These settings with [`latin_font_family`](LayoutSettings::latin_font_family) set.
    ///
    /// Takes the text (see [`OptionalText`]) or `None`.
    #[must_use]
    pub fn with_latin_font_family(mut self, value: impl OptionalText<String>) -> Self {
        self.latin_font_family = value.into_option();
        self
    }

    /// These settings with [`generic_families`](LayoutSettings::generic_families) set.
    #[must_use]
    pub fn with_generic_families(mut self, value: BTreeMap<GenericFamily, Vec<String>>) -> Self {
        self.generic_families = value;
        self
    }

    /// These settings with the fonts of one generic family set in
    /// [`generic_families`](LayoutSettings::generic_families), keeping those of
    /// the other families.
    #[must_use]
    pub fn with_generic_family(
        mut self,
        family: GenericFamily,
        names: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        self.generic_families
            .insert(family, names.into_iter().map(Into::into).collect());
        self
    }

    /// These settings with [`line_pitch`](LayoutSettings::line_pitch) set.
    #[must_use]
    pub fn with_line_pitch(mut self, value: impl Into<Option<f32>>) -> Self {
        self.line_pitch = value.into();
        self
    }

    /// These settings with [`ruby_scale`](LayoutSettings::ruby_scale) set.
    #[must_use]
    pub fn with_ruby_scale(mut self, value: f32) -> Self {
        self.ruby_scale = value;
        self
    }

    /// These settings with
    /// [`line_pitch_mode`](LayoutSettings::line_pitch_mode) set.
    #[must_use]
    pub fn with_line_pitch_mode(mut self, value: LinePitchMode) -> Self {
        self.line_pitch_mode = value;
        self
    }

    /// These settings with [`ruby_visible`](LayoutSettings::ruby_visible) set.
    #[must_use]
    pub fn with_ruby_visible(mut self, value: bool) -> Self {
        self.ruby_visible = value;
        self
    }

    /// These settings with [`letter_spacing`](LayoutSettings::letter_spacing) set.
    #[must_use]
    pub fn with_letter_spacing(mut self, value: f32) -> Self {
        self.letter_spacing = value;
        self
    }

    /// These settings with [`writing_mode`](LayoutSettings::writing_mode) set.
    #[must_use]
    pub fn with_writing_mode(mut self, value: impl Into<Option<WritingMode>>) -> Self {
        self.writing_mode = value.into();
        self
    }

    /// These settings with [`text_color`](LayoutSettings::text_color) set.
    #[must_use]
    pub fn with_text_color(mut self, value: impl Into<Option<Color>>) -> Self {
        self.text_color = value.into();
        self
    }

    /// These settings with [`background_color`](LayoutSettings::background_color) set.
    #[must_use]
    pub fn with_background_color(mut self, value: impl Into<Option<Color>>) -> Self {
        self.background_color = value.into();
        self
    }

    /// These settings with [`override_css_color`](LayoutSettings::override_css_color) set.
    #[must_use]
    pub fn with_override_css_color(mut self, value: bool) -> Self {
        self.override_css_color = value;
        self
    }

    /// These settings with [`non_linear`](LayoutSettings::non_linear) set.
    #[must_use]
    pub fn with_non_linear(mut self, value: NonLinear) -> Self {
        self.non_linear = value;
        self
    }

    /// These settings with [`color_scheme`](LayoutSettings::color_scheme) set.
    #[must_use]
    pub fn with_color_scheme(mut self, value: ColorScheme) -> Self {
        self.color_scheme = value;
        self
    }

    /// These settings with [`default_language`](LayoutSettings::default_language) set.
    ///
    /// Takes the text (see [`OptionalText`]) or `None`.
    #[must_use]
    pub fn with_default_language(mut self, value: impl OptionalText<String>) -> Self {
        self.default_language = value.into_option();
        self
    }

    /// These settings with [`hyphenation`](LayoutSettings::hyphenation) set.
    #[must_use]
    pub fn with_hyphenation(mut self, value: Hyphenation) -> Self {
        self.hyphenation = value;
        self
    }

    /// Checks that every number in the settings can be laid out.
    ///
    /// Every method of [`BookSession`] that takes settings calls this first and
    /// returns its error, so an application can call it as well to check
    /// what a user typed before laying anything out.
    ///
    /// A value that is not a number (NaN) or is infinite is an
    /// [`ErrorKind::InvalidInput`] error, as is a size that is zero or
    /// negative (`page_width`, `page_height`, `font_size`, `ruby_scale`,
    /// `line_pitch`, `max_line_length`), a negative margin, a
    /// `font_family` or `default_language` longer than 1,024 bytes, a `user_css`
    /// longer than 256 KiB, and a list
    /// in `generic_families` with more than 32 names, a name longer than 1,024
    /// bytes, a name with a comma, or a name wrapped in quotes.
    ///
    /// # Ranges
    ///
    /// A finite value outside its range is not an error: layout uses the
    /// nearest value of the range, and the pages show it (a page of a
    /// `page_width` of 10 has the width 64).
    ///
    /// | Field | Range |
    /// |---|---|
    /// | `page_width`, `page_height` | 64 to 16,384 |
    /// | `margin` | 0 up to a third of the shorter side of the page |
    /// | `margin_top`, `margin_bottom` | 0 up to a third of the page's height |
    /// | `margin_left`, `margin_right` | 0 up to a third of the page's width |
    /// | `font_size` | 4 up to the shorter side of the text area (the page without its margins) |
    /// | `line_pitch` | 0.5 to 10 times the font size |
    /// | `ruby_scale` | 0.2 to 1 |
    /// | `letter_spacing` | -0.5 to 2 times the font size |
    /// | `max_line_length` | at least the font size |
    ///
    /// The ranges that depend on another field use the value of that field
    /// after its own range is applied. A value inside its range is used as it
    /// is, so settings that need no change lay out and cache exactly as
    /// before ([`LayoutSettings::pagination_key`] is the key of the values after
    /// the ranges are applied).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`], with a message that names the field.
    pub fn validate(&self) -> Result<()> {
        // 欄を 1 つ足すと、ここがコンパイルエラーになるように、`..` を付けずに
        // すべての欄を取り出す。検査する欄は、ここで決める。
        let LayoutSettings {
            page_width,
            page_height,
            margin,
            margin_top,
            margin_right,
            margin_bottom,
            margin_left,
            first_page_side: _,
            max_line_length,
            font_size,
            font_family,
            override_css_font_family: _,
            latin_font_family,
            generic_families,
            line_pitch,
            line_pitch_mode: _,
            ruby_scale,
            ruby_visible: _,
            letter_spacing,
            writing_mode: _,
            text_color: _,
            background_color: _,
            override_css_color: _,
            color_scheme: _,
            non_linear: _,
            user_css,
            default_language,
            hyphenation: _,
        } = self;
        let positive = |name: &'static str, v: f32| -> Result<()> {
            if v.is_finite() && v > 0.0 {
                Ok(())
            } else {
                Err(invalid_setting(name, "must be a number greater than 0"))
            }
        };
        let not_negative = |name: &'static str, v: f32| -> Result<()> {
            if v.is_finite() && v >= 0.0 {
                Ok(())
            } else {
                Err(invalid_setting(
                    name,
                    "must be a number that is not negative",
                ))
            }
        };
        positive("page_width", *page_width)?;
        positive("page_height", *page_height)?;
        if let Some(margin) = *margin {
            not_negative("margin", margin)?;
        }
        for (name, side) in [
            ("margin_top", margin_top),
            ("margin_right", margin_right),
            ("margin_bottom", margin_bottom),
            ("margin_left", margin_left),
        ] {
            if let Some(v) = side {
                not_negative(name, *v)?;
            }
        }
        if let Some(v) = max_line_length {
            positive("max_line_length", *v)?;
        }
        positive("font_size", *font_size)?;
        if font_family.len() > MAX_FONT_FAMILY_BYTES {
            return Err(invalid_setting(
                "font_family",
                "must be at most 1,024 bytes long",
            ));
        }
        if latin_font_family
            .as_ref()
            .is_some_and(|family| family.len() > MAX_FONT_FAMILY_BYTES)
        {
            return Err(invalid_setting(
                "latin_font_family",
                "must be at most 1,024 bytes long",
            ));
        }
        if generic_families.values().any(|names| {
            names.len() > MAX_GENERIC_NAMES
                || names.iter().any(|name| name.len() > MAX_GENERIC_NAME_BYTES)
        }) {
            return Err(invalid_setting(
                "generic_families",
                "must have at most 32 names of at most 1,024 bytes each for a generic family",
            ));
        }
        if generic_families.values().flatten().any(|name| {
            let name = name.trim();
            name.contains(',')
                || ['"', '\'']
                    .iter()
                    .any(|&q| name.len() > 1 && name.starts_with(q) && name.ends_with(q))
        }) {
            return Err(invalid_setting(
                "generic_families",
                "takes one family name per entry, without commas or surrounding quotes",
            ));
        }
        if default_language
            .as_ref()
            .is_some_and(|tag| tag.len() > MAX_LANGUAGE_BYTES)
        {
            return Err(invalid_setting(
                "default_language",
                "must be at most 1,024 bytes long",
            ));
        }
        if user_css
            .as_ref()
            .is_some_and(|css| css.len() > MAX_USER_CSS_BYTES)
        {
            return Err(invalid_setting("user_css", "must be at most 256 KiB long"));
        }
        if let Some(v) = line_pitch {
            positive("line_pitch", *v)?;
        }
        positive("ruby_scale", *ruby_scale)?;
        if !letter_spacing.is_finite() {
            return Err(invalid_setting("letter_spacing", "must be a finite number"));
        }
        Ok(())
    }

    /// The numbers a layout actually uses: these settings with every number
    /// inside its range (the table of [`validate`](LayoutSettings::validate)).
    /// An application can show them in its settings screen. Values inside their
    /// range are returned unchanged. The ranges of some fields depend on others
    /// (a margin on the page size, the font size on the area left by the
    /// margins), so they cannot be read from the table alone.
    ///
    /// Numbers that are not finite are left as they are: check the settings with
    /// [`validate`](LayoutSettings::validate) first.
    #[must_use]
    pub fn normalized(&self) -> LayoutSettings {
        // 欄を足すとコンパイルエラーになるように、`..` を付けずにすべての欄を取り出す。
        // 数の欄を足したら、下で範囲に入れる。
        let LayoutSettings {
            page_width: _,
            page_height: _,
            margin: _,
            margin_top: _,
            margin_right: _,
            margin_bottom: _,
            margin_left: _,
            first_page_side: _,
            max_line_length: _,
            font_size: _,
            font_family: _,
            override_css_font_family: _,
            latin_font_family: _,
            generic_families: _,
            line_pitch: _,
            line_pitch_mode: _,
            ruby_scale: _,
            ruby_visible: _,
            letter_spacing: _,
            writing_mode: _,
            text_color: _,
            background_color: _,
            override_css_color: _,
            color_scheme: _,
            non_linear: _,
            user_css: _,
            default_language: _,
            hyphenation: _,
        } = self;
        let mut out = self.clone();
        out.page_width = self.page_width.clamp(MIN_PAGE_SIDE, MAX_PAGE_SIDE);
        out.page_height = self.page_height.clamp(MIN_PAGE_SIDE, MAX_PAGE_SIDE);
        let (cap_w, cap_h) = (out.page_width / 3.0, out.page_height / 3.0);
        // 全辺の `margin` は広いほうの向きの 1/3 まで。辺ごとの 1/3 は、組むときに掛ける。
        out.margin = self.margin.map(|v| v.clamp(0.0, cap_w.max(cap_h)));
        // 辺ごとの余白は、その辺の向きの 1/3 まで。
        let side = |v: Option<f32>, cap: f32| v.map(|v| v.clamp(0.0, cap));
        out.margin_top = side(self.margin_top, cap_h);
        out.margin_right = side(self.margin_right, cap_w);
        out.margin_bottom = side(self.margin_bottom, cap_h);
        out.margin_left = side(self.margin_left, cap_w);
        // 字の大きさは、設定の余白を引いた区画まで。指定の無い辺は既定の 45 とみなす。本の `@page` が
        // もっと広い余白を言う辺は、組むときに余白の側を縮める。
        let edge = |v: Option<f32>, cap: f32| v.or(out.margin).unwrap_or(DEFAULT_MARGIN).min(cap);
        let area_w = out.page_width - edge(out.margin_left, cap_w) - edge(out.margin_right, cap_w);
        let area_h = out.page_height - edge(out.margin_top, cap_h) - edge(out.margin_bottom, cap_h);
        out.font_size = self
            .font_size
            .clamp(MIN_FONT_SIZE, area_w.min(area_h).max(MIN_FONT_SIZE));
        let size = out.font_size;
        out.line_pitch = self.line_pitch.map(|v| v.clamp(0.5 * size, 10.0 * size));
        out.ruby_scale = self.ruby_scale.clamp(0.2, 1.0);
        out.letter_spacing = self.letter_spacing.clamp(-0.5 * size, 2.0 * size);
        out.max_line_length = self.max_line_length.map(|v| v.max(size));
        out
    }

    /// [`validate`](LayoutSettings::validate) and the ranges, in one step:
    /// the settings a layout entry point lays out with.
    pub(crate) fn checked(&self) -> Result<LayoutSettings> {
        self.validate()?;
        Ok(self.normalized())
    }

    /// `margin`, or the margin used when neither the settings nor the book's
    /// `@page` give one. For the expected positions of the tests.
    #[cfg(test)]
    pub(crate) fn uniform_margin(&self) -> f32 {
        self.margin.unwrap_or(DEFAULT_MARGIN)
    }

    /// The form of Han characters `default_language` decides, if it does.
    pub(crate) fn default_han(&self) -> Option<crate::font_order::HanForm> {
        self.default_language
            .as_deref()
            .and_then(crate::font_order::HanForm::of_language)
    }

    /// `default_language` が決める、語を分ける辞書の選び方。
    pub(crate) fn default_word_lang(&self) -> Option<layout::hyphenate::WordLang> {
        self.default_language
            .as_deref()
            .and_then(layout::hyphenate::WordLang::of_tag)
    }

    /// Whether `default_language` names a language other than Japanese, Korean and Chinese.
    pub(crate) fn default_latin(&self) -> bool {
        self.default_language
            .as_deref()
            .is_some_and(crate::font_order::HanForm::names_other_language)
    }
}

/// One loaded `@font-face` face: the CSS family it answers to, the
/// weight/style its descriptors declare, and the family name the
/// font file itself reports. Several faces may share one CSS
/// family (regular/bold/italic); layout picks the closest match
/// for the run's weight and slant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FontAlias {
    pub family: String, // lowercased CSS family
    pub weight: u16,
    pub weight_max: u16,
    pub italic: bool,
    pub actual: String,
    /// `unicode-range` of the face; empty = all codepoints.
    pub unicode_ranges: std::sync::Arc<[(u32, u32)]>,
    /// 面の字体を、初めて読むときにほどく。
    pub lazy: bool,
    /// この面を宣言した `@font-face` の番号（[`chapter_fonts::Declaration`]）。
    pub declared: Vec<crate::chapter_fonts::Declaration>,
}

/// The typesetting engine: owns the fonts ([`Fonts`]) that the glyphs of
/// laid-out pages refer to, and makes a [`BookSession`] for each book to lay
/// out ([`Engine::session`]).
///
/// Glyph placements stay valid as long as the engine, a session or a clone of
/// [`Engine::fonts`] lives; a renderer borrows [`Engine::fonts`] to rasterise
/// glyphs. An engine is `Send + Sync`; loading and removing a font take
/// `&mut self`, so share one between threads behind a lock of your own.
pub struct Engine {
    fonts: Fonts,
    /// Upper bound on layout worker threads; `0` is automatic.
    max_layout_threads: usize,
    /// 組むときの上限。
    ceilings: layout::Ceilings,
    /// 利用者の字体 1 つの大きさの上限。
    max_user_font_bytes: usize,
}

impl Default for Engine {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for Engine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Engine")
            .field("fonts", &self.fonts)
            .field("max_layout_threads", &self.max_layout_threads)
            .finish_non_exhaustive()
    }
}

/// Settings that are chosen once, when an [`Engine`] is built.
///
/// Get one from [`Engine::builder`]. These settings do not change the
/// pages an engine lays out (the same book and [`LayoutSettings`] give the
/// same pages for any value), so they are not part of [`LayoutSettings`].
///
/// ```
/// use hayate_kumihan::Engine;
///
/// let engine = Engine::builder().max_layout_threads(2).build();
/// # let _ = engine;
/// ```
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct EngineBuilder {
    system_fonts: bool,
    max_layout_threads: usize,
    ceilings: layout::Ceilings,
    max_user_font_bytes: usize,
}

impl Default for EngineBuilder {
    fn default() -> Self {
        Self {
            system_fonts: true,
            max_layout_threads: 0,
            ceilings: layout::Ceilings::default(),
            max_user_font_bytes: MAX_USER_FONT_BYTES,
        }
    }
}

impl EngineBuilder {
    /// Whether to load the fonts installed on this machine (default
    /// `true`). Turn it off for layout that does not depend on the
    /// machine, such as a server or a test: only fonts you load with
    /// [`Engine::load_user_font_bytes`] and the fonts embedded in books
    /// are then available.
    pub fn system_fonts(mut self, enabled: bool) -> Self {
        self.system_fonts = enabled;
        self
    }

    /// Upper bound on worker threads for whole-book layout
    /// ([`BookSession::layout`]). `0` (default) is automatic: up to
    /// 4 workers, but only once the worker pool is warm or the
    /// book is large, because a cold worker's first shaping
    /// (font matching over every system face) costs more than
    /// serial layout saves on small books. An explicit value
    /// above 1 always parallelises (capped at 8); `1` forces
    /// serial layout. The output is identical either way.
    pub fn max_layout_threads(mut self, threads: usize) -> Self {
        self.max_layout_threads = threads;
        self
    }

    /// Lower the number of items one chapter puts on its pages (the default and
    /// the most is 2,000,000). Layout of the chapter stops there and reports
    /// [`LayoutWarningKind::LimitReached`], so it uses less memory on a small
    /// device. A larger value is taken as the default, and `0` as `1`.
    ///
    /// Each line of text counts as one item too (see [`Page::lines`]), so that
    /// lines with nothing on them are bounded. A chapter near the limit is
    /// therefore cut earlier than it would be for its items alone. Its first
    /// item is kept even when the limit is too low for it and its line. However
    /// low the limit, one paragraph makes up to 16 items before they are cut.
    ///
    /// A lowered limit is part of [`Engine::layout_environment_key`], because it
    /// can change the pages.
    pub fn max_display_items(mut self, items: usize) -> Self {
        self.ceilings = self.ceilings.with_items(items);
        self
    }

    /// Lower the number of pages one chapter is cut at (the default and the
    /// most is 100,000), in the same way as
    /// [`max_display_items`](EngineBuilder::max_display_items). A cut chapter
    /// has at most that many pages.
    ///
    /// Both limits are per chapter and do not bound what a whole book takes. A
    /// caller that wants to bound memory also lays out one chapter at a time
    /// ([`BookSession::layout_chapter`]).
    pub fn max_pages(mut self, pages: usize) -> Self {
        self.ceilings = self.ceilings.with_pages(pages);
        self
    }

    /// Lower the size of one font [`Engine::load_user_font_bytes`] and
    /// [`Engine::load_user_font_file`] accept (at most 64 MiB, which is the
    /// default). A larger font is refused with [`ErrorKind::LimitExceeded`].
    /// A larger value is taken as the default, and `0` refuses every font.
    pub fn max_user_font_bytes(mut self, bytes: u64) -> Self {
        self.max_user_font_bytes = usize::try_from(bytes)
            .unwrap_or(MAX_USER_FONT_BYTES)
            .min(MAX_USER_FONT_BYTES);
        self
    }

    /// Build the engine.
    pub fn build(self) -> Engine {
        let (locale, db) = if self.system_fonts {
            fonts::system_locale_and_db()
        } else {
            ("en-US".to_string(), fontdb::Database::new())
        };
        let system = fonts::new_font_system(locale, db);
        // `mut` is only needed by the test-font registration below.
        #[cfg_attr(not(test), allow(unused_mut))]
        let mut engine = Engine {
            fonts: Fonts::new(system),
            max_layout_threads: self.max_layout_threads,
            ceilings: self.ceilings,
            max_user_font_bytes: self.max_user_font_bytes,
        };
        // Tests must not depend on the machine's fonts: they always
        // register the small subset font kept in `tests/fonts`
        // (OFL, see its README). `HAYATE_TEST_FONT` names an extra
        // font file (any TTF/OTF/TTC) to register as well.
        #[cfg(test)]
        {
            engine
                .fonts
                .lock()
                .system
                .db_mut()
                .load_font_data(include_bytes!("../tests/fonts/HayateTestSerif.ttf").to_vec());
            engine.fonts.lock().refresh_environment_key();
            if let Some(path) = std::env::var_os("HAYATE_TEST_FONT") {
                let _ = engine.load_user_font_file(path);
            }
        }
        engine
    }
}

/// The most bytes of a font file that [`Engine::load_user_font_bytes`] and [`Engine::load_user_font_file`] take.
const MAX_USER_FONT_BYTES: usize = 64 * 1024 * 1024;

impl Engine {
    /// An engine with the default settings: the machine's fonts are
    /// loaded and the number of layout threads is automatic. Same as
    /// `Engine::builder().build()`.
    pub fn new() -> Self {
        Self::builder().build()
    }

    /// Load the hyphenation patterns of a language, so that Latin words in it
    /// are split at line ends where the CSS `hyphens` allows. Patterns already
    /// loaded for the language are replaced, and `en` replaces the bundled
    /// American English ones (`en-US` is taken as `en`).
    ///
    /// `language` is a language tag such as `de`, `de-CH` or `sr-Latn`. Words
    /// are looked up by language, script and region, then by language and
    /// script, then by language and region, and then by language alone, so
    /// `de` also serves `de-AT`. Variants such as `1901` or `1996` are not looked
    /// at, so `de-1901` and `de-1996` are the same language. The common
    /// three-letter codes, such as `ger` or `deu`, are read as their two-letter
    /// forms (a code that is not among them is its own language), and `no` as
    /// `nb`. Books that are laid out after this call use the
    /// new patterns, and [`layout_environment_key`](Engine::layout_environment_key)
    /// changes.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] for a tag that names no language or names
    /// Japanese, Chinese or Korean (their text is not split by a dictionary of
    /// its own), and [`ErrorKind::LimitExceeded`] for more than 64 languages.
    pub fn set_hyphenation(&self, language: &str, patterns: HyphenationPatterns) -> Result<()> {
        self.fonts.set_hyphenation(language, patterns)
    }

    /// Remove the patterns loaded for a language with
    /// [`set_hyphenation`](Engine::set_hyphenation), and return whether there
    /// were any. The tag is read as in that method. After removing `en`, the
    /// bundled American English patterns are used again.
    pub fn remove_hyphenation(&self, language: &str) -> bool {
        self.fonts.remove_hyphenation(language)
    }

    /// The languages that words are split in, as lower-case tags in order: the
    /// ones loaded with [`set_hyphenation`](Engine::set_hyphenation) and `en`,
    /// bundled when the `hyphenation-en` feature is on.
    pub fn hyphenation_languages(&self) -> Vec<String> {
        self.fonts.dictionaries().languages()
    }

    /// Start building an engine with non-default settings.
    pub fn builder() -> EngineBuilder {
        EngineBuilder::default()
    }

    /// True when the font database holds at least one face that is not a book's.
    #[cfg(test)]
    fn has_fonts(&self) -> bool {
        self.fonts.has_fonts(false)
    }

    /// Whether the fonts of this machine and those you loaded have a glyph
    /// for every character of `text`, so that a user can be told to install a
    /// font before a book is opened. Spaces, control characters and
    /// characters that are never drawn (such as variation selectors) are not
    /// looked for, so it is `true` for an empty text.
    ///
    /// Fonts embedded in books are left out, as each serves only the text of
    /// its book that names it. A book may therefore be drawn in full although
    /// this is `false`. [`LayoutWarningKind::GlyphsMissing`] tells what a
    /// layout actually could not draw.
    ///
    /// ```
    /// use hayate_kumihan::Engine;
    ///
    /// let engine = Engine::builder().system_fonts(false).build();
    /// assert!(engine.covers(""));
    /// assert!(!engine.covers("A"));
    /// ```
    pub fn covers(&self, text: &str) -> bool {
        self.fonts.covers(text)
    }

    /// Load a user-chosen font (e.g. a reading UD font the host
    /// bundles or the user picked from disk) into the font
    /// system. Accepts TTF/OTF/TTC and WOFF/WOFF2 bytes.
    /// Returns the family names the font provides; set one as
    /// [`LayoutSettings::font_family`] to typeset with it.
    /// Oversized or unparseable input is an error, never a
    /// panic. The same bytes loaded twice register once.
    ///
    /// A font loaded here is not trusted, even when its bytes are those of a
    /// font of the operating system, since an app may pass on a file that
    /// someone gave the user: reading one of its glyphs is limited, as
    /// [`Fonts::glyph_image`] describes.
    pub fn load_user_font_bytes(&mut self, bytes: &[u8]) -> Result<LoadedFont> {
        // 外部の字体の解析器（WOFF2 の展開など）が落ちても、呼ぶ側へ出さない。
        crate::book::guard(|| {
            if bytes.is_empty() || bytes.len() > self.max_user_font_bytes {
                return Err(Error::new(
                    ErrorKind::LimitExceeded,
                    "font size out of range",
                ));
            }
            let key = fonts::font_key(bytes);
            let known = self
                .fonts
                .lock()
                .loaded_fonts
                .get(&key)
                .map(|font| font.family.clone());
            if let Some(family) = known {
                return Ok(LoadedFont {
                    families: vec![family],
                });
            }
            let sfnt = if bytes.starts_with(b"wOFF") {
                decode_woff(bytes).ok_or_else(|| Error::corrupt("invalid WOFF font"))?
            } else if bytes.starts_with(b"wOF2") {
                decode_woff2(bytes).ok_or_else(|| Error::corrupt("invalid WOFF2 font"))?
            } else {
                bytes.to_vec()
            };
            // 面を足してから、利用者の字体として覚え、鍵を作り直すまでを、1 度のロックの中で行う。
            // 途中の状態を、組版が見ないようにするため。
            let mut state = self.fonts.lock();
            let ids = state
                .system
                .db_mut()
                .load_font_source(fontdb::Source::Binary(std::sync::Arc::new(sfnt)));
            // 面を足したときだけ、作業者の写しを古くする。
            if !ids.is_empty() {
                state.generation += 1;
                // 足した字体が、総称の行き先の候補になることがある。
                let os = state.system.os();
                fonts::resolve_generic_families(state.system.db_mut(), os);
            }
            let mut families: Vec<String> = Vec::new();
            for id in &ids {
                if let Some(face) = state.system.db().face(*id) {
                    for (family, _) in &face.families {
                        if !families.contains(family) {
                            families.push(family.clone());
                        }
                    }
                }
            }
            if families.is_empty() {
                state.refresh_environment_key();
                return Err(Error::corrupt("no usable font face in input"));
            }
            // 持ち手を作るときはロックを取らない。
            let hold = self.fonts.user_font_hold(ids.to_vec());
            state.loaded_fonts.insert(
                key,
                fonts::UserFont {
                    family: families[0].clone(),
                    hold,
                },
            );
            state.refresh_environment_key();
            Ok(LoadedFont { families })
        })
    }

    /// [`Engine::load_user_font_bytes`] from a file path.
    pub fn load_user_font_file(&mut self, path: impl AsRef<Path>) -> Result<LoadedFont> {
        use std::io::Read as _;
        let limit = self.max_user_font_bytes;
        // 大きさは読む前に確かめる（大きな物を全部メモリに読んでから断らない）。読む間に伸びた物も、
        // 上限を 1 バイト超えたところで止める。
        let too_large = || Error::new(ErrorKind::LimitExceeded, "font size out of range");
        let file = std::fs::File::open(path.as_ref())?;
        if file.metadata()?.len() > limit as u64 {
            return Err(too_large());
        }
        let mut bytes = Vec::new();
        file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
        if bytes.len() > limit {
            return Err(too_large());
        }
        self.load_user_font_bytes(&bytes)
    }

    /// Remove the fonts added with [`Engine::load_user_font_bytes`] and
    /// [`Engine::load_user_font_file`] that have a face of the family
    /// `family`, and say whether there was one. The name is matched as
    /// [`LayoutSettings::font_family`] matches it: the same spelling first,
    /// and otherwise without regard to ASCII letter case. The system's fonts
    /// and the fonts of books are not removed, and a system font of the same
    /// name is used again.
    ///
    /// A font file is removed as a whole: a font collection with faces of
    /// other families takes those away too.
    ///
    /// Layouts made after this call do not use the removed fonts, and the
    /// [`Engine::layout_environment_key`] changes; without other changes it
    /// is the key from before the fonts were added. Pages laid out before
    /// keep drawing with them, and their glyphs stay usable with
    /// [`Fonts::glyph_image`] and [`Fonts::font_data`], until the last of
    /// those pages (and every clone of them) is dropped. Adding the same
    /// bytes again registers new faces, so the old pages and the new ones do
    /// not share a [`FontId`].
    pub fn remove_user_font(&mut self, family: &str) -> bool {
        self.fonts.remove_user_font(family)
    }

    /// Family names currently available to typesetting
    /// (system fonts plus everything loaded so far), sorted.
    /// Hosts use this for a font picker.
    pub fn available_font_families(&self) -> Vec<String> {
        let mut families: Vec<String> = Vec::new();
        for face in self.fonts.lock().system.db().faces() {
            for (family, _) in &face.families {
                // 本の字体につけた内部の名前は、利用者に見せない。
                if family.starts_with(fonts::BOOK_FAMILY_PREFIX) {
                    continue;
                }
                if !families.contains(family) {
                    families.push(family.clone());
                }
            }
        }
        families.sort();
        families
    }

    /// The key of the fonts and limits this engine has for any book: the fonts of the
    /// system and the ones added with [`Engine::load_user_font_bytes`]. It
    /// changes when a font is added, and it is the same on another engine of
    /// a machine with the same fonts. The fonts that books embed are not part
    /// of it, so opening or closing a book does not change it; for the key of
    /// the fonts one book is laid out with, see
    /// [`BookSession::layout_environment_key`]. See [`LayoutEnvironmentKey`].
    pub fn layout_environment_key(&self) -> LayoutEnvironmentKey {
        self.ceilings.keyed(self.fonts.environment_key())
    }

    /// What the engine holds right now: the fonts added with `load_user_font_*`, the
    /// fonts that open books borrow, and the glyph images that renderers drew.
    pub fn stats(&self) -> EngineStats {
        let (glyph_cache_images, glyph_cache_bytes) = self.fonts.glyph_cache_size();
        let (reduced_color_glyphs, refused_color_glyphs) = self.fonts.color_glyph_limits();
        let (user_fonts, book_fonts) = {
            let state = self.fonts.lock();
            (state.loaded_fonts.len(), state.book_fonts.len())
        };
        let layout_workers = self.fonts.idle_workers();
        EngineStats {
            layout_workers,
            user_fonts,
            book_fonts,
            glyph_cache_images,
            glyph_cache_bytes,
            reduced_color_glyphs,
            refused_color_glyphs,
            refused_glyphs: self.fonts.refused_glyphs(),
        }
    }

    /// Give back what the engine remembers to make later work faster: glyph
    /// images and the outlines of colour glyphs, the faces it has loaded from
    /// the fonts with their shaping plans and fallback choices, and the font
    /// systems of idle layout workers. Loaded fonts and the fonts of open books
    /// stay, and results do not change: the next layout and drawing take as
    /// long as the first ones did, and read the font files again.
    ///
    /// It can be called at any time, from any thread. It waits for a chapter
    /// that another thread is laying out with the engine's own fonts, and for a
    /// glyph that another thread is drawing (up to about two seconds), so call it
    /// from another thread than the one that must not stall. The workers that a
    /// parallel layout is using are not taken from it; they are dropped when it
    /// ends. The glyphs that were refused are forgotten too, and are counted
    /// again the next time (see [`EngineStats`]). A font file that was replaced
    /// in the meantime is read as it is now.
    ///
    /// The memory goes back to the allocator, so the resident size of the
    /// process need not drop at once. Whether it goes back to the operating
    /// system depends on the application and its allocator; with glibc,
    /// `malloc_trim(0)` does that.
    ///
    /// Open books, sessions and renderers keep caches of their own, which this
    /// does not touch: see [`Book::release_memory`],
    /// [`BookSession::release_memory`], and, with the renderer of
    /// `hayate-kumihan-render-tiny-skia`:
    ///
    /// ```text
    /// // A book was closed.
    /// renderer.clear_image_cache();
    ///
    /// // The application went to the background.
    /// renderer.release_memory();
    /// session.release_memory();
    /// engine.release_memory();
    /// ```
    ///
    /// [`Fonts::clear_glyph_cache`](crate::fonts::Fonts::clear_glyph_cache)
    /// forgets only the glyph images and the outlines of colour glyphs.
    pub fn release_memory(&self) {
        self.fonts.release_memory();
    }

    /// The engine's fonts. A renderer can also take the fonts from the page
    /// it draws ([`Page::fonts`]). Clone the result to give it to another
    /// thread.
    pub fn fonts(&self) -> &Fonts {
        &self.fonts
    }
}

/// Decompress a WOFF2 font to sfnt via the `wuff` crate (pure
/// Rust, MIT). Wrapped in catch_unwind so a malformed embedded
/// font can never panic the reader; failures fall back to system
/// fonts.
/// Decompressed-font ceiling. Embedded fonts are untrusted;
/// expansion must be bounded before allocation, not after.
const MAX_FONT_BYTES: usize = 64 * 1024 * 1024;

/// WOFF2 の表の目録に書かれた、展開した表の長さの合計。展開に必要な大きさで、`None` は目録が
/// 読めない（切れている・数が合わない）こと。変換した表（`glyf`・`loca`・`hmtx`）は変換後の長さで数える。
fn woff2_uncompressed_size(data: &[u8]) -> Option<u64> {
    /// UIntBase128: 1〜5 バイト。先頭の 0x80（無駄な 0）と 32 ビットを超える値は不正。
    fn base128(data: &[u8], at: &mut usize) -> Option<u32> {
        let mut value: u32 = 0;
        for i in 0..5 {
            let byte = *data.get(*at)?;
            *at += 1;
            if i == 0 && byte == 0x80 {
                return None;
            }
            if value > (u32::MAX >> 7) {
                return None;
            }
            value = (value << 7) | u32::from(byte & 0x7f);
            if byte & 0x80 == 0 {
                return Some(value);
            }
        }
        None
    }
    if data.len() < 48 || !data.starts_with(b"wOF2") {
        return None;
    }
    let tables = usize::from(u16::from_be_bytes([data[12], data[13]]));
    let mut at = 48;
    let mut total: u64 = 0;
    for _ in 0..tables {
        let flags = *data.get(at)?;
        at += 1;
        let tag_index = flags & 0x3f;
        let version = flags >> 6;
        let mut glyf_or_loca = tag_index == 10 || tag_index == 11;
        if tag_index == 63 {
            let tag = data.get(at..at + 4)?;
            glyf_or_loca = tag == b"glyf" || tag == b"loca";
            at += 4;
        }
        let original = base128(data, &mut at)?;
        // `glyf`・`loca` は版 0 が変換あり、そのほかの表は版 0 が変換なし。
        let transformed = if glyf_or_loca {
            version == 0
        } else {
            version != 0
        };
        let stored = if transformed {
            base128(data, &mut at)?
        } else {
            original
        };
        total = total.checked_add(u64::from(stored))?;
    }
    Some(total)
}

fn decode_woff2(data: &[u8]) -> Option<Vec<u8>> {
    // WOFF2 header: totalSfntSize at offset 16. Reject fonts
    // whose declared decompressed size exceeds the cap before
    // handing bytes to the decompressor.
    let declared = data
        .get(16..20)
        .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize)?;
    if declared > MAX_FONT_BYTES {
        return None;
    }
    // ヘッダーの申告（totalSfntSize）は信用できない。wuff が展開に使うのは、表の目録に書かれた
    // 長さの合計で、その上限（128 MiB）はこちらの上限より大きい。目録の合計も先に確かめ、
    // 上限を超える字体は、wuff が展開用の領域を確保する前に断る。
    if woff2_uncompressed_size(data)? > MAX_FONT_BYTES as u64 {
        return None;
    }
    // ここで呼ぶのは依存クレート（wuff）だけで、壊れた入力で落ちるのを受けるのは製品の
    // 動きなので、試験でも落とし直さない（`book::reraise_in_tests` を通さない）。
    let out = std::panic::catch_unwind(|| wuff::decompress_woff2(data).ok())
        .ok()
        .flatten()?;
    if out.len() > MAX_FONT_BYTES {
        return None;
    }
    Some(out)
}

/// Decompress a WOFF (v1) font to a plain sfnt (TTF/OTF) byte
/// stream: zlib-decompress each table and rebuild the offset table
/// and checksums.
fn decode_woff(data: &[u8]) -> Option<Vec<u8>> {
    use std::io::Read;
    if data.len() < 44 || !data.starts_with(b"wOFF") {
        return None;
    }
    let u16_at = |off: usize| -> Option<u16> {
        data.get(off..off + 2)
            .map(|b| u16::from_be_bytes([b[0], b[1]]))
    };
    let u32_at = |off: usize| -> Option<u32> {
        data.get(off..off + 4)
            .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    };
    let flavor = u32_at(4)?;
    let num_tables = u16_at(12)? as usize;
    if num_tables == 0 || data.len() < 44 + num_tables * 20 {
        return None;
    }
    struct Table {
        tag: [u8; 4],
        data: Vec<u8>,
        checksum: u32,
    }
    let mut tables: Vec<Table> = Vec::with_capacity(num_tables);
    let mut total_orig = 0usize;
    for i in 0..num_tables {
        let dir = 44 + i * 20;
        let tag: [u8; 4] = data[dir..dir + 4].try_into().ok()?;
        let offset = u32_at(dir + 4)? as usize;
        let comp_len = u32_at(dir + 8)? as usize;
        let orig_len = u32_at(dir + 12)? as usize;
        let checksum = u32_at(dir + 16)?;
        // Bound expansion from the directory before allocating:
        // orig_len is attacker-controlled.
        total_orig = total_orig.checked_add(orig_len)?;
        if total_orig > MAX_FONT_BYTES {
            return None;
        }
        let raw = data.get(offset..offset.checked_add(comp_len)?)?;
        let table_data = if comp_len == orig_len {
            raw.to_vec()
        } else {
            let mut out = Vec::new();
            flate2::read::ZlibDecoder::new(raw)
                .take(orig_len as u64 + 1)
                .read_to_end(&mut out)
                .ok()?;
            if out.len() != orig_len {
                return None;
            }
            out
        };
        tables.push(Table {
            tag,
            data: table_data,
            checksum,
        });
    }
    // Rebuild sfnt: offset table + directory + 4-aligned tables.
    let header_len = 12 + num_tables * 16;
    let mut offsets = Vec::with_capacity(num_tables);
    let mut pos = header_len;
    for table in &tables {
        pos = pos.div_ceil(4) * 4;
        offsets.push(pos);
        pos += table.data.len();
    }
    let mut out = vec![0u8; pos];
    let entry_selector = (usize::BITS - num_tables.leading_zeros() - 1) as u16;
    let search_range = (16u32 << entry_selector) as u16;
    out[0..4].copy_from_slice(&flavor.to_be_bytes());
    out[4..6].copy_from_slice(&(num_tables as u16).to_be_bytes());
    out[6..8].copy_from_slice(&search_range.to_be_bytes());
    out[8..10].copy_from_slice(&entry_selector.to_be_bytes());
    // 表が 4096 以上だと 16 倍が u16 に収まらない（そういう sfnt は規格の外）。u32 で計算して
    // 下位 16 ビットを入れる（`u16` のまま掛けると、デバッグビルドで桁あふれで落ちる）。
    let range_shift = (16 * num_tables as u32 - (16u32 << entry_selector)) as u16;
    out[10..12].copy_from_slice(&range_shift.to_be_bytes());
    for (i, table) in tables.iter().enumerate() {
        let dir = 12 + i * 16;
        out[dir..dir + 4].copy_from_slice(&table.tag);
        out[dir + 4..dir + 8].copy_from_slice(&table.checksum.to_be_bytes());
        out[dir + 8..dir + 12].copy_from_slice(&(offsets[i] as u32).to_be_bytes());
        out[dir + 12..dir + 16].copy_from_slice(&(table.data.len() as u32).to_be_bytes());
        out[offsets[i]..offsets[i] + table.data.len()].copy_from_slice(&table.data);
    }
    // head.checkSumAdjustment: zero it, checksum the whole font,
    // store 0xB1B0AFBA - sum.
    if let Some(i) = tables.iter().position(|t| &t.tag == b"head") {
        let adj = offsets[i] + 8;
        if adj + 4 <= out.len() {
            out[adj..adj + 4].copy_from_slice(&[0, 0, 0, 0]);
            let sum = sfnt_checksum(&out);
            let adjustment = 0xB1B0_AFBAu32.wrapping_sub(sum);
            out[adj..adj + 4].copy_from_slice(&adjustment.to_be_bytes());
        }
    }
    Some(out)
}

fn sfnt_checksum(data: &[u8]) -> u32 {
    let mut sum = 0u32;
    for chunk in data.chunks(4) {
        let mut word = [0u8; 4];
        word[..chunk.len()].copy_from_slice(chunk);
        sum = sum.wrapping_add(u32::from_be_bytes(word));
    }
    sum
}

/// Merge strip pages into one trimmed continuous page.
fn merge_scroll_pages(
    pages: Vec<Page>,
    chapter_index: usize,
    settings: &LayoutSettings,
    screen: layout::PageGeometry,
    vertical: bool,
    stacked: bool,
) -> Page {
    let mut merged = Page {
        width: settings.page_width,
        height: settings.page_height,
        content: Rect::new(0.0, 0.0, 0.0, 0.0),
        items: Vec::new().into(),
        links: Vec::new(),
        lines: Vec::new(),
        ligatures: None,
        groups: None,
        spread_pages: Vec::new(),
        text_layers: Vec::new(),
        chapter_index,
        char_start: CharOffset::new(0),
        char_end: CharOffset::new(0),
        moved: Box::default(),
        resume: None,
        vertical,
        lines_reversed: false,
        inline_reversed: false,
        background: settings.background_color,
        lease: None,
        user_fonts: None,
        flow_used: 0.0,
    };
    if pages.is_empty() {
        merged.content = screen.content_rect_in(merged.width, merged.height);
        return merged;
    }
    merged.background = pages[0].background.or(settings.background_color);
    merged.char_start = pages
        .first()
        .map(|p| p.char_start)
        .unwrap_or(CharOffset::new(0));
    merged.char_end = pages
        .last()
        .map(|p| p.char_end)
        .unwrap_or(CharOffset::new(0));
    merged.moved = pages.iter().flat_map(|p| p.moved.iter().copied()).collect();
    // 縦の流しの帯は右から左へ、それ以外は上から下へ、読む順に置く。
    let turned = vertical && !stacked;
    // 流れの方向に測った、今の帯の置き場所と、置いた中身の終わり。縦の流しは右の辺から測る。
    let mut origin = 0.0f32;
    let mut end = 0.0f32;
    // 帯の始めの余白。流しの帯はここから行を置く。
    let margin = if turned { screen.right } else { screen.top };
    for (i, mut page) in pages.into_iter().enumerate() {
        // 流しの帯は、前の帯の行の箱と中身が終わる所に、後の帯の行の始まりを合わせる。重ねた帯は
        // 1 枚が 1 ページで、中身がページからはみ出した所だけ、次の帯を後ろへ送る。
        if i > 0 {
            origin = if stacked {
                (origin + settings.page_height).max(end)
            } else {
                end - margin
            };
        }
        let (dx, dy) = if turned {
            (-origin, 0.0)
        } else {
            (0.0, origin)
        };
        if !stacked {
            end = end.max(origin + margin + page.flow_used);
        }
        for rect in page.item_bounds() {
            end = end.max(
                origin
                    + if turned {
                        page.width - rect.x
                    } else {
                        rect.y + rect.height
                    },
            );
        }
        // `translate` は、ページの座標で持つ切り抜きも一緒に動かす。
        page.translate(dx, dy);
        merged.append(page);
    }
    // Trim to content bounds plus margin. Vertical content is
    // anchored at the right of the huge strip, so shift it to
    // the left edge first.
    let bounds = merged.item_bounds().fold(
        (
            f32::INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
        ),
        |(min_x, min_y, max_x, max_y), rect| {
            let Rect {
                x,
                y,
                width: w,
                height: h,
            } = rect;
            (
                min_x.min(x),
                min_y.min(y),
                max_x.max(x + w),
                max_y.max(y + h),
            )
        },
    );
    if bounds.0.is_finite() {
        if stacked {
            merged.width = settings.page_width;
            merged.height = bounds.3 + screen.bottom;
        } else if vertical {
            merged.translate(screen.left - bounds.0, 0.0);
            merged.width = (bounds.2 - bounds.0) + (screen.left + screen.right);
            merged.height = settings.page_height;
        } else {
            merged.width = settings.page_width;
            merged.height = bounds.3 + screen.bottom;
        }
    }
    // 帯に組んだときに残した空行の位置を、つないだ範囲で決める。
    merged.clamp_line_ranges(false);
    // The bands are composed: order the whole page, not each band.
    merged.sort_by_paint_order();
    // 帯を足して伸びた配列の余りを返す。
    merged.items.shrink_to_fit();
    merged.items.pack(merged.vertical);
    merged.links.shrink_to_fit();
    merged.lines.shrink_to_fit();
    merged.content = screen.content_rect_in(merged.width, merged.height);
    merged
}

/// The settings that were the default before the default became the size of
/// CSS pixels (a page of 1200 x 1600, a font size of 42 and a margin of 90).
/// A test that checks a position by its number in that page keeps them.
#[cfg(test)]
fn earlier_default_settings() -> LayoutSettings {
    LayoutSettings {
        page_width: 1200.0,
        page_height: 1600.0,
        margin: Some(90.0),
        font_size: 42.0,
        ..LayoutSettings::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::{BookParts, ChapterPart};

    fn book_with(xhtml: &str) -> Book {
        BookParts {
            title: String::new(),
            chapters: vec![ChapterPart {
                href: "OEBPS/chap1.xhtml".to_string(),
                xhtml: xhtml.to_string().into(),
                linear: true,
                ..Default::default()
            }],
            vertical: true,
            css: String::new(),
            css_files: Vec::new(),
            fonts: Default::default(),
            images: Default::default(),
            toc: Vec::new(),
            metadata: Default::default(),
            cover: None,
            fixed_layout: false,
            ..Default::default()
        }
        .into_book()
    }

    #[test]
    fn woff_decodes_to_sfnt_with_valid_checksum() {
        use std::io::Write;
        // Build a minimal WOFF: head (54 bytes) + name table,
        // zlib-compressed.
        let head = vec![0u8; 54];
        let name = b"test-name-table".to_vec();
        let compress = |data: &[u8]| {
            let mut enc =
                flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
            enc.write_all(data).unwrap();
            enc.finish().unwrap()
        };
        let tables: [(&[u8; 4], Vec<u8>); 2] = [(b"head", head), (b"name", name)];
        let mut woff = Vec::new();
        woff.extend_from_slice(b"wOFF");
        woff.extend_from_slice(&0x0001_0000u32.to_be_bytes()); // flavor
        woff.extend_from_slice(&0u32.to_be_bytes()); // length (patched below)
        woff.extend_from_slice(&2u16.to_be_bytes()); // numTables
        woff.extend_from_slice(&0u16.to_be_bytes()); // reserved
        woff.extend_from_slice(&0u32.to_be_bytes()); // totalSfntSize
        woff.extend_from_slice(&[0u8; 24]); // version + meta/priv
        let dir_len = 44 + 2 * 20;
        let mut offset = dir_len;
        let mut blobs = Vec::new();
        for (tag, data) in &tables {
            let comp = compress(data);
            woff.extend_from_slice(*tag);
            woff.extend_from_slice(&(offset as u32).to_be_bytes());
            woff.extend_from_slice(&(comp.len() as u32).to_be_bytes());
            woff.extend_from_slice(&(data.len() as u32).to_be_bytes());
            woff.extend_from_slice(&sfnt_checksum(data).to_be_bytes());
            offset += comp.len();
            blobs.push(comp);
        }
        for blob in blobs {
            woff.extend_from_slice(&blob);
        }
        let total = woff.len() as u32;
        woff[8..12].copy_from_slice(&total.to_be_bytes());

        let sfnt = decode_woff(&woff).expect("woff decodes");
        assert_eq!(&sfnt[0..4], &0x0001_0000u32.to_be_bytes());
        assert_eq!(u16::from_be_bytes([sfnt[4], sfnt[5]]), 2);
        // Whole-font checksum including adjustment is the magic.
        assert_eq!(sfnt_checksum(&sfnt), 0xB1B0_AFBA);
        assert!(decode_woff(b"wOF2....").is_none());
        assert!(decode_woff2(b"wOF2....").is_none());
        assert!(decode_woff2(b"not a font").is_none());
        assert!(decode_woff(b"not a font").is_none());
    }

    #[test]
    fn search_ignores_ruby_readings_and_whitespace() {
        let book = book_with(
            "<html><body><p>彼は<ruby>漢字<rt>かんじ</rt></ruby>を書いた。             次の行 へ続く。</p></body></html>",
        );
        assert_eq!(
            book.search("かんじ", &SearchOptions::default())
                .unwrap_or_default()
                .hits
                .len(),
            0
        );
        let hits = book
            .search("漢字", &SearchOptions::default())
            .unwrap_or_default()
            .hits;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].position().char_offset, CharOffset::new(2));
        // Query whitespace matches a whitespace run in the text.
        assert_eq!(
            book.search("行 へ", &SearchOptions::default())
                .unwrap_or_default()
                .hits
                .len(),
            1
        );
        assert_eq!(
            book.search("  ", &SearchOptions::default())
                .unwrap_or_default()
                .hits
                .len(),
            0
        );
    }

    /// 固定レイアウトのページを拡大すると、`transform` の移動の長さも一緒に大きくなる。
    #[test]
    fn a_scaled_fixed_layout_page_scales_transform_moves() {
        let engine = Engine::new();
        let mut book = book_with(
            "<html><body style=\"writing-mode:vertical-rl\">\
             <p style=\"transform:translate(-100px,40px)\"><u>固定</u></p></body></html>",
        );
        book.fixed_layout = true;
        book.fixed_layout_pages = vec![crate::book::FixedLayoutPage {
            reflowable: false,
            stretched: Default::default(),
            spine_index: 0,
            chapter_index: Some(0),
            href: "OEBPS/chap1.xhtml".to_string(),
            idref: None,
            linear: true,
            width: Some(600),
            height: Some(800),
            image: None,
            page_spread: None,
            text_map: None,
            has_more_than_image: false,
        }];
        let lay = |scale: f32| {
            engine
                .session(book.clone())
                .unwrap()
                .fixed_layout_single_page_typeset(
                    0,
                    Size::new(600.0 * scale, 800.0 * scale),
                    &LayoutSettings::default(),
                )
                .unwrap()
                .page
        };
        // 項目の左上が描かれる所。
        let drawn = |page: &Page| -> Vec<(f32, f32)> {
            page.items
                .iter()
                .map(|item| {
                    let r = item.bounds();
                    let m = item.effects().transform.unwrap_or(Transform::identity());
                    let p = m.apply((0.0, 0.0));
                    (r.x + p.x, r.y + p.y)
                })
                .collect()
        };
        let (one, two) = (drawn(&lay(1.0)), drawn(&lay(2.0)));
        assert!(one.len() > 2);
        assert_eq!(one.len(), two.len());
        for (a, b) in one.iter().zip(&two) {
            assert!(
                (a.0 * 2.0 - b.0).abs() < 0.05 && (a.1 * 2.0 - b.1).abs() < 0.05,
                "{a:?} scaled twice is {b:?}"
            );
        }
    }

    /// 固定レイアウトの字のページで 1 字ずつ要素を置いても、整形は字ごとに 1 回しか呼ばない。
    #[test]
    fn a_fixed_layout_page_with_an_element_per_character_shapes_each_character_once() {
        let engine = Engine::new();
        let calls = |body: &str| {
            let mut book = book_with(&format!("<html><body>{body}</body></html>"));
            book.vertical = false;
            book.fixed_layout = true;
            book.fixed_layout_pages = vec![crate::book::FixedLayoutPage {
                spine_index: 0,
                chapter_index: Some(0),
                href: "OEBPS/chap1.xhtml".to_string(),
                idref: None,
                linear: true,
                reflowable: false,
                width: Some(600),
                height: Some(800),
                image: None,
                page_spread: None,
                text_map: None,
                has_more_than_image: false,
                stretched: Default::default(),
            }];
            let mut session = engine.session(book).unwrap();
            let before = crate::layout::SHAPE_CALLS.get();
            session
                .fixed_layout_single_page_typeset(
                    0,
                    Size::new(600.0, 800.0),
                    &LayoutSettings::default(),
                )
                .unwrap();
            crate::layout::SHAPE_CALLS.get() - before
        };
        let at = "position:absolute;left:10px;top:10px";
        let blocks = |n: usize| format!(r#"<div style="{at}">a</div>"#).repeat(n);
        let spans = |n: usize| {
            let spans = format!(r#"<span style="{at}">a</span>"#).repeat(n);
            format!("<p>{spans}</p>")
        };
        assert_eq!(calls(&blocks(200)) - calls(&blocks(100)), 100);
        assert_eq!(calls(&spans(200)) - calls(&spans(100)), 100);
    }

    /// 固定レイアウトの字のページの向きは、本が縦組みと推定されていても、スタイルの指定で決まる。
    #[test]
    fn a_fixed_layout_text_page_of_a_vertical_book_is_horizontal_without_a_writing_mode() {
        let engine = Engine::new();
        let direction = |css: &str| {
            let mut book = book_with("<html><body><p>あい</p></body></html>");
            book.css = css.to_string();
            book.vertical = true;
            book.fixed_layout = true;
            book.fixed_layout_pages = vec![crate::book::FixedLayoutPage {
                spine_index: 0,
                chapter_index: Some(0),
                href: "OEBPS/chap1.xhtml".to_string(),
                idref: None,
                linear: true,
                reflowable: false,
                width: Some(600),
                height: Some(800),
                image: None,
                page_spread: None,
                text_map: None,
                has_more_than_image: false,
                stretched: Default::default(),
            }];
            engine
                .session(book)
                .unwrap()
                .fixed_layout_single_page_typeset(
                    0,
                    Size::new(600.0, 800.0),
                    &LayoutSettings::default(),
                )
                .unwrap()
                .page
                .writing_mode()
        };
        assert_eq!(direction(""), WritingMode::Horizontal);
        assert_eq!(
            direction("html { writing-mode: vertical-rl }"),
            WritingMode::Vertical
        );
    }

    /// 固定レイアウトの字のページは紙の左上を原点にする。設定の余白も本の `@page` の余白も使わず、
    /// `body` の既定の余白 (8px) だけを空ける。
    #[test]
    fn a_fixed_layout_text_page_has_no_margin_from_settings_or_page_rule() {
        let engine = Engine::new();
        let first_x = |css: &str, margin: Option<f32>| {
            let mut book = book_with("<html><body><p>あいうえお</p></body></html>");
            book.css = format!("p {{ text-indent: 0 }} {css}");
            book.vertical = false;
            book.fixed_layout = true;
            // 固定レイアウトは本の向きで組むので、横書きの本にする。
            book.vertical = false;
            book.fixed_layout_pages = vec![crate::book::FixedLayoutPage {
                spine_index: 0,
                chapter_index: Some(0),
                href: "OEBPS/chap1.xhtml".to_string(),
                idref: None,
                linear: true,
                reflowable: false,
                stretched: Default::default(),
                width: Some(600),
                height: Some(800),
                image: None,
                page_spread: None,
                text_map: None,
                has_more_than_image: false,
            }];
            let settings = LayoutSettings {
                page_width: 300.0,
                page_height: 400.0,
                margin,
                ..LayoutSettings::default()
            };
            let page = engine
                .session(book)
                .unwrap()
                .fixed_layout_single_page_typeset(0, Size::new(600.0, 800.0), &settings)
                .unwrap()
                .page;
            page.items
                .iter()
                .find_map(|item| match item {
                    DisplayItem::Glyph(g) => Some(g.x),
                    _ => None,
                })
                .unwrap()
        };
        assert_eq!(first_x("", None), 8.0);
        assert_eq!(first_x("", Some(45.0)), 8.0);
        assert_eq!(first_x("@page { margin: 10px }", None), 8.0);
        assert_eq!(first_x("@page { margin: 10px }", Some(45.0)), 8.0);
    }

    #[test]
    fn fixed_layout_text_page_is_typeset() {
        let engine = Engine::new();
        let mut book = book_with("<html><body><p>固定の本文です。</p></body></html>");
        book.fixed_layout = true;
        book.fixed_layout_pages = vec![crate::book::FixedLayoutPage {
            reflowable: false,
            stretched: Default::default(),
            spine_index: 0,
            chapter_index: Some(0),
            href: "OEBPS/chap1.xhtml".to_string(),
            idref: None,
            linear: true,
            width: Some(600),
            height: Some(800),
            image: None,
            page_spread: None,
            text_map: None,
            has_more_than_image: false,
        }];
        // Image-only path leaves it empty; typeset path fills it.
        let empty = book
            .fixed_layout_single_page(0, Size::new(1200.0, 1600.0))
            .unwrap();
        assert!(empty.page.items.is_empty());
        let page = engine
            .session(book.clone())
            .unwrap()
            .fixed_layout_single_page_typeset(
                0,
                Size::new(1200.0, 1600.0),
                &LayoutSettings::default(),
            )
            .unwrap()
            .page;
        let glyphs: Vec<_> = page
            .items
            .iter()
            .filter_map(|item| match item {
                DisplayItem::Glyph(g) => Some(g),
                _ => None,
            })
            .collect();
        assert!(!glyphs.is_empty());
        assert!(glyphs
            .iter()
            .all(|g| g.x >= 0.0 && g.x < 1200.0 && g.y >= 0.0 && g.y < 1600.0));
    }

    #[test]
    fn per_side_margins_and_max_line_length() {
        let engine = Engine::new();
        let book = book_with("<html><body><p>海が見えた。山も見えた。</p></body></html>");
        let glyph_bounds = |pages: &[Page]| {
            let mut bounds = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
            for page in pages {
                for item in &page.items {
                    if let DisplayItem::Glyph(g) = item {
                        bounds.0 = bounds.0.min(g.x);
                        bounds.1 = bounds.1.min(g.y);
                        bounds.2 = bounds.2.max(g.x + g.cell_w);
                        bounds.3 = bounds.3.max(g.y + g.cell_h);
                    }
                }
            }
            bounds
        };
        // Horizontal, wide left margin: text starts further right.
        let settings = LayoutSettings {
            writing_mode: Some(WritingMode::Horizontal),
            margin: Some(50.0),
            margin_left: Some(300.0),
            ..earlier_default_settings()
        };
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages;
        assert_eq!(pages[0].width, settings.page_width);
        assert!(
            glyph_bounds(&pages).0 >= 299.0,
            "{:?}",
            glyph_bounds(&pages)
        );
        // Max line length centres the text block.
        let settings = LayoutSettings {
            writing_mode: Some(WritingMode::Horizontal),
            margin: Some(50.0),
            max_line_length: Some(400.0),
            ..earlier_default_settings()
        };
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages;
        let bounds = glyph_bounds(&pages);
        assert!(bounds.0 >= 399.0, "{bounds:?}");
        assert!(bounds.2 <= 801.0, "{bounds:?}");
    }

    #[test]
    fn search_streams_and_stops_early() {
        let book = book_with("<html><body><p>海と海と海。</p></body></html>");
        let mut seen = Vec::new();
        let delivered = book
            .search_each("海", &SearchOptions::default(), &mut |hit| {
                seen.push(hit.position().char_offset);
                seen.len() < 2
            })
            .unwrap();
        assert_eq!(delivered.hits, 2);
        assert_eq!(seen, vec![CharOffset::new(0), CharOffset::new(2)]);
        let opts = SearchOptions {
            max_hits: 1,
            ..Default::default()
        };
        assert_eq!(book.search("海", &opts).unwrap().hits.len(), 1);
        let opts = SearchOptions {
            chapter_start: 1,
            ..Default::default()
        };
        assert_eq!(book.search("海", &opts).unwrap().hits.len(), 0);
    }

    #[test]
    fn search_skips_soft_hyphens_and_the_hit_covers_them() {
        let book = book_with("<html><body><p>a regu\u{ad}lar\u{ad}ly set page</p></body></html>");
        let hits = book
            .search("regularly", &SearchOptions::default())
            .unwrap()
            .hits;
        assert_eq!(hits.len(), 1);
        // 2 から始まり、間の soft hyphen 2 つを含んで 11 字。
        assert_eq!(hits[0].position().char_offset.get(), 2);
        assert_eq!(hits[0].range.len(), 11);
        // 語の端の soft hyphen は範囲に入れない。
        let hits = book.search("regu", &SearchOptions::default()).unwrap().hits;
        assert_eq!(
            (hits[0].position().char_offset.get(), hits[0].range.len()),
            (2, 4)
        );
        // 写した文に soft hyphen が入っていても当たる。soft hyphen だけでは何も当たらない。
        let hits = book
            .search("regu\u{ad}larly", &SearchOptions::default())
            .unwrap()
            .hits;
        assert_eq!(hits.len(), 1);
        assert!(book
            .search("\u{ad}", &SearchOptions::default())
            .unwrap()
            .hits
            .is_empty());
        let regex = SearchOptions {
            regex: true,
            ..Default::default()
        };
        #[cfg(feature = "regex")]
        {
            let hits = book.search("reg\\w+y", &regex).unwrap().hits;
            assert_eq!((hits.len(), hits[0].range.len()), (1, 11));
            // 式に書いた soft hyphen は、除いた後の本文には当たらない。
            assert!(book
                .search("regu\u{ad}lar", &regex)
                .unwrap()
                .hits
                .is_empty());
        }
        #[cfg(not(feature = "regex"))]
        let _ = regex;
    }

    #[test]
    fn search_options_case_and_width() {
        let book = book_with(
            "<html><body><p>ＡＢＣとabcとｶﾞﾝﾊﾞﾙとガンバル。第3章と第12章。</p></body></html>",
        );
        // Default: case/width sensitive.
        assert_eq!(
            book.search("abc", &SearchOptions::default())
                .unwrap_or_default()
                .hits
                .len(),
            1
        );
        assert_eq!(
            book.search("ABC", &SearchOptions::default())
                .unwrap_or_default()
                .hits
                .len(),
            0
        );
        // Case-insensitive only: fullwidth still distinct.
        let opts = SearchOptions {
            case_sensitive: false,
            ..Default::default()
        };
        assert_eq!(book.search("ABC", &opts).unwrap().hits.len(), 1);
        // Width normalization: both directions, kana dakuten.
        let opts = SearchOptions {
            normalize_width: true,
            ..Default::default()
        };
        assert_eq!(book.search("ABC", &opts).unwrap().hits.len(), 1);
        assert_eq!(book.search("ガンバル", &opts).unwrap().hits.len(), 2);
        assert_eq!(book.search("ｶﾞﾝﾊﾞﾙ", &opts).unwrap().hits.len(), 2);
        // Both: fullwidth uppercase found by lowercase query.
        let opts = SearchOptions {
            case_sensitive: false,
            normalize_width: true,
            regex: false,
            ..Default::default()
        };
        let hits = book.search("abc", &opts).unwrap().hits;
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].position().char_offset, CharOffset::new(0));
        assert_eq!(hits[0].range.len(), 3);
    }

    #[cfg(feature = "regex")]
    #[test]
    fn search_options_regex() {
        let book = book_with(
            "<html><body><p>ＡＢＣとabcとｶﾞﾝﾊﾞﾙとガンバル。第3章と第12章。</p></body></html>",
        );
        // Regex.
        let opts = SearchOptions {
            regex: true,
            ..Default::default()
        };
        let hits = book.search("第[0-9]+章", &opts).unwrap().hits;
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[1].range.len(), 4);
        // Invalid regex is an error, not a panic or empty result.
        let error = book.search("(", &opts).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidRegex);
        // 元の誤りは source に残る。
        assert!(std::error::Error::source(&error).is_some());
        // Empty regex matches are skipped.
        assert_eq!(book.search("x*", &opts).unwrap().hits.len(), 0);
    }

    #[cfg(not(feature = "regex"))]
    #[test]
    fn a_regex_search_without_the_feature_is_refused() {
        let book = book_with(
            "<html><body><p>ＡＢＣとabcとｶﾞﾝﾊﾞﾙとガンバル。第3章と第12章。</p></body></html>",
        );
        let opts = SearchOptions {
            regex: true,
            ..Default::default()
        };
        match book.search("第[0-9]+章", &opts) {
            Err(error) => {
                assert_eq!(error.kind(), ErrorKind::InvalidRegex);
                assert!(error.to_string().contains("`regex`"));
            }
            other => panic!("expected the feature to be named, got {other:?}"),
        }
    }

    #[test]
    fn page_in_maps_into_chapter_pages() {
        let mk = |chapter_index, char_start, char_end| Page {
            width: 0.0,
            height: 0.0,
            content: crate::Rect::new(0.0, 0.0, 0.0, 0.0),
            items: Vec::new().into(),
            links: Vec::new(),
            lines: Vec::new(),
            ligatures: None,
            groups: None,
            spread_pages: Vec::new(),
            text_layers: Vec::new(),
            chapter_index,
            char_start: CharOffset::new(char_start),
            char_end: CharOffset::new(char_end),
            moved: Box::default(),
            resume: None,
            vertical: true,
            lines_reversed: false,
            inline_reversed: false,
            background: None,
            lease: None,
            user_fonts: None,
            flow_used: 0.0,
        };
        let pages = vec![mk(0, 0, 100), mk(0, 100, 200), mk(1, 0, 50)];
        assert_eq!(
            BookPosition::new(0, CharOffset::new(0)).page_in(&pages),
            Some(0)
        );
        assert_eq!(
            BookPosition::new(0, CharOffset::new(150)).page_in(&pages),
            Some(1)
        );
        assert_eq!(
            BookPosition::new(0, CharOffset::new(999)).page_in(&pages),
            Some(1)
        );
        assert_eq!(
            BookPosition::new(1, CharOffset::new(10)).page_in(&pages),
            Some(2)
        );
        assert_eq!(
            BookPosition::new(2, CharOffset::new(0)).page_in(&pages),
            None
        );
    }
}

#[cfg(test)]
mod layout_tests {
    use super::*;
    use crate::book::{BookParts, ChapterPart};

    fn book(chapters: Vec<&str>, vertical: bool) -> Book {
        BookParts {
            title: String::new(),
            chapters: chapters
                .into_iter()
                .enumerate()
                .map(|(i, xhtml)| ChapterPart {
                    href: format!("OEBPS/chap{}.xhtml", i + 1),
                    xhtml: xhtml.to_string().into(),
                    linear: true,
                    spine_index: i,
                    ..Default::default()
                })
                .collect(),
            vertical,
            css: String::new(),
            css_files: Vec::new(),
            fonts: Default::default(),
            images: Default::default(),
            toc: Vec::new(),
            metadata: Default::default(),
            cover: None,
            fixed_layout: false,
            ..Default::default()
        }
        .into_book()
    }

    fn glyphs(page: &Page) -> Vec<&GlyphPlacement> {
        page.items
            .iter()
            .filter_map(|i| match i {
                DisplayItem::Glyph(g) => Some(g),
                _ => None,
            })
            .collect()
    }

    fn small_settings() -> LayoutSettings {
        LayoutSettings {
            page_width: 600.0,
            page_height: 800.0,
            margin: Some(50.0),
            font_size: 40.0,
            ..LayoutSettings::default()
        }
    }

    /// Every position of the book, from before the first chapter to past the
    /// last one, found through both routes: the pages themselves and the
    /// pagination cache made from them.
    fn assert_both_routes_agree(book: &Book, pages: &[Page], settings: &LayoutSettings) {
        let key = crate::fonts::LayoutEnvironmentKey(0);
        let cache = crate::cache::PaginationCache::from_pages(book, settings, key, pages);
        let chapters = pages.iter().map(|p| p.chapter_index).max().unwrap_or(0) + 2;
        let longest = pages.iter().map(|p| p.char_end.get()).max().unwrap_or(0) + 3;
        for chapter in 0..chapters {
            for offset in 0..=longest {
                let position = BookPosition::new(chapter, CharOffset::new(offset));
                assert_eq!(
                    position.page_in(pages),
                    cache.page_for_position(position),
                    "chapter {chapter}, offset {offset}"
                );
            }
        }
    }

    #[test]
    fn the_pages_and_the_cache_find_the_same_page_for_every_position() {
        let settings = small_settings();
        let paragraphs: String = (0..40)
            .map(|i| {
                format!("<p>これは{i}番目の段落で、折り返しが起きるくらいの長さがあります。</p>")
            })
            .collect();
        let html = format!(
            "<html><body><h1>見出し</h1>{paragraphs}<img src=\"a.png\"/><p>画像の次の段落。</p></body></html>"
        );
        let mut book = Book::from_html(&html, "t").unwrap();
        let href = book.chapters[0].href.clone();
        let image_href = href
            .rsplit_once('/')
            .map_or("a.png".to_string(), |(dir, _)| format!("{dir}/a.png"));
        book.insert_image(image_href, dot_png());
        for vertical in [false, true] {
            let settings = LayoutSettings {
                writing_mode: Some(if vertical {
                    WritingMode::Vertical
                } else {
                    WritingMode::Horizontal
                }),
                ..settings.clone()
            };
            let pages = Engine::new()
                .session(book.clone())
                .unwrap()
                .layout(&settings)
                .unwrap()
                .pages;
            assert!(pages.len() >= 3, "{} pages", pages.len());
            assert!(
                pages
                    .iter()
                    .any(|p| p.items.iter().any(|i| matches!(i, DisplayItem::Image(_)))),
                "the book has a picture"
            );
            assert_both_routes_agree(&book, &pages, &settings);
        }
    }

    #[test]
    fn the_pages_and_the_cache_agree_on_chapter_ends_empty_pages_and_gaps() {
        let settings = small_settings();
        let book = Book::from_html("<html><body><p>あ</p></body></html>", "t").unwrap();
        let page = |chapter_index: usize, start: usize, end: usize| {
            let mut page = Page::new((100.0, 100.0));
            page.chapter_index = chapter_index;
            page.char_start = CharOffset::new(start);
            page.char_end = CharOffset::new(end);
            page
        };
        // A page whose range is empty and that draws no text, as a picture or a
        // rule does.
        let pages = vec![
            // a chapter whose first page has no text
            page(0, 0, 0),
            page(0, 0, 10),
            // a page with no text between two pages, and a gap before the next
            page(0, 10, 10),
            page(0, 12, 20),
            // a page with no text where the chapter ends
            page(0, 20, 20),
            // a page with no text that no page with text starts after
            page(0, 20, 20),
            // a chapter that has only a page with no text
            page(1, 0, 0),
            // a chapter with one page
            page(2, 0, 5),
        ];
        assert_both_routes_agree(&book, &pages, &settings);
        let found =
            |chapter, offset| BookPosition::new(chapter, CharOffset::new(offset)).page_in(&pages);
        // The page with text that starts at the same offset wins.
        assert_eq!(found(0, 0), Some(1));
        assert_eq!(found(0, 9), Some(1));
        // Where no page with text starts, the page with no text holds its own offset.
        assert_eq!(found(0, 10), Some(2));
        assert_eq!(found(0, 11), Some(3));
        assert_eq!(found(0, 20), Some(4));
        // Past the end of the chapter, the last page with text.
        assert_eq!(found(0, 999), Some(3));
        assert_eq!(found(1, 3), Some(6));
        assert_eq!(found(3, 0), None);
    }

    #[test]
    fn a_page_with_text_beats_a_page_without_one_that_starts_at_the_same_offset() {
        let settings = small_settings();
        let book = Book::from_html("<html><body><p>あ</p></body></html>", "t").unwrap();
        let blank = |start: usize| {
            let mut page = Page::new((100.0, 100.0));
            page.char_start = CharOffset::new(start);
            page.char_end = CharOffset::new(start);
            page
        };
        let text = |start: usize, end: usize| {
            let mut page = blank(start);
            page.char_end = CharOffset::new(end);
            page
        };
        // Pages with no text, one after another, and a page with text at the
        // same offset after them.
        let pages = vec![text(0, 4), blank(4), blank(4), text(4, 9), blank(9)];
        assert_both_routes_agree(&book, &pages, &settings);
        let found = |offset| BookPosition::new(0, CharOffset::new(offset)).page_in(&pages);
        assert_eq!(found(4), Some(3));
        assert_eq!(found(3), Some(0));
        assert_eq!(found(9), Some(4));
        // A page with text that has an empty range (a hyphen alone, say) still
        // counts as one that has text.
        let mut hyphen = blank(4);
        hyphen.items.push(DisplayItem::Glyph(
            Engine::new()
                .session(book.clone())
                .unwrap()
                .layout(&settings)
                .unwrap()
                .pages
                .iter()
                .find_map(|p| {
                    p.items.iter().find_map(|i| match i {
                        DisplayItem::Glyph(g) => Some(g.clone()),
                        _ => None,
                    })
                })
                .unwrap(),
        ));
        assert!(hyphen.has_text());
        assert!(!blank(4).has_text());
        let pages = vec![blank(4), hyphen];
        assert_both_routes_agree(&book, &pages, &settings);
        assert_eq!(found_in(&pages, 4), Some(1));
    }

    fn found_in(pages: &[Page], offset: usize) -> Option<usize> {
        BookPosition::new(0, CharOffset::new(offset)).page_in(pages)
    }

    #[test]
    fn a_page_of_a_picture_sits_at_the_picture_and_the_position_finds_the_text() {
        let settings = small_settings();
        let paragraphs: String = (0..12)
            .map(|i| {
                format!("<p>これは{i}番目の段落で、ページをまたぐくらいの長さがあります。</p>")
            })
            .collect();
        let picture = "<img src=\"a.png\" style=\"width:500px;height:700px\"/>";
        let html = format!(
            "<html><body>{picture}{paragraphs}{picture}<p>画像の次の段落。</p>{picture}</body></html>"
        );
        let mut book = Book::from_html(&html, "t").unwrap();
        let href = book.chapters[0].href.clone();
        let image_href = href
            .rsplit_once('/')
            .map_or("a.png".to_string(), |(dir, _)| format!("{dir}/a.png"));
        book.insert_image(image_href, dot_png());
        for vertical in [false, true] {
            let settings = LayoutSettings {
                writing_mode: Some(if vertical {
                    WritingMode::Vertical
                } else {
                    WritingMode::Horizontal
                }),
                ..settings.clone()
            };
            let pages = Engine::new()
                .session(book.clone())
                .unwrap()
                .layout(&settings)
                .unwrap()
                .pages;
            assert_both_routes_agree(&book, &pages, &settings);
            let pictures: Vec<usize> = (0..pages.len()).filter(|&i| !pages[i].has_text()).collect();
            assert_eq!(pictures.len(), 3, "{vertical}: {pictures:?}");
            // The chapter's range never goes backwards, and a page with no text
            // has an empty one.
            for window in pages.windows(2) {
                assert!(window[0].char_start <= window[1].char_start);
                assert!(window[0].char_end <= window[1].char_end);
            }
            for &i in &pictures {
                assert_eq!(pages[i].char_start, pages[i].char_end, "page {i}");
            }
            // The first page is a picture at the start of the chapter.
            assert_eq!(pictures[0], 0);
            assert_eq!(pages[0].char_start, CharOffset::new(0));
            // The picture after the paragraphs sits between the end of the text
            // before it and the start of the text after it (the break between
            // blocks is a character of its own, so the ends need not be equal).
            let after_text = pictures[1];
            assert!(pages[after_text].char_start >= pages[after_text - 1].char_end);
            assert!(pages[after_text].char_start <= pages[after_text + 1].char_start);
            // The last picture sits at the end of the chapter's text.
            let last = pictures[2];
            assert_eq!(last, pages.len() - 1);
            assert!(pages[last].char_start >= pages[last - 1].char_end);
            // Asking for a position finds the page with text, whichever of the
            // two starts there, and the pages with text come back from their own start.
            for (i, page) in pages.iter().enumerate() {
                let position = BookPosition::at_page(&pages, i).unwrap();
                let found = position.page_in(&pages).unwrap();
                if page.has_text() {
                    assert_eq!(found, i, "page {i}");
                } else if i + 1 < pages.len() && pages[i + 1].char_start == page.char_start {
                    assert_eq!(found, i + 1, "page {i}");
                    assert!(pages[found].has_text());
                } else {
                    // No page with text starts at the picture, so the picture
                    // holds its own offset.
                    assert_eq!(found, i, "page {i}");
                }
            }
        }
    }

    fn rects(page: &Page) -> Vec<RectPlacement> {
        page.items
            .iter()
            .filter_map(|i| match i {
                DisplayItem::Rect(r) => Some(r.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn hr_is_drawn_as_a_rule_across_the_line_in_horizontal_text() {
        let engine = Engine::new();
        let html = "<html><body><p>前の段落</p><hr/><p>後の段落</p></body></html>";
        let book = book(vec![html], false);
        let settings = small_settings();
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages;
        let text: String = glyphs(&pages[0]).iter().map(|g| g.ch).collect();
        assert_eq!(text, "前の段落後の段落");
        let rules = rects(&pages[0]);
        assert_eq!(rules.len(), 1, "{rules:?}");
        let rule = &rules[0];
        assert_eq!(rule.rect.height, 1.0);
        assert_eq!(rule.rect.x, settings.uniform_margin());
        assert_eq!(
            rule.rect.width,
            settings.page_width - 2.0 * settings.uniform_margin()
        );
        let before = glyphs(&pages[0])
            .into_iter()
            .find(|g| g.ch == '前')
            .unwrap();
        let after = glyphs(&pages[0])
            .into_iter()
            .find(|g| g.ch == '後')
            .unwrap();
        assert!(before.y < rule.rect.y && rule.rect.y < after.y, "{rule:?}");
    }

    #[test]
    fn hr_is_drawn_as_a_vertical_rule_in_vertical_text() {
        let engine = Engine::new();
        let html = "<html><body><p>前の段落</p><hr/><p>後の段落</p></body></html>";
        let book = book(vec![html], true);
        let settings = small_settings();
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages;
        let text: String = glyphs(&pages[0]).iter().map(|g| g.ch).collect();
        assert_eq!(text, "前の段落後の段落");
        let rules = rects(&pages[0]);
        assert_eq!(rules.len(), 1, "{rules:?}");
        let rule = &rules[0];
        assert_eq!(rule.rect.width, 1.0);
        assert_eq!(rule.rect.y, settings.uniform_margin());
        assert_eq!(
            rule.rect.height,
            settings.page_height - 2.0 * settings.uniform_margin()
        );
        let before = glyphs(&pages[0])
            .into_iter()
            .find(|g| g.ch == '前')
            .unwrap();
        let after = glyphs(&pages[0])
            .into_iter()
            .find(|g| g.ch == '後')
            .unwrap();
        assert!(before.x > rule.rect.x && rule.rect.x > after.x, "{rule:?}");
    }

    #[test]
    fn hr_adds_no_character_to_text_positions_search_or_page_ranges() {
        for vertical in [false, true] {
            let html = "<html><body><p>前の段落</p><hr/><hr/><p>後の段落</p></body></html>";
            let book = book(vec![html], vertical);
            // 区切りの改行 1 つだけが段落の間に入り、罫線は文字を足さない。
            assert_eq!(
                html::chapter_plain_text(&book.chapters[0]),
                "前の段落\n後の段落"
            );
            let pages = Engine::new()
                .session(book.clone())
                .unwrap()
                .layout(&small_settings())
                .unwrap()
                .pages;
            let after = glyphs(&pages[0])
                .into_iter()
                .find(|g| g.ch == '後')
                .unwrap();
            assert_eq!(after.char_offset, 5, "vertical={vertical}");
            let hits = book.search("後の", &SearchOptions::default()).unwrap().hits;
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].position().char_offset, CharOffset::new(5));
            assert_eq!(
                hits[0].position().page_in(&pages),
                Some(0),
                "vertical={vertical}"
            );
            // 罫線は 2 本。ページの範囲は字から決まり、罫線は広げない。
            assert_eq!(rects(&pages[0]).len(), 2, "vertical={vertical}");
            assert_eq!(
                (pages[0].char_start, pages[0].char_end),
                (CharOffset::new(0), CharOffset::new(9))
            );
        }
    }

    #[test]
    fn a_page_that_starts_with_an_hr_starts_at_the_next_character() {
        let html =
            "<html><body><p>前</p><hr style=\"page-break-before:always\"/><p>後</p></body></html>";
        let book = book(vec![html], false);
        let pages = Engine::new()
            .session(book.clone())
            .unwrap()
            .layout(&small_settings())
            .unwrap()
            .pages;
        assert_eq!(pages.len(), 2);
        assert_eq!(
            (pages[0].char_start, pages[0].char_end),
            (CharOffset::new(0), CharOffset::new(1))
        );
        assert_eq!(rects(&pages[0]).len(), 0);
        // 2 ページ目は罫線から始まり、字は「後」だけ（区切りの改行の次）。
        assert_eq!(rects(&pages[1]).len(), 1);
        assert_eq!(
            (pages[1].char_start, pages[1].char_end),
            (CharOffset::new(2), CharOffset::new(3))
        );
        assert_eq!(
            BookPosition::new(0, CharOffset::new(2)).page_in(&pages),
            Some(1)
        );
    }

    #[test]
    fn a_page_with_only_an_hr_has_no_characters() {
        let html = "<html><body><p>前</p><hr style=\"page-break-before:always;page-break-after:always\"/><p>後</p></body></html>";
        let book = book(vec![html], false);
        let pages = Engine::new()
            .session(book.clone())
            .unwrap()
            .layout(&small_settings())
            .unwrap()
            .pages;
        assert_eq!(pages.len(), 3);
        assert_eq!(rects(&pages[1]).len(), 1);
        assert!(glyphs(&pages[1]).is_empty());
        assert_eq!(pages[1].char_start, pages[1].char_end);
        // 字を探す位置は、罫線だけのページを飛ばして字のあるページに着く。
        assert_eq!(
            BookPosition::new(0, CharOffset::new(2)).page_in(&pages),
            Some(2)
        );
        assert_eq!(
            (pages[2].char_start, pages[2].char_end),
            (CharOffset::new(2), CharOffset::new(3))
        );
    }

    #[test]
    fn an_hr_inside_a_paragraph_does_not_split_the_text() {
        let html = "<html><body><p>前の<hr/>後</p></body></html>";
        let book = book(vec![html], false);
        assert_eq!(html::chapter_plain_text(&book.chapters[0]), "前の後");
        let pages = Engine::new()
            .session(book.clone())
            .unwrap()
            .layout(&small_settings())
            .unwrap()
            .pages;
        assert_eq!(rects(&pages[0]).len(), 1);
        let after = glyphs(&pages[0])
            .into_iter()
            .find(|g| g.ch == '後')
            .unwrap();
        assert_eq!(after.char_offset, 2);
    }

    #[test]
    fn hr_follows_the_book_css() {
        let settings = small_settings();
        let layout = |css: &str, hr: &str, settings: &LayoutSettings| {
            let html = format!(
                "<html><head><style>{css}</style></head><body><p>前</p>{hr}<p>後</p></body></html>"
            );
            let mut b = book(vec![html.as_str()], false);
            b.css = css.to_string();
            let pages = Engine::new()
                .session(b.clone())
                .unwrap()
                .layout(settings)
                .unwrap()
                .pages;
            rects(&pages[0])
        };
        // 何も指定しないときは、本文の色の細い線。
        let plain = layout("", "<hr/>", &settings);
        assert_eq!((plain.len(), plain[0].rect.height), (1, 1.0));
        assert_eq!(plain[0].color, Color::rgba(0, 0, 0, 255));
        // 太さと色は、本の CSS の罫線に従う。
        let styled = layout(
            "hr{border:0;border-bottom:3px solid #336699}",
            "<hr/>",
            &settings,
        );
        assert_eq!((styled.len(), styled[0].rect.height), (1, 3.0));
        assert_eq!(styled[0].color, Color::rgba(0x33, 0x66, 0x99, 255));
        // 罫線の色が無ければ、本文の色（`color`）を使う。
        let colored = layout("hr{color:#cc0000}", "<hr/>", &settings);
        assert_eq!(colored[0].color, Color::rgba(0xcc, 0, 0, 255));
        // `border: 0` に高さと背景色を足した形は、その高さと色の線になる。
        let bg = layout(
            "hr{border:0;height:2px;background-color:#00aa00}",
            "<hr/>",
            &settings,
        );
        assert_eq!(
            (bg.len(), bg[0].rect.height, bg[0].color),
            (1, 2.0, Color::rgba(0, 0xaa, 0, 255))
        );
        // 幅を決めると、その長さで中央に置く。
        let narrow = layout("hr{width:100px}", "<hr/>", &settings);
        assert_eq!(narrow[0].rect.width, 100.0);
        assert_eq!(
            narrow[0].rect.x,
            settings.uniform_margin()
                + (settings.page_width - 2.0 * settings.uniform_margin() - 100.0) / 2.0
        );
        // 描かないもの。
        for (css, hr) in [
            ("", "<hr hidden=\"hidden\"/>"),
            ("hr{display:none}", "<hr/>"),
            ("hr{border:none}", "<hr/>"),
            ("hr{border:0}", "<hr/>"),
            ("hr{border:0;height:2px}", "<hr/>"),
        ] {
            assert!(layout(css, hr, &settings).is_empty(), "{css} {hr}");
        }
        // 読み手の色が本の色に勝つときは、罫線もその色になる。
        let theme = LayoutSettings {
            text_color: Some(Color::rgba(10, 20, 30, 255)),
            override_css_color: true,
            ..settings.clone()
        };
        let themed = layout("hr{border:0;border-top:3px solid #336699}", "<hr/>", &theme);
        assert_eq!(themed[0].color, Color::rgba(10, 20, 30, 255));
        let themed_bg = layout(
            "hr{border:0;height:2px;background:#00aa00}",
            "<hr/>",
            &theme,
        );
        assert_eq!(themed_bg[0].color, Color::rgba(10, 20, 30, 255));
    }

    #[test]
    fn hr_in_vertical_text_is_a_vertical_rule_that_follows_the_css() {
        let settings = small_settings();
        let html = "<html><body><p>前</p><hr/><p>後</p></body></html>";
        let mut b = book(vec![html], true);
        b.css = "hr{border:0;border-left:4px solid #336699;height:200px}".to_string();
        let pages = Engine::new()
            .session(b.clone())
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages;
        let rules = rects(&pages[0]);
        assert_eq!(rules.len(), 1);
        assert_eq!((rules[0].rect.width, rules[0].rect.height), (4.0, 200.0));
        assert_eq!(rules[0].color, Color::rgba(0x33, 0x66, 0x99, 255));
    }

    /// 1 x 1 の透明な PNG（自前のバイト列）。大きさは CSS で決める。
    fn dot_png() -> Vec<u8> {
        vec![
            0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1f, 0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0a, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9c, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0d, 0x0a, 0x2d, 0xb4, 0x00,
            0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
        ]
    }

    fn images(page: &Page) -> Vec<&ImagePlacement> {
        page.items
            .iter()
            .filter_map(|i| match i {
                DisplayItem::Image(im) => Some(im),
                _ => None,
            })
            .collect()
    }

    fn laid_out_with_image(body: &str, css: &str, vertical: bool) -> Vec<Page> {
        let html = format!("<html><body>{body}</body></html>");
        let mut b = book(vec![html.as_str()], vertical);
        b.css = css.to_string();
        b.insert_image("OEBPS/img/a.png".to_string(), dot_png());
        Engine::new()
            .session(b.clone())
            .unwrap()
            .layout(&small_settings())
            .unwrap()
            .pages
    }

    /// 矩形の色（描く順を見るための目印）。
    fn rect_index(page: &Page, color: Color) -> usize {
        page.items
            .iter()
            .position(|i| matches!(i, DisplayItem::Rect(r) if r.color == color))
            .unwrap_or_else(|| panic!("{color:?} の矩形がある"))
    }

    #[test]
    fn items_come_out_in_painting_order() {
        let (red, blue, green) = (
            Color::rgba(255, 0, 0, 255),
            Color::rgba(0, 0, 255, 255),
            Color::rgba(0, 255, 0, 255),
        );
        let pages = laid_out_with_image(
            "<p class=\"r\">赤</p><p class=\"b\">青</p><p class=\"g\">緑</p><p class=\"g2\">緑 2</p>",
            ".r{position:relative;z-index:2;background:#f00}.b{position:relative;z-index:1;background:#00f}.g{background:#0f0}.g2{background:#0f0;position:relative;z-index:1}",
            false,
        );
        // 文書の順は 赤（2）・青（1）・緑（0）。描く順は値の小さい順で、同じ値は文書の順。
        let page = &pages[0];
        assert!(rect_index(page, green) < rect_index(page, blue));
        assert!(rect_index(page, blue) < rect_index(page, red));
        let rects: Vec<Color> = page
            .items
            .iter()
            .filter_map(|i| match i {
                DisplayItem::Rect(r) => Some(r.color),
                _ => None,
            })
            .collect();
        // 青（1）と 2 つ目の緑（1）は同じ値なので、文書の順（青が先）のまま。
        assert_eq!(rects, vec![green, blue, green, red]);
    }

    #[test]
    fn a_scrolled_page_orders_items_across_bands() {
        // 帯をつなげた後に全体で並べる。1 枚目の帯の赤（5）は、後の帯の青（0）より後に描く。
        let filler = "<p>行です。</p>".repeat(40);
        let html = format!(
            "<html><body><p style=\"position:relative;z-index:5;background:#f00\">赤</p>{filler}<p style=\"position:relative;background:#00f\">青</p></body></html>"
        );
        let book = book(vec![html.as_str()], false);
        let mut settings = small_settings();
        settings.page_height = 200.0;
        let engine = Engine::new();
        assert!(
            engine
                .session(book.clone())
                .unwrap()
                .layout(&settings)
                .unwrap()
                .pages
                .len()
                >= 2
        );
        for mode in [ScrollMode::Stacked, ScrollMode::Flow] {
            let page = engine
                .session(book.clone())
                .unwrap()
                .layout_chapter_scroll(0, &settings, mode)
                .unwrap()
                .page;
            let (red, blue) = (
                rect_index(&page, Color::rgba(255, 0, 0, 255)),
                rect_index(&page, Color::rgba(0, 0, 255, 255)),
            );
            assert!(blue < red, "{mode:?}: 青 {blue}、赤 {red}");
        }
    }

    #[test]
    fn a_fixed_layout_spread_orders_images_and_typeset_text_together() {
        let engine = Engine::new();
        let mut book = book(
            vec!["<html><body><div style=\"position:relative;z-index:-1;background:#00f\">うしろ</div><p>本文</p></body></html>"],
            false,
        );
        book.fixed_layout = true;
        book.insert_image("OEBPS/img/a.png".to_string(), dot_png());
        let page_of = |chapter_index, image| crate::book::FixedLayoutPage {
            reflowable: false,
            stretched: Default::default(),
            spine_index: 0,
            chapter_index,
            href: "OEBPS/chap1.xhtml".to_string(),
            idref: None,
            linear: true,
            width: Some(600),
            height: Some(800),
            image,
            page_spread: None,
            text_map: None,
            has_more_than_image: false,
        };
        book.fixed_layout_pages = vec![
            // 画像のページ（z は 0）が先、文字のページ（-1 の箱）が後に組まれる。
            page_of(
                None,
                Some(crate::book::FixedLayoutImage {
                    href: "OEBPS/img/a.png".to_string(),
                    media_type: "image/png".to_string(),
                    width: Some(1),
                    height: Some(1),
                }),
            ),
            page_of(Some(0), None),
        ];
        let spreads = book.fixed_layout_spreads(
            Size::new(1200.0, 800.0),
            &FixedSpreadOptions::default().with_cover_alone(false),
        );
        let page = engine
            .session(book.clone())
            .unwrap()
            .fixed_layout_spread_page_typeset(
                &spreads[0],
                Size::new(1200.0, 800.0),
                &LayoutSettings::default(),
            )
            .unwrap()
            .page;
        let image = page
            .items
            .iter()
            .position(|i| matches!(i, DisplayItem::Image(_)))
            .expect("画像がある");
        let back = rect_index(&page, Color::rgba(0, 0, 255, 255));
        assert!(back < image, "うしろの箱 {back}、画像 {image}");
    }

    #[test]
    fn a_small_image_in_a_paragraph_sits_in_the_line_in_horizontal_text() {
        let css = ".i{width:1em;height:1em;vertical-align:text-bottom}";
        let pages = laid_out_with_image(
            "<p>前<img class=\"i\" src=\"img/a.png\" alt=\"印\"/>後</p>",
            css,
            false,
        );
        assert_eq!(pages.len(), 1);
        let gs = glyphs(&pages[0]);
        let (before, after) = (gs[0], gs[1]);
        assert_eq!((before.ch, after.ch), ('前', '後'));
        // 画像は行の中の字と字の間にあり、同じ行に残る。
        let im = images(&pages[0]);
        assert_eq!(im.len(), 1);
        assert!(
            before.x + before.cell_w <= im[0].rect.x + 0.01
                && im[0].rect.x + im[0].rect.width <= after.x + 0.01
        );
        assert_eq!(before.y, after.y);
        // 下の端は字の基線に載り、大きさは CSS の 1em。
        assert_eq!((im[0].rect.width, im[0].rect.height), (40.0, 40.0));
        assert!(
            (im[0].rect.y + im[0].rect.height - (before.y + before.font_size)).abs() < 0.01,
            "{:?}",
            im[0].rect.y
        );
        // 画像は字の位置を取らず、zoom 用の元の画像と alt を持つ。
        assert_eq!((before.char_offset, after.char_offset), (0, 1));
        let meta = im[0].meta.as_deref().expect("meta");
        assert_eq!(meta.href.as_deref(), Some("OEBPS/img/a.png"));
        assert_eq!(meta.alt, "印");
    }

    #[test]
    fn a_small_image_in_a_paragraph_sits_in_the_column_in_vertical_text() {
        let css = ".i{width:1em;height:1em;vertical-align:text-bottom}";
        let pages = laid_out_with_image(
            "<p>前<img class=\"i\" src=\"img/a.png\" alt=\"印\"/>後</p>",
            css,
            true,
        );
        assert_eq!(pages.len(), 1);
        let gs = glyphs(&pages[0]);
        let (before, after) = (gs[0], gs[1]);
        let im = images(&pages[0]);
        assert_eq!(im.len(), 1);
        // 同じ列で、「前」の下、「後」の上。字と同じ中心に立てて置く。
        assert_eq!(before.x, after.x);
        assert!(
            before.y + before.cell_h <= im[0].rect.y + 0.01
                && im[0].rect.y + im[0].rect.height <= after.y + 0.01
        );
        assert!(
            (im[0].rect.x + im[0].rect.width / 2.0 - (before.x + before.cell_w / 2.0)).abs() < 0.01
        );
        assert_eq!((before.char_offset, after.char_offset), (0, 1));
    }

    #[test]
    fn an_image_that_does_not_fit_a_line_or_has_no_text_keeps_its_own_block() {
        // 行より高い画像も、`display: block` なら段落の中で別の行に置く。
        let tall = laid_out_with_image(
            "<p>前<img class=\"i\" src=\"img/a.png\"/>後</p>",
            ".i{width:300px;height:300px;display:block}",
            false,
        );
        let gs = glyphs(&tall[0]);
        let im = images(&tall[0]);
        assert_eq!(im.len(), 1);
        assert!(
            gs[0].y + gs[0].cell_h <= im[0].rect.y + 0.01,
            "前の下に画像"
        );
        assert!(
            im[0].rect.y + im[0].rect.height <= gs[1].y + 0.01,
            "画像の下に後"
        );
        // 文字の無い段落の画像は、1em でも別の行のまま（大きさは CSS のまま、余白の左端に置く）。
        let alone = laid_out_with_image(
            "<p><img class=\"i\" src=\"img/a.png\"/></p>",
            ".i{width:1em;height:1em}",
            false,
        );
        let im = images(&alone[0]);
        assert_eq!(im.len(), 1);
        assert_eq!(im[0].rect.x, small_settings().uniform_margin());
        // 回り込む画像は、文字があっても別のまま。
        let floated = laid_out_with_image(
            "<p>前<img class=\"i\" src=\"img/a.png\"/>後</p>",
            ".i{width:1em;height:1em;float:right}",
            false,
        );
        let im = images(&floated[0]);
        assert_eq!(im.len(), 1);
        assert!(
            im[0].rect.x + im[0].rect.width
                > small_settings().page_width - small_settings().uniform_margin() - 1.0
        );
    }

    #[test]
    fn a_one_em_image_does_not_make_its_line_taller() {
        let css = ".i{width:1em;height:1em;vertical-align:text-bottom}";
        let with_image = laid_out_with_image(
            "<p>一行目の本文<img class=\"i\" src=\"img/a.png\"/>の続き</p><p>次</p>",
            css,
            false,
        );
        let with_text = laid_out_with_image("<p>一行目の本文印の続き</p><p>次</p>", css, false);
        let next = |pages: &[Page]| {
            glyphs(&pages[0])
                .into_iter()
                .find(|g| g.ch == '次')
                .unwrap()
                .y
        };
        assert_eq!(next(&with_image), next(&with_text));
        // 縦組みでも、次の段落の列の位置は変わらない。
        let with_image = laid_out_with_image(
            "<p>一行目の本文<img class=\"i\" src=\"img/a.png\"/>の続き</p><p>次</p>",
            css,
            true,
        );
        let with_text = laid_out_with_image("<p>一行目の本文印の続き</p><p>次</p>", css, true);
        let next_x = |pages: &[Page]| {
            glyphs(&pages[0])
                .into_iter()
                .find(|g| g.ch == '次')
                .unwrap()
                .x
        };
        assert_eq!(next_x(&with_image), next_x(&with_text));
    }

    #[test]
    fn an_image_in_a_link_keeps_its_alt_in_the_accessibility_tree() {
        let html = "<html><body><p>前<a href=\"x.xhtml\"><img src=\"img/a.png\" alt=\"押す\" style=\"width:1em;height:1em\"/></a>後</p></body></html>";
        let mut b = book(vec![html], false);
        b.insert_image("OEBPS/img/a.png".to_string(), dot_png());
        let tree = assist::accessibility_tree(&b, 0).expect("chapter 0");
        assert!(tree
            .nodes()
            .any(|n| n.role() == assist::A11yRole::Image && n.label() == Some("押す")));
        let pages = Engine::new()
            .session(b.clone())
            .unwrap()
            .layout(&small_settings())
            .unwrap()
            .pages;
        let im = images(&pages[0]);
        assert_eq!(im.len(), 1);
        assert_eq!(im[0].meta.as_deref().map(|m| m.alt.as_str()), Some("押す"));
    }

    /// 横組みの 1 段落を組み、字（空白を除く）ごとの基線の高さを、
    /// 字と大きさと一緒に返す。基線の高さは `y + font_size` で、字の大きさによらない。
    fn horizontal_baselines(html_body: &str) -> Vec<(char, f32, f32)> {
        let engine = Engine::new();
        let html = format!("<html><body>{html_body}</body></html>");
        let book = book(vec![html.as_str()], false);
        let settings = LayoutSettings {
            page_width: 800.0,
            page_height: 600.0,
            margin: Some(20.0),
            font_size: 24.0,
            ..LayoutSettings::default()
        };
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages;
        assert_eq!(pages.len(), 1, "text must fit on one page");
        glyphs(&pages[0])
            .into_iter()
            .filter(|g| g.ch != ' ')
            .map(|g| (g.ch, g.y + g.font_size, g.font_size))
            .collect()
    }

    /// `<sup>` / `<sub>` の中の字がすべて、まわりの字から `shift`（字の大きさの比）だけ
    /// 上（正）か下（負）にずれ、まわりの字は動かないことを確かめる。
    fn assert_baseline_shift(outside: &str, inside: &str, tag: &str, shift: f32) {
        let body = format!("<p>ab<{tag}>{inside}</{tag}>cd</p>");
        let got = horizontal_baselines(&body);
        let reference = got
            .iter()
            .find(|(c, ..)| *c == 'a')
            .map(|g| g.1)
            .expect("outside letter");
        let mut n_inside = 0;
        for (ch, base, size) in &got {
            if outside.contains(*ch) {
                assert!(
                    (base - reference).abs() < 0.01,
                    "{body}: {ch:?} outside <{tag}> moved: {base} vs {reference}"
                );
            } else {
                n_inside += 1;
                let expected = reference - shift * size;
                assert!(
                    (base - expected).abs() < 0.01,
                    "{body}: {ch:?} in <{tag}> baseline {base}, expected {expected} (shift {shift})"
                );
            }
        }
        assert_eq!(n_inside, inside.chars().count(), "{body}: {got:?}");
    }

    #[test]
    fn superscript_and_subscript_shift_ascii_words() {
        assert_baseline_shift("abcd", "2", "sup", 0.35);
        assert_baseline_shift("abcd", "xyz", "sup", 0.35);
        assert_baseline_shift("abcd", "2", "sub", -0.2);
        assert_baseline_shift("abcd", "xyz", "sub", -0.2);
    }

    #[test]
    fn superscript_and_subscript_shift_accented_cyrillic_and_greek_words() {
        assert_baseline_shift("abcd", "\u{e9}", "sup", 0.35);
        assert_baseline_shift("abcd", "t\u{ea}te", "sup", 0.35);
        assert_baseline_shift("abcd", "\u{43f}\u{440}\u{438}\u{432}", "sup", 0.35);
        assert_baseline_shift("abcd", "\u{3b1}\u{3b2}", "sub", -0.2);
    }

    #[test]
    fn superscript_keeps_the_word_with_quotes_around_it_together() {
        assert_baseline_shift("abcd", "\u{201c}x\u{201d}", "sup", 0.35);
    }

    /// 1 つの段落を組み、行（縦書きは列）ごとの字を、行の中の並びで返す。
    /// 1 ページに収まるよう、行の長さだけを `line_len` にして、もう一方は十分に大きくする。
    fn paragraph_lines(text: &str, line_len: f32, vertical: bool) -> Vec<Vec<(char, u32)>> {
        let engine = Engine::new();
        let html = format!(
            r#"<html><body><p style="text-indent: 0; text-align: left; hyphens: none">{text}</p></body></html>"#
        );
        let book = book(vec![html.as_str()], vertical);
        let margin = 20.0;
        let settings = if vertical {
            LayoutSettings {
                page_width: 6000.0,
                page_height: line_len + margin * 2.0,
                margin: Some(margin),
                font_size: 24.0,
                ..LayoutSettings::default()
            }
        } else {
            LayoutSettings {
                page_width: line_len + margin * 2.0,
                page_height: 6000.0,
                margin: Some(margin),
                font_size: 24.0,
                ..LayoutSettings::default()
            }
        };
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages;
        assert_eq!(pages.len(), 1, "text must fit on one page");
        let mut lines: std::collections::BTreeMap<i32, Vec<(f32, char, u32)>> =
            std::collections::BTreeMap::new();
        for g in glyphs(&pages[0]) {
            let (across, along) = if vertical { (g.x, g.y) } else { (g.y, g.x) };
            lines
                .entry(across.round() as i32)
                .or_default()
                .push((along, g.ch, g.char_offset));
        }
        // 横書きは上から下、縦書きは右から左へ読む。
        let mut ordered: Vec<Vec<(f32, char, u32)>> = lines.into_values().collect();
        if vertical {
            ordered.reverse();
        }
        ordered
            .into_iter()
            .map(|mut v| {
                v.sort_by(|a, b| a.0.total_cmp(&b.0));
                v.into_iter().map(|(_, c, o)| (c, o)).collect()
            })
            .collect()
    }

    /// 行の先頭の字の、1 つ前の字（段落の中での並びで）。段落の先頭の行は `None`。
    fn char_before_line(text: &str, line: &[(char, u32)]) -> Option<char> {
        let first = line.iter().find(|(c, _)| *c != ' ')?;
        let at = usize::try_from(first.1).ok()?.checked_sub(1)?;
        text.chars().nth(at)
    }

    /// 行の長さを変えながら組み、行が切れるのは空白のところだけであることを確かめる。
    /// 字の幅（システムのフォントの有無）に頼らず、行の先頭の 1 つ前の字が空白かだけを見る。
    fn assert_breaks_only_at_spaces(text: &str) {
        // 行より長い語は字の間で分けるので、どの語も入る長さから調べる。字の幅はシステムの字体で
        // 変わるので、1 字を 24 px の字の大きさより広く見る。
        let longest = text
            .split(' ')
            .map(|word| word.chars().count())
            .max()
            .unwrap_or(0);
        let mut broke = 0;
        for len in (120.max(longest * 28)..=640).step_by(8) {
            let lines = paragraph_lines(text, len as f32, false);
            for line in lines.iter().skip(1) {
                let before = char_before_line(text, line);
                assert_eq!(
                    before,
                    Some(' '),
                    "width {len}: a line starts mid-word at {:?} in {text:?}",
                    line.iter().map(|(c, _)| *c).collect::<String>()
                );
                broke += 1;
            }
        }
        assert!(
            broke > 10,
            "the widths must make lines break ({broke} breaks)"
        );
    }

    #[test]
    fn latin_words_with_accents_are_not_split() {
        // ドイツ語・フランス語・ポーランド語の字（アクセント付きのラテン文字）。
        assert_breaks_only_at_spaces(
            "Mädchen Mädchen Müßiggänger Übergrößenträger Schönheitsköniginnen Mädchen Mädchen",
        );
        assert_breaks_only_at_spaces(
            "café déjà vu où français garçon naïveté Être forêt café déjà vu où français",
        );
        assert_breaks_only_at_spaces("Łódź zażółć gęślą jaźń Łódź zażółć gęślą jaźń Łódź zażółć");
        // 結合文字で書いたもの（a + U+0308 など）も、基底の字から切り離さない。
        assert_breaks_only_at_spaces(
            "Ma\u{308}dchen Ma\u{308}dchen cafe\u{301} de\u{301}ja\u{300} Ma\u{308}dchen cafe\u{301} de\u{301}ja\u{300}",
        );
    }

    #[test]
    fn cyrillic_and_greek_words_are_not_split() {
        assert_breaks_only_at_spaces(
            "Привет мир привет мир Здравствуйте, товарищи! Привет мир привет мир",
        );
        assert_breaks_only_at_spaces(
            "Καλημέρα κόσμε ελληνικά γράμματα Καλημέρα κόσμε ελληνικά γράμματα",
        );
    }

    #[test]
    fn apostrophes_and_quotation_marks_stay_with_their_word() {
        assert_breaks_only_at_spaces(
            "I don\u{2019}t know, don\u{2019}t ask; don\u{2019}t tell, don\u{2019}t go, don\u{2019}t stay, they\u{2019}re here",
        );
        // 『不思議の国のアリス』の 1 段落目。
        assert_breaks_only_at_spaces(
            "Alice was beginning to get very tired of sitting by her sister on the bank, \
             and of having nothing to do: once or twice she had peeped into the book her \
             sister was reading, but it had no pictures or conversations in it, \u{201c}and \
             what is the use of a book,\u{201d} thought Alice \u{201c}without pictures or \
             conversations?\u{201d}",
        );
        // ドイツ語の „…“ と »…«、フランス語の « … »、スウェーデン語の ”…”。
        assert_breaks_only_at_spaces(
            "Er sagte \u{201e}Hallo\u{201c} und sie sagte \u{201e}Guten Tag\u{201c} und er \u{bb}Ja\u{ab} sagte",
        );
        assert_breaks_only_at_spaces(
            "Il dit \u{ab}\u{a0}bonjour\u{a0}\u{bb} et elle dit \u{ab} merci \u{bb} puis il partit",
        );
        assert_breaks_only_at_spaces(
            "Hon sa \u{201d}hej\u{201d} och han sa \u{201d}tack\u{201d} medan \u{2019}tis noon",
        );
    }

    #[cfg(feature = "hyphenation-en")]
    #[test]
    fn curly_quotes_around_a_word_keep_its_hyphenation_points() {
        // 引用符で囲んだ語も、囲まない語と同じところでハイフンを入れて切れる。
        let hyphenated = |text: &str| {
            let mut count = 0;
            for len in (100..=300).step_by(4) {
                let engine = Engine::new();
                let html = format!(
                    r#"<html><body><p style="text-indent: 0; text-align: left">{text}</p></body></html>"#
                );
                let mut book = book(vec![html.as_str()], false);
                book.metadata.language = Some("en".to_string());
                let settings = LayoutSettings {
                    page_width: len as f32 + 40.0,
                    page_height: 6000.0,
                    margin: Some(20.0),
                    font_size: 24.0,
                    ..LayoutSettings::default()
                };
                let pages = engine
                    .session(book.clone())
                    .unwrap()
                    .layout(&settings)
                    .unwrap()
                    .pages;
                count += glyphs(&pages[0])
                    .iter()
                    .filter(|g| g.annotation() && g.ch == '-')
                    .count();
            }
            count
        };
        let plain = hyphenated("so the internationalization of everything went on");
        let quoted =
            hyphenated("so the \u{201c}internationalization\u{201d} of everything went on");
        assert!(plain > 0, "the plain word must hyphenate ({plain})");
        assert!(quoted > 0, "the quoted word must hyphenate ({quoted})");
    }

    /// 幅を変えながら組み、行末に足したハイフンの数を数える。
    fn added_hyphens(css: &str, text: &str, hyphenation: Hyphenation) -> usize {
        let html = format!(
            r#"<html><body><p style="text-indent: 0; text-align: left; {css}">{text}</p></body></html>"#
        );
        let mut book = book(vec![html.as_str()], false);
        book.metadata.language = Some("en".to_string());
        let mut count = 0;
        for len in (100..=300).step_by(4) {
            let settings = LayoutSettings {
                page_width: len as f32 + 40.0,
                page_height: 6000.0,
                margin: Some(20.0),
                font_size: 24.0,
                hyphenation,
                ..LayoutSettings::default()
            };
            let pages = Engine::new()
                .session(book.clone())
                .unwrap()
                .layout(&settings)
                .unwrap()
                .pages;
            count += glyphs(&pages[0])
                .iter()
                .filter(|g| g.annotation() && g.ch == '-')
                .count();
        }
        count
    }

    #[cfg(feature = "hyphenation-en")]
    #[test]
    fn hyphens_and_the_setting_decide_where_a_word_is_split() {
        use Hyphenation::{Auto, FollowCss, Off};
        let word = "so the internationalization of everything went on";
        // 1 語の中の soft hyphen だけで切れる形（長さは自動の切れ目と重ならなくてよい）。
        let soft = "so the interna\u{ad}tionaliza\u{ad}tion of everything went on";
        // 指定なし: 既定は自動、FollowCss と Off は切らない。
        assert!(added_hyphens("", word, Auto) > 0);
        assert_eq!(added_hyphens("", word, FollowCss), 0);
        assert_eq!(added_hyphens("", word, Off), 0);
        // manual と initial は自動で切らないが、soft hyphen は効く。
        for css in [
            "hyphens: manual",
            "hyphens: initial",
            "-epub-hyphens: manual",
            "-moz-hyphens: manual",
        ] {
            assert_eq!(added_hyphens(css, word, Auto), 0, "{css}");
            assert!(added_hyphens(css, soft, Auto) > 0, "{css}");
        }
        // auto は FollowCss でも切る。Off は自動を止めて soft hyphen は残す。
        assert!(added_hyphens("hyphens: auto", word, FollowCss) > 0);
        assert_eq!(added_hyphens("hyphens: auto", word, Off), 0);
        assert!(added_hyphens("hyphens: auto", soft, Off) > 0);
        assert!(added_hyphens("", soft, FollowCss) > 0);
        // unset は継ぐので指定なしのまま（既定では自動）。
        assert!(added_hyphens("hyphens: unset", word, Auto) > 0);
        // none は soft hyphen も使わない。
        assert_eq!(added_hyphens("hyphens: none", word, Auto), 0);
        assert_eq!(added_hyphens("hyphens: none", soft, Auto), 0);
    }

    /// 行（縦書きは列）の先頭の字と末尾の字（空白を除く）を、行の長さごとに集めて調べる。
    fn assert_quotes_follow_kinsoku(text: &str, vertical: bool) {
        const CLOSING: [char; 4] = ['\u{2019}', '\u{201d}', '\u{bb}', '\u{203a}'];
        const OPENING: [char; 4] = ['\u{2018}', '\u{201c}', '\u{ab}', '\u{2039}'];
        let mut breaks = 0;
        for len in (120..=640).step_by(4) {
            let lines = paragraph_lines(text, len as f32, vertical);
            for (i, line) in lines.iter().enumerate() {
                let chars: Vec<char> = line.iter().map(|(c, _)| *c).filter(|c| *c != ' ').collect();
                let shown: String = chars.iter().collect();
                if i > 0 {
                    breaks += 1;
                    assert!(
                        !CLOSING.contains(&chars[0]),
                        "length {len}: a closing quotation mark heads the line {shown:?}"
                    );
                }
                if i + 1 < lines.len() {
                    assert!(
                        !OPENING.contains(chars.last().unwrap()),
                        "length {len}: an opening quotation mark ends the line {shown:?}"
                    );
                }
            }
        }
        assert!(
            breaks > 40,
            "the lengths must make lines break ({breaks} breaks)"
        );
    }

    #[test]
    fn quotation_marks_between_japanese_characters_follow_the_kinsoku_table() {
        let text = "彼は\u{201c}こんにちは\u{201d}と言い、\u{2018}さようなら\u{2019}と答えた。\
                    \u{201c}ありがとう\u{201d}\u{201c}どういたしまして\u{201d}と二人は笑い、\
                    \u{ab}はい\u{bb}\u{2039}いいえ\u{203a}と言った。"
            .repeat(3);
        assert_quotes_follow_kinsoku(&text, false);
        assert_quotes_follow_kinsoku(&text, true);
    }

    #[test]
    fn quotation_marks_in_the_first_paragraph_of_alice_follow_the_line_rules() {
        let text = "Alice was beginning to get very tired of sitting by her sister on the bank, \
             and of having nothing to do: once or twice she had peeped into the book her \
             sister was reading, but it had no pictures or conversations in it, \u{201c}and \
             what is the use of a book,\u{201d} thought Alice \u{201c}without pictures or \
             conversations?\u{201d}";
        assert_quotes_follow_kinsoku(text, false);
        // 「” thought Alice」が行頭に来ない。
        for len in (120..=640).step_by(4) {
            for line in paragraph_lines(text, len as f32, false) {
                let shown: String = line.iter().map(|(c, _)| *c).collect();
                assert!(
                    !shown.trim_start().starts_with("\u{201d} thought"),
                    "{len}: {shown:?}"
                );
            }
        }
    }

    #[test]
    fn a_word_that_starts_with_an_apostrophe_may_head_a_line() {
        // `’tis` の ’ は語の字に付いている。行頭禁則の対象にして、前の語を次の行へ送ったり、
        // 行の長さを超えてぶら下げたりしてはならない。
        let text = "\u{2019}tis the season, \u{2019}tis the reason, \u{2019}tis the rhyme, \
                    \u{2019}tis the time, \u{2019}tis here, \u{2019}tis there, \u{2019}tis all";
        for len in (120..=640).step_by(4) {
            let engine = Engine::new();
            let html = format!(
                r#"<html><body><p style="text-indent: 0; text-align: left; hyphens: none">{text}</p></body></html>"#
            );
            let book = book(vec![html.as_str()], false);
            let settings = LayoutSettings {
                page_width: len as f32 + 40.0,
                page_height: 6000.0,
                margin: Some(20.0),
                font_size: 24.0,
                ..LayoutSettings::default()
            };
            let pages = engine
                .session(book.clone())
                .unwrap()
                .layout(&settings)
                .unwrap()
                .pages;
            for g in glyphs(&pages[0]) {
                assert!(
                    g.x + g.cell_w <= 20.0 + len as f32 + 0.01,
                    "length {len}: {:?} hangs past the line end ({})",
                    g.ch,
                    g.x + g.cell_w
                );
            }
        }
    }

    #[test]
    fn chapters_start_on_new_pages() {
        let engine = Engine::new();
        let book = book(
            vec![
                "<html><body><p>第一章の本文。</p></body></html>",
                "<html><body><p>第二章の本文。</p></body></html>",
            ],
            true,
        );
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&small_settings())
            .unwrap()
            .pages;
        assert_eq!(pages.len(), 2);
        assert_eq!(pages[0].chapter_index, 0);
        assert_eq!(pages[1].chapter_index, 1);
        assert_eq!(pages[1].char_start, CharOffset::new(0));
    }

    #[test]
    fn kinsoku_keeps_punctuation_off_line_head() {
        // Column length fits exactly 4 chars at 40px in 160px of
        // text height; the 5th char is 。 which must not head a
        // column, so it overflows into the first column instead.
        let engine = Engine::new();
        let book = book(
            vec![r#"<html><body><p style="text-indent: 0">あいうえ。かきくけこ</p></body></html>"#],
            true,
        );
        let settings = LayoutSettings {
            page_height: 260.0, // text height 160 = 4 cells
            ..small_settings()
        };
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages;
        let first_col_x = glyphs(&pages[0])
            .iter()
            .map(|g| g.x)
            .fold(f32::MIN, f32::max);
        let punct = glyphs(&pages[0])
            .into_iter()
            .find(|g| g.ch == '。')
            .expect("punctuation placed");
        assert!(
            (punct.x - first_col_x).abs() < 1.0,
            "。 should overflow in first column, x={} first={} glyphs={:?}",
            punct.x,
            first_col_x,
            glyphs(&pages[0])
                .iter()
                .map(|g| (g.ch, g.x, g.y))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn kinsoku_pushes_out_small_kana_and_hangs_punctuation_run() {
        // 4 cells per column. Small っ must not head a column
        // and is not hanging punctuation, so え is pushed out
        // to the next column together with it （追い出し）.
        let engine = Engine::new();
        let book1 = book(
            vec![r#"<html><body><p style="text-indent: 0">あいうえっかきくけ</p></body></html>"#],
            true,
        );
        let settings = LayoutSettings {
            page_height: 260.0,
            ..small_settings()
        };
        let pages = engine
            .session(book1.clone())
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages;
        let gs = glyphs(&pages[0]);
        let first_col_x = gs.iter().map(|g| g.x).fold(f32::MIN, f32::max);
        let e = gs.iter().find(|g| g.ch == 'え').unwrap();
        let small = gs.iter().find(|g| g.ch == 'っ').unwrap();
        assert!(e.x < first_col_x - 1.0, "え pushed to next column");
        assert!((small.x - e.x).abs() < 1.0, "っ follows え");

        // Consecutive sentence punctuation hangs together.
        let book2 = book(
            vec![r#"<html><body><p style="text-indent: 0">あいうえ。。かきく</p></body></html>"#],
            true,
        );
        let pages = engine
            .session(book2.clone())
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages;
        let gs = glyphs(&pages[0]);
        let first_col_x = gs.iter().map(|g| g.x).fold(f32::MIN, f32::max);
        let puncts: Vec<_> = gs.iter().filter(|g| g.ch == '。').collect();
        assert_eq!(puncts.len(), 2);
        assert!(
            puncts.iter().all(|g| (g.x - first_col_x).abs() < 1.0),
            "both 。 hang in the first column"
        );
    }

    #[test]
    fn ruby_splits_across_columns_and_yakumono_tightens() {
        let engine = Engine::new();
        // 4 cells per column; a 6-char ruby base starting after
        // 2 chars must split 2/4 across columns.
        let book1 = book(
            vec!["<html><body><p style=\"text-indent: 0\">あい<ruby>漢字漢字漢字<rt>かんじかんじかんじ</rt></ruby>う</p></body></html>"],
            true,
        );
        let settings = LayoutSettings {
            page_height: 260.0,
            ..small_settings()
        };
        let pages = engine
            .session(book1.clone())
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages;
        let gs = glyphs(&pages[0]);
        let base_cols: std::collections::HashSet<i32> = gs
            .iter()
            .filter(|g| g.ch == '漢' || g.ch == '字')
            .map(|g| g.x as i32)
            .collect();
        assert!(
            base_cols.len() >= 2,
            "ruby base split across columns: {base_cols:?}"
        );

        // 。」 pair: the 。 advance halves (約物の詰め).
        let book2 = book(vec!["<html><body><p>「あい。」う</p></body></html>"], false);
        let pages = engine
            .session(book2.clone())
            .unwrap()
            .layout(&small_settings())
            .unwrap()
            .pages;
        let gs = glyphs(&pages[0]);
        let punct = gs.iter().find(|g| g.ch == '。').unwrap();
        let close = gs.iter().find(|g| g.ch == '」').unwrap();
        assert!(
            close.x - punct.x < punct.font_size * 0.75,
            "yakumono pair tightened: gap={}",
            close.x - punct.x
        );
    }

    #[test]
    fn long_form_typesetting_invariants_hold() {
        // A long self-written chapter mixing ruby, brackets,
        // numbers, small kana, and sentence punctuation. Both
        // writing modes must keep glyphs on the page (hanging
        // punctuation may pass the text edge, never the page),
        // keep character offsets ordered, and never head a
        // line/column with closing punctuation or small kana.
        let sentence = "「<ruby>図書館<rt>としょかん</rt></ruby>の窓から、12羽の鳥が飛び立った。ちょっと待って！」と彼女は言った。";
        let chapter = format!(
            "<html><body>{}</body></html>",
            format!("<p>{}</p>", sentence.repeat(12)).repeat(10)
        );
        for vertical in [true, false] {
            let engine = Engine::builder().max_layout_threads(1).build();
            let book = book(vec![&chapter], vertical);
            let settings = LayoutSettings {
                page_width: 720.0,
                page_height: 960.0,
                margin: Some(60.0),
                font_size: 32.0,
                ..LayoutSettings::default()
            };
            let pages = engine
                .session(book.clone())
                .unwrap()
                .layout(&settings)
                .unwrap()
                .pages;
            assert!(pages.len() > 3, "vertical={vertical} pages={}", pages.len());
            let mut previous_offset = 0u32;
            for page in &pages {
                let gs = glyphs(page);
                assert!(!gs.is_empty());
                for g in &gs {
                    assert!(
                        g.x >= -g.font_size
                            && g.x <= settings.page_width + g.font_size
                            && g.y >= -g.font_size
                            && g.y <= settings.page_height + g.font_size,
                        "glyph off page: vertical={vertical} {:?}",
                        (g.ch, g.x, g.y)
                    );
                    assert!(g.char_offset >= previous_offset || g.annotation());
                    if !g.annotation() {
                        previous_offset = g.char_offset;
                    }
                }
                // Line/column heads: group by the line axis
                // coordinate, take the first glyph in reading
                // order of each group.
                let mut heads: std::collections::HashMap<i32, &GlyphPlacement> =
                    std::collections::HashMap::new();
                for g in gs.iter().filter(|g| !g.annotation()) {
                    let key = if vertical {
                        (g.x / 4.0).round() as i32
                    } else {
                        (g.y / 4.0).round() as i32
                    };
                    heads.entry(key).or_insert(g);
                }
                for head in heads.values() {
                    assert!(
                        !"、。！？」』）ゃゅょっぁぃぅぇぉ".contains(head.ch),
                        "kinsoku violation at line head: vertical={vertical} {:?}",
                        head.ch
                    );
                }
            }
        }
    }

    #[test]
    fn laying_out_the_same_book_again_gives_the_same_pages() {
        let engine = Engine::new();
        let book1 = book(
            vec![
                "<html><body><p>第一章の本文です。</p></body></html>",
                "<html><body><p>第二章の本文です。</p></body></html>",
            ],
            true,
        );
        let settings = small_settings();
        let first = engine
            .session(book1.clone())
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages;
        let second = engine
            .session(book1.clone())
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages;
        assert_eq!(format!("{first:?}"), format!("{second:?}"));
        let bigger = LayoutSettings {
            font_size: 48.0,
            ..small_settings()
        };
        let other = engine
            .session(book1.clone())
            .unwrap()
            .layout(&bigger)
            .unwrap()
            .pages;
        assert_ne!(format!("{first:?}"), format!("{other:?}"));
        let again = engine
            .session(book1.clone())
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages;
        assert_eq!(format!("{first:?}"), format!("{again:?}"));
    }

    #[test]
    fn returned_pages_carry_no_spare_capacity() {
        // 複数ページにまたがる本文とリンクを組み、返すページの配列に
        // 余りの容量が残らないことを確かめる。
        let engine = Engine::new();
        let body = "<p>これは詰めた後の容量を確かめる本文です。<a href=\"https://example.com/\">リンク</a>を含みます。</p>"
            .repeat(60);
        let book = book(vec![&format!("<html><body>{body}</body></html>")], true);
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&small_settings())
            .unwrap()
            .pages;
        assert!(pages.len() > 1, "本文が複数ページにまたがる");
        assert!(pages.iter().any(|p| !p.links.is_empty()));
        for page in &pages {
            assert_eq!(page.items.capacity(), page.items.len());
            assert_eq!(page.links.capacity(), page.links.len());
        }
        let chapter = engine
            .session(book.clone())
            .unwrap()
            .layout_chapter(0, &small_settings())
            .unwrap()
            .pages;
        for page in &chapter {
            assert_eq!(page.items.capacity(), page.items.len());
        }
    }

    #[test]
    fn ruby_reading_is_smaller_and_offset() {
        let engine = Engine::new();
        let book = book(
            vec!["<html><body><p><ruby>漢字<rt>かんじ</rt></ruby>の本</p></body></html>"],
            true,
        );
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&small_settings())
            .unwrap()
            .pages;
        let gs = glyphs(&pages[0]);
        let base = gs.iter().find(|g| g.ch == '漢').unwrap();
        let rt = gs.iter().find(|g| g.ch == 'か').unwrap();
        assert!(rt.font_size < base.font_size);
        assert!(rt.x > base.x, "ruby sits right of base in vertical");
        assert_eq!(rt.char_offset, base.char_offset);
    }

    #[test]
    fn tcy_digits_share_one_cell() {
        let engine = Engine::new();
        let book = book(
            vec!["<html><body><p>第12章と2026年</p></body></html>"],
            true,
        );
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&small_settings())
            .unwrap()
            .pages;
        let gs = glyphs(&pages[0]);
        let one = gs.iter().find(|g| g.ch == '1').unwrap();
        let two = gs.iter().find(|g| g.ch == '2').unwrap();
        assert!(
            (one.y - two.y).abs() < 1.0,
            "12 set horizontally in one cell"
        );
        assert!(!one.rotate_cw() && !two.rotate_cw());
        // Long digit run is sideways.
        let long = gs.iter().find(|g| g.ch == '0').unwrap();
        assert!(long.rotate_cw());
    }

    /// 縦書きの章で、CSS `css` を当てた `body` の中の 1 つの `<span class="t">` の数字が
    /// 1 マスに組まれる（縦中横）なら true、横に倒される（回転）なら false を返す。
    fn digits_are_upright_combined(css: &str, digits: &str) -> bool {
        let engine = Engine::new();
        let mut book = book(
            vec![&format!(
                "<html><body><p>本文<span class=\"t\">{digits}</span>終わり</p></body></html>"
            )],
            true,
        );
        book.css = css.to_string();
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&small_settings())
            .unwrap()
            .pages;
        let gs = glyphs(&pages[0]);
        let first = gs
            .iter()
            .find(|g| g.ch == digits.chars().next().unwrap())
            .unwrap();
        let tcy = digits.chars().all(|c| {
            gs.iter()
                .any(|g| g.ch == c && !g.rotate_cw() && (g.y - first.y).abs() < 1.0)
        });
        let sideways = gs
            .iter()
            .filter(|g| digits.contains(g.ch) && g.rotate_cw())
            .count();
        // どちらでもない（桁がばらばらに立つなど）組み方は、テストの前提が崩れている。
        assert!(
            tcy != (sideways > 0),
            "縦中横でも横倒しでもない: tcy={tcy} sideways={sideways}"
        );
        tcy
    }

    #[test]
    fn tcy_epub_text_combine_horizontal_combines_and_none_does_not() {
        // 4 桁は、CSS がなければ横に倒れる（自動で組まれるのは 2 桁まで）。
        assert!(!digits_are_upright_combined("", "2026"));
        for css in [
            ".t { text-combine-upright: all; }",
            ".t { -epub-text-combine: horizontal; }",
            ".t { -webkit-text-combine: horizontal; }",
            // 電書協の CSS の形：標準と EPUB 3.0 の書き方を同じ規則に並べる。
            ".t { text-combine-upright: all; -epub-text-combine: horizontal; }",
            ".t { -epub-text-combine: horizontal; text-combine-upright: all; }",
            ".t { -webkit-text-combine: horizontal; -epub-text-combine: horizontal; }",
            // EPUB 3.0 の `horizontal 整数` も組む。整数は今は `all` と同じに扱う（桁数を絞らない）。
            ".t { -epub-text-combine: horizontal 2; }",
            ".t { -webkit-text-combine: horizontal 4; }",
        ] {
            assert!(digits_are_upright_combined(css, "2026"), "{css}");
            assert!(digits_are_upright_combined(css, "123"), "{css}");
        }
        for css in [
            ".t { -epub-text-combine: none; }",
            ".t { text-combine-upright: all; -epub-text-combine: none; }",
            ".t { -webkit-text-combine: none; }",
            // `horizontal` は、接頭辞のない `text-combine-upright` では読まない。
            ".t { text-combine-upright: horizontal; }",
            ".t { text-combine-upright: horizontal 2; }",
            // 整数でない値は読めない。
            ".t { -epub-text-combine: horizontal x; }",
        ] {
            assert!(!digits_are_upright_combined(css, "2026"), "{css}");
        }
    }

    #[test]
    fn tcy_digits_n_combines_only_up_to_n_digits() {
        let digits_2 = ".t { text-combine-upright: digits 2; }";
        assert!(digits_are_upright_combined(digits_2, "12"));
        assert!(!digits_are_upright_combined(digits_2, "123"));
        assert!(!digits_are_upright_combined(digits_2, "2026"));
        let digits_3 = ".t { -epub-text-combine: horizontal; text-combine-upright: digits 3; }";
        assert!(digits_are_upright_combined(digits_3, "123"));
        assert!(!digits_are_upright_combined(digits_3, "2026"));
        let digits_4 = ".t { text-combine-upright: digits 4; }";
        assert!(digits_are_upright_combined(digits_4, "2026"));
        // N を省くと 2。
        assert!(!digits_are_upright_combined(
            ".t { text-combine-upright: digits; }",
            "123"
        ));
    }

    #[test]
    fn horizontal_layout_rows_top_to_bottom() {
        let engine = Engine::new();
        let book = book(
            vec!["<html><body><p>横書きの本文です。次の文も続きます。</p></body></html>"],
            false,
        );
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&small_settings())
            .unwrap()
            .pages;
        let gs = glyphs(&pages[0]);
        assert!(gs.len() > 5);
        assert!(gs.iter().all(|g| !g.rotate_cw()));
        // First glyph left of second glyph on the same row.
        assert!(gs[1].x > gs[0].x);
    }

    #[test]
    fn heading_column_does_not_overlap_body() {
        // h1 is 1.5em by UA sheet (60px at base 40) while the body
        // pitch is 40*1.9=76; the heading column must widen so its
        // glyph cells clear the first body column.
        let engine = Engine::new();
        let book = book(
            vec!["<html><body><h1>見出し</h1><p>本文の列です。</p></body></html>"],
            true,
        );
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&small_settings())
            .unwrap()
            .pages;
        let gs = glyphs(&pages[0]);
        let heading_right = gs
            .iter()
            .filter(|g| g.font_size > 40.0)
            .map(|g| g.x)
            .fold(f32::MAX, f32::min);
        let body_right = gs
            .iter()
            .filter(|g| g.font_size <= 40.0)
            .map(|g| g.x + g.cell_w)
            .fold(f32::MIN, f32::max);
        assert!(
            body_right <= heading_right,
            "body column right edge {body_right} overlaps heading left edge {heading_right}"
        );
    }

    #[test]
    fn selection_caret_rects_and_text() {
        let engine = Engine::new();
        let book = book(
            vec!["<html><body><p>あいうえおかきくけこ</p></body></html>"],
            true,
        );
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&small_settings())
            .unwrap()
            .pages;
        let page = &pages[0];
        let gs = glyphs(page);
        let third = gs.iter().find(|g| g.ch == 'う').unwrap();
        // Point in the top half of the cell: caret before the glyph;
        // bottom half: after it (vertical flow runs downwards).
        assert_eq!(
            page.position_at_point((third.x + 1.0, third.y + 1.0)),
            Some(BookPosition::new(
                0,
                CharOffset::new(third.char_offset as usize)
            ))
        );
        assert_eq!(
            page.position_at_point((third.x + 1.0, third.y + third.cell_h - 1.0)),
            Some(BookPosition::new(
                0,
                CharOffset::new(third.char_offset as usize + 1)
            ))
        );
        // Rects for a 3-char range in one column merge into one.
        let rects = page.rects_for_range(ChapterRange::new(
            page.range().chapter_index(),
            TextRange::new(CharOffset::new(1), CharOffset::new(4)),
        ));
        assert_eq!(rects.len(), 1);
        assert!(rects[0].height >= third.cell_h * 2.5);
        assert_eq!(
            page.rects_for_range(ChapterRange::new(
                page.range().chapter_index(),
                TextRange::new(CharOffset::new(4), CharOffset::new(4))
            ))
            .len(),
            0
        );
        assert_eq!(
            book.text_in(ChapterRange::new(
                0,
                TextRange::new(CharOffset::new(1), CharOffset::new(4))
            ))
            .unwrap(),
            "いうえ"
        );
        assert_eq!(
            book.text_in(ChapterRange::new(
                0,
                TextRange::new(CharOffset::new(4), CharOffset::new(1))
            ))
            .unwrap(),
            "いうえ"
        );
        assert_eq!(
            book.text_in(ChapterRange::new(
                9,
                TextRange::new(CharOffset::new(0), CharOffset::new(3))
            ))
            .unwrap(),
            ""
        );
    }

    /// 見出しの目次の位置は、本文・組版・検索・CFI と同じ数え方で、飛んだページに見出しの字がある。
    #[test]
    fn a_heading_toc_offset_is_counted_like_the_page() {
        // 同じ字を本文の前の方に置き、コメントと `template` を挟んで、下ごしらえ後の位置も確かめる。
        let filler = "<p>終章の前の本文。</p>".repeat(80);
        let html = format!(
            "<html><body><!-- <h1>旧</h1> --><p>終章を読む。</p>{filler}<template><h1>雛形</h1></template>\
             <h1><ruby>終<rt>しゅう</rt></ruby>章</h1><p>本文。</p></body></html>"
        );
        let book = crate::formats::parse_html_book(&html, "hint")
            .unwrap()
            .into_book();
        let entry = &book.toc[0];
        let offset = entry.at.unwrap().get();
        let plain: Vec<char> = crate::book::chapter_plain_text(&book.chapters[0])
            .chars()
            .collect();
        assert_eq!(String::from_iter(&plain[offset..offset + 2]), "終章");
        let at = BookPosition::new(0, CharOffset::new(offset));
        let cfi = book.cfi_for_position(at).unwrap().unwrap();
        assert_eq!(book.resolve_cfi(&cfi).unwrap(), at);
        let hits = book.search("終章", &Default::default()).unwrap().hits;
        assert_eq!(hits.last().unwrap().position(), at);
        let pages = Engine::new()
            .session(book.clone())
            .unwrap()
            .layout(&small_settings())
            .unwrap()
            .pages;
        let page = pages
            .iter()
            .position(|page| {
                glyphs(page)
                    .iter()
                    .any(|g| !g.annotation() && g.char_offset as usize == offset && g.ch == '終')
            })
            .expect("the heading is on a page");
        assert!(page > 0, "the heading is not on the first page");
    }

    #[test]
    fn speech_ranges_are_counted_like_the_page_and_give_rects() {
        use crate::speech::{chapter_ssml, SpeechOptions, SsmlOptions};
        let engine = Engine::new();
        let first = "あ<ruby>漢字<rt>かんじ</rt></ruby>いう。えおか。".repeat(60);
        let book = book(
            vec![&format!(
                "<html><body><p>{first}</p><p>きくけ。</p></body></html>"
            )],
            true,
        );
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&small_settings())
            .unwrap()
            .pages;
        // The text is long enough to run over several pages, so a sentence
        // can sit on a later page and one can cross a page break.
        assert!(pages.len() >= 3, "{} pages", pages.len());
        let segments = book
            .chapter(0)
            .unwrap()
            .speech_segments(&SpeechOptions::default())
            .unwrap()
            .segments;
        assert_eq!(segments.len(), 60 * 2 + 1);
        // The page each drawn character is on, by its place in the chapter text.
        let mut page_of = std::collections::BTreeMap::new();
        for (index, page) in pages.iter().enumerate() {
            // The readings of ruby are drawn at their base character's offset.
            for glyph in glyphs(page).into_iter().filter(|g| !g.annotation()) {
                page_of.insert(glyph.char_offset as usize, (index, glyph.ch));
            }
        }
        let mut crossing = 0;
        for segment in &segments {
            assert_eq!(
                book.text_in(ChapterRange::new(0, segment.range.range()))
                    .unwrap(),
                segment.text,
                "{segment:?}"
            );
            let range = segment.range.range();
            // The page's own characters at those offsets are the sentence's.
            let drawn: String = (range.start().get()..range.end().get())
                .map(|offset| page_of.get(&offset).map_or('\u{0}', |&(_, ch)| ch))
                .collect();
            assert_eq!(drawn, segment.text, "{segment:?}");
            let on: std::collections::BTreeSet<usize> = (range.start().get()..range.end().get())
                .map(|offset| page_of[&offset].0)
                .collect();
            crossing += usize::from(on.len() > 1);
            // Every page that draws part of the sentence gives rectangles
            // for it, and a page that draws none gives none.
            for (index, page) in pages.iter().enumerate() {
                let rects =
                    page.rects_for_range(ChapterRange::new(page.range().chapter_index(), range));
                assert_eq!(
                    !rects.is_empty(),
                    on.contains(&index),
                    "{index} {segment:?}"
                );
            }
        }
        assert!(crossing >= 1, "no sentence crosses a page");
        // The base characters inside a ruby and the head of the second
        // paragraph are where the page counts them.
        let ruby = &segments[0];
        assert_eq!(page_of[&(ruby.range.range().start().get() + 1)].1, '漢');
        let last = segments.last().unwrap();
        assert_eq!(page_of[&last.range.range().start().get()].1, 'き');
        let ssml = chapter_ssml(&book, 0, &SsmlOptions::default()).unwrap();
        assert!(ssml.text.contains("<sub alias=\"かんじ\">漢字</sub>"));
        assert_eq!(ssml.marks.len(), segments.len());
    }

    #[test]
    fn highlights_become_background_rects() {
        let engine = Engine::new();
        let book = book(
            vec!["<html><body><p>海が見えた。海が見えた。</p></body></html>"],
            true,
        );
        let hits = book
            .search("海が見えた", &SearchOptions::default())
            .unwrap_or_default()
            .hits;
        assert_eq!(hits.len(), 2);
        let highlights: Vec<Highlight> = hits
            .iter()
            .map(|h| {
                Highlight::new(
                    ChapterRange::new(
                        h.position().chapter_index,
                        TextRange::new(
                            h.position().char_offset,
                            h.position().char_offset + h.range.len(),
                        ),
                    ),
                    Color::rgba(255, 235, 120, 255),
                )
            })
            .collect();
        let settings = small_settings();
        let mut pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages;
        let laid_out_items = pages[0].items.len();
        pages[0].apply_highlights(&highlights);
        assert_eq!(pages[0].items.len(), laid_out_items + 2);
        // Each highlight rect sits right before the first glyph it covers.
        for hit in &hits {
            let at = pages[0]
                .items
                .iter()
                .position(|i| matches!(i, DisplayItem::Glyph(g) if g.char_offset as usize == hit.position().char_offset.get()))
                .unwrap();
            assert!(
                matches!(&pages[0].items[at - 1], DisplayItem::Rect(r) if r.color == Color::rgba(255, 235, 120, 255)),
                "ハイライトの矩形は {} 文字目の字の直前",
                hit.position().char_offset
            );
        }
        let rects = pages[0]
            .items
            .iter()
            .filter(|i| matches!(i, DisplayItem::Rect(_)))
            .count();
        assert_eq!(rects, 2);
    }

    #[test]
    fn highlights_paint_over_paragraph_backgrounds_and_under_the_text() {
        let engine = Engine::new();
        let mut book = book(
            vec!["<html><body><p class=\"a\">最初の段落。</p><p class=\"b\">次の段落の本文。</p></body></html>"],
            false,
        );
        book.css = ".a{background:#ccf}.b{background:#cfc}".to_string();
        let settings = small_settings();
        let mut page = engine
            .session(book.clone())
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages
            .remove(0);
        let laid_out = page.items.clone();
        let (blue, green, yellow) = (
            Color::rgba(0xcc, 0xcc, 0xff, 255),
            Color::rgba(0xcc, 0xff, 0xcc, 255),
            Color::rgba(255, 235, 120, 255),
        );
        let background = |items: &[DisplayItem], color: Color| {
            items
                .iter()
                .position(|i| matches!(i, DisplayItem::Rect(r) if r.color == color))
                .unwrap_or_else(|| panic!("{color:?} の背景がある"))
        };
        // 1 つ目の段落（背景あり）の「最初」と、2 つ目の段落（背景あり）の「本文」。
        let plain = "最初の段落。次の段落の本文。";
        let first = plain.chars().position(|c| c == '最').unwrap();
        let second = plain.chars().position(|c| c == '本').unwrap();
        page.apply_highlights(&[
            Highlight::new(
                ChapterRange::new(
                    0,
                    TextRange::new(CharOffset::new(first), CharOffset::new(first + 2)),
                ),
                yellow,
            ),
            Highlight::new(
                ChapterRange::new(
                    0,
                    TextRange::new(CharOffset::new(second), CharOffset::new(second + 2)),
                ),
                yellow,
            ),
        ]);
        let yellow_at: Vec<usize> = page
            .items
            .iter()
            .enumerate()
            .filter(|(_, i)| matches!(i, DisplayItem::Rect(r) if r.color == yellow))
            .map(|(n, _)| n)
            .collect();
        assert_eq!(yellow_at.len(), 2);
        for (&at, background_color) in yellow_at.iter().zip([blue, green]) {
            // 自分の段落の背景より後（背景の上）、字より前（字の下）。
            assert!(background(&page.items, background_color) < at);
            assert!(matches!(&page.items[at + 1], DisplayItem::Glyph(_)));
        }
        // 2 つ目のハイライトは、1 つ目の段落の字の後ろ（2 つ目の段落の背景の上）にある。
        assert!(yellow_at[0] < background(&page.items, green));
        assert!(background(&page.items, green) < yellow_at[1]);
        // ハイライトを除くと、もとの並びのまま。
        let without: Vec<&DisplayItem> = page
            .items
            .iter()
            .filter(|i| !matches!(i, DisplayItem::Rect(r) if r.color == yellow))
            .collect();
        assert_eq!(without.len(), laid_out.len());
        for (a, b) in without.iter().zip(&laid_out) {
            assert_eq!(a.bounds(), b.bounds());
        }
        // まとめて除くと、足した四角だけが無くなる。
        page.clear_highlights();
        assert_eq!(page.items.len(), laid_out.len());
        for (a, b) in page.items.iter().zip(&laid_out) {
            assert_eq!(a.bounds(), b.bounds());
        }
    }

    #[test]
    fn clearing_highlights_keeps_what_the_book_drew_also_on_a_clone_and_after_scaling() {
        let engine = Engine::new();
        let book = book(
            vec![
                "<html><body><p style=\"background:#fcc\"><u>下線の字</u>です。</p>\
<table style=\"border:1px solid #000\"><tr><td style=\"border:1px solid #000\">表</td></tr></table></body></html>",
            ],
            false,
        );
        let mut page = engine
            .session(book)
            .unwrap()
            .layout(&small_settings())
            .unwrap()
            .pages
            .remove(0);
        let bounds =
            |page: &Page| -> Vec<Rect> { page.items.iter().map(DisplayItem::bounds).collect() };
        let laid_out = bounds(&page);
        // 何も足していないページは変わらない。
        page.clear_highlights();
        assert_eq!(bounds(&page), laid_out);
        // 呼ぶ側が入れた四角も、足した四角に入る。
        page.insert_behind_text(vec![RectPlacement::new(
            Rect::new(0.0, 0.0, 40.0, 40.0),
            Color::rgba(1, 2, 3, 255),
        )]);
        assert_eq!(page.items.len(), laid_out.len() + 1);
        let mut copy = page.clone();
        copy.scale_translate(2.0, 3.0, 4.0);
        copy.clear_highlights();
        assert_eq!(copy.items.len(), laid_out.len());
        page.clear_highlights();
        page.clear_highlights();
        assert_eq!(bounds(&page), laid_out);
    }

    #[test]
    fn applying_no_highlight_leaves_the_items_alone() {
        let engine = Engine::new();
        let book = book(
            vec!["<html><body><p style=\"background:#fcc\">本文です。</p></body></html>"],
            false,
        );
        let mut page = engine
            .session(book.clone())
            .unwrap()
            .layout(&small_settings())
            .unwrap()
            .pages
            .remove(0);
        let before: Vec<Rect> = page.items.iter().map(DisplayItem::bounds).collect();
        page.apply_highlights(&[]);
        // 別の章のハイライトも使わない。
        page.apply_highlights(&[Highlight::new(
            ChapterRange::new(3, TextRange::new(CharOffset::new(0), CharOffset::new(2))),
            Color::rgba(1, 2, 3, 255),
        )]);
        page.insert_behind_text(Vec::new());
        let after: Vec<Rect> = page.items.iter().map(DisplayItem::bounds).collect();
        assert_eq!(before, after);
    }

    #[test]
    fn theme_color_override_modes() {
        let engine = Engine::new();
        let mut book = book(
            vec!["<html><body><p>本文と<span class=\"red\">赤字</span>と<a href=\"chap1.xhtml\">リンク</a></p></body></html>"],
            true,
        );
        book.css = ".red { color: #ff0000; }".to_string();
        let theme = [10, 20, 30, 255];
        // Non-override: only the unset default is replaced.
        let settings = LayoutSettings {
            text_color: Some(theme.into()),
            background_color: Some(Color::rgba(1, 2, 3, 255)),
            ..small_settings()
        };
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages;
        assert_eq!(pages[0].background, Some(Color::rgba(1, 2, 3, 255)));
        let gs = glyphs(&pages[0]);
        let body = gs.iter().find(|g| g.ch == '本').unwrap();
        let red = gs.iter().find(|g| g.ch == '赤').unwrap();
        let link = gs.iter().find(|g| g.ch == 'リ').unwrap();
        assert_eq!(body.color, theme.into());
        assert_eq!(red.color, Color::rgba(255, 0, 0, 255));
        assert_ne!(link.color, theme.into());
        // Override: everything takes the theme colour.
        let settings = LayoutSettings {
            override_css_color: true,
            ..settings
        };
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages;
        assert!(glyphs(&pages[0]).iter().all(|g| g.color == theme.into()));
    }

    #[test]
    fn decorations_background_and_block_border() {
        let engine = Engine::new();
        let mut book = book(
            vec!["<html><body><p><span class=\"u\">傍線</span>と<span class=\"bg\">背景</span></p><blockquote><p>引用文です。</p></blockquote></body></html>"],
            true,
        );
        book.css = ".u { text-decoration: underline; } .bg { background-color: #fff3b0; } blockquote { background-color: #f5f0e6; border: 2px solid #b58900; }".to_string();
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&small_settings())
            .unwrap()
            .pages;
        let rects: Vec<&RectPlacement> = pages[0]
            .items
            .iter()
            .filter_map(|i| match i {
                DisplayItem::Rect(r) => Some(r),
                _ => None,
            })
            .collect();
        // Underline rects (thin, vertical), inline bg, block bg, border.
        assert!(
            rects
                .iter()
                .any(|r| r.rect.width < 4.0 && r.rect.height > 20.0),
            "underline"
        );
        assert!(
            rects
                .iter()
                .any(|r| r.color == Color::rgba(255, 243, 176, 255)),
            "inline bg"
        );
        assert!(
            rects
                .iter()
                .any(|r| r.color == Color::rgba(245, 240, 230, 255)),
            "block bg"
        );
        assert!(
            rects
                .iter()
                .any(|r| r.color == Color::rgba(181, 137, 0, 255)),
            "border"
        );
    }

    #[test]
    fn table_grid_borders_and_cell_positions() {
        for vertical in [true, false] {
            let engine = Engine::new();
            let mut book = book(
                vec!["<html><body><table><tr><th>時刻</th><th>行き先</th></tr><tr><td>7時</td><td>島行き</td></tr></table><p>表の後。</p></body></html>"],
                vertical,
            );
            book.css = "th, td { border: 1px solid #999999; padding: 4px; } th { background-color: #eeeeee; }".to_string();
            let pages = engine
                .session(book.clone())
                .unwrap()
                .layout(&small_settings())
                .unwrap()
                .pages;
            let rects: Vec<&RectPlacement> = pages[0]
                .items
                .iter()
                .filter_map(|i| match i {
                    DisplayItem::Rect(r) => Some(r),
                    _ => None,
                })
                .collect();
            assert!(
                rects
                    .iter()
                    .any(|r| r.color == Color::rgba(153, 153, 153, 255)),
                "cell borders vertical={vertical}"
            );
            assert!(
                rects
                    .iter()
                    .any(|r| r.color == Color::rgba(238, 238, 238, 255)),
                "header background vertical={vertical}"
            );
            // Header and body cells occupy different columns/rows.
            let gs = glyphs(&pages[0]);
            let head = gs.iter().find(|g| g.ch == '時').unwrap();
            let body_cell = gs.iter().find(|g| g.ch == '7').unwrap();
            if vertical {
                assert!(body_cell.x < head.x, "rows go right to left");
            } else {
                assert!(body_cell.y > head.y, "rows go top to bottom");
            }
            // Plain-text offsets unchanged by the cell separator.
            assert_eq!(
                book.text_in(ChapterRange::new(
                    0,
                    TextRange::new(CharOffset::new(0), CharOffset::new(3))
                ))
                .unwrap(),
                "時刻\u{3000}"
            );
        }
    }

    #[test]
    fn block_background_and_border_cross_pages() {
        // A long blockquote that cannot fit on one small page must
        // carry its background and border on every page it touches.
        let engine = Engine::new();
        let long = "海の近くに住む人は天気の変わり目を匂いで知るという。".repeat(12);
        let mut book = book(
            vec![&format!(
                "<html><body><p>前置き。</p><blockquote><p>{long}</p></blockquote><p>後書き。</p></body></html>"
            )],
            true,
        );
        book.css =
            "blockquote { background-color: #f5f0e6; border: 2px solid #b58900; }".to_string();
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&small_settings())
            .unwrap()
            .pages;
        assert!(pages.len() >= 2, "blockquote spans pages: {}", pages.len());
        let boxed_pages = pages
            .iter()
            .filter(|page| {
                page.items.iter().any(|i| {
                    matches!(i, DisplayItem::Rect(r) if r.color == Color::rgba(245, 240, 230, 255) && r.rect.width > 50.0)
                }) && page.items.iter().any(|i| {
                    matches!(i, DisplayItem::Rect(r) if r.color == Color::rgba(181, 137, 0, 255))
                })
            })
            .count();
        assert!(
            boxed_pages >= 2,
            "background+border on {boxed_pages} pages, want >= 2"
        );
        // Rects sit behind glyphs: on each boxed page the first
        // background rect precedes the quote glyphs it backs.
        for page in &pages {
            if let Some(bg) = page.items.iter().position(|i| {
                matches!(i, DisplayItem::Rect(r) if r.color == Color::rgba(245, 240, 230, 255) && r.rect.width > 50.0)
            }) {
                assert!(
                    page.items[bg..]
                        .iter()
                        .any(|i| matches!(i, DisplayItem::Glyph(_))),
                    "glyphs after background"
                );
            }
        }
    }

    #[test]
    fn table_colspan_rowspan_grid() {
        for vertical in [true, false] {
            let engine = Engine::new();
            let mut book = book(
                vec!["<html><body><table><tr><th colspan=\"2\">船の便</th><th>備考</th></tr><tr><td rowspan=\"2\">島行き</td><td>7時</td><td>朝</td></tr><tr><td>17時</td><td>夕</td></tr></table></body></html>"],
                vertical,
            );
            book.css = "th, td { border: 1px solid #999999; padding: 4px; } th { background-color: #eeeeee; }".to_string();
            let pages = engine
                .session(book.clone())
                .unwrap()
                .layout(&small_settings())
                .unwrap()
                .pages;
            let gs = glyphs(&pages[0]);
            let head = gs.iter().find(|g| g.ch == '船').unwrap();
            let note = gs.iter().find(|g| g.ch == '備').unwrap();
            let island = gs.iter().find(|g| g.ch == '島').unwrap();
            let seven = gs.iter().find(|g| g.ch == '7').unwrap();
            let evening = gs.iter().find(|g| g.ch == '夕').unwrap();
            if vertical {
                // Transposed: colspan spans down the column, so the
                // header occupies the first two cell slots and 備考
                // sits below it; rowspan spans row-columns, so the
                // third row's cells skip the 島行き slot.
                assert!(note.y > head.y, "colspan header above note cell");
                assert!(
                    island.x > evening.x,
                    "rowspan cell right of third row-column"
                );
                // セルの既定は行の向きの中央寄せ（`vertical-align: middle`）なので、行をまたぐ
                // セルは、またぐ 2 行の間にある。
                assert!(island.x <= seven.x + 1.0, "rowspan cell between its rows");
                assert!(
                    (evening.y - note.y).abs() < 1.0,
                    "third row aligns under 備考 slot: evening.y={} note.y={}",
                    evening.y,
                    note.y
                );
            } else {
                assert!(note.x > head.x, "colspan header left of note cell");
                assert!(island.y > head.y);
                assert!(
                    (evening.x - note.x).abs() < 1.0,
                    "third row aligns under 備考 column"
                );
                assert!(seven.x > island.x, "7時 right of rowspan cell");
            }
            // Header background spans two columns: wider/taller than
            // a single cell.
            let bg: Vec<&RectPlacement> = pages[0]
                .items
                .iter()
                .filter_map(|i| match i {
                    DisplayItem::Rect(r)
                        if r.color == Color::rgba(238, 238, 238, 255)
                            && r.rect.width > 50.0
                            && r.rect.height > 50.0 =>
                    {
                        Some(r)
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(bg.len(), 2, "two header cells vertical={vertical}");
            let span_rect = bg
                .iter()
                .max_by(|a, b| {
                    (a.rect.width * a.rect.height)
                        .partial_cmp(&(b.rect.width * b.rect.height))
                        .unwrap()
                })
                .unwrap();
            let single = bg
                .iter()
                .min_by(|a, b| {
                    (a.rect.width * a.rect.height)
                        .partial_cmp(&(b.rect.width * b.rect.height))
                        .unwrap()
                })
                .unwrap();
            if vertical {
                assert!(
                    span_rect.rect.height > single.rect.height * 1.4,
                    "colspan taller"
                );
            } else {
                assert!(
                    span_rect.rect.width > single.rect.width * 1.4,
                    "colspan wider"
                );
            }
        }
    }

    #[test]
    fn image_placement_carries_source_for_zoom() {
        let engine = Engine::new();
        let mut book = book(
            vec![
                r#"<html><body><p><img src="img/a.png" alt="山の絵"/></p><p>本文。</p></body></html>"#,
            ],
            true,
        );
        // 1x1 PNG (same self-made bytes as the float test).
        let png: Vec<u8> = vec![
            0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1f, 0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0a, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9c, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0d, 0x0a, 0x2d, 0xb4, 0x00,
            0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
        ];
        book.insert_image("OEBPS/img/a.png".to_string(), png);
        book.insert_image(
            "OEBPS/img/b.svg".to_string(),
            br#"<svg xmlns="http://www.w3.org/2000/svg" width="340" height="220" viewBox="0 0 340 220"></svg>"#
                .to_vec(),
        );
        // Source facts without decoding.
        let info = book.image_info("OEBPS/img/a.png").expect("png info");
        assert_eq!(info.media_type, "image/png");
        assert_eq!((info.width, info.height), (Some(1), Some(1)));
        let svg = book.image_info("OEBPS/img/b.svg").expect("svg info");
        assert_eq!(svg.media_type, "image/svg+xml");
        assert_eq!((svg.width, svg.height), (Some(340), Some(220)));
        assert_eq!(book.image_infos().len(), 2);
        assert!(book.image_info("OEBPS/img/none.png").is_none());

        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&small_settings())
            .unwrap()
            .pages;
        let page = &pages[0];
        let placed: Vec<&ImagePlacement> = page.images().collect();
        assert_eq!(placed.len(), 1);
        let img = placed[0];
        assert_eq!(img.href(), Some("OEBPS/img/a.png"));
        assert_eq!(img.alt(), "山の絵");
        assert_eq!((img.intrinsic_width, img.intrinsic_height), (1, 1));
        // Tap-to-zoom hit test.
        let hit = page
            .image_at_point((
                img.rect.x + img.rect.width / 2.0,
                img.rect.y + img.rect.height / 2.0,
            ))
            .expect("image hit");
        assert_eq!(hit.href(), img.href());
        assert!(page.image_at_point((1.0, 1.0)).is_none());
        assert_eq!(
            img.fit_size((100.0, 50.0)),
            crate::display::Size::new(50.0, 50.0)
        );
    }

    #[test]
    fn avif_image_is_not_drawn_but_its_size_and_the_page_remain() {
        // AVIF の画素は復号しない。本の画像としては縦横と種類が分かり、
        // 組版は画像だけを捨てて、本文のページは作る（落ちない）。
        let engine = Engine::new();
        let mut book = book(
            vec![
                r#"<html><body><p><img src="img/a.avif" alt="絵"/></p><p>本文。</p></body></html>"#,
            ],
            true,
        );
        book.insert_image(
            "OEBPS/img/a.avif".to_string(),
            include_bytes!("../tests/fixtures/sample.avif").to_vec(),
        );
        let info = book.image_info("OEBPS/img/a.avif").expect("avif info");
        assert_eq!(info.media_type, "image/avif");
        assert_eq!((info.width, info.height), (Some(64), Some(48)));
        let laid = engine
            .session(book.clone())
            .unwrap()
            .layout(&small_settings())
            .unwrap();
        assert!(!laid.pages.is_empty());
        assert_eq!(laid.pages.iter().flat_map(|p| p.images()).count(), 0);
        let kinds: Vec<_> = laid.warnings.iter().map(|w| w.kind).collect();
        assert_eq!(kinds, [LayoutWarningKind::ImageUnreadable]);
    }

    #[test]
    fn vertical_multicol_stacks_tiers() {
        // column-count in vertical writing: two tiers (上段・下段),
        // each reading right to left, upper tier first.
        let engine = Engine::new();
        let text = "港町の路地を歩く場面を重ねていく。猫が塀の上で昼寝をしていた。洗濯物が風に揺れ、どこかで味噌汁の匂いがした。彼女は地図を閉じて、気の向くままに歩くことにした。";
        let mut book = book(
            vec![&format!(
                "<html><body><div class=\"cols\"><p>{text}</p><p>{text}</p></div></body></html>"
            )],
            true,
        );
        book.css = ".cols { column-count: 2; column-gap: 48px; } p { text-indent: 0; }".to_string();
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&small_settings())
            .unwrap()
            .pages;
        let gs = glyphs(&pages[0]);
        assert!(gs.len() > 40, "glyphs placed: {}", gs.len());
        // Tier height: text_h=700, gap 48 -> (700-48)/2 = 326.
        // Upper-tier glyphs end by margin+326, lower start after.
        let upper = gs.iter().filter(|g| g.y < 50.0 + 326.0).count();
        let lower = gs.iter().filter(|g| g.y >= 50.0 + 326.0 + 48.0).count();
        assert!(upper > 10, "upper tier glyphs: {upper}");
        assert!(lower > 10, "lower tier glyphs: {lower}");
        // No glyph sits in the gap band between tiers.
        assert!(
            gs.iter()
                .all(|g| g.y < 50.0 + 326.0 || g.y >= 50.0 + 326.0 + 48.0 - 1.0),
            "glyph in tier gap"
        );
        // Reading order: the first glyph is in the upper tier at
        // the right; later text reaches the lower tier.
        let first = gs.iter().min_by_key(|g| g.char_offset).unwrap();
        assert!(first.y < 50.0 + 326.0);
        assert!(first.x > 300.0, "first column near right: {}", first.x);
    }

    #[test]
    fn table_css_width_and_min_content() {
        // A long unbreakable word sets its column floor; a CSS
        // width on another cell is honoured. Horizontal layout,
        // 500px text width. The CSS width stays small enough that
        // the word fits beside it even without hyphenation; a
        // wider one yields to the word's min-content.
        let engine = Engine::new();
        let mut book = book(
            vec!["<html><body><table><tr><td class=\"w\">短い</td><td>international</td><td>説明の文章が長く続くセルです。折り返して表示されます。</td></tr></table></body></html>"],
            false,
        );
        book.metadata.language = Some("en".to_string());
        book.css =
            "td { border: 1px solid #999999; padding: 4px; } .w { width: 100px; }".to_string();
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&small_settings())
            .unwrap()
            .pages;
        let gs = glyphs(&pages[0]);
        let short = gs.iter().find(|g| g.ch == '短').unwrap();
        let word = gs.iter().find(|g| g.ch == 'i').unwrap();
        let desc = gs.iter().find(|g| g.ch == '説').unwrap();
        // First column is the CSS width (100 + padding and border).
        assert!(
            (105.0..125.0).contains(&(word.x - short.x)),
            "css width column: short.x={} word.x={}",
            short.x,
            word.x
        );
        // The long word column is at least the word's width, so
        // the description starts after the whole word.
        let word_end = gs
            .iter()
            .filter(|g| g.ch.is_ascii_lowercase())
            .map(|g| g.x + g.cell_w)
            .fold(0.0, f32::max);
        assert!(
            desc.x >= word_end - 1.0,
            "desc.x={} word_end={word_end}",
            desc.x
        );
        // Everything fits the text width.
        assert!(gs.iter().all(|g| g.x + g.cell_w <= 550.0 + 1.0));
    }

    #[test]
    fn mathml_typeset_fraction_and_scripts() {
        // Fraction stacks numerator above denominator with a
        // rule; superscript shrinks and rises. Plain text keeps
        // the flattened form.
        let engine = Engine::builder().system_fonts(false).build();
        let book = book(
            vec![
                r#"<html><body><p>式 <math><mfrac><mi>a</mi><mi>b</mi></mfrac><mo>+</mo><msup><mi>x</mi><mn>2</mn></msup><mo>+</mo><msqrt><mi>y</mi></msqrt></math> 終</p></body></html>"#,
            ],
            false,
        );
        assert_eq!(
            html::chapter_plain_text(&book.chapters[0]),
            "式 a/b+x^2+√(y) 終"
        );
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&small_settings())
            .unwrap()
            .pages;
        let gs = glyphs(&pages[0]);
        let a = gs.iter().find(|g| g.ch == 'a').unwrap();
        let b = gs.iter().find(|g| g.ch == 'b').unwrap();
        assert!(a.y < b.y - 10.0, "numerator above: a.y={} b.y={}", a.y, b.y);
        assert!((a.x - b.x).abs() < 30.0, "fraction centred");
        // Fraction rule rect between them.
        let rules: Vec<_> = pages[0]
            .items
            .iter()
            .filter_map(|i| match i {
                crate::display::DisplayItem::Rect(r)
                    if r.rect.height < 4.0 && r.rect.width > 20.0 =>
                {
                    Some(r)
                }
                _ => None,
            })
            .collect();
        assert!(
            rules.len() >= 2,
            "fraction rule + sqrt overline: {}",
            rules.len()
        );
        let x = gs.iter().find(|g| g.ch == 'x').unwrap();
        let two = gs.iter().find(|g| g.ch == '2').unwrap();
        assert!(two.y < x.y - 5.0, "superscript raised");
        assert!(two.font_size < x.font_size, "superscript smaller");
        let root = gs.iter().find(|g| g.ch == '√').unwrap();
        let y = gs.iter().find(|g| g.ch == 'y').unwrap();
        assert!(root.x < y.x, "radical before radicand");
    }

    #[test]
    fn multiple_floats_do_not_overlap() {
        // Two floated images in a row: the second queues after the
        // first instead of replacing it, so their rectangles are
        // disjoint and text flows below both.
        let engine = Engine::new();
        let mut book = book(
            vec!["<html><body><p><img class=\"f\" src=\"img/a.png\"/><img class=\"f\" src=\"img/a.png\"/>回り込みの本文が続く。列車は海岸沿いを走り続け、窓の外では波が寄せては返していた。彼女は文庫本を開いたまま眺めていた。</p></body></html>"],
            true,
        );
        book.css = ".f { float: right; width: 200px; }".to_string();
        // 200x140 PNG, self-made bytes via the image crate would be
        // circular; use a 1x1 PNG and CSS width instead.
        let png: Vec<u8> = vec![
            0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1f, 0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0a, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9c, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0d, 0x0a, 0x2d, 0xb4, 0x00,
            0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
        ];
        book.insert_image("OEBPS/img/a.png".to_string(), png);
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&small_settings())
            .unwrap()
            .pages;
        let imgs: Vec<&ImagePlacement> = pages[0]
            .items
            .iter()
            .filter_map(|i| match i {
                DisplayItem::Image(im) => Some(im),
                _ => None,
            })
            .collect();
        assert_eq!(
            imgs.len(),
            2,
            "pages={} items={:?}",
            pages.len(),
            pages.iter().map(|p| p.items.len()).collect::<Vec<_>>()
        );
        let (a, b) = (imgs[0], imgs[1]);
        assert!(
            b.rect.x + b.rect.width <= a.rect.x + 0.5,
            "second float queues left of first: a.x={} b.x={} b.w={}",
            a.rect.x,
            b.rect.x,
            b.rect.width
        );
    }

    #[test]
    fn clear_starts_below_float() {
        // Horizontal: a right float, a short paragraph beside it,
        // then a clear:both paragraph that must start below the
        // image instead of beside it.
        let engine = Engine::new();
        let mut book = book(
            vec!["<html><body><p><img class=\"f\" src=\"img/a.png\"/>短い段落。</p><p class=\"c\">回り込みを終えた段落は画像の下から始まるはずだ。</p></body></html>"],
            false,
        );
        book.css =
            ".f { float: right; width: 200px; height: 300px; } .c { clear: both; }".to_string();
        let png: Vec<u8> = vec![
            0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1f, 0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0a, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9c, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0d, 0x0a, 0x2d, 0xb4, 0x00,
            0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
        ];
        book.insert_image("OEBPS/img/a.png".to_string(), png);
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&small_settings())
            .unwrap()
            .pages;
        let img = pages[0]
            .items
            .iter()
            .find_map(|i| match i {
                DisplayItem::Image(im) => Some(im),
                _ => None,
            })
            .expect("float image placed");
        let gs = glyphs(&pages[0]);
        let beside = gs.iter().find(|g| g.ch == '短').unwrap();
        let cleared = gs.iter().find(|g| g.ch == '回').unwrap();
        assert!(
            beside.y < img.rect.y + img.rect.height,
            "first paragraph beside float"
        );
        assert!(
            cleared.y >= img.rect.y + img.rect.height - 1.0,
            "clear paragraph below float: cleared.y={} img bottom={}",
            cleared.y,
            img.rect.y + img.rect.height
        );
    }

    #[test]
    fn float_intrudes_into_multicol_first_column() {
        // A float before a multi-column block shortens the
        // first column's lines instead of being overlapped or
        // cleared away, in both writing modes.
        let png: Vec<u8> = vec![
            0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1f, 0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0a, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9c, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0d, 0x0a, 0x2d, 0xb4, 0x00,
            0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
        ];
        let text = "港町の路地を歩く場面を重ねていく。猫が塀の上で昼寝をしていた。洗濯物が風に揺れ、どこかで味噌汁の匂いがした。".repeat(3);
        for vertical in [false, true] {
            let engine = Engine::new();
            let mut book = book(
                vec![&format!(
                    "<html><body><p><img class=\"f\" src=\"img/a.png\"/></p><div class=\"cols\"><p>{text}</p></div></body></html>"
                )],
                vertical,
            );
            book.css =
                ".f { float: left; width: 150px; height: 200px; } .cols { column-count: 2; }"
                    .to_string();
            book.insert_image("OEBPS/img/a.png".to_string(), png.clone());
            let pages = engine
                .session(book.clone())
                .unwrap()
                .layout(&small_settings())
                .unwrap()
                .pages;
            let img = pages[0]
                .items
                .iter()
                .find_map(|i| match i {
                    DisplayItem::Image(im) => Some(im),
                    _ => None,
                })
                .expect("float image placed");
            let gs = glyphs(&pages[0]);
            assert!(!gs.is_empty(), "vertical={vertical}");
            for g in &gs {
                let overlap = g.x < img.rect.x + img.rect.width - 1.0
                    && g.x + g.cell_w > img.rect.x + 1.0
                    && g.y < img.rect.y + img.rect.height - 1.0
                    && g.y + g.cell_h > img.rect.y + 1.0;
                assert!(
                    !overlap,
                    "vertical={vertical} glyph {} at ({},{}) overlaps float ({},{} {}x{})",
                    g.ch, g.x, g.y, img.rect.x, img.rect.y, img.rect.width, img.rect.height
                );
            }
            // Some text sits beside the float (not cleared below).
            let beside = if vertical {
                gs.iter()
                    .any(|g| g.x >= img.rect.x && g.x < img.rect.x + img.rect.width)
            } else {
                gs.iter()
                    .any(|g| g.y >= img.rect.y && g.y < img.rect.y + img.rect.height)
            };
            assert!(beside, "vertical={vertical} text beside float");
        }
    }

    #[test]
    fn block_margins_and_heading_grid_snap() {
        // Horizontal: margin-top/bottom are cross-axis space
        // between blocks. Vertical: margin-right/left are.
        for vertical in [false, true] {
            let engine = Engine::new();
            let mut book = book(
                vec!["<html><body><p>前の段落。</p><p class=\"m\">余白の段落。</p><p>後の段落。</p></body></html>"],
                vertical,
            );
            book.css = ".m { margin: 60px; }".to_string();
            let pages = engine
                .session(book.clone())
                .unwrap()
                .layout(&small_settings())
                .unwrap()
                .pages;
            let gs = glyphs(&pages[0]);
            let pos = |ch: char| {
                let g = gs.iter().find(|g| g.ch == ch).unwrap();
                if vertical {
                    -g.x
                } else {
                    g.y
                }
            };
            // Cross-axis distance from previous block's first
            // glyph to the margin block's, and on to the next:
            // each includes the 60px margin on top of one pitch.
            let pitch = small_settings().font_size * 1.8;
            assert!(
                pos('余') - pos('前') >= pitch + 55.0,
                "vertical={vertical} before gap {}",
                pos('余') - pos('前')
            );
            assert!(
                pos('後') - pos('余') >= pitch + 55.0,
                "vertical={vertical} after gap {}",
                pos('後') - pos('余')
            );
        }
        // Heading advance snaps to a pitch multiple: the body
        // column after a heading sits on the pitch grid.
        let engine = Engine::new();
        let book = book(
            vec!["<html><body><h1>見出し</h1><p>本文の段落である。</p></body></html>"],
            true,
        );
        let settings = small_settings();
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages;
        let gs = glyphs(&pages[0]);
        let body = gs.iter().find(|g| g.ch == '本').unwrap();
        let pitch = settings.font_size * 1.9;
        // Body column centre sits on the pitch grid measured
        // from the right margin.
        let body_center = body.x + body.cell_w / 2.0;
        let grid0 = settings.page_width - settings.uniform_margin() - pitch / 2.0;
        let columns = (grid0 - body_center) / pitch;
        assert!(
            (columns - columns.round()).abs() < 0.05 && columns >= 1.0,
            "body column grid position {columns}"
        );
    }

    #[test]
    fn letter_spacing_widens_advance() {
        let engine = Engine::new();
        let book1 = book(vec!["<html><body><p>港町の朝</p></body></html>"], true);
        let base = engine
            .session(book1.clone())
            .unwrap()
            .layout(&small_settings())
            .unwrap()
            .pages;
        let spaced_settings = LayoutSettings {
            letter_spacing: 10.0,
            ..small_settings()
        };
        let spaced = engine
            .session(book1.clone())
            .unwrap()
            .layout(&spaced_settings)
            .unwrap()
            .pages;
        let y_of =
            |pages: &[Page], ch: char| glyphs(&pages[0]).iter().find(|g| g.ch == ch).unwrap().y;
        // Second glyph sits one spacing lower than without.
        let diff = y_of(&spaced, '町') - y_of(&base, '町');
        assert!((diff - 10.0).abs() < 1.0, "diff {diff}");
    }

    #[test]
    fn multi_column_balances_lines() {
        // Horizontal column-count: 2 splits a long block into two
        // balanced columns; glyphs appear on both halves and the
        // block takes about half the height of single-column.
        let text = "港町の路地を歩く場面を重ねていく。猫が塀の上で昼寝をしていた。".repeat(2);
        let html = format!(
            "<html><body><div class=\"cols\"><p>{text}</p></div><p>段組みの後。</p></body></html>"
        );
        let engine = Engine::new();
        let mut book = book(vec![&html], false);
        book.css = ".cols { column-count: 2; column-gap: 40px; }".to_string();
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&small_settings())
            .unwrap()
            .pages;
        let gs = glyphs(&pages[0]);
        let mid = small_settings().page_width / 2.0;
        assert!(
            gs.iter().any(|g| g.ch == '港' && g.x < mid),
            "left column has text"
        );
        assert!(gs.iter().any(|g| g.x > mid), "right column has text");
        // Following paragraph starts below both columns.
        let after = gs.iter().find(|g| g.ch == '段').unwrap();
        let col_bottom = gs
            .iter()
            .filter(|g| g.char_offset < after.char_offset)
            .map(|g| g.y)
            .fold(0.0, f32::max);
        assert!(after.y > col_bottom, "after paragraph below columns");
        // column-width alone also yields columns.
        book.css = ".cols { column-width: 200px; }".to_string();
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&small_settings())
            .unwrap()
            .pages;
        assert!(glyphs(&pages[0]).iter().any(|g| g.x > mid));
        // Vertical layout ignores multi-column (documented).
        let mut vbook = self::layout_tests::book(vec![&html], true);
        vbook.css = ".cols { column-count: 2; }".to_string();
        let pages = engine
            .session(vbook.clone())
            .unwrap()
            .layout(&small_settings())
            .unwrap()
            .pages;
        assert!(!pages.is_empty());
    }

    #[test]
    fn english_justify_widens_spaces_not_letters() {
        // Justified Latin text: lines break at spaces, slack goes
        // into word spaces, and letters inside a word keep their
        // natural spacing.
        let engine = Engine::new();
        let mut book = book(
            vec!["<html><body><p class=\"j\">The harbour town woke before dawn, and the market voices carried across the quiet water while fishing boats slipped out with the tide toward the island.</p></body></html>"],
            false,
        );
        book.css = ".j { text-align: justify; text-indent: 0; }".to_string();
        let settings = small_settings();
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages;
        let gs = glyphs(&pages[0]);
        // No word is split across rows: consecutive letters of
        // "harbour" share a y.
        let word: Vec<&&GlyphPlacement> = gs
            .iter()
            .filter(|g| (4..11).contains(&g.char_offset))
            .collect();
        assert_eq!(word.len(), 7);
        assert!(word.iter().all(|g| (g.y - word[0].y).abs() < 1.0));
        // Letters inside the word are not stretched: each step is
        // about one glyph advance (well under a full em).
        for pair in word.windows(2) {
            assert!(
                pair[1].x - pair[0].x < settings.font_size * 0.9,
                "letter spacing stretched: {} -> {}",
                pair[0].x,
                pair[1].x
            );
        }
        // First (justified) row reaches near the right margin.
        let first_y = gs[0].y;
        let right = gs
            .iter()
            .filter(|g| (g.y - first_y).abs() < 1.0)
            .map(|g| g.x + g.cell_w)
            .fold(0.0, f32::max);
        let text_right = settings.page_width - settings.uniform_margin();
        assert!(
            right > text_right - settings.font_size,
            "justified row right edge {right}, text right {text_right}"
        );
    }

    #[test]
    fn missing_glyphs_become_replacement_not_blank() {
        // Symbols/emoji fall back to system fonts;
        // characters no font has (here a noncharacter) must not
        // become blank .notdef gaps.
        let engine = Engine::new();
        let book = book(
            vec!["<html><body><p>記号★🚢🎉🐱😀と不足\u{10fffe}の確認。</p></body></html>"],
            false,
        );
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&small_settings())
            .unwrap()
            .pages;
        let gs = glyphs(&pages[0]);
        assert!(
            gs.iter()
                .filter(|g| !g.ch.is_whitespace())
                .all(|g| g.glyph_id != 0),
            "no .notdef glyphs: {:?}",
            gs.iter().map(|g| (g.ch, g.glyph_id)).collect::<Vec<_>>()
        );
        // The star comes from a fallback font or the base font,
        // either way it has a real glyph.
        assert!(gs.iter().any(|g| g.ch == '★' && g.glyph_id != 0));
    }

    /// 巻物の帯は長い軸が 200 万 px だが、字の大きさの上限は、頼まれた設定のページの大きさで決まる。
    #[test]
    fn a_scroll_caps_the_font_size_by_the_page_not_the_strip() {
        let mut book = book(
            vec!["<html><body><p>あいうえお</p><h1>かきくけこ</h1></body></html>"],
            false,
        );
        book.css = "p { font-size: 30000px } h1 { font: 90000px/2 serif }".to_string();
        let settings = LayoutSettings {
            page_width: 600.0,
            page_height: 800.0,
            ..LayoutSettings::default()
        };
        let engine = Engine::new();
        for (mode, writing_mode) in [
            (ScrollMode::Flow, WritingMode::Horizontal),
            (ScrollMode::Flow, WritingMode::Vertical),
            (ScrollMode::Stacked, WritingMode::Horizontal),
        ] {
            let settings = LayoutSettings {
                writing_mode: Some(writing_mode),
                ..settings.clone()
            };
            let page = engine
                .session(book.clone())
                .unwrap()
                .layout_chapter_scroll(0, &settings, mode)
                .unwrap()
                .page;
            let largest = glyphs(&page)
                .iter()
                .map(|g| g.font_size)
                .fold(0.0, f32::max);
            assert!(
                largest > 0.0 && largest <= 800.0,
                "{mode:?} {writing_mode:?}: {largest}"
            );
        }
        // The pages of the same book come out at the same cap.
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout_chapter(0, &settings)
            .unwrap()
            .pages;
        let paged_largest = pages
            .iter()
            .flat_map(glyphs)
            .map(|g| g.font_size)
            .fold(0.0, f32::max);
        assert_eq!(paged_largest, 800.0);
    }

    #[test]
    fn a_scroll_asks_the_screen_size_of_the_page_not_of_the_strip() {
        for (writing_mode, width, height, side, unit) in [
            (WritingMode::Horizontal, 800.0, 600.0, "height", "vh"),
            (WritingMode::Vertical, 600.0, 800.0, "width", "vw"),
        ] {
            let shape = if width > height {
                "landscape"
            } else {
                "portrait"
            };
            let mut book = book(
                vec![
                    "<html><body><p class=\"a\">猫</p><p class=\"b\">犬</p><div class=\"f\"><p class=\"c\">鳥</p><p>鹿</p></div></body></html>",
                ],
                // 本と違う向きを設定すると幅と高さが回るので、本の向きを組む向きにそろえる。
                writing_mode == WritingMode::Vertical,
            );
            book.css = format!(
                "@media (max-{side}: 1000px) {{ .a {{ display: none }} }} \
                 @media (orientation: {shape}) {{ .b {{ display: none }} }} \
                 .f {{ display: flex; flex-direction: column }} \
                 .c {{ font-size: 5{unit}; {side}: 50% }}"
            );
            let settings = LayoutSettings {
                page_width: width,
                page_height: height,
                writing_mode: Some(writing_mode),
                ..LayoutSettings::default()
            };
            let engine = Engine::new();
            // Each character with how far it stands from the first one, which
            // the `%` side of the box decides for the second.
            let shown = |glyphs: &[&GlyphPlacement]| -> Vec<(char, f32, i32, i32)> {
                let first = glyphs.first().map_or((0.0, 0.0), |g| (g.x, g.y));
                glyphs
                    .iter()
                    .map(|g| {
                        let (x, y) = (g.x - first.0, g.y - first.1);
                        (g.ch, g.font_size, x.round() as i32, y.round() as i32)
                    })
                    .collect()
            };
            let layout = engine
                .session(book.clone())
                .unwrap()
                .layout(&settings)
                .unwrap();
            let paged = shown(&layout.pages.iter().flat_map(glyphs).collect::<Vec<_>>());
            assert_eq!(
                paged.iter().map(|g| g.0).collect::<String>(),
                "鳥鹿",
                "{writing_mode:?}"
            );
            assert_eq!(paged[0].1, 30.0, "{writing_mode:?}");
            // Half of the 600 of the page's side along the flow.
            assert!(paged[1].2.abs().max(paged[1].3.abs()) >= 270, "{paged:?}");
            for mode in [ScrollMode::Flow, ScrollMode::Stacked] {
                let page = engine
                    .session(book.clone())
                    .unwrap()
                    .layout_chapter_scroll(0, &settings, mode)
                    .unwrap()
                    .page;
                let scrolled = shown(&glyphs(&page));
                assert_eq!(scrolled, paged, "{writing_mode:?} {mode:?}");
            }
        }
    }

    #[test]
    fn scroll_layout_is_one_continuous_page() {
        let text = "海が見えた。船はゆっくりと岸を離れ、波の音が近づいてくる。".repeat(30);
        let book = BookParts {
            title: "作例".to_string(),
            vertical: true,
            chapters: vec![ChapterPart {
                href: "chap.xhtml".to_string(),
                xhtml: format!("<html><body><p>{text}</p></body></html>").into(),
                linear: true,
                ..Default::default()
            }],
            ..Default::default()
        }
        .into_book();
        let engine = Engine::new();
        let settings = LayoutSettings::default();
        let paged = engine
            .session(book.clone())
            .unwrap()
            .layout_chapter(0, &settings)
            .unwrap()
            .pages;
        assert!(paged.len() > 1, "chapter spans pages when paged");
        let scroll = engine
            .session(book.clone())
            .unwrap()
            .layout_chapter_scroll(0, &settings, ScrollMode::Flow)
            .unwrap()
            .page;
        assert!(scroll.vertical);
        assert_eq!(scroll.char_start, CharOffset::new(0));
        assert!(scroll.char_end >= paged.last().unwrap().char_end);
        // Continuous strip: wider than one page, glyphs inside.
        assert!(scroll.width > settings.page_width, "{}", scroll.width);
        assert_eq!(scroll.height, settings.page_height);
        assert!(scroll.items.iter().all(|item| match item {
            DisplayItem::Glyph(g) => g.x >= 0.0 && g.x + g.cell_w <= scroll.width + 1.0,
            _ => true,
        }));
        // Horizontal scroll grows downward.
        let horizontal = LayoutSettings {
            writing_mode: Some(WritingMode::Horizontal),
            ..LayoutSettings::default()
        };
        let scroll_h = engine
            .session(book.clone())
            .unwrap()
            .layout_chapter_scroll(0, &horizontal, ScrollMode::Flow)
            .unwrap()
            .page;
        assert!(!scroll_h.vertical);
        assert!(
            scroll_h.height > settings.page_height,
            "{}",
            scroll_h.height
        );
        assert_eq!(scroll_h.width, settings.page_width);
        // Stacked vertical scroll: page width, grows downward,
        // later text below earlier text.
        let stacked = engine
            .session(book.clone())
            .unwrap()
            .layout_chapter_scroll(0, &settings, ScrollMode::Stacked)
            .unwrap()
            .page;
        assert!(stacked.vertical);
        assert_eq!(stacked.width, settings.page_width);
        assert!(stacked.height > settings.page_height, "{}", stacked.height);
        assert!(stacked.items.iter().all(|item| match item {
            DisplayItem::Glyph(g) => g.x >= 0.0 && g.x + g.cell_w <= stacked.width + 1.0,
            _ => true,
        }));
        let first_y = stacked.items.iter().find_map(|item| match item {
            DisplayItem::Glyph(g) => Some(g.y),
            _ => None,
        });
        let last_y = stacked.items.iter().rev().find_map(|item| match item {
            DisplayItem::Glyph(g) => Some(g.y),
            _ => None,
        });
        assert!(last_y > first_y, "{first_y:?} -> {last_y:?}");
    }

    #[test]
    fn left_ruby_and_hanging_indent_positions() {
        // Left ruby sits left of its base in vertical writing.
        let book1 = book(
            vec!["<html><body><p>港<ruby style=\"ruby-position: under\">町<rt>まち</rt></ruby>の朝</p></body></html>"],
            true,
        );
        let engine = Engine::new();
        let settings = earlier_default_settings();
        let pages = engine
            .session(book1.clone())
            .unwrap()
            .layout_chapter(0, &settings)
            .unwrap()
            .pages;
        let glyphs: Vec<&GlyphPlacement> = pages[0]
            .items
            .iter()
            .filter_map(|item| match item {
                DisplayItem::Glyph(g) => Some(g),
                _ => None,
            })
            .collect();
        let base = glyphs.iter().find(|g| g.ch == '町').unwrap();
        let rt = glyphs.iter().find(|g| g.annotation()).unwrap();
        assert!(rt.x < base.x, "left ruby {} vs base {}", rt.x, base.x);

        // Hanging indent: first column starts at 2em, wrapped
        // columns at 4em (margin 90, font 42).
        let text = "港の朝は早い。".repeat(30);
        let book2 = book(
            vec![&format!(
                "<html><body><p style=\"margin-inline-start: 4em; text-indent: -2em\">{text}</p></body></html>"
            )],
            true,
        );
        let pages = engine
            .session(book2.clone())
            .unwrap()
            .layout_chapter(0, &settings)
            .unwrap()
            .pages;
        let mut glyphs: Vec<&GlyphPlacement> = pages[0]
            .items
            .iter()
            .filter_map(|item| match item {
                DisplayItem::Glyph(g) if !g.annotation() => Some(g),
                _ => None,
            })
            .collect();
        glyphs.sort_by_key(|g| g.char_offset);
        let first = glyphs[0];
        assert!((first.y - 174.0).abs() < 2.0, "first y {}", first.y);
        let wrapped_min_y = glyphs
            .iter()
            .filter(|g| g.x < first.x - 10.0)
            .map(|g| g.y)
            .fold(f32::INFINITY, f32::min);
        assert!(
            (wrapped_min_y - 258.0).abs() < 2.0,
            "wrapped y {wrapped_min_y}"
        );
    }

    #[test]
    fn parallel_layout_matches_serial() {
        // Whole-book layout on worker threads (cloned font
        // database per worker) must produce the identical
        // display list, font IDs included, as serial layout.
        let para = "港町の路地を歩く場面を重ねていく。朝の光が窓から差し込んでいた。";
        let chapters: Vec<String> = (0..6)
            .map(|i| {
                format!(
                    "<html><body><h1>第{}章</h1><p>{}</p></body></html>",
                    i + 1,
                    para.repeat(60)
                )
            })
            .collect();
        let refs: Vec<&str> = chapters.iter().map(|c| c.as_str()).collect();
        let book = book(refs, true);

        let serial_settings = small_settings();
        let engine = Engine::builder().max_layout_threads(1).build();
        let serial = engine
            .session(book.clone())
            .unwrap()
            .layout(&serial_settings)
            .unwrap()
            .pages;

        let parallel_settings = small_settings();
        let engine = Engine::builder().max_layout_threads(4).build();
        let parallel = engine
            .session(book.clone())
            .unwrap()
            .layout(&parallel_settings)
            .unwrap()
            .pages;
        let parallel_again = engine
            .session(book.clone())
            .unwrap()
            .layout(&parallel_settings)
            .unwrap()
            .pages;

        let fingerprint = |pages: &[Page]| {
            pages
                .iter()
                .map(|page| {
                    (
                        page.chapter_index,
                        page.char_start,
                        page.char_end,
                        page.items
                            .iter()
                            .map(|item| match item {
                                DisplayItem::Glyph(g) => format!(
                                    "g{:?}/{}/{}/{:.2}/{:.2}",
                                    g.font_id, g.glyph_id, g.ch, g.x, g.y
                                ),
                                DisplayItem::Rect(r) => {
                                    format!(
                                        "r{:.2}/{:.2}/{:.2}/{:.2}",
                                        r.rect.x, r.rect.y, r.rect.width, r.rect.height
                                    )
                                }
                                DisplayItem::Image(img) => {
                                    format!("i{:.2}/{:.2}", img.rect.x, img.rect.y)
                                }
                            })
                            .collect::<Vec<_>>(),
                    )
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(fingerprint(&serial), fingerprint(&parallel));
        assert_eq!(fingerprint(&parallel), fingerprint(&parallel_again));
        assert!(serial.len() > 6, "pages {}", serial.len());
    }

    #[test]
    fn layout_chapter_matches_whole_book() {
        // Per-chapter layout concatenated equals whole-book layout,
        // so callers can cache chapters independently.
        let engine = Engine::new();
        let long = "港町の路地を歩く場面を重ねていく。".repeat(10);
        let book = book(
            vec![
                "<html><body><p>第一章の本文。</p></body></html>",
                &format!("<html><body><p>{long}</p></body></html>"),
                "<html><body><p>第三章の本文。</p></body></html>",
            ],
            true,
        );
        let settings = small_settings();
        let whole = engine
            .session(book.clone())
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages;
        let mut joined: Vec<Page> = Vec::new();
        for i in 0..book.chapters.len() {
            joined.extend(
                engine
                    .session(book.clone())
                    .unwrap()
                    .layout_chapter(i, &settings)
                    .unwrap()
                    .pages,
            );
        }
        assert_eq!(joined.len(), whole.len());
        for (a, b) in joined.iter().zip(&whole) {
            assert_eq!(a.chapter_index, b.chapter_index);
            assert_eq!(a.char_start, b.char_start);
            assert_eq!(a.char_end, b.char_end);
            assert_eq!(a.items.len(), b.items.len());
        }
        // 範囲外の章は、空のページを返さず、`InvalidInput` にする。
        let error = engine
            .session(book.clone())
            .unwrap()
            .layout_chapter(99, &settings)
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidInput);
    }

    #[test]
    fn empty_and_broken_chapters_do_not_panic() {
        let engine = Engine::new();
        let book = book(
            vec![
                "<html><body></body></html>",
                "not xml at all <<<",
                "<html><body><p>未閉鎖の段落",
            ],
            true,
        );
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&small_settings())
            .unwrap()
            .pages;
        assert!(!pages.is_empty());
    }
}

#[cfg(test)]
mod fuzz_tests {
    use super::*;
    use crate::book::{BookParts, ChapterPart};

    /// Deterministic xorshift64* so failures reproduce.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x >> 12;
            x ^= x << 25;
            x ^= x >> 27;
            self.0 = x;
            x.wrapping_mul(0x2545_F491_4F6C_DD1D)
        }
        fn below(&mut self, n: usize) -> usize {
            (self.next() % n.max(1) as u64) as usize
        }
    }

    fn mutate(rng: &mut Rng, data: &mut Vec<u8>) {
        for _ in 0..1 + rng.below(24) {
            if data.is_empty() {
                break;
            }
            match rng.below(4) {
                0 => {
                    let i = rng.below(data.len());
                    data[i] = rng.next() as u8;
                }
                1 => {
                    let i = rng.below(data.len());
                    data.insert(i, rng.next() as u8);
                }
                2 => {
                    let i = rng.below(data.len());
                    data.remove(i);
                }
                _ => {
                    let keep = rng.below(data.len());
                    data.truncate(keep);
                }
            }
        }
    }

    const XHTML: &str = r#"<html><head><title>t</title></head><body>
        <h1 id="top">見出し</h1>
        <p class="lead">本文<ruby>漢字<rt>かんじ</rt></ruby>と<a href="chap2.xhtml#sea">リンク</a>。</p>
        <table><tr><th colspan="2">便</th></tr><tr><td rowspan="2">島</td><td>7時</td></tr></table>
        <p><img src="img/a.png" alt="絵"/><svg width="10" height="10"><text>字</text></svg></p>
        <ul><li>項目</li></ul><blockquote><p>引用&amp;注釈&#x6d77;</p></blockquote>
        </body></html>"#;
    const CSS: &str = r#"
        html { writing-mode: vertical-rl; }
        p.lead { text-indent: 2em; color: #123456; }
        div > p span.x { font-size: 0.9em; float: right; column-count: 2; }
        @font-face { font-family: "F"; src: url(fonts/f.ttf); font-weight: 100 900; }
        @media print { p { margin: 1em; } }
    "#;

    #[test]
    fn size_limits_hold_at_the_bytes_entry_points() {
        // PDF and PDB bytes get the size limit the path side has
        // (without the `mobi` feature a PDB is `Unsupported` whatever its size)
        #[cfg(feature = "mobi")]
        {
            let too_big_pdb = vec![0u8; 128 * 1024 * 1024 + 1];
            assert_eq!(
                open_bytes(&too_big_pdb, Format::Pdb).unwrap_err().kind(),
                ErrorKind::LimitExceeded
            );
        }
        // (without the `pdf` feature a PDF is `Unsupported` whatever its size)
        #[cfg(feature = "pdf")]
        {
            let too_big_pdf = vec![0u8; 512 * 1024 * 1024 + 1];
            assert_eq!(
                open_bytes(&too_big_pdf, Format::Pdf).unwrap_err().kind(),
                ErrorKind::LimitExceeded
            );
        }
        let fresh = Engine::new();
        assert_eq!(fresh.stats(), EngineStats::default());
    }

    #[test]
    fn a_book_opened_elsewhere_gets_its_embedded_fonts_when_a_session_opens() {
        let font = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fonts/HayateTestSerif.ttf"
        ))
        .unwrap();
        let mut book = BookParts {
            title: "f".to_string(),
            chapters: vec![ChapterPart {
                href: "c.xhtml".to_string(),
                xhtml: "<html><body><p class=\"e\">あい</p></body></html>"
                    .to_string()
                    .into(),
                linear: true,
                ..Default::default()
            }],
            css_files: vec![(
                "s.css".to_string(),
                "@font-face { font-family: \"Emb\"; src: url(f.ttf); } p.e { font-family: Emb; }"
                    .to_string(),
            )],
            ..Default::default()
        };
        book.fonts
            .insert("f.ttf".to_string(), std::sync::Arc::new(font));
        // `Book` fields are private to the crate, so a test here builds
        // the book directly instead of opening a file; the engine never
        // saw it through `open`.
        let engine = Engine::new();
        assert!(engine.fonts.lock().book_fonts.is_empty());
        let book = book.into_book();
        let mut session = engine.session(book.clone()).unwrap();
        session.layout(&LayoutSettings::default()).unwrap();
        assert_eq!(engine.fonts.lock().book_fonts.len(), 1);
        // Later sessions, layouts and chapters do not register it again.
        session.layout(&LayoutSettings::default()).unwrap();
        session
            .layout_chapter(0, &LayoutSettings::default())
            .unwrap();
        engine.session(book.clone()).unwrap();
        assert_eq!(engine.fonts.lock().book_fonts.len(), 1);
    }

    /// 字体を 1 つも持たない `Engine`。テストでは `build` が必ず小さな字体を登録するので、外す。
    pub(crate) fn engine_without_fonts() -> Engine {
        let engine = Engine::builder().system_fonts(false).build();
        let ids: Vec<_> = engine
            .fonts
            .lock()
            .system
            .db()
            .faces()
            .map(|f| f.id)
            .collect();
        for id in ids {
            engine.fonts.lock().system.db_mut().remove_face(id);
        }
        engine
    }

    /// 字体を埋め込んだ本を、`Book` を直接作って返す（`Book` の欄はこのクレートの外から作れない）。
    fn book_with_embedded_font() -> Book {
        let font = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fonts/HayateTestSerif.ttf"
        ))
        .unwrap();
        let mut book = BookParts {
            title: "f".to_string(),
            chapters: vec![ChapterPart {
                href: "c.xhtml".to_string(),
                xhtml: "<html><body><p class=\"e\">あいうえお</p></body></html>"
                    .to_string()
                    .into(),
                linear: true,
                ..Default::default()
            }],
            css_files: vec![(
                "s.css".to_string(),
                "@font-face { font-family: \"Emb\"; src: url(f.ttf); } p.e { font-family: Emb; }"
                    .to_string(),
            )],
            ..Default::default()
        };
        book.fonts
            .insert("f.ttf".to_string(), std::sync::Arc::new(font));
        book.into_book()
    }

    #[test]
    fn a_book_with_its_own_fonts_is_typeset_on_an_engine_without_system_fonts() {
        let book = book_with_embedded_font();
        let settings = LayoutSettings::default();

        // システムや利用者の字体が無い `Engine` でも、その本が字体を持てば組める。
        let engine = engine_without_fonts();
        assert!(!engine.has_fonts());
        let whole = engine
            .session(book.clone())
            .unwrap()
            .layout(&settings)
            .expect("本の字体で組める")
            .pages;
        assert!(!whole.is_empty());
        // 本の字体は、システムや利用者の字体には数えない。
        assert!(!engine.has_fonts());

        // 章ごとに組む道も同じ（別の `Engine` で、最初の呼び出しが章ごとの組版）。
        let by_chapter = engine_without_fonts();
        let chapter = by_chapter
            .session(book.clone())
            .unwrap()
            .layout_chapter(0, &settings)
            .expect("本の字体で組める")
            .pages;
        assert_eq!(format!("{chapter:?}"), format!("{whole:?}"));

        // 先に字体を登録しておいた `Engine` と、同じページ列になる。
        let registered = engine_without_fonts();
        let mut lease = fonts::FontLease::new(&registered.fonts);
        session::register_book_fonts(&registered.fonts, &book, &mut lease).unwrap();
        let pages = registered
            .session(book.clone())
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages;
        assert_eq!(format!("{pages:?}"), format!("{whole:?}"));

        // 範囲外の章は、字体を登録した後で数えるので、字体が無いのではなく範囲外の誤りになる。
        let out_of_range = engine_without_fonts();
        let error = out_of_range
            .session(book.clone())
            .unwrap()
            .layout_chapter(9, &settings)
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidInput);
    }

    #[test]
    fn a_book_without_fonts_still_fails_with_no_fonts_on_an_engine_without_system_fonts() {
        let mut book = book_with_embedded_font();
        book.fonts.clear();
        let engine = engine_without_fonts();
        let settings = LayoutSettings::default();
        assert_eq!(
            engine
                .session(book.clone())
                .unwrap()
                .layout(&settings)
                .unwrap_err()
                .kind(),
            ErrorKind::NoFonts
        );
        assert_eq!(
            engine
                .session(book.clone())
                .unwrap()
                .layout_chapter(0, &settings)
                .unwrap_err()
                .kind(),
            ErrorKind::NoFonts
        );
    }

    #[test]
    fn mutated_xhtml_and_css_never_panic() {
        let mut rng = Rng(0x0123_4567_89ab_cdef);
        let engine = Engine::new();
        for _ in 0..300 {
            let mut xhtml = XHTML.as_bytes().to_vec();
            mutate(&mut rng, &mut xhtml);
            let xhtml = String::from_utf8_lossy(&xhtml).into_owned();
            let parsed = html::parse_chapter(&xhtml, "OEBPS/chap1.xhtml");
            let _ = parsed.plain_text.chars().count();

            let mut css = CSS.as_bytes().to_vec();
            mutate(&mut rng, &mut css);
            let css = String::from_utf8_lossy(&css).into_owned();
            let sheet = css::StyleSheet::parse(&css);
            let ctx = css::ResolveContext {
                root_font_size: 42.0,
                rem_font_size: 42.0,
                page_width: 1200.0,
                page_height: 1600.0,
                font_size_cap: 1600.0,
                line_height: 1.8,
                root_line_height: 1.8,
                abs_scale: 1.0,
                color_scheme: crate::ColorScheme::Light,
                match_work: None,
                media_answers: None,
                forced_vertical: None,
                setting_vertical: None,
                unmarked_vertical: false,
                turned: false,
            };
            for block in &parsed.blocks {
                let _ = sheet.resolve_path_refs(&parsed.elems.chain(block.elem).refs(), &ctx);
            }

            // Layout the mutated pair: must terminate without panic.
            let book = BookParts {
                title: String::new(),
                chapters: vec![ChapterPart {
                    href: "OEBPS/chap1.xhtml".to_string(),
                    xhtml: xhtml.into(),
                    linear: true,
                    ..Default::default()
                }],
                vertical: rng.below(2) == 0,
                css,
                css_files: Vec::new(),
                fonts: Default::default(),
                images: Default::default(),
                toc: Vec::new(),
                metadata: Default::default(),
                cover: None,
                fixed_layout: false,
                ..Default::default()
            }
            .into_book();
            let pages = engine
                .session(book.clone())
                .unwrap()
                .layout(&LayoutSettings::default())
                .unwrap()
                .pages;
            assert!(!pages.is_empty());
            let _ = book
                .search("漢字", &SearchOptions::default())
                .unwrap_or_default()
                .hits;
        }
    }

    #[test]
    fn mutated_epub_bytes_never_panic() {
        use std::io::Write;
        // A minimal valid EPUB to mutate.
        let mut buf = Vec::new();
        {
            let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
            let opts = zip::write::SimpleFileOptions::default();
            zip.start_file("META-INF/container.xml", opts).unwrap();
            zip.write_all(br#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#).unwrap();
            zip.start_file("content.opf", opts).unwrap();
            zip.write_all(br#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>t</dc:title></metadata><manifest><item id="c" href="chap1.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="c"/></spine></package>"#).unwrap();
            zip.start_file("chap1.xhtml", opts).unwrap();
            zip.write_all(XHTML.as_bytes()).unwrap();
            zip.finish().unwrap();
        }
        let path = std::env::temp_dir().join(format!("hayate-fuzz-{}.epub", std::process::id()));
        let mut rng = Rng(0xfedc_ba98_7654_3210);
        let engine = Engine::new();
        for _ in 0..200 {
            let mut data = buf.clone();
            mutate(&mut rng, &mut data);
            std::fs::write(&path, &data).unwrap();
            // Ok or Err are both fine; panic/hang is not.
            if let Ok(book) = crate::open(&path) {
                // 章の無い本は `InvalidInput` で返る。どちらでも、落ちたり戻らなかったりしなければよい。
                let _ = engine
                    .session(book.clone())
                    .unwrap()
                    .layout(&LayoutSettings::default());
            }
        }
        // Pure random bytes too.
        for _ in 0..50 {
            let data: Vec<u8> = (0..rng.below(4096)).map(|_| rng.next() as u8).collect();
            std::fs::write(&path, &data).unwrap();
            let _ = crate::open(&path);
        }
        let _ = std::fs::remove_file(path);
    }
    #[test]
    fn mutated_book_formats_never_panic() {
        // Every container/format parser gets mutated and
        // truncated self-generated seeds. Opening may fail;
        // panicking, hanging, or producing an unbounded book
        // may not. Layout uses a small page so a book that
        // does open is also typeset.
        let seeds: Vec<(&str, Vec<u8>)> = vec![
            (
                "mobi",
                include_bytes!("../tests/fixtures/sample.mobi").to_vec(),
            ),
            (
                "azw3",
                include_bytes!("../tests/fixtures/sample.azw3").to_vec(),
            ),
            (
                "azw3",
                include_bytes!("../tests/fixtures/sample-dual.azw3").to_vec(),
            ),
            (
                // HUFF/CDIC で圧縮した MOBI 6 と KF8（FDST の流れの表、EXTH 121）。
                "mobi",
                include_bytes!("../tests/fixtures/sample-huff.mobi").to_vec(),
            ),
            (
                "azw3",
                include_bytes!("../tests/fixtures/sample-huff-kf8.azw3").to_vec(),
            ),
            (
                "cb7",
                include_bytes!("../tests/fixtures/sample.cb7").to_vec(),
            ),
            (
                // LZMA2 の辞書を 4 GiB 近くと申告する 7z（展開の前に断る）。
                "cb7",
                include_bytes!("../tests/fixtures/dict-bomb.cb7").to_vec(),
            ),
            (
                // TeX の入れ子の命令（深さと作業量の上限）。
                "tex",
                format!(
                    "\\section{{x}}\n\n{}x{}\n\n\\textbf{{a}} \\emph{{b}} \\foo{{c}} *d* **e**\n",
                    "\\textbf{{".repeat(40),
                    "}}".repeat(40)
                )
                .into_bytes(),
            ),
            (
                "html",
                b"<html><head><title>t</title><style>p{color:red}</style></head><body><h1>x</h1><p>body</p></body></html>".to_vec(),
            ),
            (
                // 本文の区切り方の境目（`</br>`、読みの中の改行、CDATA、引用符の中の `>`・`<`、
                // `script` の中の `<`、字の `<`、閉じない引用符と CDATA）。
                "html",
                include_bytes!("../fuzz/seeds/layout_html/body-reading")[1..].to_vec(),
            ),
            (
                // 入れ子の深さが上限（16 段）を超える `:not(`・`:has(`。
                "html",
                format!(
                    "<html><head><style>p{}a{} {{color:red}}</style></head><body><p>x</p></body></html>",
                    ":not(:has(".repeat(20),
                    "))".repeat(20)
                )
                .into_bytes(),
            ),
            (
                // `%` の直後が多バイト文字のリンクと、上限をまたぐ長さの多バイト文字の属性。
                "html",
                format!(
                    "<html><head><title>{0}</title></head><body><p title=\"{0}\"><a href=\"%aé\">x</a></p></body></html>",
                    "あ".repeat(3000)
                )
                .into_bytes(),
            ),
            (
                // 閉じない `<style>` の繰り返しと、閉じた `<script>`・`<style>`。
                "html",
                format!(
                    "<html><head>{}</head><body><script></script><style></style><p>x</p>{}",
                    "<style>".repeat(64),
                    "<STYLE>".repeat(8)
                )
                .into_bytes(),
            ),
            (
                "md",
                "# Title\n\n[x](%aé)\n\n- item\n\n| a | b |\n|---|---|\n| 1 | 2 |\n".as_bytes().to_vec(),
            ),
            (
                "fb2",
                "<?xml version=\"1.0\"?><FictionBook><description><title-info><book-title>t</book-title></title-info></description><body><section><p>body</p></section></body></FictionBook>".as_bytes().to_vec(),
            ),
            (
                "txt",
                "題名\n著者\n\n本文《よみ》です。［＃改ページ］\n次の章。".as_bytes().to_vec(),
            ),
            (
                "pdf",
                b"%PDF-1.4\n1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R >>\nendobj\n4 0 obj\n<< /Length 31 >>\nstream\nBT 72 720 Td (Hello) Tj ET\nendstream\nendobj\ntrailer\n<< /Root 1 0 R >>\n%%EOF\n".to_vec(),
            ),
            (
                // 目次の項目が自分を指す循環。
                "pdf",
                b"%PDF-1.4\n1 0 obj\n<< /Type /Catalog /Pages 2 0 R /Outlines 7 0 R >>\nendobj\n2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R >>\nendobj\n4 0 obj\n<< /Length 31 >>\nstream\nBT 72 720 Td (Hello) Tj ET\nendstream\nendobj\n7 0 obj\n<< /Type /Outlines /First 8 0 R >>\nendobj\n8 0 obj\n<< /First 8 0 R /Next 8 0 R >>\nendobj\ntrailer\n<< /Root 1 0 R >>\n%%EOF\n".to_vec(),
            ),
            ("kfx", b"CONT\x00\x00\x00\x00garbage".to_vec()),
            ("cbz", b"PK\x03\x04garbage".to_vec()),
            (
                // 画像の名前だけを持つ小さな CBZ（ページ数・合計の数え方を通す）。
                "cbz",
                {
                    use std::io::Write as _;
                    let mut buf = Vec::new();
                    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
                    let opts = zip::write::SimpleFileOptions::default();
                    for name in ["ComicInfo.xml", "1.png", "2.png", "10.jpg"] {
                        zip.start_file(name, opts).unwrap();
                        zip.write_all(b"<ComicInfo><Title>t</Title></ComicInfo>")
                            .unwrap();
                    }
                    zip.finish().unwrap();
                    buf
                },
            ),
            ("pdb", b"garbage".to_vec()),
            ("lit", b"ITOLITLSgarbage".to_vec()),
            (
                "rtf",
                r"{\rtf1\ansi {\info{\title t}}\pard body\par\trowd\cellx3000\cellx6000\intbl a\cell b\cell\row {\pict\pngblip 89504e47}\par}".as_bytes().to_vec(),
            ),
            ("docx", b"PK\x03\x04garbage".to_vec()),
            ("odt", b"PK\x03\x04garbage".to_vec()),
            ("xps", b"PK\x03\x04garbage".to_vec()),
            (
                "mhtml",
                b"MIME-Version: 1.0\r\nContent-Type: multipart/related; boundary=\"B\"\r\n\r\n--B\r\nContent-Type: text/html\r\n\r\n<html><body><p>body</p></body></html>\r\n--B--\r\n".to_vec(),
            ),
            (
                "warc",
                b"WARC/1.0\r\nWARC-Type: response\r\nContent-Type: application/http\r\nContent-Length: 60\r\n\r\nHTTP/1.1 200 OK\r\nContent-Type: text/html\r\n\r\n<html><body>x</body></html>\r\n\r\n".to_vec(),
            ),
            ("chm", b"ITSFgarbage".to_vec()),
        ];
        let settings = LayoutSettings {
            page_width: 400.0,
            page_height: 600.0,
            margin: Some(40.0),
            font_size: 28.0,
            ..LayoutSettings::default()
        };
        let engine = Engine::builder().max_layout_threads(1).build();
        let mut rng = Rng(0x5eed_5eed_5eed_5eed);
        for (index, (ext, seed)) in seeds.iter().enumerate() {
            let path = std::env::temp_dir()
                .join(format!("hayate-fuzz-{}-{index}.{ext}", std::process::id()));
            // Truncations at a spread of lengths.
            for keep in (0..=seed.len()).step_by((seed.len() / 16).max(1)) {
                std::fs::write(&path, &seed[..keep]).unwrap();
                if let Ok(book) = crate::open(&path) {
                    assert!(book.chapters.len() <= 5_000);
                    let _ = engine.session(book.clone()).unwrap().layout(&settings);
                }
            }
            for _ in 0..80 {
                let mut data = seed.clone();
                mutate(&mut rng, &mut data);
                std::fs::write(&path, &data).unwrap();
                match crate::open(&path) {
                    Ok(book) => {
                        assert!(book.chapters.len() <= 5_000);
                        // 章の無い本は、組まずに `InvalidInput` で返る。
                        if book.chapters.is_empty() {
                            let e = engine
                                .session(book.clone())
                                .unwrap()
                                .layout(&settings)
                                .unwrap_err();
                            assert_eq!(e.kind(), ErrorKind::InvalidInput, "{ext} #{index}");
                            continue;
                        }
                        let laid = engine
                            .session(book.clone())
                            .unwrap()
                            .layout(&settings)
                            .unwrap();
                        assert!(laid.pages.len() <= 100_000);
                        // 公開の入口は panic を戻り値や知らせにして返すので、
                        // 見逃さないように、章が落ちた知らせが無いことを調べる。
                        let failed: Vec<_> = laid
                            .warnings
                            .into_iter()
                            .filter(|w| w.kind == LayoutWarningKind::ChapterFailed)
                            .collect();
                        assert!(failed.is_empty(), "{ext} #{index}: {failed:?}");
                    }
                    Err(e) if e.kind() == ErrorKind::Panicked => {
                        panic!("{ext} #{index}: 開く処理で panic した: {e}")
                    }
                    Err(_) => {}
                }
            }
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod security_tests {
    use super::*;
    use crate::book::{BookParts, ChapterPart};

    #[test]
    fn woff_expansion_bomb_is_rejected_from_directory() {
        // One table declaring a 1 GiB original length.
        let mut data = vec![0u8; 44 + 20];
        data[0..4].copy_from_slice(b"wOFF");
        data[12..14].copy_from_slice(&1u16.to_be_bytes());
        let dir = 44;
        data[dir..dir + 4].copy_from_slice(b"glyf");
        data[dir + 4..dir + 8].copy_from_slice(&64u32.to_be_bytes());
        data[dir + 8..dir + 12].copy_from_slice(&4u32.to_be_bytes());
        data[dir + 12..dir + 16].copy_from_slice(&(1024 * 1024 * 1024u32).to_be_bytes());
        assert!(decode_woff(&data).is_none());
    }

    #[test]
    fn woff_with_thousands_of_tables_is_decoded_without_overflow() {
        for num_tables in [4095usize, 4096, 8192, 65_535] {
            let mut data = vec![0u8; 44 + num_tables * 20];
            data[0..4].copy_from_slice(b"wOFF");
            data[12..14].copy_from_slice(&(num_tables as u16).to_be_bytes());
            for i in 0..num_tables {
                let dir = 44 + i * 20;
                data[dir..dir + 4].copy_from_slice(&(i as u32).to_be_bytes());
                data[dir + 4..dir + 8].copy_from_slice(&64u32.to_be_bytes());
            }
            // 空の表だけなので、組み直せる（桁あふれで落ちないことを確かめる）。
            assert!(decode_woff(&data).is_some(), "{num_tables} tables");
        }
    }

    /// 表が 1 つだけの WOFF2 の頭。`directory` は表の目録の中身。
    fn woff2_head(directory: &[u8], declared: u32) -> Vec<u8> {
        let mut data = vec![0u8; 48];
        data[0..4].copy_from_slice(b"wOF2");
        data[12..14].copy_from_slice(&1u16.to_be_bytes());
        data[16..20].copy_from_slice(&declared.to_be_bytes());
        data.extend_from_slice(directory);
        data
    }

    /// UIntBase128（上の桁から 7 ビットずつ）。
    fn base128(mut value: u32) -> Vec<u8> {
        let mut groups = vec![(value & 0x7f) as u8];
        value >>= 7;
        while value > 0 {
            groups.push((value & 0x7f) as u8 | 0x80);
            value >>= 7;
        }
        groups.reverse();
        groups
    }

    #[test]
    fn woff2_directory_lengths_are_added_up_the_way_the_decoder_does() {
        // cmap（目録の番号 0）で変換なし: 元の長さがそのまま展開後の長さ。
        let mut directory = vec![0u8];
        directory.extend(base128(100 * 1024 * 1024));
        assert_eq!(
            woff2_uncompressed_size(&woff2_head(&directory, 1)),
            Some(100 * 1024 * 1024)
        );
        // glyf（番号 10）は版 0 が変換ありで、変換後の長さを数える。版 3 は変換なし。
        let mut directory = vec![10u8];
        directory.extend(base128(5000));
        directory.extend(base128(300));
        assert_eq!(
            woff2_uncompressed_size(&woff2_head(&directory, 1)),
            Some(300)
        );
        let mut directory = vec![10u8 | 0xc0];
        directory.extend(base128(5000));
        assert_eq!(
            woff2_uncompressed_size(&woff2_head(&directory, 1)),
            Some(5000)
        );
        // hmtx（番号 3）は版 1 が変換あり。
        let mut directory = vec![3u8 | 0x40];
        directory.extend(base128(900));
        directory.extend(base128(40));
        assert_eq!(
            woff2_uncompressed_size(&woff2_head(&directory, 1)),
            Some(40)
        );
        // 目録が切れている、長さの表し方が不正（先頭の 0x80、6 バイト以上）は読めない。
        assert_eq!(woff2_uncompressed_size(&woff2_head(&[0u8], 1)), None);
        assert_eq!(
            woff2_uncompressed_size(&woff2_head(&[0u8, 0x80, 1], 1)),
            None
        );
        assert_eq!(
            woff2_uncompressed_size(&woff2_head(&[0u8, 0xff, 0xff, 0xff, 0xff, 0xff, 1], 1)),
            None
        );
    }

    #[test]
    fn woff2_whose_directory_asks_for_more_than_the_cap_is_rejected_whatever_the_header_says() {
        // ヘッダーは小さな大きさを申告し、目録は上限を超える長さを書いている。圧縮率が妥当に見える
        // 大きさまで中身を詰めても、展開の前に断る。
        let mut directory = vec![0u8];
        directory.extend(base128(MAX_FONT_BYTES as u32 + 1));
        let mut data = woff2_head(&directory, 1000);
        data.resize(2 * 1024 * 1024, 0);
        assert_eq!(
            woff2_uncompressed_size(&data),
            Some(MAX_FONT_BYTES as u64 + 1)
        );
        assert!(decode_woff2(&data).is_none());
    }

    #[test]
    fn woff2_declared_size_bomb_is_rejected() {
        let mut data = vec![0u8; 48];
        data[0..4].copy_from_slice(b"wOF2");
        data[16..20].copy_from_slice(&(1024 * 1024 * 1024u32).to_be_bytes());
        assert!(decode_woff2(&data).is_none());
    }

    #[test]
    fn search_hits_are_capped() {
        let book = BookParts {
            title: String::new(),
            chapters: vec![ChapterPart {
                href: "chap.xhtml".to_string(),
                xhtml: format!("<html><body><p>{}</p></body></html>", "あ".repeat(50_000)).into(),
                linear: true,
                ..Default::default()
            }],
            vertical: false,
            css: String::new(),
            css_files: Vec::new(),
            fonts: Default::default(),
            images: Default::default(),
            toc: Vec::new(),
            metadata: Default::default(),
            cover: None,
            fixed_layout: false,
            ..Default::default()
        }
        .into_book();
        assert_eq!(
            book.search("あ", &SearchOptions::default())
                .unwrap_or_default()
                .hits
                .len(),
            10_000
        );
    }
}

#[cfg(test)]
mod linear_tests {
    use super::*;
    use crate::book::{BookParts, ChapterPart};

    #[test]
    fn non_linear_chapters_are_out_of_flow_but_reachable() {
        let chapter = |href: &str, text: &str, linear: bool| ChapterPart {
            href: href.to_string(),
            xhtml: format!("<html><body><p>{text}</p></body></html>").into(),
            linear,
            ..Default::default()
        };
        let book = BookParts {
            chapters: vec![
                chapter("c1.xhtml", "本文です", true),
                chapter("notes.xhtml", "注釈です", false),
                chapter("c2.xhtml", "続きです", true),
            ],
            ..Default::default()
        }
        .into_book();
        let engine = Engine::new();
        let settings = LayoutSettings::default();
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages;
        let indices: Vec<usize> = pages.iter().map(|p| p.chapter_index).collect();
        assert!(indices.contains(&0) && indices.contains(&2));
        assert!(!indices.contains(&1));
        // Explicit layout of the auxiliary chapter still works.
        let notes = engine
            .session(book.clone())
            .unwrap()
            .layout_chapter(1, &settings)
            .unwrap()
            .pages;
        assert!(!notes.is_empty());
        assert!(notes.iter().all(|p| p.chapter_index == 1));
        // Search covers the main flow only.
        assert!(book
            .search("注釈", &SearchOptions::default())
            .unwrap_or_default()
            .hits
            .is_empty());
        assert_eq!(
            book.search("本文", &SearchOptions::default())
                .unwrap_or_default()
                .hits
                .len(),
            1
        );
    }

    fn chapter(href: &str, text: &str, linear: bool) -> ChapterPart {
        ChapterPart {
            href: href.to_string(),
            xhtml: format!("<html><body><p>{text}</p></body></html>").into(),
            linear,
            ..Default::default()
        }
    }

    /// Chapter 1 is non-linear. Every chapter holds enough text
    /// for several pages at `small()`.
    fn flow_book() -> Book {
        let body = |c: &str| c.repeat(60);
        BookParts {
            chapters: vec![
                chapter("c1.xhtml", &body("本文です。"), true),
                chapter("notes.xhtml", &body("注釈です。"), false),
                chapter("c2.xhtml", &body("続きです。"), true),
                chapter("c3.xhtml", &body("終わりです。"), true),
            ],
            ..Default::default()
        }
        .into_book()
    }

    fn small() -> LayoutSettings {
        LayoutSettings {
            page_width: 400.0,
            page_height: 400.0,
            margin: Some(40.0),
            font_size: 40.0,
            ..LayoutSettings::default()
        }
    }

    fn in_flow(settings: LayoutSettings) -> LayoutSettings {
        LayoutSettings {
            non_linear: NonLinear::InFlow,
            ..settings
        }
    }

    fn pages_per_chapter(pages: &[Page], chapters: usize) -> Vec<Option<usize>> {
        (0..chapters)
            .map(|i| {
                let n = pages.iter().filter(|p| p.chapter_index == i).count();
                (n > 0).then_some(n)
            })
            .collect()
    }

    #[test]
    fn default_is_out_of_flow_and_matches_explicit() {
        assert_eq!(LayoutSettings::default().non_linear, NonLinear::OutOfFlow);
        assert_eq!(SearchOptions::default().non_linear, NonLinear::OutOfFlow);
        let book = flow_book();
        let engine = Engine::new();
        let default_pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&small())
            .unwrap()
            .pages;
        let explicit = LayoutSettings {
            non_linear: NonLinear::OutOfFlow,
            ..small()
        };
        let explicit_pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&explicit)
            .unwrap()
            .pages;
        let key = |pages: &[Page]| -> Vec<(usize, CharOffset, CharOffset)> {
            pages
                .iter()
                .map(|p| (p.chapter_index, p.char_start, p.char_end))
                .collect()
        };
        assert_eq!(key(&default_pages), key(&explicit_pages));
        assert!(default_pages.iter().all(|p| p.chapter_index != 1));
    }

    #[test]
    fn in_flow_lays_out_every_chapter_in_spine_order() {
        let book = flow_book();
        let engine = Engine::new();
        let out = engine
            .session(book.clone())
            .unwrap()
            .layout(&small())
            .unwrap()
            .pages;
        let inside = engine
            .session(book.clone())
            .unwrap()
            .layout(&in_flow(small()))
            .unwrap()
            .pages;
        // Chapter order follows the spine and each chapter is contiguous.
        let order: Vec<usize> = inside.iter().map(|p| p.chapter_index).collect();
        assert!(order.windows(2).all(|w| w[0] <= w[1]), "{order:?}");
        let counts = pages_per_chapter(&inside, 4);
        assert!(
            counts.iter().all(|c| c.is_some_and(|n| n > 1)),
            "{counts:?}"
        );
        // The other chapters are laid out exactly as before; only
        // the non-linear chapter's pages are added.
        let notes = counts[1].unwrap();
        assert_eq!(inside.len(), out.len() + notes);
        let without_notes: Vec<_> = inside.iter().filter(|p| p.chapter_index != 1).collect();
        assert_eq!(without_notes.len(), out.len());
        for (a, b) in without_notes.iter().zip(&out) {
            assert_eq!(
                (a.chapter_index, a.char_start, a.char_end),
                (b.chapter_index, b.char_start, b.char_end)
            );
        }
    }

    #[test]
    fn in_flow_search_covers_every_chapter() {
        let book = flow_book();
        let in_flow = SearchOptions {
            non_linear: NonLinear::InFlow,
            ..SearchOptions::default()
        };
        assert!(book
            .search("注釈", &SearchOptions::default())
            .unwrap_or_default()
            .hits
            .is_empty());
        let hits = book.search("注釈", &in_flow).unwrap().hits;
        assert_eq!(hits.len(), 60);
        assert!(hits.iter().all(|h| h.position().chapter_index == 1));
        // Hits come in spine order across the whole book.
        let all = book.search("です", &in_flow).unwrap().hits;
        let chapters: Vec<usize> = all.iter().map(|h| h.position().chapter_index).collect();
        assert!(chapters.windows(2).all(|w| w[0] <= w[1]));
        assert_eq!(all.len(), 240);
        assert_eq!(
            book.search("です", &SearchOptions::default())
                .unwrap_or_default()
                .hits
                .len(),
            180
        );
        // A chapter window still applies.
        let window = SearchOptions {
            chapter_start: 1,
            chapter_end: Some(2),
            ..in_flow
        };
        assert_eq!(book.search("です", &window).unwrap().hits.len(), 60);
    }

    #[test]
    fn in_flow_progress_counts_the_non_linear_chapter() {
        let book = flow_book();
        let engine = Engine::new();
        let settings = in_flow(small());
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages;
        let total = pages.len();
        for (page_index, page) in pages.iter().enumerate() {
            let progress = book
                .reading_progress(
                    BookPosition::new(page.chapter_index, page.char_start),
                    NonLinear::InFlow,
                )
                .unwrap();
            let numbers = progress.position.page_progress_in(&pages).unwrap();
            assert_eq!(numbers.page_index, page_index);
            assert_eq!(numbers.total_pages, total);
            assert_eq!(numbers.remaining_pages, total - 1 - page_index);
        }
        // Character totals count the non-linear chapter too.
        let chars = |i: usize| html::chapter_plain_text(&book.chapters[i]).chars().count();
        let all: usize = (0..4).map(chars).sum();
        let at_notes = book
            .reading_progress(BookPosition::new(1, CharOffset::new(10)), NonLinear::InFlow)
            .unwrap();
        assert_eq!(at_notes.total_chars, all);
        assert_eq!(at_notes.chars_before, chars(0) + 10);
        let last = book
            .reading_progress(BookPosition::new(3, CharOffset::new(0)), NonLinear::InFlow)
            .unwrap();
        assert_eq!(last.chars_before, chars(0) + chars(1) + chars(2));
        // The default counts the main flow only, and
        // `reading_progress` keeps doing so.
        let default = book
            .reading_progress(
                BookPosition::new(3, CharOffset::new(0)),
                NonLinear::OutOfFlow,
            )
            .unwrap();
        assert_eq!(default.total_chars, all - chars(1));
        assert_eq!(default.chars_before, chars(0) + chars(2));
        let notes_default = book
            .reading_progress(
                BookPosition::new(1, CharOffset::new(10)),
                NonLinear::OutOfFlow,
            )
            .unwrap();
        assert_eq!(notes_default.chars_before, chars(0));
    }

    #[test]
    fn page_labels_count_across_the_non_linear_chapter_in_flow() {
        let book = flow_book();
        let engine = Engine::new();
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&in_flow(small()))
            .unwrap()
            .pages;
        let labels = book.page_labels(&pages).unwrap();
        let numbers: Vec<String> = labels.iter().map(|l| l.label.clone()).collect();
        let expected: Vec<String> = (1..=pages.len()).map(|n| n.to_string()).collect();
        assert_eq!(numbers, expected);
    }

    #[test]
    fn changing_non_linear_never_reuses_layouts() {
        let book = flow_book();
        let engine = Engine::new();
        let out = small();
        let inside = in_flow(small());
        assert_ne!(
            cache::settings_cache_key(&out),
            cache::settings_cache_key(&inside)
        );
        // Persisted page boundaries made under one value are
        // refused under the other.
        let key = engine.layout_environment_key();
        let out_pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&out)
            .unwrap()
            .pages;
        let saved = cache::PaginationCache::from_pages(&book, &out, key, &out_pages);
        assert_eq!(saved.check(&book, &out, key), Ok(()));
        assert_eq!(
            saved.check(&book, &inside, key),
            Err(cache::CacheError::Stale(cache::StaleReason::Settings))
        );
        let in_pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&inside)
            .unwrap()
            .pages;
        assert!(in_pages.len() > out_pages.len());
        let restored = cache::PaginationCache::from_pages(&book, &inside, key, &in_pages);
        assert!(restored.check(&book, &inside, key).is_ok());
        assert!(restored.check(&book, &out, key).is_err());
    }

    #[test]
    fn out_of_flow_key_is_the_default_and_in_flow_differs() {
        // `OutOfFlow` is written into the key as nothing at all, so the
        // value for the default settings does not depend on the setting
        // (its fixed value is pinned in `cache::tests`).
        let default = LayoutSettings::default();
        let mut explicit = default.clone();
        explicit.non_linear = NonLinear::OutOfFlow;
        assert_eq!(
            cache::settings_cache_key(&default),
            cache::settings_cache_key(&explicit)
        );
        explicit.non_linear = NonLinear::InFlow;
        assert_ne!(
            cache::settings_cache_key(&default),
            cache::settings_cache_key(&explicit)
        );
    }
}

#[cfg(test)]
mod coverage_tests {
    use super::*;
    use crate::book::{BookParts, ChapterPart};

    fn book_with(body: &str, css: &str) -> Book {
        BookParts {
            chapters: vec![ChapterPart {
                href: "c.xhtml".to_string(),
                xhtml: format!("<html><body>{body}</body></html>").into(),
                linear: true,
                ..Default::default()
            }],
            css: css.to_string(),
            css_files: vec![("s.css".to_string(), css.to_string())],
            ..BookParts::default()
        }
        .into_book()
    }

    #[test]
    fn a_scrolling_box_is_not_clipped_on_a_page() {
        let text = "word after word until it is longer than the box. ".repeat(4);
        let engine = Engine::new();
        for (overflow, clipped) in [
            ("visible", false),
            ("auto", false),
            ("scroll", false),
            ("hidden", true),
            ("clip", true),
        ] {
            let book = book_with(
                &format!("<div class=\"box\">{text}</div>"),
                &format!(
                    ".box {{ display: flex; width: 6em; height: 6em; overflow: {overflow}; }}"
                ),
            );
            let pages = engine
                .session(book)
                .unwrap()
                .layout(&LayoutSettings::default())
                .unwrap()
                .pages;
            let mut glyphs = pages.iter().flat_map(|p| &p.items).filter_map(|i| match i {
                DisplayItem::Glyph(g) => Some(g),
                _ => None,
            });
            assert_eq!(
                glyphs.any(|g| g.effects.as_ref().is_some_and(|e| e.clip.is_some())),
                clipped,
                "{overflow}"
            );
        }
    }

    /// 本文の字を、ページと位置つきで組む。
    fn scroll_layout(body: &str, css: &str) -> Vec<(usize, char, f32, f32)> {
        let engine = Engine::new();
        let pages = engine
            .session(book_with(body, css))
            .unwrap()
            .layout(&LayoutSettings::default())
            .unwrap()
            .pages;
        pages
            .iter()
            .enumerate()
            .flat_map(|(n, p)| p.items.iter().map(move |i| (n, i)))
            .filter_map(|(n, i)| match i {
                DisplayItem::Glyph(g) if !g.annotation() => Some((n, g.ch, g.x, g.y)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_vertical_paragraph_in_a_flex_box_keeps_its_stacked_run() {
        let css = ".box { display: flex; } .v { writing-mode: vertical-rl; }";
        let glyphs = scroll_layout("<div class=\"box\"><p class=\"v\">abcd</p></div>", css);
        assert!(
            glyphs
                .windows(2)
                .all(|w| w[1].3 > w[0].3 && (w[1].2 - w[0].2).abs() < 8.0),
            "{glyphs:?}"
        );
    }

    #[test]
    fn a_scrolling_page_element_does_not_change_how_the_lines_wrap() {
        let body = "<p style=\"white-space: nowrap\">word word word word word word word word word word word word word word word word word word word word word word</p>";
        assert_eq!(
            scroll_layout(body, "html, body { overflow-y: scroll; }"),
            scroll_layout(body, "")
        );
    }

    #[test]
    fn a_vertical_box_low_on_a_horizontal_page_stays_on_the_page() {
        for filler in 20..32 {
            let text = "縦の箱の中の文章です。".repeat(20);
            let body = format!(
                "{}<p class=\"v\">{text}</p>",
                "<p>本文の行</p>".repeat(filler)
            );
            let glyphs = scroll_layout(&body, ".v { writing-mode: vertical-rl; }");
            let settings = LayoutSettings::default();
            let bottom = settings.page_height - settings.margin.unwrap_or(DEFAULT_MARGIN) + 1.0;
            assert!(
                glyphs.iter().all(|g| g.3 <= bottom),
                "{filler}: {:?}",
                glyphs.iter().find(|g| g.3 > bottom)
            );
        }
    }

    const SCROLL_BOX: &str = ".box { display: flex; width: 10em; height: 3em; overflow: auto; }";

    #[test]
    fn a_scrolling_box_grows_and_pushes_the_text_after_it() {
        let text = "word after word until it is longer than the box. ".repeat(3);
        let body = format!("<div class=\"box\">{text}</div><p>Z</p>");
        let glyphs = scroll_layout(&body, SCROLL_BOX);
        let after = glyphs.iter().find(|g| g.1 == 'Z').unwrap();
        // 字体の幅で行の数は変わる。後ろの字は、箱の字より後ろのページか、下にある。
        let lowest = glyphs
            .iter()
            .filter(|g| g.1 != 'Z')
            .map(|g| (g.0, g.3))
            .fold((0, 0.0), |a, b| if b > a { b } else { a });
        assert!((after.0, after.3) > lowest, "{after:?} {lowest:?}");
    }

    #[test]
    fn a_scrolling_box_of_the_whole_page_height_takes_only_its_content() {
        for height in ["100%", "100vh"] {
            let css = format!(".box {{ display: flex; height: {height}; overflow: auto; }}");
            let glyphs = scroll_layout("<div class=\"box\">ab</div><p>Z</p>", &css);
            assert!(glyphs.iter().all(|g| g.0 == 0), "{height}: {glyphs:?}");
        }
    }

    #[test]
    fn a_scrolling_box_taller_than_the_page_continues_on_the_next_page() {
        let text = "word after word until it is longer than the page. ".repeat(200);
        let body = format!("<div class=\"box\">{text}</div>");
        let glyphs = scroll_layout(&body, SCROLL_BOX);
        let painted = glyphs.iter().filter(|g| !g.1.is_whitespace()).count();
        let written = text.chars().filter(|c| !c.is_whitespace()).count();
        assert_eq!(painted, written);
        assert!(glyphs.iter().any(|g| g.0 > 0));
        let height = LayoutSettings::default().page_height;
        assert!(glyphs.iter().all(|g| g.3 < height), "off the page");
    }

    #[test]
    fn a_long_preformatted_line_in_a_scrolling_box_wraps_on_the_page() {
        let line = "0123456789 ".repeat(30);
        let body = format!("<div style=\"overflow-x:auto\"><pre>{line}</pre></div>");
        let glyphs = scroll_layout(&body, "");
        let width = LayoutSettings::default().page_width;
        assert!(glyphs.iter().all(|g| g.2 < width), "off the page");
    }

    #[test]
    fn a_horizontal_paragraph_in_a_vertical_book_wraps_and_continues_on_the_next_page() {
        let text = "word after word until it is longer than the page. ".repeat(60);
        let body = format!("<div class=\"y\">{text}</div>");
        let css = "html { writing-mode: vertical-rl; } .y { writing-mode: horizontal-tb; }";
        let glyphs = scroll_layout(&body, css);
        let settings = LayoutSettings::default();
        assert!(glyphs
            .iter()
            .all(|g| g.2 < settings.page_width && g.3 < settings.page_height));
        let painted = glyphs.iter().filter(|g| !g.1.is_whitespace()).count();
        let written = text.chars().filter(|c| !c.is_whitespace()).count();
        assert_eq!(painted, written);
    }

    fn page_text(pages: &[Page]) -> String {
        pages
            .iter()
            .flat_map(|p| &p.items)
            .filter_map(|i| match i {
                DisplayItem::Glyph(g) if !g.annotation() => Some(g.ch),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn scripted_book_text_still_readable() {
        // Scripting is out of scope by design (no WebView), but
        // a scripted book's static text must typeset and the
        // script body must not leak into the page.
        let book = book_with(
            "<p>本文です</p><script>alert('x'); document.write('注入')</script><p>続きです</p>",
            "",
        );
        let engine = Engine::new();
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&LayoutSettings::default())
            .unwrap()
            .pages;
        let text = page_text(&pages);
        assert!(text.contains("本文です"), "{text}");
        assert!(text.contains("続きです"), "{text}");
        assert!(!text.contains("alert"), "{text}");
        assert!(!text.contains("注入"), "{text}");
    }

    #[test]
    fn css_display_none_and_transform_and_page_break() {
        let book = book_with(
            "<p>見える</p><p class=\"gone\">消える</p><p class=\"up\">abc</p><p class=\"pb\">次ページ</p>",
            ".gone{display:none} .up{text-transform:uppercase} .pb{page-break-before:always}",
        );
        let engine = Engine::new();
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&LayoutSettings::default())
            .unwrap()
            .pages;
        let text = page_text(&pages);
        assert!(text.contains("見える"), "{text}");
        assert!(!text.contains("消える"), "{text}");
        assert!(text.contains("ABC"), "{text}");
        assert!(pages.len() >= 2, "page-break-before must split");
        assert!(page_text(&pages[pages.len() - 1..]).contains("次ページ"));
    }

    #[test]
    fn xhtml_elements_fallbacks() {
        let book = book_with(
            "<figure><figcaption>図の説明</figcaption></figure><details><summary>概要</summary><p>詳細</p></details><p><q>引用</q>と<mark>印</mark></p><hr/><p>後</p>",
            "",
        );
        let engine = Engine::new();
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&LayoutSettings::default())
            .unwrap()
            .pages;
        let text = page_text(&pages);
        for expected in ["図の説明", "概要", "詳細", "「引用」", "印", "後"] {
            assert!(text.contains(expected), "{expected} in {text}");
        }
        // `<hr/>` は字ではなく罫線（細い長方形）で描く。
        assert!(!text.contains('＊'), "{text}");
        let rules = pages
            .iter()
            .flat_map(|p| &p.items)
            .filter(|i| matches!(i, DisplayItem::Rect(r) if r.rect.height <= 1.0))
            .count();
        assert_eq!(rules, 1);
    }
    #[test]
    fn flex_row_and_grid_place_items_side_by_side() {
        let book = book_with(
            "<div class=\"row\"><p>左の箱</p><p>右の箱</p></div>\
             <div class=\"grid\"><p>一</p><p>二</p><p>三</p></div>",
            ".row{display:flex;gap:20px} .grid{display:grid;grid-template-columns:1fr 1fr 1fr;gap:10px}",
        );
        let engine = Engine::new();
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&LayoutSettings::default())
            .unwrap()
            .pages;
        let gs: Vec<&GlyphPlacement> = pages[0]
            .items
            .iter()
            .filter_map(|i| match i {
                DisplayItem::Glyph(g) => Some(g),
                _ => None,
            })
            .collect();
        let left = gs.iter().find(|g| g.ch == '左').unwrap();
        let right = gs.iter().find(|g| g.ch == '右').unwrap();
        assert!(right.x > left.x + 50.0, "flex items side by side");
        assert!((right.y - left.y).abs() < 5.0, "same flex line");
        let one = gs.iter().find(|g| g.ch == '一').unwrap();
        let two = gs.iter().find(|g| g.ch == '二').unwrap();
        let three = gs.iter().find(|g| g.ch == '三').unwrap();
        assert!(two.x > one.x && three.x > two.x, "grid columns advance");
        assert!(one.y > left.y, "grid below flex");
    }

    /// Regression: the flex/grid container key used to be built with
    /// `{:?}` on the element path. The derived `Debug` of the sibling
    /// summaries an element then carried followed `prev_siblings` recursively
    /// and each sibling listed all of its own previous siblings, so the text
    /// doubled with every item (a 5-item grid reached ~400 MB, 8 items
    /// several GB).
    /// A 40-item flex row and a 40-item grid must lay out at once.
    #[test]
    fn many_item_flex_and_grid_do_not_blow_up() {
        let items: String = (0..40).map(|i| format!("<p>項目{i}</p>")).collect();
        let book = book_with(
            &format!("<div class=\"row\">{items}</div><div class=\"grid\">{items}</div>"),
            ".row{display:flex;flex-wrap:wrap} .grid{display:grid;grid-template-columns:1fr 1fr 1fr}",
        );
        let started = std::time::Instant::now();
        let engine = Engine::new();
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&LayoutSettings::default())
            .unwrap()
            .pages;
        assert!(!pages.is_empty());
        let elements: usize = pages.iter().map(|p| p.items.len()).sum();
        assert!(elements < 20_000, "display list stays small: {elements}");
        assert!(
            started.elapsed() < std::time::Duration::from_secs(20),
            "layout took {:?}",
            started.elapsed()
        );
    }

    /// Output that would exceed the display-item ceiling is cut off
    /// (pages built so far are kept) instead of growing without bound.
    #[test]
    fn display_item_ceiling_truncates_the_chapter() {
        let body: String = (0..400)
            .map(|i| format!("<p>段落{i}の本文です。</p>"))
            .collect();
        let book = book_with(&body, "");
        let engine = Engine::new();
        let full = engine
            .session(book.clone())
            .unwrap()
            .layout(&LayoutSettings::default())
            .unwrap()
            .pages;
        let full_items: usize = full.iter().map(|p| p.items.len()).sum();
        assert!(full.len() > 2 && full_items > 1000);

        layout::TEST_ITEM_CEILING.with(|c| c.set(Some(500)));
        let engine = Engine::new();
        let cut = engine
            .session(book.clone())
            .unwrap()
            .layout(&LayoutSettings::default())
            .unwrap()
            .pages;
        layout::TEST_ITEM_CEILING.with(|c| c.set(None));
        let cut_items: usize = cut.iter().map(|p| p.items.len()).sum();
        assert!(!cut.is_empty(), "pages built before the cut are kept");
        assert!(cut_items < full_items / 2, "{cut_items} vs {full_items}");
        assert!(
            cut_items < 500 + 1500,
            "stops near the ceiling: {cut_items}"
        );
    }

    /// 上限で章が途中までになったことは、結果と一緒に返る知らせで分かる。
    #[test]
    fn a_chapter_cut_at_the_display_item_limit_is_reported() {
        let body: String = (0..400)
            .map(|i| format!("<p>段落{i}の本文です。</p>"))
            .collect();
        let book = book_with(&body, "");

        // 上限に届かないときは、知らせは無い。
        let engine = Engine::new();
        let whole = engine
            .session(book.clone())
            .unwrap()
            .layout(&LayoutSettings::default())
            .unwrap();
        assert!(whole.warnings.is_empty());

        layout::TEST_ITEM_CEILING.with(|c| c.set(Some(500)));
        let mut session = engine.session(book.clone()).unwrap();
        let cut = session.layout(&LayoutSettings::default()).unwrap();
        layout::TEST_ITEM_CEILING.with(|c| c.set(None));
        let warnings = cut.warnings;
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert_eq!(
            warnings[0].kind,
            LayoutWarningKind::LimitReached(Limit::DisplayItems)
        );
        assert_eq!(warnings[0].chapter_index, Some(0));
        assert!(
            warnings[0]
                .message
                .contains("display item limit (500 items)"),
            "{}",
            warnings[0].message
        );

        // 章を組み直すたびに、同じ知らせがまた出る。
        layout::TEST_ITEM_CEILING.with(|c| c.set(Some(500)));
        let again = session
            .layout_chapter(0, &LayoutSettings::default())
            .unwrap()
            .warnings;
        assert_eq!(again, warnings);
        // 組み直し続けても、知らせは呼び出しごとに 1 つで、積み上がらない。
        for _ in 0..3 {
            let more = session
                .layout_chapter(0, &LayoutSettings::default())
                .unwrap()
                .warnings;
            assert_eq!(more.len(), 1, "{more:?}");
        }
        layout::TEST_ITEM_CEILING.with(|c| c.set(None));
    }

    /// 後ろに付ける内容（`::after`）の整形で字形の上限に当たっても、その知らせは次のブロックに持ち越さない。
    /// 持ち越すと、上限に当たっていない次のブロックが、最初の項目の前で切られる。
    #[test]
    fn the_glyph_limit_of_generated_content_does_not_cut_the_next_block() {
        let small = include_bytes!("../tests/fonts/HayateTestBombSmall.ttf");
        let serif = include_bytes!("../tests/fonts/HayateTestSerif.ttf");
        let css = format!("p.a::after {{ content: \"{}\" }}", "あ".repeat(3_000));
        let lay = |body: &str| {
            let mut engine = Engine::builder().system_fonts(false).build();
            engine.load_user_font_bytes(serif).unwrap();
            let family = engine.load_user_font_bytes(small).unwrap().families[0].clone();
            let settings = LayoutSettings {
                font_family: family,
                ..LayoutSettings::default()
            };
            let laid = engine
                .session(book_with(body, &css))
                .unwrap()
                .layout(&settings)
                .unwrap();
            let glyphs = laid
                .pages
                .iter()
                .flat_map(|page| &page.items)
                .filter(|item| matches!(item, crate::display::DisplayItem::Glyph(_)))
                .count();
            (glyphs, laid.warnings)
        };
        let (alone, notice) = lay("<p class=\"a\">x</p>");
        assert_eq!(notice.len(), 1, "{notice:?}");
        assert_eq!(
            notice[0].kind,
            LayoutWarningKind::LimitReached(Limit::GlyphAllowance)
        );
        assert_eq!(notice[0].chapter_index, Some(0));
        let (both, again) = lay("<p class=\"a\">x</p><p>xyz</p>");
        // 余地は章に 1 つの知らせで伝え、本文は切らない（次のブロックの字も組む）。
        assert_eq!(again.len(), 1, "{again:?}");
        assert!(
            both >= alone + 3,
            "the next block is laid out: {alone} and {both}"
        );
    }

    /// 箇条書きの印の整形で余地を使い切っても、その項目の本文は切られない。
    #[test]
    fn using_up_the_glyph_allowance_in_a_marker_leaves_the_text_of_the_item() {
        let small = include_bytes!("../tests/fonts/HayateTestBombSmall.ttf");
        let serif = include_bytes!("../tests/fonts/HayateTestSerif.ttf");
        let css = format!("li {{ list-style-type: \"{}\" }}", "あ".repeat(3_000));
        let mut engine = Engine::builder().system_fonts(false).build();
        engine.load_user_font_bytes(serif).unwrap();
        let family = engine.load_user_font_bytes(small).unwrap().families[0].clone();
        let settings = LayoutSettings {
            font_family: family,
            ..LayoutSettings::default()
        };
        let laid = engine
            .session(book_with("<ul><li>xyz</li><li>abc</li></ul>", &css))
            .unwrap()
            .layout(&settings)
            .unwrap();
        let glyphs = laid
            .pages
            .iter()
            .flat_map(|page| &page.items)
            .filter(|item| matches!(item, crate::display::DisplayItem::Glyph(_)))
            .count();
        assert!(laid
            .warnings
            .iter()
            .any(|w| w.kind == LayoutWarningKind::LimitReached(Limit::GlyphAllowance)));
        // 印（3,000 字ぶん × 2）と、本文の 6 字。
        assert!(glyphs >= 6_000 + 6, "{glyphs}");
    }

    /// 1 つの段落の中で切れたときも知らせる。
    #[test]
    fn a_cut_inside_one_paragraph_is_reported() {
        let long_text = "あ".repeat(20_000);
        let book = book_with(&format!("<p>{long_text}</p>"), "");
        layout::TEST_ITEM_CEILING.with(|c| c.set(Some(1000)));
        let engine = Engine::new();
        let warnings = engine
            .session(book.clone())
            .unwrap()
            .layout(&LayoutSettings::default())
            .unwrap()
            .warnings;
        layout::TEST_ITEM_CEILING.with(|c| c.set(None));
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert_eq!(
            warnings[0].kind,
            LayoutWarningKind::LimitReached(Limit::BlockItems)
        );
        // 章の残りを組まなかったのではなく、1 つのブロックの本文を切ったと伝える。
        assert!(
            warnings[0].message.contains("a block cut at the limit")
                && warnings[0]
                    .message
                    .contains("the rest of that block is dropped")
                && !warnings[0]
                    .message
                    .contains("the rest of the chapter is dropped"),
            "{}",
            warnings[0].message
        );
    }

    /// 1 つのブロックの上限で本文を切っても、章の残りは組む。知らせも、章の残りを
    /// 落としたとは言わない。
    #[test]
    fn a_cut_block_leaves_the_rest_of_the_chapter_laid_out() {
        let long_text = "あ".repeat(20_000);
        let book = book_with(&format!("<p>{long_text}</p><p>あとの段落</p>"), "");
        layout::TEST_ITEM_CEILING.with(|c| c.set(Some(1000)));
        let engine = Engine::new();
        let Layout {
            pages, warnings, ..
        } = engine
            .session(book.clone())
            .unwrap()
            .layout(&LayoutSettings::default())
            .unwrap();
        layout::TEST_ITEM_CEILING.with(|c| c.set(None));
        assert!(
            page_text(&pages).contains("あとの段落"),
            "章の残りは組まれる"
        );
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].message.contains(
                "the rest of that block is dropped, and the rest of the chapter is laid out"
            ),
            "{}",
            warnings[0].message
        );
    }

    /// 1 つのブロックを切ったあとに、章全体の上限でも章の残りを組まなかったときは、
    /// 章の残りを落としたことを伝える（ブロックだけを切ったと伝えると、実際より軽い）。
    #[test]
    fn a_chapter_stopped_after_a_cut_block_says_the_chapter_was_cut() {
        let long_text = "あ".repeat(20_000);
        let rest: String = (0..400)
            .map(|i| format!("<p>段落{i}の本文です。</p>"))
            .collect();
        let book = book_with(&format!("<p>{long_text}</p>{rest}"), "");
        layout::TEST_ITEM_CEILING.with(|c| c.set(Some(1000)));
        let engine = Engine::new();
        let Layout {
            pages, warnings, ..
        } = engine
            .session(book.clone())
            .unwrap()
            .layout(&LayoutSettings::default())
            .unwrap();
        layout::TEST_ITEM_CEILING.with(|c| c.set(None));
        assert!(
            !page_text(&pages).contains("段落399の本文"),
            "章の残りは組まれない"
        );
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0]
                .message
                .contains("display item limit (1000 items): the rest of the chapter is dropped"),
            "{}",
            warnings[0].message
        );
    }

    /// ページ数の上限で止まったときは、ページ数の上限を知らせる。
    #[test]
    fn a_chapter_cut_at_the_page_limit_is_reported() {
        let body: String = (0..400)
            .map(|i| format!("<p>段落{i}の本文です。</p>"))
            .collect();
        let book = book_with(&body, "");
        layout::TEST_PAGE_CEILING.with(|c| c.set(Some(2)));
        let engine = Engine::new();
        let Layout {
            pages, warnings, ..
        } = engine
            .session(book.clone())
            .unwrap()
            .layout(&LayoutSettings::default())
            .unwrap();
        layout::TEST_PAGE_CEILING.with(|c| c.set(None));
        assert!(!pages.is_empty() && pages.len() <= 3, "{}", pages.len());
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert_eq!(
            warnings[0].kind,
            LayoutWarningKind::LimitReached(Limit::Pages)
        );
        assert!(
            warnings[0].message.contains("page limit (2 pages)"),
            "{}",
            warnings[0].message
        );
    }

    /// 並列に組んだ章でも、止まった章の番号が知らせに入る。
    #[test]
    fn chapters_cut_on_worker_threads_are_reported_in_order() {
        let paragraph = "これは並列に組む章の本文です。".repeat(40);
        let chapters: Vec<String> = (0..6)
            .map(|i| {
                if i % 2 == 0 {
                    let body: String = (0..200).map(|_| format!("<p>{paragraph}</p>")).collect();
                    format!("<html><body>{body}</body></html>")
                } else {
                    "<html><body><p>短い章。</p></body></html>".to_string()
                }
            })
            .collect();
        let mut book = BookParts::default();
        for (i, xhtml) in chapters.into_iter().enumerate() {
            book.chapters.push(ChapterPart {
                href: format!("c{i}.xhtml"),
                xhtml: xhtml.into(),
                linear: true,
                ..Default::default()
            });
        }
        layout::TEST_ITEM_CEILING.with(|c| c.set(Some(3000)));
        let engine = Engine::builder().max_layout_threads(3).build();
        let book = book.into_book();
        let mut session = engine.session(book.clone()).unwrap();
        let laid = session.layout(&LayoutSettings::default()).unwrap();
        layout::TEST_ITEM_CEILING.with(|c| c.set(None));
        assert!(session.has_workers(), "並列用のスレッドが使われた");
        // 並べ替えずに比べる。スレッドの終わった順ではなく、章の順に入る。
        let cut: Vec<usize> = laid
            .warnings
            .iter()
            .filter(|w| w.kind == LayoutWarningKind::LimitReached(Limit::DisplayItems))
            .filter_map(|w| w.chapter_index)
            .collect();
        assert_eq!(cut, vec![0, 2, 4]);
    }

    /// 1 つの段落の中でも、表示項目の上限が効く（上限は、以前はブロックの間でしか調べなかった）。
    #[test]
    fn display_item_ceiling_applies_inside_one_paragraph() {
        let spans: String = (0..3000).map(|i| format!("<span>語{i}</span>")).collect();
        let long_text = "あ".repeat(20_000);
        for body in [format!("<p>{spans}</p>"), format!("<p>{long_text}</p>")] {
            let book = book_with(&body, "");
            let engine = Engine::new();
            let full = engine
                .session(book.clone())
                .unwrap()
                .layout(&LayoutSettings::default())
                .unwrap()
                .pages;
            let full_items: usize = full.iter().map(|p| p.items.len()).sum();
            assert!(full_items > 10_000, "{full_items}");

            layout::TEST_ITEM_CEILING.with(|c| c.set(Some(1000)));
            let engine = Engine::new();
            let cut = engine
                .session(book.clone())
                .unwrap()
                .layout(&LayoutSettings::default())
                .unwrap()
                .pages;
            layout::TEST_ITEM_CEILING.with(|c| c.set(None));
            let cut_items: usize = cut.iter().map(|p| p.items.len()).sum();
            assert!(!cut.is_empty());
            assert!(cut_items < 3000, "{cut_items} vs {full_items}");
        }
    }

    /// 章が多い合成の本。`image` が真なら、各章に 1 枚ずつ、別の名前の画像を置く。
    fn many_chapters(count: usize, image: Option<&[u8]>) -> Book {
        let mut book = BookParts {
            vertical: false,
            ..BookParts::default()
        };
        for c in 0..count {
            let figure = if image.is_some() {
                format!("<p><img src=\"i{c}.png\" alt=\"図\"/></p>")
            } else {
                String::new()
            };
            book.chapters.push(ChapterPart {
                href: format!("c{c}.xhtml"),
                xhtml: format!(
                    "<html><body>{figure}<p>{c} 番目の章の本文です。{}</p></body></html>",
                    "章を順に組む。".repeat(12)
                )
                .into(),
                linear: true,
                ..Default::default()
            });
            if let Some(png) = image {
                book.images.insert(format!("i{c}.png"), png.to_vec().into());
            }
        }
        book.into_book()
    }

    /// 本全体の組版は、1 つの章を 1 回だけ組む（並列に組んだ結果をそのまま使い、
    /// 直列で組み直すのは、worker で落ちた章だけ）。
    #[test]
    fn whole_book_layout_lays_out_each_chapter_once() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        for chapters in [129usize, 200] {
            let book = many_chapters(chapters, None);
            for threads in [1usize, 4] {
                let counter = std::sync::Arc::new(AtomicUsize::new(0));
                layout::set_test_chapter_counter(Some(counter.clone()));
                let engine = Engine::builder()
                    .system_fonts(false)
                    .max_layout_threads(threads)
                    .build();
                let mut session = engine.session(book.clone()).unwrap();
                let pages = session.layout(&LayoutSettings::default()).unwrap().pages;
                layout::set_test_chapter_counter(None);
                assert!(pages.len() >= chapters, "{}", pages.len());
                assert_eq!(
                    counter.load(Ordering::Relaxed),
                    chapters,
                    "chapters={chapters} threads={threads}"
                );
                if threads > 1 {
                    assert!(
                        session.has_workers(),
                        "chapters={chapters}: 並列の道を通っていない"
                    );
                }
            }
        }
    }

    /// `layout_chapter` を章ごとに呼ぶときも、呼んだ回数だけ組む。
    #[test]
    fn laying_out_a_chapter_again_lays_it_out_again() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let book = many_chapters(3, None);
        let counter = std::sync::Arc::new(AtomicUsize::new(0));
        layout::set_test_chapter_counter(Some(counter.clone()));
        let engine = Engine::builder().system_fonts(false).build();
        let settings = LayoutSettings::default();
        let first = engine
            .session(book.clone())
            .unwrap()
            .layout_chapter(1, &settings)
            .unwrap()
            .pages;
        let second = engine
            .session(book.clone())
            .unwrap()
            .layout_chapter(1, &settings)
            .unwrap()
            .pages;
        layout::set_test_chapter_counter(None);
        assert_eq!(counter.load(Ordering::Relaxed), 2);
        assert_eq!(format!("{first:?}"), format!("{second:?}"));
    }

    /// 並列（4）と直列（1）で、同じ本から同じページが同じ順に出る。時間は測らない。
    #[test]
    fn parallel_and_serial_layout_give_the_same_pages_in_order() {
        let book = many_chapters(40, None);
        let settings = LayoutSettings::default();
        let layout_with = |threads: usize| {
            let engine = Engine::builder()
                .system_fonts(false)
                .max_layout_threads(threads)
                .build();
            let laid = engine
                .session(book.clone())
                .unwrap()
                .layout(&settings)
                .unwrap();
            // テスト用の字体に無い字の知らせは出る。
            assert!(laid
                .warnings
                .iter()
                .all(|w| w.kind == LayoutWarningKind::GlyphsMissing));
            laid.pages
        };
        let serial = layout_with(1);
        let parallel = layout_with(4);
        assert_eq!(serial.len(), parallel.len());
        let order: Vec<usize> = parallel.iter().map(|p| p.chapter_index).collect();
        assert!(order.windows(2).all(|w| w[0] <= w[1]), "章の順が崩れた");
        assert_eq!(format!("{serial:?}"), format!("{parallel:?}"));
    }

    /// The four ways to open a book (`open`, `open_bytes`, `OpenOptions::open`,
    /// `OpenOptions::open_bytes`) turn a panic into an error.
    #[cfg(feature = "aozora")]
    #[test]
    fn panics_at_the_open_entry_points_become_errors() {
        let dir = std::env::temp_dir().join(format!("hayate-open-panic-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("book.txt");
        std::fs::write(&path, "本文です。").unwrap();
        let options = OpenOptions::default();
        let bytes = "本文です。".as_bytes();
        type Opened = Result<Book>;
        let by_path: [(&str, &dyn Fn() -> Opened); 2] = [
            ("open", &|| open(&path)),
            ("OpenOptions::open", &|| options.open(&path)),
        ];
        let by_bytes: [(&str, &dyn Fn() -> Opened); 2] = [
            ("open_bytes", &|| open_bytes(bytes, Format::Aozora)),
            ("OpenOptions::open_bytes", &|| {
                options.open_bytes(bytes, Format::Aozora)
            }),
        ];
        for (site, entries) in [("open", by_path), ("open_bytes", by_bytes)] {
            for (name, entry) in entries {
                book::fault::arm(site);
                let opened = entry();
                book::fault::disarm();
                match opened {
                    Err(e) if e.kind() == ErrorKind::Panicked => {
                        assert!(e.to_string().contains(site), "{name}: {e}")
                    }
                    other => panic!("{name}: expected Panicked, got {other:?}"),
                }
                assert!(entry().is_ok(), "{name} opens once disarmed");
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A panic inside an open or layout entry point becomes an error
    /// (open) or an empty result plus a message (layout), not an
    /// unwind into the host.
    #[cfg(feature = "aozora")]
    #[test]
    fn panics_at_entry_points_become_errors() {
        let dir = std::env::temp_dir().join(format!("hayate-panic-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("book.txt");
        std::fs::write(&path, "本文です。").unwrap();

        let engine = Engine::new();
        book::fault::arm("open");
        let opened = crate::open(&path);
        book::fault::disarm();
        match opened {
            Err(e) if e.kind() == ErrorKind::Panicked => {
                assert!(e.to_string().contains("injected fault at open"))
            }
            other => panic!("expected Panicked, got {other:?}"),
        }
        let shown = format!("{}", book::Error::panicked("boom"));
        assert!(shown.contains("boom"));

        let book = crate::open(&path).expect("opens once disarmed");
        book::fault::arm("layout");
        let failed = engine
            .session(book.clone())
            .unwrap()
            .layout(&LayoutSettings::default());
        book::fault::disarm();
        // 章の組版が落ちても、その章は 1 ページの代わりの表示になる（本全体は 0 ページにならない）。
        let Layout {
            pages, warnings, ..
        } = failed.expect("a chapter that panics is replaced, not returned as an error");
        assert_eq!(pages.len(), 1);
        assert!(pages[0].items.is_empty(), "代わりの表示も落ちたときは空白");
        assert!(!warnings.is_empty(), "the caught panic is reported");
        assert!(warnings.iter().all(|w| {
            w.kind == LayoutWarningKind::ChapterFailed
                && w.message.contains("injected fault at layout")
        }));
        let laid = engine
            .session(book.clone())
            .unwrap()
            .layout(&LayoutSettings::default())
            .unwrap();
        assert!(
            !laid.pages.is_empty(),
            "engine is usable after a caught panic"
        );
        assert!(laid.warnings.is_empty());
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(&dir);
    }

    /// 1 つの章の組版が落ちても、その章だけが「表示できません」の代わりの表示になり、
    /// ほかの章は組まれる（以前は本全体が 0 ページになった）。
    #[test]
    fn a_chapter_that_cannot_be_laid_out_is_replaced_and_the_rest_is_kept() {
        let mut book = book_with("<p>一つ目の章です。</p>", "");
        for text in ["二つ目の章です。", "三つ目の章です。"] {
            book.chapters.push(ChapterPart {
                href: format!("{text}.xhtml"),
                xhtml: format!("<html><body><p>{text}</p></body></html>").into(),
                linear: true,
                ..Default::default()
            });
        }
        let settings = LayoutSettings::default();
        let engine = Engine::builder().max_layout_threads(1).build();
        book::fault::arm_once("layout");
        let Layout {
            pages, warnings, ..
        } = engine
            .session(book.clone())
            .unwrap()
            .layout(&settings)
            .unwrap();
        book::fault::disarm();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert_eq!(warnings[0].kind, LayoutWarningKind::ChapterFailed);
        assert_eq!(warnings[0].chapter_index, Some(0));
        assert!(
            warnings[0].message.contains("layout_chapter 0"),
            "{warnings:?}"
        );
        let chapters: Vec<usize> = pages.iter().map(|p| p.chapter_index).collect();
        assert_eq!(chapters, vec![0, 1, 2], "章ごとに 1 ページ");
        assert!(page_text(&pages[..1]).contains("この章は表示できません"));
        assert!(page_text(&pages[1..2]).contains("二つ目"));
        assert!(page_text(&pages[2..]).contains("三つ目"));
        // 次の組版は章を組み直すので、落ちなければ代わりの表示は出ず、知らせも無い。
        let again = engine
            .session(book.clone())
            .unwrap()
            .layout(&settings)
            .unwrap();
        assert_eq!(again.pages.len(), 3);
        assert!(page_text(&again.pages[..1]).contains("一つ目の章"));
        assert!(again.warnings.is_empty());
    }

    /// 本の中身を解析する公開関数は、中で落ちても呼ぶ側へ panic を出さず、
    /// 空の結果（または `Err`）を返す。解析の入口で落ちるように仕掛けて、全部を通す。
    #[test]
    fn public_functions_that_read_a_book_return_instead_of_panicking() {
        use crate::assist::ruby_readings;
        use crate::contents::is_image_only_chapter;
        use crate::location::BookRange;
        use crate::speech::{chapter_ssml, SpeechOptions, SsmlOptions};
        let book = book_with("<p>本文です。</p><p><a href=\"#a\">注</a></p>", "");
        let settings = LayoutSettings::default();
        let options = SearchOptions::default();
        let regex = SearchOptions {
            regex: true,
            ..SearchOptions::default()
        };
        let chapter = &book.chapters[0];
        book::fault::arm("content");
        let _ = html::chapter_plain_text(chapter);
        let handle = book.chapter(0).unwrap();
        let _ = handle.xhtml();
        let _ = handle.plain_text();
        let _ = html::parse_blocks(&chapter.xhtml, &chapter.href);
        let _ = html::parse_chapter(&chapter.xhtml, &chapter.href);
        let _ = book.search("本文", &options);
        let _ = book.search("本.", &regex);
        {
            assert!(book.footnotes().is_err());
            assert!(book.note_references().is_err());
            assert!(book.footnote_for_href("c.xhtml#a").is_err());
        }
        // 壊れた章は数えず、数えなかった章として返す。
        assert_eq!(book.stats().unwrap().unread.len(), 1);
        assert!(book.links().is_err());
        assert!(book.external_links().is_err());
        assert!(book.chapter_images().is_err());
        assert!(is_image_only_chapter(&book, 0).is_err());
        {
            let _ = book.cfi_for_position(BookPosition::new(0, CharOffset::new(1)));
            let _ = book.chapter_cfi(0);
            let _ = BookRange::new(
                BookPosition {
                    chapter_index: 0,
                    char_offset: CharOffset::new(0),
                    object_index: None,
                },
                BookPosition {
                    chapter_index: 0,
                    char_offset: CharOffset::new(2),
                    object_index: None,
                },
            )
            .chapter_ranges(&book);
        }
        assert!(book.chapter(0).unwrap().accessibility_tree().is_err());
        assert!(ruby_readings(&book, 0).is_err());
        assert!(book
            .chapter(0)
            .unwrap()
            .speech_segments(&SpeechOptions::default())
            .is_err());
        let _ = book.heading_at(BookPosition::new(0, CharOffset::new(0)));
        let _ = book.dictionary_context(
            ChapterRange::new(0, TextRange::new(CharOffset::new(0), CharOffset::new(2))),
            3,
        );
        let _ = book.dictionary_lookup(BookPosition::new(0, CharOffset::new(0)), 3);
        let _ = book.ssml(&SsmlOptions::default());
        assert!(chapter_ssml(&book, 0, &SsmlOptions::default()).is_err());
        let engine = Engine::new();
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages;
        let _ = book.page_labels(&pages).unwrap();
        book::fault::disarm();
    }

    /// 本の中身を読む公開関数の本体が、守りの入口（`guard*`）から始まっていること。
    /// 公開関数を足したら、ここに加えて同じ入口を通す。
    #[test]
    fn functions_that_read_a_book_start_inside_a_guard() {
        let sources: [(&str, &str); 22] = [
            ("book.rs", include_str!("book.rs")),
            ("html/read.rs", include_str!("html/read.rs")),
            ("search.rs", include_str!("search.rs")),
            ("notes.rs", include_str!("notes.rs")),
            ("contents.rs", include_str!("contents.rs")),
            ("fixed_layout.rs", include_str!("fixed_layout.rs")),
            ("media_overlay.rs", include_str!("media_overlay.rs")),
            ("cfi.rs", include_str!("cfi.rs")),
            ("assist.rs", include_str!("assist.rs")),
            ("assist/tree.rs", include_str!("assist/tree.rs")),
            ("reading.rs", include_str!("reading.rs")),
            ("cover.rs", include_str!("cover.rs")),
            (
                "formats/single_html.rs",
                include_str!("formats/single_html.rs"),
            ),
            ("formats/markdown.rs", include_str!("formats/markdown.rs")),
            ("formats/fb2.rs", include_str!("formats/fb2.rs")),
            ("formats/markup.rs", include_str!("formats/markup.rs")),
            ("aozora/mod.rs", include_str!("aozora/mod.rs")),
            ("aozora/text.rs", include_str!("aozora/text.rs")),
            ("text_decode.rs", include_str!("text_decode.rs")),
            ("speech.rs", include_str!("speech.rs")),
            ("location.rs", include_str!("location.rs")),
            ("session.rs", include_str!("session.rs")),
        ];
        let guarded: &[(&str, &str)] = &[
            ("html/read.rs", "chapter_plain_text"),
            ("book.rs", "xhtml"),
            ("book.rs", "plain_text"),
            ("html/read.rs", "parse_blocks"),
            ("html/read.rs", "parse_chapter"),
            ("book.rs", "image_info"),
            ("book.rs", "image_infos"),
            ("search.rs", "search"),
            ("notes.rs", "footnotes_inner"),
            ("notes.rs", "note_references_inner"),
            ("notes.rs", "footnote_for_href"),
            ("contents.rs", "stats_inner"),
            ("contents.rs", "links_inner"),
            ("contents.rs", "external_links_inner"),
            ("contents.rs", "chapter_images_inner"),
            ("contents.rs", "is_image_only_chapter"),
            ("fixed_layout.rs", "fixed_layout_spread_page"),
            ("fixed_layout.rs", "fixed_layout_spread_pages"),
            ("fixed_layout.rs", "fixed_layout_single_page"),
            ("cfi.rs", "cfi_for"),
            ("cfi.rs", "cfi_with_text"),
            ("cfi.rs", "cfi_for_range"),
            ("cfi.rs", "resolve"),
            ("cfi.rs", "resolve_range"),
            ("cfi.rs", "resolve_detailed"),
            ("cfi.rs", "cfi_for_range_with_text"),
            ("cfi.rs", "resolve_cfis_inner"),
            ("cfi.rs", "cfi_for_position"),
            ("cfi.rs", "cfi_for_chapter_range"),
            ("cfi.rs", "resolve_cfi"),
            ("cfi.rs", "resolve_cfi_range"),
            ("cfi.rs", "chapter_cfi"),
            ("location.rs", "chapter_ranges"),
            ("assist.rs", "accessibility_tree"),
            ("assist.rs", "ruby_readings"),
            ("assist.rs", "dictionary_lookup"),
            ("assist.rs", "hit_context"),
            ("speech.rs", "speech_segments"),
            ("reading.rs", "dictionary_context"),
            ("speech.rs", "chapter_ssml"),
            ("speech.rs", "ssml_of"),
            ("cover.rs", "cover_image"),
            ("cover.rs", "cover_thumbnail_png"),
            ("cover.rs", "page_thumbnail_png"),
            ("cover.rs", "image_thumbnail_png"),
            ("book.rs", "from_html"),
            ("book.rs", "open"),
            ("book.rs", "open_bytes"),
            ("formats/single_html.rs", "parse_html_book"),
            ("formats/markdown.rs", "parse_markdown_book"),
            ("formats/fb2.rs", "parse_fb2_book"),
            ("formats/markup.rs", "parse_markup_book"),
            ("aozora/mod.rs", "parse_aozora_text"),
            ("text_decode.rs", "decode_text_bytes"),
            ("session.rs", "session"),
        ];
        for (file, name) in guarded {
            let source = sources.iter().find(|(f, _)| f == file).expect(file).1;
            let at = source
                .find(&format!("fn {name}("))
                .or_else(|| source.find(&format!("fn {name}<")))
                .unwrap_or_else(|| panic!("{file}: {name} がない"));
            // 引数の並びが終わって本体の `{` が来るまでを飛ばし、本体の最初の行を見る。
            let body = &source[at..];
            let open = body.find(" {\n").expect(name);
            let after = body[open..].lines().nth(1).unwrap_or("");
            assert!(
                after.trim_start().starts_with("crate::book::guard"),
                "{file}: {name} の本体が守りの入口から始まっていない: {after:?}"
            );
        }
    }

    /// 本全体の組版は、本の中身を全部なめる指紋を計算しない
    /// （章ごとに計算すると、章の数 × 本の大きさの時間がかかる）。
    #[test]
    fn whole_book_layout_does_not_hash_the_book() {
        let mut book = book_with("<p>最初の章です。</p>", "");
        for i in 0..60 {
            book.chapters.push(ChapterPart {
                href: format!("c{i}.xhtml"),
                xhtml: format!("<html><body><p>{i} 番目の章です。</p></body></html>").into(),
                linear: true,
                ..Default::default()
            });
        }
        let settings = LayoutSettings::default();
        let engine = Engine::builder().max_layout_threads(1).build();
        cache::FINGERPRINT_CALLS.with(|c| c.set(0));
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages;
        for chapter in 0..book.chapters.len() {
            engine
                .session(book.clone())
                .unwrap()
                .layout_chapter(chapter, &settings)
                .unwrap();
        }
        let calls = cache::FINGERPRINT_CALLS.with(|c| c.get());
        assert!(pages.len() >= 61, "{}", pages.len());
        assert_eq!(calls, 0, "指紋を {calls} 回計算した（章は 61）");
    }

    /// Glyph ranges from the shaper can end inside a multi-byte
    /// character (seen with curly quotes in Project Gutenberg's
    /// "Alice's Adventures in Wonderland"). That used to panic in the
    /// shaper, `layout_chapter` swallowed it, and the chapter had no pages.
    #[test]
    fn curly_quotes_do_not_panic_the_shaper() {
        let text = "Alice’s Right Foot, Esq.,\n       Hearthrug,\n         near the Fender,\n\
                    “Fury said to a\n         mouse, That he\n     ‘Let us\n      both go to\n       law: ";
        let book = book_with(&format!("<pre>{text}</pre><p>{text}</p>"), "");
        let engine = Engine::new();
        let laid = engine
            .session(book.clone())
            .unwrap()
            .layout(&LayoutSettings::default())
            .unwrap();
        // 引用符の字形がシステムの字体に無い知らせは、ここでは見ない。
        let other = |w: &&LayoutWarning| w.kind != LayoutWarningKind::GlyphsMissing;
        let warnings: Vec<_> = laid.warnings.iter().filter(other).collect();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(!laid.pages.is_empty());
    }

    /// Glyph offsets count from the start of the run, not from the start
    /// of the line the shaper cut it into: a glyph after a newline used to
    /// restart from 0 and point at an earlier character.
    #[test]
    fn glyph_offsets_keep_growing_across_a_newline() {
        let book = book_with("<pre>ab\ncd\nef</pre>", "");
        let engine = Engine::new();
        let Layout {
            pages, warnings, ..
        } = engine
            .session(book.clone())
            .unwrap()
            .layout(&LayoutSettings::default())
            .unwrap();
        assert!(warnings.is_empty());
        let offsets: Vec<u32> = pages[0]
            .items
            .iter()
            .filter_map(|item| match item {
                DisplayItem::Glyph(g) if g.ch.is_alphabetic() => Some(g.char_offset),
                _ => None,
            })
            .collect();
        assert_eq!(offsets.len(), 6);
        assert!(offsets.windows(2).all(|w| w[0] < w[1]), "{offsets:?}");
    }

    /// With no font at all, layout returns an error and no pages
    /// (the shaper has no face to use).
    #[test]
    fn no_fonts_is_an_error_not_a_panic() {
        let book = book_with("<p>本文</p>", "");
        let engine = Engine::new();
        let ids: Vec<_> = engine
            .fonts
            .lock()
            .system
            .db()
            .faces()
            .map(|f| f.id)
            .collect();
        for id in ids {
            engine.fonts.lock().system.db_mut().remove_face(id);
        }
        assert!(!engine.has_fonts());
        let settings = LayoutSettings::default();
        for failed in [
            engine
                .session(book.clone())
                .unwrap()
                .layout(&settings)
                .map(|_| ()),
            engine
                .session(book.clone())
                .unwrap()
                .layout_chapter(0, &settings)
                .map(|_| ()),
            engine
                .session(book.clone())
                .unwrap()
                .layout_chapter_scroll(0, &settings, ScrollMode::Flow)
                .map(|_| ()),
        ] {
            let error = failed.expect_err("no fonts is an error");
            assert_eq!(error.kind(), ErrorKind::NoFonts);
            assert!(error.to_string().contains("no fonts available"));
        }
    }

    #[test]
    fn writing_mode_box_and_visibility_and_small_caps() {
        let mut book = book_with(
            "<p>本文</p><div class=\"vbox\"><p>縦の箱</p></div>\
             <p>前<span class=\"hid\">隠</span>後</p>\
             <p class=\"sc\">Small Caps</p>",
            ".vbox{writing-mode:vertical-rl} .hid{visibility:hidden} \
             .sc{font-variant:small-caps}",
        );
        book.vertical = false;
        let engine = Engine::new();
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&LayoutSettings::default())
            .unwrap()
            .pages;
        let gs: Vec<&GlyphPlacement> = pages
            .iter()
            .flat_map(|p| &p.items)
            .filter_map(|i| match i {
                DisplayItem::Glyph(g) => Some(g),
                _ => None,
            })
            .collect();
        // Vertical box: glyphs stack downward (same x, y grows).
        let tate = gs.iter().find(|g| g.ch == '縦').unwrap();
        let hako = gs.iter().find(|g| g.ch == '箱').unwrap();
        assert!((tate.x - hako.x).abs() < 5.0, "vertical box column");
        assert!(hako.y > tate.y + 10.0, "vertical box stacks down");
        // visibility:hidden keeps its space but paints nothing.
        let hidden = gs.iter().find(|g| g.ch == '隠').unwrap();
        assert_eq!(hidden.color.a, 0);
        let mae = gs.iter().find(|g| g.ch == '前').unwrap();
        let ato = gs.iter().find(|g| g.ch == '後').unwrap();
        assert!(ato.x > mae.x + hidden.cell_w, "hidden keeps space");
        // Small caps: lowercase becomes smaller capitals.
        let s = gs.iter().find(|g| g.ch == 'S').unwrap();
        let m = gs.iter().find(|g| g.ch == 'M').unwrap();
        assert!(m.font_size < s.font_size, "small capital shrinks");
    }

    #[test]
    fn ruby_can_be_hidden() {
        let book = book_with("<p><ruby>漢字<rt>かんじ</rt></ruby></p>", "");
        let engine = Engine::new();
        let settings = LayoutSettings {
            ruby_visible: false,
            ..LayoutSettings::default()
        };
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages;
        assert!(!page_text(&pages).contains('か'));
        assert!(page_text(&pages).contains('漢'));
    }
    #[test]
    fn css_padding_counter_and_quotes() {
        // Flex item padding: glyphs stay inside the border box.
        let book = book_with(
            "<div class=\"row\"><p>一つ目の箱</p><p>二つ目</p></div>",
            ".row { display: flex; gap: 20px; }              .row p { background: #eef; border: 2px solid #000; padding: 30px; text-indent: 0; }",
        );
        let engine = Engine::new();
        let settings = LayoutSettings {
            writing_mode: Some(WritingMode::Horizontal),
            ..LayoutSettings::default()
        };
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages;
        let rects: Vec<&RectPlacement> = pages[0]
            .items
            .iter()
            .filter_map(|i| match i {
                DisplayItem::Rect(r) if r.rect.width > 50.0 && r.rect.height > 50.0 => Some(r),
                _ => None,
            })
            .collect();
        assert!(!rects.is_empty(), "flex box painted");
        let first = pages[0]
            .items
            .iter()
            .filter_map(|i| match i {
                DisplayItem::Glyph(g) if g.ch == '一' => Some(g),
                _ => None,
            })
            .next()
            .expect("glyph");
        assert!(
            first.x >= rects[0].rect.x + 25.0,
            "padding insets glyph: glyph x {} box x {}",
            first.x,
            rects[0].rect.x
        );

        // Counters + ::before and nested <q> quotes.
        let book = book_with(
            "<div class=\"c\"><p>項目</p><p>項目</p></div>             <p><q>外<q>内</q>後</q></p>",
            ".c { counter-reset: item; }              .c p { counter-increment: item; text-indent: 0; }              .c p::before { content: counter(item) \". \"; }              q { quotes: \"「\" \"」\" \"『\" \"』\"; }",
        );
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages;
        let text: String = pages
            .iter()
            .flat_map(|p| &p.items)
            .filter_map(|i| match i {
                DisplayItem::Glyph(g) => Some(g.ch),
                _ => None,
            })
            .collect();
        assert!(text.contains("1. 項目"), "counter 1: {text}");
        assert!(text.contains("2. 項目"), "counter 2: {text}");
        assert!(text.contains("「外『内』後」"), "nested quotes: {text}");
    }
}

#[cfg(test)]
mod segment_break_tests {
    use super::*;
    use crate::book::{BookParts, ChapterPart};

    /// 字形を `文字@位置+字数` の並びにする（注釈の字は除く）。
    fn glyphs(body: &str, vertical: bool) -> Vec<(char, usize, usize)> {
        let book = BookParts {
            chapters: vec![ChapterPart {
                href: "c.xhtml".to_string(),
                xhtml: format!("<html><body>{body}</body></html>").into(),
                linear: true,
                ..Default::default()
            }],
            ..BookParts::default()
        }
        .into_book();
        let settings = LayoutSettings {
            writing_mode: Some(if vertical {
                WritingMode::Vertical
            } else {
                WritingMode::Horizontal
            }),
            ..LayoutSettings::default()
        };
        let engine = Engine::new();
        engine
            .session(book.clone())
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages
            .iter()
            .flat_map(|p| &p.items)
            .filter_map(|i| match i {
                DisplayItem::Glyph(g) if !g.annotation() => {
                    Some((g.ch, g.char_offset as usize, g.char_len as usize))
                }
                _ => None,
            })
            .collect()
    }

    fn text(g: &[(char, usize, usize)]) -> String {
        g.iter().map(|x| x.0).collect()
    }

    #[test]
    fn english_line_break_is_set_as_a_space() {
        let g = glyphs("<p>confess one\nthing and\n  more</p>", false);
        assert_eq!(text(&g), "confess one thing and more");
    }

    #[test]
    fn break_between_japanese_characters_adds_no_space() {
        let g = glyphs("<p>日本\n語の\n  本文</p>", false);
        assert_eq!(text(&g), "日本語の本文");
    }

    #[test]
    fn break_between_japanese_and_latin_is_a_space() {
        let g = glyphs("<p>日本\nabc\n日本</p>", false);
        assert_eq!(text(&g), "日本 abc 日本");
    }

    #[test]
    fn break_between_inline_elements_is_a_space() {
        let g = glyphs("<p><em>one</em>\n<em>two</em> three</p>", false);
        assert_eq!(text(&g), "one two three");
    }

    #[test]
    fn indentation_and_line_end_leave_no_stray_spaces() {
        let g = glyphs("<p>\n    one\n    two\n</p><p>   a    b</p>", false);
        assert_eq!(text(&g), "one twoa b");
    }

    #[test]
    fn pre_is_unchanged() {
        let g = glyphs("<pre>a  b\tc\nd</pre>", false);
        // タブは字形 1 つで、次のタブ位置まで送る。
        assert_eq!(text(&g), "a  b cd");
    }

    #[test]
    fn pre_line_keeps_breaks_but_collapses_spaces() {
        let g = glyphs("<p style=\"white-space:pre-line\">a   b \n  c</p>", false);
        assert_eq!(text(&g), "a bc");
        let one_line = glyphs("<p style=\"white-space:pre-line\">a\nb</p>", false);
        assert_eq!(text(&one_line), "ab");
    }

    #[test]
    fn nowrap_turns_breaks_into_no_break_spaces() {
        let g = glyphs("<p style=\"white-space:nowrap\">one\nthing</p>", false);
        assert_eq!(text(&g), "one\u{a0}thing");
    }

    #[test]
    fn char_positions_follow_the_shown_spaces() {
        // 画面で空白 1 つになる改行とタブは本文の字で、消える改行は本文にも無い。
        let body = "one\ntwo  three\t four\n日本\n語 end\n";
        let source = format!("<p>{body}</p>");
        let plain: Vec<char> = crate::html::plain_text_of_markup(&source, "c.xhtml")
            .chars()
            .collect();
        assert_eq!(
            plain.iter().collect::<String>(),
            "one two three four 日本語 end"
        );
        let g = glyphs(&source, false);
        assert_eq!(text(&g), "one two three four 日本語 end");
        for (ch, offset, len) in g {
            assert_eq!(len, 1, "{ch} {offset}");
            assert_eq!(plain[offset], ch, "offset {offset}");
        }
    }
}

#[cfg(test)]
mod user_font_file_tests {
    use super::*;

    /// A file in the temporary folder that is removed when this goes away.
    struct TempFile(std::path::PathBuf);

    impl Drop for TempFile {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    /// A file of `len` bytes (a sparse file where the system has them, so the size costs nothing).
    fn file_of(name: &str, len: u64) -> TempFile {
        let path = std::env::temp_dir().join(format!(
            "hayate-user-font-test-{}-{name}",
            std::process::id()
        ));
        let file = std::fs::File::create(&path).unwrap();
        file.set_len(len).unwrap();
        TempFile(path)
    }

    fn engine() -> Engine {
        Engine::builder().system_fonts(false).build()
    }

    #[test]
    fn a_file_over_the_limit_is_refused_by_its_size() {
        let file = file_of("over", MAX_USER_FONT_BYTES as u64 + 1);
        let error = engine().load_user_font_file(&file.0).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::LimitExceeded);
    }

    #[test]
    fn a_file_of_exactly_the_limit_is_not_refused_by_its_size() {
        // The zeros are not a font, so it is refused for that reason, and not for the size.
        let file = file_of("exact", MAX_USER_FONT_BYTES as u64);
        let error = engine().load_user_font_file(&file.0).unwrap_err();
        assert_ne!(error.kind(), ErrorKind::LimitExceeded);
    }

    #[test]
    fn a_file_that_is_missing_is_an_io_error_and_an_empty_one_is_refused() {
        let missing = std::env::temp_dir().join("hayate-user-font-test-missing-file");
        let error = engine().load_user_font_file(&missing).unwrap_err();
        assert_ne!(error.kind(), ErrorKind::LimitExceeded);
        let empty = file_of("empty", 0);
        let error = engine().load_user_font_file(&empty.0).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::LimitExceeded);
    }

    /// A device that reports no length and never ends: the read stops at one byte over the limit.
    #[cfg(unix)]
    #[test]
    fn a_source_that_reports_no_length_is_stopped_when_it_reads_past_the_limit() {
        let error = engine().load_user_font_file("/dev/zero").unwrap_err();
        assert_eq!(error.kind(), ErrorKind::LimitExceeded);
    }
}
