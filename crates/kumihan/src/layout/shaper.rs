//! 文字列を cosmic-text で整形して、字形（`Glyph`）の列にする `Shaper`。

use super::{
    resolve_font_alias_entry, resolve_transform, tighten_yakumono, FamilyChoice, Glyph, GlyphDeco,
    Item, RunStyle,
};
use crate::display::DisplayEffects;
use crate::FontAlias;
use cosmic_text::{
    Attrs, Buffer, Family, FontFeatures, FontSystem, Metrics, Shaping, Style, Weight,
};
use std::collections::HashMap;
use std::sync::Arc;

/// 字体が持つ太さと、可変の字体の `wght` 軸の範囲。
type BookWeight = (u16, Option<(u16, u16)>);

pub(super) struct Shaper<'a> {
    pub(super) fs: &'a mut FontSystem,
    /// 再利用する整形バッファ。再帰呼び出し時は一時的に取り出して戻す。
    buffer: Option<Buffer>,
    /// 字体の名前（小文字）が、字体の一覧にあるか。
    installed: HashMap<String, bool>,
    /// システムや利用者の字体の面があるか。無いと、代わりの字体を探しても何も見つからない（本の字体は
    /// その本が名指ししたときしか使わない）ので、字体を決められない字は `own` で組む。
    has_other_fonts: bool,
    /// 組む本の `@font-face` の面（`has_other_fonts` が偽のときの、最後の頼み）。名指しの無い字は、
    /// 最初の面の家族の面から、要求の太さにいちばん近いものを選ぶ。
    own: Vec<FontAlias>,
    /// 本の字体の内部の家族名ごとの、字体が持つ太さと、可変の字体の `wght` 軸の範囲。
    book_weights: HashMap<String, Option<BookWeight>>,
}

impl<'a> Shaper<'a> {
    pub(super) fn new(fs: &'a mut FontSystem) -> Self {
        let has_other_fonts = fs
            .db()
            .faces()
            .any(|face| !crate::fonts::is_book_face(face));
        Self {
            fs,
            buffer: None,
            installed: HashMap::new(),
            has_other_fonts,
            own: Vec::new(),
            book_weights: HashMap::new(),
        }
    }

    /// 本の字体の面を引く太さ。cosmic-text は、名指しの面を、要求の太さが面の太さと同じか、可変の字体の軸の
    /// 範囲に入るときしか選ばないので、面が持つ太さ（可変なら要求を軸の範囲に収めた太さ）で引く。
    /// どの面を使うか（CSS の照合と、太字を任せるか）は、これより前に決めてある。
    fn book_weight(&mut self, name: &str, requested: u16) -> u16 {
        if !self.book_weights.contains_key(name) {
            let found = self
                .fs
                .db()
                .faces()
                .find(|face| {
                    crate::fonts::is_book_face(face)
                        && face.families.first().is_some_and(|(n, _)| n == name)
                })
                .map(|face| (face.id, face.weight));
            let entry = found.map(|(id, weight)| {
                let axis = crate::fonts::weight_axis_of(self.fs, id);
                let range = axis.map(|(lo, hi)| (lo.ceil() as u16, hi.floor() as u16));
                (weight.0, range)
            });
            self.book_weights.insert(name.to_string(), entry);
        }
        match self.book_weights[name] {
            Some((_, Some((lo, hi)))) if lo <= hi => requested.clamp(lo, hi),
            Some((face_weight, _)) => face_weight,
            None => requested,
        }
    }

    /// 面が、太字を出せないシステムや利用者の字体か。本の字体と、可変で軸が 700 を含む字体は、
    /// 太字を出せる。それ以外は、字体が持つ太さが 600 未満のとき。
    fn face_is_thin(&mut self, id: cosmic_text::fontdb::ID) -> bool {
        let Some(face) = self.fs.db().face(id) else {
            return false;
        };
        if crate::fonts::is_book_face(face) || face.weight.0 >= 600 {
            return false;
        }
        let covers_bold = crate::fonts::weight_axis_of(self.fs, id)
            .is_some_and(|(min, max)| min <= 700.0 && 700.0 <= max);
        !covers_bold
    }

