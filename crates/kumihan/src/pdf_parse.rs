//! PDF の値を、予算から引きながら解く小さい解析。読み方は lopdf 0.48 の
//! `parser` に合わせ、結果は [`lopdf::Object`] で返す。値は作る前に、配列や字の列が
//! 伸びるときの山（古い枠と新しい枠で中身の 3 倍まで）で予算から引くので、解く間の
//! 確保は予算を超えない。なめた字の量も、解けたかどうかによらず別の予算から引く。

use lopdf::{Dictionary, Object, Stream, StringFormat};

/// lopdf が読む値の入れ子の深さ。
const MAX_DEPTH: usize = 100;
/// lopdf が読む、文字列の中の丸括弧の入れ子の深さ。
const MAX_BRACKET: usize = 100;
/// 取り消しを確かめる間隔（なめたバイト数）。解析をまたいで数える。
const CHECK_EVERY: usize = 64 * 1024;
/// 解析 1 回ごとになめた量から引く分。すぐ失敗する解析にも値段を付ける。
const PARSE_COST: usize = 64;

/// 値 1 つの分。倍々で伸びる配列の枠 3 つ分。
const VALUE: usize = 3 * size_of::<Object>();
/// 配列 1 つの分。最初に取る要素 4 個分の確保。
const ARRAY: usize = 480;
/// 辞書 1 つの分と、項目 1 つの分。
const DICTIONARY: usize = 400;
const ENTRY: usize = 320;

/// 値を解けなかった理由。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Failure {
    /// lopdf も値として読めない字（途中で切れた字、入れ子が深すぎる字を含む）。
    Syntax,
    /// 解いた値が予算に入らない。
    Held,
    /// なめた字が予算を超えた。
    Scanned,
    /// 取り消された。
    Cancelled,
}

type Parsed<T> = Result<T, Failure>;

/// 解析の予算。引きながら使う。
pub(crate) struct Budget {
    /// 解いた値に使える残りのバイト数。
    pub(crate) held: usize,
    /// なめてよい残りのバイト数。
    pub(crate) scanned: usize,
    /// 前に取り消しを確かめてからなめたバイト数。
    pub(crate) unchecked: usize,
}

struct Parser<'a, 'b> {
    bytes: &'a [u8],
    at: usize,
    budget: &'b mut Budget,
}

fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | 0 | 0x0c)
}

fn is_regular(byte: u8) -> bool {
    !is_space(byte) && !b"()<>[]{}/%".contains(&byte)
}

fn hex(byte: u8) -> Option<u8> {
    char::from(byte)
        .to_digit(16)
        .and_then(|value| u8::try_from(value).ok())
}

