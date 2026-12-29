use super::*;
use crate::book::{BookParts, ChapterPart};

/// `os` で、入っている家族が `installed` のときの、5 つの総称の行き先（候補が無ければ `-`）。
fn chosen(os: Os, installed: &[&str]) -> [&'static str; 5] {
    let installed: HashSet<&str> = installed.iter().copied().collect();
    GENERICS.map(|generic| choose(os, generic, &installed).unwrap_or("-"))
}

#[test]
fn windows_takes_the_first_installed_candidate() {
    let all = [
        "Cambria",
        "Times New Roman",
        "Segoe UI",
        "Arial",
        "Courier New",
        "Cascadia Mono",
        "Consolas",
        "Comic Sans MS",
        "Impact",
    ];
    assert_eq!(
        chosen(Os::Windows, &all),
        [
            "Times New Roman",
            "Arial",
            "Consolas",
            "Comic Sans MS",
            "Impact"
        ]
    );
    assert_eq!(
        chosen(
            Os::Windows,
            &["Cambria", "Segoe UI", "Cascadia Mono", "Courier New"]
        ),
        ["Cambria", "Segoe UI", "Cascadia Mono", "-", "-"]
    );
    assert_eq!(
        chosen(Os::Windows, &["Courier New"]),
        ["-", "-", "Courier New", "-", "-"]
    );
}

#[test]
fn macos_takes_the_first_installed_candidate() {
    let all = [
        "Times New Roman",
        "Times",
        "Arial",
        "Helvetica",
        "Courier New",
        "Monaco",
        "Menlo",
        "Comic Sans MS",
        "Apple Chancery",
        "Impact",
        "Papyrus",
    ];
    assert_eq!(
        chosen(Os::Macos, &all),
        ["Times", "Helvetica", "Menlo", "Apple Chancery", "Papyrus"]
    );
    assert_eq!(
        chosen(
            Os::Macos,
            &[
                "Times New Roman",
                "Arial",
                "Monaco",
                "Comic Sans MS",
                "Impact"
            ]
        ),
        [
            "Times New Roman",
            "Arial",
            "Monaco",
            "Comic Sans MS",
            "Impact"
        ]
    );
}

#[test]
fn linux_keeps_the_families_it_already_used_and_leaves_cursive_and_fantasy() {
    let all = [
        "Liberation Serif",
        "Noto Serif",
        "DejaVu Serif",
        "DejaVu Sans",
        "Noto Sans",
        "Open Sans",
        "Liberation Mono",
        "DejaVu Sans Mono",
        "Noto Sans Mono",
        "Comic Sans MS",
        "Impact",
    ];
    assert_eq!(
        chosen(Os::Unix, &all),
        ["Liberation Serif", "Open Sans", "Noto Sans Mono", "-", "-"]
    );
    assert_eq!(
        chosen(Os::Unix, &["DejaVu Serif", "Noto Serif"])[0],
        "Noto Serif"
    );
    assert_eq!(chosen(Os::Unix, &["DejaVu Serif"])[0], "DejaVu Serif");
    assert_eq!(
        chosen(Os::Unix, &["Noto Serif", "Noto Sans", "DejaVu Sans Mono"]),
        ["Noto Serif", "Noto Sans", "DejaVu Sans Mono", "-", "-"]
    );
    assert_eq!(chosen(Os::Unix, &["HayateTestSerif"]), ["-"; 5]);
}

#[test]
fn resolving_changes_only_the_generics_that_have_a_candidate() {
    let mut db = Database::new();
    crate::test_faces::install(&mut db);
    db.set_serif_family("Kept Serif");
    db.set_monospace_family("Kept Mono");
    resolve_generic_families(&mut db, Os::Windows);
    assert_eq!(db.family_name(&Family::Serif), "Kept Serif");
    assert_eq!(db.family_name(&Family::SansSerif), "Segoe UI");
    assert_eq!(db.family_name(&Family::Monospace), "Courier New");
}

/// 合成の面を 1 枚、`family`・`weight` で足す。
fn add(db: &mut Database, family: &str, weight: u16) {
    let mut info = db.faces().next().expect("面がある").clone();
    info.families = vec![(family.to_string(), fontdb::Language::English_UnitedStates)];
    info.post_script_name = format!("{family}-{weight}");
    info.weight = fontdb::Weight(weight);
    db.push_face_info(info);
}

