//! 総称（`serif`・`monospace` など）の行き先の家族を、OS ごとに選ぶ。
//!
//! 総称ごとの候補を順に持ち、入っている最初の家族を行き先にする。候補は、その OS にほぼ必ず入っていて、
//! 既定としてよく使われている家族にする。どれも入っていなければ、行き先は変えない。
//! 行き先は字体の一覧（`fontdb::Database`）の総称の家族名として持つので、整形、SVG の中の文字、
//! 字体の環境の鍵は、同じ名前を見る。字体を足したあとは、`resolve_generic_families` を呼び直す。

use std::collections::HashSet;

use fontdb::{Database, Family};

use crate::font_order::Os;

/// 総称の種類。`Family` のうち、家族名を指すもの以外の 5 つ。
const GENERICS: [Family<'static>; 5] = [
    Family::Serif,
    Family::SansSerif,
    Family::Monospace,
    Family::Cursive,
    Family::Fantasy,
];

/// `os` で、総称 `generic` の行き先の候補（先のものから使う）。
fn candidates(os: Os, generic: Family<'_>) -> &'static [&'static str] {
    match (os, generic) {
        (Os::Windows, Family::Serif) => &["Times New Roman", "Cambria"],
        (Os::Windows, Family::SansSerif) => &["Arial", "Segoe UI"],
        (Os::Windows, Family::Monospace) => &["Consolas", "Cascadia Mono", "Courier New"],
        (Os::Windows, Family::Cursive) => &["Comic Sans MS"],
        (Os::Windows, Family::Fantasy) => &["Impact"],
        (Os::Macos, Family::Serif) => &["Times", "Times New Roman"],
        (Os::Macos, Family::SansSerif) => &["Helvetica", "Arial"],
        (Os::Macos, Family::Monospace) => &["Menlo", "Monaco", "Courier New"],
        (Os::Macos, Family::Cursive) => &["Apple Chancery", "Comic Sans MS"],
        (Os::Macos, Family::Fantasy) => &["Papyrus", "Impact"],
        (Os::Unix, Family::Serif) => &["Liberation Serif", "Noto Serif", "DejaVu Serif"],
        (Os::Unix, Family::SansSerif) => &["Open Sans", "Noto Sans", "DejaVu Sans"],
        (Os::Unix, Family::Monospace) => &["Noto Sans Mono", "DejaVu Sans Mono", "Liberation Mono"],
        _ => &[],
    }
}

/// `installed`（入っている家族の名前）にある、最初の候補。
fn choose(os: Os, generic: Family<'_>, installed: &HashSet<&str>) -> Option<&'static str> {
    candidates(os, generic)
        .iter()
        .copied()
        .find(|family| installed.contains(family))
}

/// 総称の行き先の名前（`GENERICS` の順）。
pub(super) fn current_generic_families(db: &Database) -> [String; 5] {
    GENERICS.map(|generic| db.family_name(&generic).to_string())
}

/// [`current_generic_families`] で控えた行き先に戻す。
pub(super) fn set_generic_families(db: &mut Database, names: &[String; 5]) {
    for (generic, name) in GENERICS.into_iter().zip(names) {
        set_generic_family(db, generic, name);
    }
}

fn set_generic_family(db: &mut Database, generic: Family<'_>, name: &str) {
    match generic {
        Family::Serif => db.set_serif_family(name),
        Family::SansSerif => db.set_sans_serif_family(name),
        Family::Monospace => db.set_monospace_family(name),
        Family::Cursive => db.set_cursive_family(name),
        Family::Fantasy => db.set_fantasy_family(name),
        Family::Name(_) => {}
    }
}

/// `db` に入っている家族から、総称の行き先を決め直す。候補が 1 つも無い総称は、今の名前のままにする。
/// 本の字体は、内部の家族名で入っているので、候補にならない。
pub(crate) fn resolve_generic_families(db: &mut Database, os: Os) {
    let chosen: Vec<(Family<'static>, &'static str)> = {
        let installed: HashSet<&str> = db
            .faces()
            .filter(|face| !super::is_book_face(face))
            .flat_map(|face| face.families.iter().map(|(name, _)| name.as_str()))
            .collect();
        GENERICS
            .into_iter()
            .filter_map(|generic| Some((generic, choose(os, generic, &installed)?)))
            .collect()
    };
    for (generic, family) in chosen {
        set_generic_family(db, generic, family);
    }
}

#[cfg(test)]
mod tests;