impl<'a> Parser<'a, '_> {
    fn rest(&self) -> &'a [u8] {
        self.bytes.get(self.at..).unwrap_or_default()
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.at).copied()
    }

    /// `n` バイトをなめた分を引き、間隔ごとに取り消しを確かめる。
    fn spend(&mut self, n: usize) -> Parsed<()> {
        self.budget.scanned = self.budget.scanned.checked_sub(n).ok_or(Failure::Scanned)?;
        self.budget.unchecked = self.budget.unchecked.saturating_add(n);
        if self.budget.unchecked >= CHECK_EVERY {
            self.budget.unchecked = 0;
            crate::cancel::check().map_err(|_| Failure::Cancelled)?;
        }
        Ok(())
    }

    /// `n` バイト進む。
    fn advance(&mut self, n: usize) -> Parsed<()> {
        self.spend(n)?;
        self.at += n;
        Ok(())
    }

    fn charge(&mut self, n: usize) -> Parsed<()> {
        self.budget.held = self.budget.held.checked_sub(n).ok_or(Failure::Held)?;
        Ok(())
    }

    fn take(&mut self, tag: &[u8]) -> Parsed<bool> {
        let found = self.rest().starts_with(tag);
        if found {
            self.advance(tag.len())?;
        }
        Ok(found)
    }

    fn expect(&mut self, tag: &[u8]) -> Parsed<()> {
        match self.take(tag)? {
            true => Ok(()),
            false => Err(Failure::Syntax),
        }
    }

    /// 行の終わりを 1 つ読む。
    fn eol(&mut self) -> Parsed<bool> {
        Ok(self.take(b"\r\n")? || self.take(b"\n")? || self.take(b"\r")?)
    }

    /// 空白とコメント。行の終わりの無いコメントは、読まずに残す。
    fn space(&mut self) -> Parsed<()> {
        loop {
            let blanks = self.rest().iter().take_while(|&&b| is_space(b)).count();
            if blanks > 0 {
                self.advance(blanks)?;
                continue;
            }
            if self.peek() != Some(b'%') {
                return Ok(());
            }
            let rest = self.rest();
            match rest.iter().position(|&b| matches!(b, b'\r' | b'\n')) {
                Some(end) => {
                    let end = end + 1 + usize::from(rest[end..].starts_with(b"\r\n"));
                    self.advance(end)?;
                }
                // 進まないが、終わりまで探した分は引く。
                None => return self.spend(rest.len()),
            }
        }
    }

    fn digits(&mut self) -> Parsed<&'a [u8]> {
        let rest = self.rest();
        let n = rest.iter().take_while(|b| b.is_ascii_digit()).count();
        self.advance(n)?;
        Ok(&rest[..n])
    }

    fn unsigned(&mut self) -> Parsed<Option<u64>> {
        let digits = self.digits()?;
        if digits.is_empty() {
            return Ok(None);
        }
        Ok(digits.iter().try_fold(0u64, |value, &digit| {
            value.checked_mul(10)?.checked_add(u64::from(digit - b'0'))
        }))
    }

    /// `12 0` のような番号と世代。
    fn id(&mut self) -> Parsed<Option<(u32, u16)>> {
        let Some(number) = self.unsigned()?.and_then(|n| u32::try_from(n).ok()) else {
            return Ok(None);
        };
        self.space()?;
        let Some(generation) = self.unsigned()?.and_then(|n| u16::try_from(n).ok()) else {
            return Ok(None);
        };
        self.space()?;
        Ok(Some((number, generation)))
    }

    /// 参照、実数、整数のどれか。
    fn number(&mut self) -> Parsed<Object> {
        let start = self.at;
        if self.peek().is_some_and(|b| b.is_ascii_digit()) {
            if let Some(id) = self.id()? {
                if self.take(b"R")? {
                    return Ok(Object::Reference(id));
                }
            }
            self.at = start;
        }
        let negative = self.peek() == Some(b'-');
        if matches!(self.peek(), Some(b'+' | b'-')) {
            self.advance(1)?;
        }
        let digits = self.digits()?;
        let real = if digits.is_empty() {
            if !(self.peek() == Some(b'.')
                && self.bytes.get(self.at + 1).is_some_and(u8::is_ascii_digit))
            {
                return Err(Failure::Syntax);
            }
            self.advance(1)?;
            true
        } else {
            self.take(b".")?
        };
        if real {
            // 小数の中のマイナスは、lopdf と同じく読み飛ばす。
            let tail = self
                .rest()
                .iter()
                .take_while(|&&b| b == b'-' || b.is_ascii_digit())
                .count();
            self.advance(tail)?;
            let text = &self.bytes[start..self.at];
            self.charge(text.len())?;
            let kept: String = text
                .iter()
                .enumerate()
                .filter(|&(i, &b)| i == 0 || b != b'-')
                .map(|(_, &b)| char::from(b))
                .collect();
            return kept.parse().map(Object::Real).map_err(|_| Failure::Syntax);
        }
        let magnitude = digits.iter().try_fold(0u64, |value, &digit| {
            value.checked_mul(10)?.checked_add(u64::from(digit - b'0'))
        });
        magnitude
            .and_then(|magnitude| match negative {
                true => 0i64.checked_sub_unsigned(magnitude),
                false => i64::try_from(magnitude).ok(),
            })
            .map(Object::Integer)
            .ok_or(Failure::Syntax)
    }

    fn push(&mut self, out: &mut Vec<u8>, bytes: &[u8]) -> Parsed<()> {
        self.charge(3 * bytes.len())?;
        out.extend_from_slice(bytes);
        Ok(())
    }

    fn name(&mut self) -> Parsed<Vec<u8>> {
        self.expect(b"/")?;
        let mut name = Vec::new();
        loop {
            let rest = self.rest();
            let run = rest
                .iter()
                .position(|&b| b == b'#' || !is_regular(b))
                .unwrap_or(rest.len());
            self.advance(run)?;
            self.push(&mut name, &rest[..run])?;
            // `#` と 16 進 2 字は 1 バイト。ほかの `#` で名前は終わる。
            let escaped = match self.rest() {
                [b'#', high, low, ..] => hex(*high).zip(hex(*low)),
                _ => None,
            };
            let Some((high, low)) = escaped else {
                return Ok(name);
            };
            self.advance(3)?;
            self.push(&mut name, &[high << 4 | low])?;
        }
    }

    /// `(` の次から、対の `)` まで。
    fn literal(&mut self) -> Parsed<Vec<u8>> {
        self.expect(b"(")?;
        let mut out = Vec::new();
        let mut depth = 0usize;
        loop {
            let rest = self.rest();
            let Some(run) = rest.iter().position(|b| b"()\\\r\n".contains(b)) else {
                self.spend(rest.len())?;
                return Err(Failure::Syntax);
            };
            self.advance(run)?;
            self.push(&mut out, &rest[..run])?;
            if self.take(b"(")? {
                depth += 1;
                if depth > MAX_BRACKET {
                    return Err(Failure::Syntax);
                }
                self.push(&mut out, b"(")?;
            } else if self.take(b")")? {
                if depth == 0 {
                    return Ok(out);
                }
                depth -= 1;
                self.push(&mut out, b")")?;
            } else if self.eol()? {
                self.push(&mut out, b"\n")?;
            } else {
                self.expect(b"\\")?;
                self.escape(&mut out)?;
            }
        }
    }

    fn escape(&mut self, out: &mut Vec<u8>) -> Parsed<()> {
        let digits = self
            .rest()
            .iter()
            .take(3)
            .take_while(|b| matches!(b, b'0'..=b'7'))
            .count();
        if digits > 0 {
            let value = self.rest()[..digits]
                .iter()
                .fold(0u16, |value, &digit| value * 8 + u16::from(digit - b'0'));
            self.advance(digits)?;
            // 8 ビットに入らない分は捨てる。
            return self.push(out, &[value.to_le_bytes()[0]]);
        }
        if self.eol()? {
            return Ok(());
        }
        let byte = self.peek().ok_or(Failure::Syntax)?;
        self.advance(1)?;
        let byte = match byte {
            b'n' => b'\n',
            b'r' => b'\r',
            b't' => b'\t',
            b'b' => 0x08,
            b'f' => 0x0c,
            other => other,
        };
        self.push(out, &[byte])
    }

    /// `<` の次から `>` まで。16 進の字でない字があれば `None`。
    fn hexadecimal(&mut self) -> Parsed<Option<Vec<u8>>> {
        let start = self.at;
        self.expect(b"<")?;
        let mut out = Vec::new();
        let mut half = false;
        loop {
            let blanks = self.rest().iter().take_while(|&&b| is_space(b)).count();
            self.advance(blanks)?;
            let Some(digit) = self.peek().and_then(hex) else {
                break;
            };
            self.advance(1)?;
            match out.last_mut() {
                Some(last) if half => *last |= digit,
                _ => self.push(&mut out, &[digit << 4])?,
            }
            half = !half;
        }
        if self.take(b">")? {
            return Ok(Some(out));
        }
        self.at = start;
        Ok(None)
    }

    /// 値 1 つ。`depth` は、この値を含めて入れてよい深さ。
    fn value(&mut self, depth: usize) -> Parsed<Object> {
        self.charge(VALUE)?;
        match self.peek() {
            Some(b'n') => self.expect(b"null").map(|()| Object::Null),
            Some(b't') => self.expect(b"true").map(|()| Object::Boolean(true)),
            Some(b'f') => self.expect(b"false").map(|()| Object::Boolean(false)),
            Some(b'0'..=b'9' | b'+' | b'-' | b'.') => self.number(),
            Some(b'/') => self.name().map(Object::Name),
            Some(b'(') => self.literal().map(Object::string_literal),
            Some(b'<') => match self.hexadecimal()? {
                Some(bytes) => Ok(Object::String(bytes, StringFormat::Hexadecimal)),
                None => self.dictionary(depth).map(Object::Dictionary),
            },
            Some(b'[') => self.array(depth).map(Object::Array),
            _ => Err(Failure::Syntax),
        }
    }

    /// 配列や辞書の中の値 1 つと、後ろの空白。
    fn inner(&mut self, depth: usize) -> Parsed<Object> {
        let depth = depth.checked_sub(1).ok_or(Failure::Syntax)?;
        let value = self.value(depth)?;
        self.space()?;
        Ok(value)
    }

    fn array(&mut self, depth: usize) -> Parsed<Vec<Object>> {
        self.charge(ARRAY)?;
        self.expect(b"[")?;
        self.space()?;
        let mut items = Vec::new();
        while !self.take(b"]")? {
            items.push(self.inner(depth)?);
        }
        Ok(items)
    }

    fn dictionary(&mut self, depth: usize) -> Parsed<Dictionary> {
        self.charge(DICTIONARY)?;
        self.expect(b"<<")?;
        self.space()?;
        let mut dictionary = Dictionary::new();
        while !self.take(b">>")? {
            self.charge(ENTRY)?;
            let key = self.name()?;
            self.space()?;
            let value = self.inner(depth)?;
            dictionary.set(key, value);
        }
        Ok(dictionary)
    }

    /// `N G obj` で始まる物。ストリームは、長さがじかに書かれた物だけを読む。
    fn indirect(&mut self) -> Parsed<Indirect> {
        self.spend(PARSE_COST)?;
        self.space()?;
        let id = self.id()?.ok_or(Failure::Syntax)?;
        self.expect(b"obj")?;
        self.space()?;
        if !self.rest().starts_with(b"<<") {
            let object = self.value(MAX_DEPTH)?;
            // 数や名前は、途中で切れていても値になる。後ろに `endobj` があれば全部ある。
            let whole = matches!(object, Object::Array(_) | Object::String(..)) || {
                self.space()?;
                self.rest().starts_with(b"endobj")
            };
            return Ok(Indirect { id, object, whole });
        }
        self.charge(VALUE)?;
        let dictionary = self.dictionary(MAX_DEPTH)?;
        let after = self.at;
        self.space()?;
        let word = self.take(b"stream")?;
        let stream = word && {
            let blanks = self
                .rest()
                .iter()
                .take_while(|&&b| matches!(b, b' ' | b'\t'))
                .count();
            self.advance(blanks)?;
            self.eol()?
        };
        if !stream {
            // 続く字が切れていると、ストリームの頭かどうか分からない。`stream` の 6 字が
            // そろう長さがあれば分かり、`endobj` の無いファイルでも値は決まる。
            let whole = !word && self.rest().len() >= b"stream".len();
            self.at = after;
            return Ok(Indirect {
                id,
                object: Object::Dictionary(dictionary),
                whole,
            });
        }
        let length = dictionary
            .get(b"Length")
            .and_then(Object::as_i64)
            .ok()
            .and_then(|length| usize::try_from(length).ok())
            .ok_or(Failure::Syntax)?;
        let data = self.rest().get(..length).ok_or(Failure::Syntax)?;
        self.charge(length)?;
        self.advance(length)?;
        self.eol()?;
        self.expect(b"endstream")?;
        Ok(Indirect {
            id,
            object: Object::Stream(Stream::new(dictionary, data.to_vec())),
            whole: true,
        })
    }
}