    /// 組む本の字体のうち、最初のものの内部の家族名を渡す。
    pub(super) fn with_own_fonts(mut self, aliases: &[FontAlias]) -> Self {
        self.own = aliases.to_vec();
        self
    }

    /// 字体を決められない字を組む、本の字体の面。
    fn own_face(&self, style: &RunStyle) -> Option<FamilyChoice> {
        let first = self.own.first()?;
        let alias = resolve_font_alias_entry(&self.own, &first.family, style.weight, style.italic)
            .unwrap_or(first);
        Some(FamilyChoice::Book {
            name: alias.actual.clone(),
            weights: (alias.weight, alias.weight_max),
        })
    }

    /// 字体の名前の字体が、字体の一覧にあるか。
    fn is_installed(&mut self, name: &str) -> bool {
        let key = name.to_ascii_lowercase();
        if let Some(&known) = self.installed.get(&key) {
            return known;
        }
        let found = self.fs.db().faces().any(|face| {
            face.families
                .iter()
                .any(|(family, _)| family.eq_ignore_ascii_case(name))
        });
        self.installed.insert(key, found);
        found
    }

    /// `font-family` の先頭から見て、使える最初の字体か総称。先頭の字体が無いときは、
    /// 後ろの字体のうち、ある字体か総称（`monospace` など）を使う。どれも無ければ先頭のまま
    /// にして、あとは cosmic-text の代替に任せる。
    ///
    /// システムや利用者の字体が 1 つも無いときは、代わりの字体が見つからないので、本の最初の字体に向ける
    /// （総称の `serif` などと、見つからない名前も）。総称の `monospace` を引く道は、データベースの
    /// 等幅の面を見るので、本の等幅の字体は選ばれうる（`monospaced` の面は印の家族名があっても入る）。
    pub(super) fn usable_family(&mut self, style: &RunStyle) -> FamilyChoice {
        let chosen = self.usable_family_of(style).clone();
        if self.has_other_fonts || self.own.is_empty() {
            return chosen;
        }
        let found = match &chosen {
            FamilyChoice::Name(name) => self.is_installed(name),
            FamilyChoice::Book { .. } => true,
            _ => false,
        };
        match (self.own_face(style), found) {
            (Some(own), false) => own,
            _ => chosen,
        }
    }

    fn usable_family_of<'s>(&mut self, style: &'s RunStyle) -> &'s FamilyChoice {
        let FamilyChoice::Name(first) = &style.family else {
            return &style.family;
        };
        if self.is_installed(first) {
            return &style.family;
        }
        for candidate in &style.family_rest {
            match candidate {
                FamilyChoice::Name(name) if !self.is_installed(name) => continue,
                other => return other,
            }
        }
        &style.family
    }
}

