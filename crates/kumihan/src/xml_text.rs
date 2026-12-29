//! XML の字を読む。quick-xml は、要素の字を `Text`・`GeneralRef`（文字参照）・`CData` に
//! 分けて返すので、要素の終わりまで [`XmlText::push`] でつないでから値を決める。

use std::collections::HashMap;

use quick_xml::events::{BytesStart, Event};

/// 文書の中で宣言する実体の数の上限（SVG の実体と同じ値）。
const MAX_ENTITIES: usize = 1_000;
/// 1 つの文書で、宣言した実体を展開する量の上限（SVG の実体と同じ値）。
const MAX_ENTITY_BYTES: usize = 32 * 1024 * 1024;
/// 実体の値の中の参照を辿る深さの上限。
const MAX_ENTITY_DEPTH: u32 = 16;

/// 展開がこの量を超えるたびに、取り消しを見る。
const CANCEL_STEP: usize = 1024 * 1024;

/// 1 つの XML 文書の字を読む。文書型宣言の実体を覚えるので、文書ごとに作る。
#[derive(Default)]
pub(crate) struct XmlText {
    declared: HashMap<String, String>,
    /// 宣言した実体を展開した量。
    spent: usize,
    /// 値を後で切る長さ。これより長い分は持たない。`None` は全部持つ。
    limit: Option<usize>,
    /// 宣言の名前の終わりを探して見た字の数。
    #[cfg(test)]
    name_steps: usize,
}

/// `&#…;` の `#` より後ろが指す字。数でないか、字の無い番号は `None`。
/// タブ・改行・復帰のほかの制御の字は、置き換えの字にする。
pub(crate) fn character_reference(number: &str) -> Option<char> {
    let (digits, radix) = match number.strip_prefix(['x', 'X']) {
        Some(hex) => (hex, 16),
        None => (number, 10),
    };
    // 符号を付けた形は数として読まない。
    let code = digits
        .chars()
        .all(|c| c.is_digit(radix))
        .then(|| u32::from_str_radix(digits, radix).ok())
        .flatten();
    let found = code.and_then(char::from_u32)?;
    let control = found.is_control() && !matches!(found, '\t' | '\n' | '\r');
    Some(if control { '\u{fffd}' } else { found })
}

impl XmlText {
    /// 値を `limit` byte に切る使い手の物。それより長い字は、切る位置が変わらない分だけ持つ。
    pub(crate) fn capped(limit: usize) -> Self {
        XmlText {
            limit: Some(limit),
            ..Self::default()
        }
    }

    /// `out` が上限を超えて伸びたら、切る位置より後ろを落とす。後ろに空白でない字があった
    /// ことは、1 字の `x` で残すので、前後の空白を落として長さを見る使い手の答えは変わらない。
    fn cap(&self, out: &mut String) {
        let Some(limit) = self.limit else {
            return;
        };
        if out.len() <= limit + 16 {
            return;
        }
        let spaces = out.len() - out.trim_start().len();
        out.drain(..spaces);
        if out.len() <= limit + 16 {
            return;
        }
        let keep = out.floor_char_boundary(limit + 8);
        let more = out[keep..].chars().any(|c| !c.is_whitespace());
        out.truncate(keep);
        if more {
            out.push('x');
        }
    }

    /// `event` が字なら `out` の後ろに足して `true`。文書型宣言は、実体を覚えて `false`。
    pub(crate) fn push(&mut self, out: &mut String, event: &Event<'_>) -> bool {
        match event {
            Event::Text(text) => out.push_str(text),
            Event::CData(data) => out.push_str(data),
            Event::GeneralRef(name) => self.reference(out, name, 0),
            Event::DocType(doctype) => {
                self.declare(doctype);
                return false;
            }
            _ => return false,
        }
        self.cap(out);
        true
    }

    /// 属性の値を、文字参照を解いて返す。
    pub(crate) fn attr(&mut self, element: &BytesStart<'_>, name: &str) -> Option<String> {
        let value = crate::book::attr(element, name)?;
        Some(self.decoded(value))
    }

    /// [`decoded`](Self::decoded) を、値の長さの上限を掛けずに。id のように、切ると別の物になる値に使う。
    pub(crate) fn decoded_whole(&mut self, value: String) -> String {
        let limit = self.limit.take();
        let out = self.decoded(value);
        self.limit = limit;
        out
    }

    /// 属性の値の文字参照を解く。
    pub(crate) fn decoded(&mut self, value: String) -> String {
        if !value.contains('&') {
            return value;
        }
        let mut out = String::with_capacity(value.len());
        self.decode(&mut out, &value, 0);
        out
    }