/// `N G obj` で始まる物。
pub(crate) struct Indirect {
    pub(crate) id: (u32, u16),
    pub(crate) object: Object,
    /// `bytes` の後ろに続きがあっても、値は変わらない。
    pub(crate) whole: bool,
}

/// `bytes` の頭の物。後ろの字は読まない。
pub(crate) fn indirect(bytes: &[u8], budget: &mut Budget) -> Parsed<Indirect> {
    Parser {
        bytes,
        at: 0,
        budget,
    }
    .indirect()
}

/// `bytes` の頭の値 1 つ。空白とコメントの後から読む。
pub(crate) fn direct(bytes: &[u8], budget: &mut Budget) -> Parsed<Object> {
    let mut parser = Parser {
        bytes,
        at: 0,
        budget,
    };
    parser.spend(PARSE_COST)?;
    parser.space()?;
    parser.value(MAX_DEPTH - 1)
}

#[cfg(test)]
mod tests {
    use lopdf::{Document, Object};

    use super::{direct, indirect, Budget, Failure};

    fn roomy() -> Budget {
        Budget {
            held: usize::MAX,
            scanned: usize::MAX,
            unchecked: 0,
        }
    }

    /// lopdf が `text` を 1 番の物として読んだ値。
    fn by_lopdf(text: &[u8]) -> Option<Object> {
        let mut file = b"%PDF-1.7\n".to_vec();
        let mut offsets = Vec::new();
        for body in [
            &b"1 0 obj\n<</Type/Catalog/Pages 2 0 R>>\nendobj\n"[..],
            b"2 0 obj\n<</Type/Pages/Kids[]/Count 0>>\nendobj\n",
        ] {
            offsets.push(file.len());
            file.extend_from_slice(body);
        }
        offsets.push(file.len());
        file.extend_from_slice(b"3 0 obj\n");
        file.extend_from_slice(text);
        file.extend_from_slice(b"\nendobj\n");
        let at = file.len();
        let mut table = "xref\n0 4\n0000000000 65535 f \n".to_string();
        for offset in offsets {
            table += &format!("{offset:010} 00000 n \n");
        }
        table += &format!("trailer\n<</Size 4/Root 1 0 R>>\nstartxref\n{at}\n%%EOF\n");
        file.extend_from_slice(table.as_bytes());
        // `get_object` は参照の先をたどるので、表から引く。
        Document::load_mem(&file)
            .ok()?
            .objects
            .get(&(3, 0))
            .cloned()
    }