impl Shaper<'_> {
    pub(super) fn shape(
        &mut self,
        text: &str,
        size: f32,
        vertical: bool,
        style: &RunStyle,
        base_offset: usize,
    ) -> Vec<Glyph> {
        // unicode-range: runs outside the primary face's range
        // shape with the fallback family.
        if !style.unicode_ranges.is_empty()
            && text.chars().any(|c| {
                !style
                    .unicode_ranges
                    .iter()
                    .any(|(lo, hi)| (*lo..=*hi).contains(&(c as u32)))
            })
        {
            let covered = |c: char| {
                style
                    .unicode_ranges
                    .iter()
                    .any(|(lo, hi)| (*lo..=*hi).contains(&(c as u32)))
            };
            let mut out = Vec::new();
            let mut run = String::new();
            let mut run_covered = None::<bool>;
            let mut run_offset = base_offset;
            for (offset, c) in (base_offset..).zip(text.chars()) {
                let cov = covered(c);
                if run_covered.is_some_and(|rc| rc != cov) && !run.is_empty() {
                    let mut sub = style.clone();
                    if run_covered == Some(false) {
                        sub.family = style.fallback_family.clone();
                    }
                    sub.unicode_ranges = Vec::new();
                    out.extend(self.shape(&run, size, vertical, &sub, run_offset));
                    run.clear();
                    run_offset = offset;
                }
                run_covered = Some(cov);
                run.push(c);
            }
            if !run.is_empty() {
                let mut sub = style.clone();
                if run_covered == Some(false) {
                    sub.family = style.fallback_family.clone();
                }
                sub.unicode_ranges = Vec::new();
                out.extend(self.shape(&run, size, vertical, &sub, run_offset));
            }
            return out;
        }
        // U+001C〜U+001E・U+0085・U+2028・U+2029 は、cosmic-text が段落の区切りとして扱い、
        // 区切りをはさんで左右の向きが混ざると表明に当たって落ちる。
        // 1 文字を 1 文字（空白）に置き換えるので、文字の位置は変わらない。
        const SEPARATORS: [char; 6] = [
            '\u{1c}', '\u{1d}', '\u{1e}', '\u{85}', '\u{2028}', '\u{2029}',
        ];
        let separators_replaced;
        let text = if text.contains(SEPARATORS) {
            separators_replaced = text.replace(SEPARATORS, " ");
            separators_replaced.as_str()
        } else {
            text
        };
        let mut buffer = match self.buffer.take() {
            Some(mut buf) => {
                buf.set_metrics(Metrics::new(size, size));
                buf
            }
            None => {
                // `Buffer::new` shapes an empty text with the default font, which
                // does not exist when only books' fonts are registered.
                let mut buf = Buffer::new_empty(Metrics::new(size, size));
                buf.set_size(None, None);
                buf
            }
        };
        // 本の字体の面を引く太さと、システムや利用者の字体に任せる場合。
        let chosen = self.usable_family(style);
        let mut weight = style.weight;
        // 本の字体に太字が無くてシステムや利用者の字体に任せた面と、その面の太さ。
        let mut left_to_system: Option<(FamilyChoice, u16)> = None;
        let family_name = match &chosen {
            FamilyChoice::Name(name) => Some(name.clone()),
            FamilyChoice::Book { name, weights } => {
                let matched = style
                    .weight
                    .clamp(weights.0.min(weights.1), weights.0.max(weights.1));
                if self.has_other_fonts && style.weight >= 600 && matched < 600 {
                    // 本の字体に太字が無いので、字体の無い名前にして、システムや利用者の字体の
                    // 太字に任せる。
                    left_to_system = Some((chosen.clone(), matched));
                    // 代わりの字体の探し方は、太さちょうどの面しか選ばないので、要求が 600〜900 の
                    // どれでも 700 で引き、太字の字体が太さによって別の家族にならないようにする。
                    weight = 700;
                    Some(String::new())
                } else {
                    weight = self.book_weight(name, style.weight);
                    Some(name.clone())
                }
            }
            _ => None,
        };
        let family = match (&family_name, &chosen) {
            (Some(name), _) => Family::Name(name),
            (None, FamilyChoice::Serif) => Family::Serif,
            (None, FamilyChoice::SansSerif) => Family::SansSerif,
            _ => Family::Monospace,
        };
        let mut attrs = Attrs::new()
            .family(family)
            .weight(Weight(weight))
            .style(if style.italic {
                Style::Italic
            } else {
                Style::Normal
            });
        {
            let mut features = FontFeatures::new();
            if vertical {
                features.enable(cosmic_text::FeatureTag::new(b"vert"));
            }
            for (tag, value) in &style.font_features {
                if tag.len() == 4 {
                    let mut bytes = [0u8; 4];
                    bytes.copy_from_slice(tag.as_bytes());
                    if *value == 0 {
                        features.disable(cosmic_text::FeatureTag::new(&bytes));
                    } else {
                        features.enable(cosmic_text::FeatureTag::new(&bytes));
                    }
                }
            }
            attrs = attrs.font_features(features);
        }
        if (style.font_stretch - 100.0).abs() > 0.5 {
            use cosmic_text::fontdb::Stretch;
            let stretch = match style.font_stretch {
                x if x < 62.5 => Stretch::UltraCondensed,
                x if x < 75.0 => Stretch::ExtraCondensed,
                x if x < 87.5 => Stretch::Condensed,
                x if x < 100.0 => Stretch::SemiCondensed,
                x if x < 112.5 => Stretch::Normal,
                x if x < 125.0 => Stretch::SemiExpanded,
                x if x < 150.0 => Stretch::Expanded,
                x if x < 200.0 => Stretch::ExtraExpanded,
                _ => Stretch::UltraExpanded,
            };
            attrs = attrs.stretch(stretch);
        }
        buffer.set_text(text, &attrs, Shaping::Advanced, None);
        let _ = &attrs;
        buffer.shape_until_scroll(self.fs, false);
        // Byte offset -> char index map, built once: counting
        // chars per glyph made shaping quadratic in run length.
        // ASCII のみの区間はバイト位置と文字位置が一致するため表を作らない。
        let is_ascii = text.is_ascii();
        let char_map: Vec<(usize, usize)> = if is_ascii {
            Vec::new()
        } else {
            text.char_indices()
                .enumerate()
                .map(|(ci, (byte, _))| (byte, ci))
                .collect()
        };
        let char_at = |byte: usize| -> usize {
            if is_ascii {
                byte
            } else {
                match char_map.binary_search_by_key(&byte, |&(b, _)| b) {
                    Ok(i) => char_map[i].1,
                    Err(i) => i,
                }
            }
        };
        let effects = DisplayEffects {
            shadow: style.text_shadow.clone(),
            transform: resolve_transform(&style.transform_fns, style.transform_origin, size, size),
            clip: style.clip.clone(),
            filter: style.filter.clone(),
            mask: style.mask.clone(),
            ..DisplayEffects::default()
        }
        .into_arc();
        // 区間の字形は、まれな装飾を 1 つの `GlyphDeco` で共有する（全部が既定なら作らない）。
        let deco = GlyphDeco {
            link: style.link.clone(),
            emphasis: None,
            emphasis_under: false,
            underline: style.underline,
            overline: style.overline,
            line_through: style.line_through,
            background: style.background,
            decoration_style: style.decoration_style,
            decoration_color: style.decoration_color,
            decoration_thickness: style.decoration_thickness,
            baseline_shift: style.baseline_shift,
        };
        let deco: Option<Arc<GlyphDeco>> = (!deco.is_default()).then(|| Arc::new(deco));
        // Glyph ranges are byte offsets within their own buffer line (the
        // text is cut at every newline), not within `text`. Rebase them
        // before indexing `text`, and snap to character boundaries so a
        // range from the shaper can never split a character.
        let mut line_starts = Vec::with_capacity(buffer.lines.len());
        let mut line_start = 0usize;
        for line in &buffer.lines {
            line_starts.push(line_start);
            line_start += line.text().len() + line.ending().as_str().len();
        }
        let mut glyphs = Vec::with_capacity(if is_ascii { text.len() } else { char_map.len() });
        for run in buffer.layout_runs() {
            let line_base = line_starts.get(run.line_i).copied().unwrap_or(0);
            for g in run.glyphs {
                let start = text.floor_char_boundary((line_base + g.start).min(text.len()));
                let end = text
                    .ceil_char_boundary((line_base + g.end).min(text.len()))
                    .max(start);
                let ch = text[start..end].chars().next().unwrap_or('\u{fffd}');
                glyphs.push(Glyph {
                    char_offset: u32::try_from(base_offset + char_at(start)).unwrap_or(u32::MAX),
                    char_len: u16::try_from((char_at(end) - char_at(start)).max(1))
                        .unwrap_or(u16::MAX),
                    font_id: g.font_id,
                    glyph_id: g.glyph_id,
                    font_size: g.font_size,
                    weight: g.font_weight,
                    flags: g.cache_key_flags,
                    advance: if g.w > 0.0 { g.w } else { size },
                    color: style.color,
                    deco: deco.clone(),
                    ch,
                    annotation: style.annotation,
                    turned: false,
                    effects: effects.clone(),
                    z_index: style.z_index,
                });
            }
        }
        self.buffer = Some(buffer);
        // 太字をシステムや利用者の字体に任せたとき、任せた先に太字が無い（選ばれた面の太さが 600 未満）か、
        // その字体に無い字は、本の字体にあればその字で組む（本の字体は、代わりの字体の探し方からは
        // 使えないので、ここで本の字体を引き直す）。
        if let Some((book, matched)) = left_to_system {
            let mut book_style = style.clone();
            book_style.family = book;
            book_style.weight = matched;
            book_style.unicode_ranges = Vec::new();
            // 一続きの組み直しは、圏点も付けるので、`emphasis` は元のまま。字ごとの引き直しは字だけ。
            let mut again_style = book_style.clone();
            book_style.emphasis = false;
            let mut thin_faces: HashMap<cosmic_text::fontdb::ID, bool> = HashMap::new();
            let mut is_thin = |this: &mut Self, g: &Glyph| -> bool {
                if g.ch.is_whitespace() || g.glyph_id == 0 {
                    return false;
                }
                *thin_faces
                    .entry(g.font_id)
                    .or_insert_with(|| this.face_is_thin(g.font_id))
            };
            let thin_flags: Vec<bool> = glyphs.iter().map(|g| is_thin(self, g)).collect();
            let visible = glyphs.iter().filter(|g| !g.ch.is_whitespace()).count();
            if visible > 0 && thin_flags.iter().filter(|t| **t).count() == visible {
                // どの字も、太字の無い面で組まれた。本の字体で組み直して、字がすべて有ればそれを使う。
                again_style.emphasis = style.emphasis;
                let again = self.shape(text, size, vertical, &again_style, base_offset);
                if again
                    .iter()
                    .all(|g| g.glyph_id != 0 || g.ch.is_whitespace())
                {
                    return again;
                }
            }
            // まとまり（基底の字と結合文字、合字など、同じ文字の位置から始まる字形）ごとに、本の字体で
            // 引き直す。2 つ目以降の字形は、まとまりの組み直しの結果で置き換え、基底の字では置き換えない。
            let mut i = 0;
            while i < glyphs.len() {
                let offset = glyphs[i].char_offset;
                let mut j = i + 1;
                while j < glyphs.len() && glyphs[j].char_offset == offset {
                    j += 1;
                }
                let needs = !glyphs[i].ch.is_whitespace()
                    && (i..j).any(|k| glyphs[k].glyph_id == 0 || thin_flags[k]);
                if needs {
                    let len = glyphs[i..j].iter().map(|g| g.char_len).max().unwrap_or(1);
                    let first = (offset as usize).saturating_sub(base_offset);
                    let cluster: String = text.chars().skip(first).take(len as usize).collect();
                    let found = self.shape(&cluster, size, vertical, &book_style, 0);
                    if found.len() == j - i {
                        for (g, found) in glyphs[i..j].iter_mut().zip(&found) {
                            if found.glyph_id != 0 {
                                g.font_id = found.font_id;
                                g.glyph_id = found.glyph_id;
                                g.flags = found.flags;
                                g.weight = found.weight;
                                g.advance = found.advance;
                            }
                        }
                    }
                }
                i = j;
            }
        }
        if vertical
            && glyphs
                .iter()
                .any(|g| matches!(g.ch, '\u{201c}' | '\u{201d}'))
        {
            self.vertical_double_quotes(&mut glyphs, size, style);
        }
        // Missing glyphs (.notdef) would render as blank gaps;
        // substitute U+FFFD so the reader sees something is there.
        // Fallback itself is cosmic-text/fontdb's job: symbols and
        // monochrome emoji come from system fallback fonts, colour
        // emoji fonts render as silhouettes through the mask path.
        if text != "\u{fffd}"
            && glyphs
                .iter()
                .any(|g| g.glyph_id == 0 && !g.ch.is_whitespace())
        {
            let mut mark_style = style.clone();
            mark_style.emphasis = false;
            if let Some(replacement) = self
                .shape("\u{fffd}", size, vertical, &mark_style, 0)
                .into_iter()
                .next()
                .filter(|g| g.glyph_id != 0)
            {
                for g in &mut glyphs {
                    if g.glyph_id == 0 && !g.ch.is_whitespace() {
                        g.font_id = replacement.font_id;
                        g.glyph_id = replacement.glyph_id;
                        if g.advance <= 0.0 {
                            g.advance = replacement.advance;
                        }
                    }
                }
            }
        }
        // Soft hyphens are break opportunities, not glyphs: the
        // horizontal path splits on them before shaping and
        // inserts Item::Hyphen markers; anywhere else (vertical
        // runs, ruby) they must not occupy a cell or draw.
        glyphs.retain(|g| g.ch != '\u{00ad}');
        if style.spacing_trim {
            tighten_yakumono(&mut glyphs);
        }
        if style.letter_spacing != 0.0 {
            for g in &mut glyphs {
                g.advance = (g.advance + style.letter_spacing).max(1.0);
            }
        }
        if style.word_spacing != 0.0 {
            for g in &mut glyphs {
                if g.ch == ' ' {
                    g.advance = (g.advance + style.word_spacing).max(1.0);
                }
            }
        }
        if style.emphasis {
            let mut mark_style = style.clone();
            mark_style.emphasis = false;
            mark_style.link = None;
            mark_style.underline = false;
            mark_style.overline = false;
            mark_style.line_through = false;
            mark_style.background = None;
            let mark_text = style.emphasis_mark.as_deref().unwrap_or("・");
            if let Some(mut mark) = self
                .shape(mark_text, size * 0.5, vertical, &mark_style, 0)
                .into_iter()
                .next()
            {
                mark.annotation = true;
                if let Some(color) = style.emphasis_color {
                    mark.color = color;
                }
                // 圏点は空白と約物（句読点・かっこなど）以外の字形にだけ付ける。印を足した装飾を 1 つだけ作り、
                // 空白以外の字形で共有する（空白の字形は元の装飾のまま）。
                let with_mark = Arc::new(GlyphDeco {
                    emphasis: Some(Box::new(mark)),
                    emphasis_under: style.emphasis_under,
                    ..deco.as_deref().cloned().unwrap_or_default()
                });
                for g in &mut glyphs {
                    if !g.ch.is_whitespace() && !is_yakumono(g.ch) {
                        g.deco = Some(with_mark.clone());
                    }
                }
            }
        }
        glyphs
    }

    /// 字体が `ch` に当てる字形の番号（`vert` などの置き換えより前の、文字表の字形）。
    fn cmap_glyph(&mut self, font_id: cosmic_text::fontdb::ID, ch: char) -> Option<u16> {
        crate::fonts::cmap_glyph_of(self.fs, font_id, ch)
    }

    /// 縦組みの `“”` の字形を決める。字体が縦用の字形（`vert` による置き換え）を持てばそのまま立て、
    /// 持たなければ `〝〟`（U+301D・U+301F）の縦用の字形に替えて立て、それも無ければ `turned` を立てて
    /// 横倒しにする。字の位置の番号と `ch`（本文の字）は元の `“”` のままにする。
    fn vertical_double_quotes(&mut self, glyphs: &mut [Glyph], size: f32, style: &RunStyle) {
        for g in glyphs.iter_mut() {
            let substitute = match g.ch {
                '\u{201c}' => '\u{301d}',
                '\u{201d}' => '\u{301f}',
                _ => continue,
            };
            if g.glyph_id == 0 {
                continue;
            }
            if self.cmap_glyph(g.font_id, g.ch) != Some(g.glyph_id) {
                // 字体の `vert` が、縦用の字形に置き換えた。
                continue;
            }
            let mut mark_style = style.clone();
            mark_style.emphasis = false;
            mark_style.link = None;
            mark_style.unicode_ranges = Vec::new();
            let mut buf = [0u8; 4];
            let found = self
                .shape(substitute.encode_utf8(&mut buf), size, true, &mark_style, 0)
                .into_iter()
                .next()
                .filter(|f| {
                    f.glyph_id != 0
                        && f.font_id == g.font_id
                        && self.cmap_glyph(f.font_id, substitute) != Some(f.glyph_id)
                });
            match found {
                Some(f) => {
                    g.glyph_id = f.glyph_id;
                    g.flags = f.flags;
                    g.advance = f.advance;
                }
                None => g.turned = true,
            }
        }
    }

    /// Shape a 縦中横 run, shrinking the font if it exceeds the cell.
    pub(super) fn shape_tcy(
        &mut self,
        text: &str,
        size: f32,
        style: &RunStyle,
        base_offset: usize,
    ) -> Item {
        let mut glyphs = self.shape(text, size, false, style, base_offset);
        let total: f32 = glyphs.iter().map(|g| g.advance).sum();
        if let Some(fitted) = tcy_fitted_size(size, total) {
            glyphs = self.shape(text, fitted, false, style, base_offset);
        }
        Item::Tcy { glyphs, cell: size }
    }
}