#[test]
fn a_font_loaded_after_the_engine_is_built_becomes_a_candidate() {
    let mut engine = crate::Engine::builder().system_fonts(false).build();
    let candidate = candidates(Os::HOST, Family::Monospace)[0];
    let (before, key) = {
        let mut state = engine.fonts.lock();
        let before = state
            .system
            .db()
            .family_name(&Family::Monospace)
            .to_string();
        // 名前が候補の面は、字体のバイト列からは作れないので、一覧へ直接足しておく。
        add(state.system.db_mut(), candidate, 400);
        state.refresh_environment_key();
        (before, state.environment_key)
    };
    assert_ne!(before, candidate);
    engine
        .load_user_font_bytes(include_bytes!(
            "../../../tests/fonts/HayateTestVariable.ttf"
        ))
        .expect("読める");
    let state = engine.fonts.lock();
    assert_eq!(state.system.db().family_name(&Family::Monospace), candidate);
    assert!(state.environment_key != key);
}

#[test]
fn a_cursive_candidate_whose_face_has_weight_zero_is_still_chosen() {
    use crate::font_order::{candidates, HanForm, Request};
    let mut db = Database::new();
    crate::test_faces::install(&mut db);
    add(&mut db, "Apple Chancery", 0);
    resolve_generic_families(&mut db, Os::Macos);
    assert_eq!(db.family_name(&Family::Cursive), "Apple Chancery");
    let request = Request {
        family: Family::Cursive,
        monospace: false,
        mincho: false,
        weight: fontdb::Weight(400),
        stretch: fontdb::Stretch::Normal,
        style: fontdb::Style::Normal,
    };
    let order = candidates(&db, Os::Macos, &[], HanForm::Ja, &request, &[], "a");
    let face = db.face(order[0]).expect("面がある");
    assert_eq!(face.families[0].0, "Apple Chancery");
}

#[test]
fn worker_threads_use_the_family_resolved_after_a_font_was_loaded() {
    use crate::display::DisplayItem;
    let mut book = BookParts::default();
    let code = "<p><code>abc def</code></p>".repeat(80);
    book.chapters = (0..12)
        .map(|index| ChapterPart {
            href: format!("c{index}.xhtml"),
            xhtml: format!("<html><body>{code}</body></html>").into(),
            linear: true,
            spine_index: index,
            idref: None,
            semantic_types: Vec::new(),
            continued: false,
            itemref_id: None,
            marks: Default::default(),
        })
        .collect();
    let book = book.into_book();
    let mut engine = crate::Engine::builder()
        .system_fonts(false)
        .max_layout_threads(3)
        .build();
    let settings = crate::LayoutSettings::default();
    // 作業者の写しを、総称の行き先を決め直す前に作っておく。そのときの行き先は、入っている別の家族にする
    // （決め直さなければ、こちらで組まれる）。
    engine
        .fonts
        .lock()
        .system
        .db_mut()
        .set_monospace_family("HayateTestSerif");
    engine
        .session(book.clone())
        .expect("開ける")
        .layout(&settings)
        .expect("組める");
    assert!(
        engine.fonts.lock().layout_workers.is_some(),
        "複数スレッドで組んだ"
    );
    let candidate = candidates(Os::HOST, Family::Monospace)[0];
    let id = {
        let mut state = engine.fonts.lock();
        let db = state.system.db_mut();
        let mut info = db.faces().next().expect("面がある").clone();
        info.families = vec![(
            candidate.to_string(),
            fontdb::Language::English_UnitedStates,
        )];
        info.post_script_name = candidate.to_string();
        // 等幅の印が無いので、総称の行き先になったときだけ選ばれる。
        info.monospaced = false;
        db.push_face_info(info)
    };
    engine
        .load_user_font_bytes(include_bytes!(
            "../../../tests/fonts/HayateTestVariable.ttf"
        ))
        .expect("読める");
    let layout = engine
        .session(book)
        .expect("開ける")
        .layout(&settings)
        .expect("組める");
    let mut glyphs = 0;
    for item in layout.pages.iter().flat_map(|page| &page.items) {
        if let DisplayItem::Glyph(glyph) = item {
            assert_eq!(glyph.font_id, crate::FontId(id));
            glyphs += 1;
        }
    }
    assert!(glyphs > 1000, "{glyphs}");
}