    fn mine(text: &[u8]) -> Option<Object> {
        let mut body = b"3 0 obj\n".to_vec();
        body.extend_from_slice(text);
        body.extend_from_slice(b"\nendobj\n");
        indirect(&body, &mut roomy()).ok().map(|found| found.object)
    }

    fn same(text: &[u8]) {
        assert_eq!(
            mine(text),
            by_lopdf(text),
            "{}",
            String::from_utf8_lossy(text)
        );
    }

    #[test]
    fn values_are_read_as_lopdf_reads_them() {
        for text in [
            &b"[-1-1.1.1+2 nullnulltruefalse]"[..],
            b"[1 0 R 2 3 4 0 R 5 0 6]",
            b"[4294967296 0 R 1 65536 R]",
            b"[9223372036854775808]",
            b"[-9223372036854775808 9223372036854775807]",
            b"[0.00-4142502 1. .5 -.5 +3.]",
            b"<</A/B#20C/D#/E 1>>",
            b"<</A 1/A 2/B[<<>>]>>",
            b"(a\\(b\\)c (nested (twice)) \\101\\0\\7777 \\n\\r\\t\\b\\f\\q \\\r\nz\r\ny\rx)",
            b"<48 65 6C6C 6F>",
            b"<123>",
            b"<>",
            b"[%comment\r1%another\n 2]",
            b"<<%c\n/K%c\n<</L(m)>>>>",
            b"[\x00\x0c1]",
            b"[1\x0b2]",
            b"[1 2",
            b"<</A>>",
            b"abc",
            b"[1 abc]",
            b"<</Length 3>>\nstream\nabc\nendstream",
            b"<</Length 3>> stream \r\nabcendstream",
            b"12 junk",
        ] {
            same(text);
        }
        for depth in [50, 98, 99, 100, 101, 102] {
            same(format!("{}1{}", "[".repeat(depth), "]".repeat(depth)).as_bytes());
            same(format!("{}{}", "(".repeat(depth), ")".repeat(depth)).as_bytes());
        }
    }