    /// `text` の中の `&名前;` を解いて `out` に足す。
    fn decode(&mut self, out: &mut String, text: &str, depth: u32) {
        let mut rest = text;
        while let Some(at) = rest.find('&') {
            out.push_str(&rest[..at]);
            let after = &rest[at + 1..];
            // 名前に `&` や空白は入らないので、そこまでで `;` を探すのをやめる。
            match after.find(|c: char| c == ';' || c == '&' || c.is_whitespace()) {
                Some(end) if after.as_bytes()[end] == b';' => {
                    self.reference(out, &after[..end], depth);
                    self.cap(out);
                    rest = &after[end + 1..];
                }
                _ => {
                    out.push('&');
                    rest = after;
                }
            }
        }
        out.push_str(rest);
    }

    /// `&name;` の指す字を `out` に足す。解けない名前は、書いてあるとおりに残す。
    fn reference(&mut self, out: &mut String, name: &str, depth: u32) {
        if let Some(number) = name.strip_prefix('#') {
            if let Some(found) = character_reference(number) {
                out.push(found);
                return;
            }
        } else if let Some(found) = quick_xml::escape::resolve_xml_entity(name) {
            out.push_str(found);
            return;
        } else if let Some(value) = self.declared.get(name) {
            // 中身の無い実体を重ねて指されても量が増えるように、名前の長さも数える。
            let cost = value.len() + name.len();
            if depth < MAX_ENTITY_DEPTH && self.spent + cost <= MAX_ENTITY_BYTES {
                let step = self.spent / CANCEL_STEP;
                self.spent += cost;
                // 取り消されたら、残りを使い切ったことにして、それより後を展開しない。
                if self.spent / CANCEL_STEP != step && crate::cancel::is_cancelled() {
                    self.spent = MAX_ENTITY_BYTES;
                    return;
                }
                let value = value.clone();
                self.decode(out, &value, depth + 1);
                return;
            }
        } else if let Some(found) = quick_xml::escape::resolve_html5_entity(name) {
            out.push_str(found);
            return;
        }
        out.push('&');
        out.push_str(name);
        out.push(';');
    }