/// 縦中横が 1 マスに収まらないときに縮めて組み直す大きさ。縮めるほどの幅でない、または求めた大きさが
/// 0・無限・非数になる（字形の幅が無限になる字体）ときは `None` で、組み直さない。大きさ 0 で組むと
/// cosmic-text が異常終了する。
fn tcy_fitted_size(size: f32, total: f32) -> Option<f32> {
    // 非数との比べは偽になるので、`total` が非数でも組み直さない。
    let fitted = (total > size).then(|| size * size / total)?;
    fitted.is_normal().then_some(fitted)
}

/// JIS X 4051 の約物か。圏点（傍点）は約物には付けない。
///
/// 約物の分類のうち、始め括弧類・終わり括弧類・ハイフン類・区切り約物・中点類・句点類・読点類と、
/// 分離禁止の字（ダッシュ・三点リーダー・二点リーダー）を約物とする。全角の字のほか、欧文の
/// 同じ働きの字（`( ) [ ] { } " ' - , . : ; ! ?` など）も含める。
/// 前置・後置の省略記号（`¥`・`％`・`°` など）、長音符（`ー`）、繰り返し記号（`々`・`ゝ`）は、
/// 約物ではなく文字として扱うので含めない。
pub(super) fn is_yakumono(c: char) -> bool {
    matches!(
        c,
        // 始め括弧類
        '(' | '[' | '{' | '‘' | '“' | '（' | '［' | '｛' | '〔' | '〈' | '《' | '「' | '『' | '【'
            | '〖' | '〘' | '〝' | '｟' | '«' | '‹'
            // 終わり括弧類
            | ')' | ']' | '}' | '’' | '”' | '）' | '］' | '｝' | '〕' | '〉' | '》' | '」' | '』'
            | '】' | '〗' | '〙' | '〟' | '｠' | '»' | '›'
            // 引用符（上下で同じ字）
            | '"' | '\''
            // ハイフン類
            | '-' | '‐' | '‑' | '‒' | '–' | '゠' | '〜' | '～'
            // 区切り約物
            | '!' | '?' | '！' | '？' | '‼' | '⁇' | '⁈' | '⁉'
            // 中点類
            | '・' | '･' | ':' | ';' | '：' | '；'
            // 句点類
            | '。' | '．' | '｡' | '.'
            // 読点類
            | '、' | '，' | '､' | ','
            // 分離禁止の字（ダッシュ・リーダー）
            | '—' | '―' | '…' | '‥'
    )
}

#[cfg(test)]
mod tcy_fitted_size_tests {
    use super::tcy_fitted_size;

    #[test]
    fn a_width_that_fits_is_not_shaped_again() {
        assert_eq!(tcy_fitted_size(20.0, 20.0), None);
        assert_eq!(tcy_fitted_size(20.0, 10.0), None);
        assert_eq!(tcy_fitted_size(20.0, f32::NAN), None);
    }

    #[test]
    fn a_wide_run_is_shrunk_into_the_cell() {
        assert_eq!(tcy_fitted_size(20.0, 40.0), Some(10.0));
    }

    #[test]
    fn a_width_that_gives_a_size_of_zero_is_not_shaped_again() {
        // 幅が無限なら縮めた大きさは 0 になり、0 では組めない。
        assert_eq!(tcy_fitted_size(21.0, f32::INFINITY), None);
        assert_eq!(tcy_fitted_size(1e-30, 1.0), None);
    }
}