    /// くじの並び。同じ種はいつも同じ並びになる。
    #[test]
    fn random_runs_of_tokens_are_read_as_lopdf_reads_them() {
        const TOKENS: [&str; 34] = [
            "[", "]", "<<", ">>", "/a", "/B#41", "/", "#", "1", "0", "R", "-", "+", ".", "null",
            "true", "false", "(", ")", "\\", "<", ">", "4f", " ", "\n", "\r", "%c\n", "x",
            "12 0 R", "3.5", "(s)", "<41>", "[1]", "<</k 1>>",
        ];
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        let mut read = 0;
        for _ in 0..6000 {
            let inside: String = (0..next(9)).map(|_| TOKENS[next(TOKENS.len())]).collect();
            let text = match next(3) {
                0 => format!("[{inside}]"),
                1 => format!("<</v {inside}>>"),
                _ => inside,
            };
            // 物の終わりの語に掛かる並びは、lopdf の回復の読みになる。
            if text.is_empty() || text.matches('(').count() != text.matches(')').count() {
                continue;
            }
            let found = mine(text.as_bytes());
            read += usize::from(found.is_some());
            let expected = by_lopdf(text.as_bytes());
            if expected.is_some() || found.is_some() {
                assert_eq!(found, expected, "{text:?}");
            }
        }
        assert!(read > 500, "only {read} were values");
    }