    /// 文書型宣言の中の `<!ENTITY 名前 "値">` を覚える。外のファイルを指す宣言と、
    /// 引数実体は読まない。同じ名前は、先の宣言が効く。値の中の文字参照は、宣言の時ではなく
    /// 使う時に 1 度だけ解く（XML より解く回数が少ない）。
    fn declare(&mut self, doctype: &str) {
        let mut rest = doctype;
        while let Some(at) = rest.find('<') {
            rest = &rest[at..];
            if let Some(comment) = rest.strip_prefix("<!--") {
                rest = comment.find("-->").map_or("", |end| &comment[end + 3..]);
                continue;
            }
            let Some(declaration) = rest.strip_prefix("<!ENTITY") else {
                rest = &rest[1..];
                continue;
            };
            rest = declaration;
            let declaration = declaration.trim_start();
            // 名前に `<` と `>` は入らないので、次の宣言より先は見ない。
            let end = declaration.find(|c: char| c.is_whitespace() || c == '<' || c == '>');
            #[cfg(test)]
            {
                self.name_steps += end.unwrap_or(declaration.len());
            }
            let Some(end) = end.filter(|&end| declaration[end..].starts_with(char::is_whitespace))
            else {
                continue;
            };
            let (name, value) = declaration.split_at(end);
            let value = value.trim_start();
            let Some(quote @ ('"' | '\'')) = value.chars().next() else {
                continue;
            };
            let Some((value, after)) = value[1..].split_once(quote) else {
                break;
            };
            rest = after;
            if name != "%" && self.declared.len() < MAX_ENTITIES {
                self.declared
                    .entry(name.to_string())
                    .or_insert_with(|| value.to_string());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(xml: &str) -> String {
        let mut reader = quick_xml::Reader::from_str(xml);
        let mut text = XmlText::default();
        let mut out = String::new();
        loop {
            let event = reader.read_event().unwrap();
            if let Event::Eof = event {
                return out;
            }
            text.push(&mut out, &event);
        }
    }

    #[test]
    fn references_and_cdata_are_joined_with_the_text() {
        assert_eq!(
            read("<a>Tom &amp; Jerry &#39;s &#x3042;&hellip;<![CDATA[ <b>&amp; ]]>&lt;</a>"),
            "Tom & Jerry 's あ… <b>&amp; <"
        );
    }

    #[test]
    fn an_unknown_name_is_left_as_written() {
        assert_eq!(read("<a>x&nosuch;y&#xZZ;</a>"), "x&nosuch;y&#xZZ;");
    }

    #[test]
    fn entities_of_the_document_type_are_expanded() {
        let xml = "<!DOCTYPE a [ <!-- <!ENTITY no \"no\"> --> <!ENTITY pub \"A &amp; B &co;\">\n\
                   <!ENTITY co 'Co.'> <!ENTITY % p \"x\"> <!ENTITY out SYSTEM \"file\"> \
                   <!ENTITY co \"later\"> ]><a>&pub; &no; &out;</a>";
        assert_eq!(read(xml), "A & B Co. &no; &out;");
    }

    #[test]
    fn a_declaration_without_spaces_is_scanned_once() {
        let inside = "<!ENTITY".repeat(20_000) + &">".repeat(20_000);
        let xml = format!("<!DOCTYPE a [ {inside} ]><a/>");
        let mut reader = quick_xml::Reader::from_str(&xml);
        let mut text = XmlText::default();
        let mut seen = false;
        loop {
            match reader.read_event().unwrap() {
                Event::Eof => break,
                event => {
                    seen |= matches!(event, Event::DocType(_));
                    text.push(&mut String::new(), &event);
                }
            }
        }
        assert!(seen);
        assert!(text.name_steps <= xml.len(), "{}", text.name_steps);
    }

    #[test]
    fn numbers_that_are_controls_or_signed_are_not_taken_as_they_are() {
        assert_eq!(
            read("<a>&#0;|&#x1F;|&#x85;|&#9;&#10;&#13;|&#+65;|&#x+41;</a>"),
            "\u{fffd}|\u{fffd}|\u{fffd}|\t\n\r|&#+65;|&#x+41;"
        );
    }

    #[test]
    fn a_name_past_the_limits_is_left_as_written() {
        // 深さ 16 まで辿って、その先の参照は残る。
        let mut deep = String::new();
        for i in 0..20 {
            deep += &format!("<!ENTITY e{i} \"&e{};\">", i + 1);
        }
        deep += "<!ENTITY e20 \"end\">";
        assert_eq!(read(&format!("<!DOCTYPE a [ {deep} ]><a>&e0;</a>")), "&e16;");

        // 1,000 個より後の宣言は覚えない。
        let many: String = (0..1_001)
            .map(|i| format!("<!ENTITY m{i} \"y\">"))
            .collect();
        let xml = format!("<!DOCTYPE a [ {many} ]><a>&m999;&m1000;</a>");
        assert_eq!(read(&xml), "y&m1000;");

        // 展開の量が尽きた後の参照は残る。
        let big = "z".repeat(MAX_ENTITY_BYTES / 2 + 1);
        let xml = format!("<!DOCTYPE a [ <!ENTITY big \"{big}\"> ]><a>&big;&big;</a>");
        let out = read(&xml);
        assert!(out.ends_with("&big;") && out.len() == big.len() + 5);
    }

    #[test]
    fn a_cancelled_opening_stops_the_expansion() {
        let chunk = "z".repeat(CANCEL_STEP / 4);
        let xml = format!(
            "<!DOCTYPE a [ <!ENTITY c \"{chunk}\"> ]><a>{}</a>",
            "&c;".repeat(20)
        );
        let token = crate::CancelToken::new();
        token.cancel();
        let _watch = crate::cancel::watch(Some(&token));
        assert!(read(&xml).len() < 2 * CANCEL_STEP);
    }

    #[test]
    fn a_capped_value_is_cut_where_the_whole_one_would_be() {
        let limit = 100;
        let long = "字".repeat(200);
        let blank = " ".repeat(300);
        for value in [
            long.clone(),
            format!("{blank}{long}{blank}"),
            format!("a{blank}b"),
            format!("short{blank}"),
        ] {
            let mut full = value.trim().to_string();
            crate::book::truncate_to_char_boundary(&mut full, limit);
            let xml = format!("<a>{value}</a>");
            let mut reader = quick_xml::Reader::from_str(&xml);
            let mut text = XmlText::capped(limit);
            let mut out = String::new();
            loop {
                match reader.read_event().unwrap() {
                    Event::Eof => break,
                    event => {
                        text.push(&mut out, &event);
                    }
                }
            }
            assert!(out.len() <= limit + 16 || out.trim().len() <= limit);
            let trimmed = out.trim();
            assert_eq!(trimmed.len() > limit, value.trim().len() > limit);
            let mut cut = trimmed.to_string();
            crate::book::truncate_to_char_boundary(&mut cut, limit);
            assert_eq!(cut, full);
        }
    }

    #[test]
    fn entities_that_refer_to_each_other_stop_at_the_budget() {
        let wide = "&b;".repeat(100);
        let xml =
            format!("<!DOCTYPE a [ <!ENTITY a \"{wide}\"> <!ENTITY b \"&a;\"> ]><a>&a;</a>");
        assert!(read(&xml).len() < MAX_ENTITY_BYTES);
    }
}