    /// 辞書の後ろに `endobj` が無くても、`stream` でないと分かる長さがあれば、続きで
    /// 値は変わらない。
    #[test]
    fn a_dictionary_without_endobj_is_whole_once_it_cannot_be_a_stream() {
        for (rest, whole) in [
            ("endobj", true),
            ("2 0 obj", true),
            ("str", false),
            ("", false),
            ("stream", false),
        ] {
            let bytes = format!("1 0 obj\n<</A 1>>\n{rest}");
            let found = indirect(bytes.as_bytes(), &mut roomy()).unwrap();
            assert_eq!(found.whole, whole, "{rest:?}");
        }
    }

    #[test]
    fn a_value_over_a_budget_is_not_made() {
        for text in [
            "[".to_string() + &"-1".repeat(100_000) + "]",
            "[".to_string() + &"null".repeat(100_000) + "]",
            "[".to_string() + &"[]".repeat(100_000) + "]",
            "(".to_string() + &"a".repeat(1_000_000) + ")",
        ] {
            let mut budget = Budget {
                held: 1 << 20,
                scanned: usize::MAX,
                unchecked: 0,
            };
            assert_eq!(direct(text.as_bytes(), &mut budget), Err(Failure::Held));
        }
        // 空白やコメントも、なめた量に数える。
        let text = format!("[{}]", " %\n".repeat(100_000));
        let mut budget = Budget {
            held: usize::MAX,
            scanned: 1000,
            unchecked: 0,
        };
        assert_eq!(direct(text.as_bytes(), &mut budget), Err(Failure::Scanned));
    }
}
