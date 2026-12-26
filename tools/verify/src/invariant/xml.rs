//! 合成の本の XHTML を字句に分ける（整った XML だけを読む。壊れた入力は扱わない）。

use std::ops::Range;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Attr {
    pub name: String,
    /// 名前の先頭から、閉じる引用符の後まで。
    pub span: Range<usize>,
    /// 引用符の中。
    pub value: Range<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Kind {
    Start {
        name: String,
        attrs: Vec<Attr>,
        empty: bool,
    },
    End {
        name: String,
    },
    Text,
    /// 注釈・処理命令・文書型の宣言・CDATA。
    Other,
}

#[derive(Debug, Clone)]
pub(crate) struct Token {
    pub kind: Kind,
    pub range: Range<usize>,
    /// 外側の要素の開始の字句の番号（外から内の順）。
    pub ancestors: Vec<usize>,
    /// 開始の字句なら、対の終了の字句の後ろ（空の要素は自分の後ろ）。ほかは字句の後ろ。
    pub end: usize,
}

pub(crate) fn tokens(source: &str) -> Vec<Token> {
    let mut out: Vec<Token> = Vec::new();
    let mut open: Vec<usize> = Vec::new();
    let mut at = 0;
    while at < source.len() {
        let rest = &source[at..];
        let (kind, len) = if let Some(body) = rest.strip_prefix("<!--") {
            (Kind::Other, 4 + body.find("-->").expect("注釈の終わり") + 3)
        } else if let Some(body) = rest.strip_prefix("<![CDATA[") {
            (
                Kind::Other,
                9 + body.find("]]>").expect("CDATA の終わり") + 3,
            )
        } else if rest.starts_with("<?") {
            (Kind::Other, rest.find("?>").expect("処理命令の終わり") + 2)
        } else if rest.starts_with("<!") {
            (Kind::Other, rest.find('>').expect("宣言の終わり") + 1)
        } else if let Some(body) = rest.strip_prefix("</") {
            let close = body.find('>').expect("タグの終わり");
            let name = body[..close].trim().to_string();
            (Kind::End { name }, 2 + close + 1)
        } else if rest.starts_with('<') {
            start_tag(source, at)
        } else {
            (Kind::Text, rest.find('<').unwrap_or(rest.len()))
        };
        let index = out.len();
        if let Kind::End { .. } = kind {
            let start = open.pop().expect("開いた要素がある");
            out[start].end = at + len;
        }
        out.push(Token {
            kind: kind.clone(),
            range: at..at + len,
            ancestors: open.clone(),
            end: at + len,
        });
        if let Kind::Start { empty: false, .. } = kind {
            open.push(index);
        }
        at += len;
    }
    out
}

fn start_tag(source: &str, at: usize) -> (Kind, usize) {
    let bytes = source.as_bytes();
    let space = |b: u8| matches!(b, b' ' | b'\t' | b'\r' | b'\n');
    let stop = |b: u8| space(b) || matches!(b, b'/' | b'>' | b'=');
    let mut i = at + 1;
    let start = i;
    while !stop(bytes[i]) {
        i += 1;
    }
    let name = source[start..i].to_string();
    let mut attrs = Vec::new();
    loop {
        while space(bytes[i]) {
            i += 1;
        }
        match bytes[i] {
            b'>' => {
                let kind = Kind::Start {
                    name,
                    attrs,
                    empty: false,
                };
                return (kind, i + 1 - at);
            }
            b'/' => {
                let kind = Kind::Start {
                    name,
                    attrs,
                    empty: true,
                };
                return (kind, i + 2 - at);
            }
            _ => {
                let from = i;
                while !stop(bytes[i]) {
                    i += 1;
                }
                let attr = source[from..i].to_string();
                while bytes[i] != b'"' && bytes[i] != b'\'' {
                    i += 1;
                }
                let quote = bytes[i];
                let value = i + 1;
                i = value;
                while bytes[i] != quote {
                    i += 1;
                }
                attrs.push(Attr {
                    name: attr,
                    span: from..i + 1,
                    value: value..i,
                });
                i += 1;
            }
        }
    }
}

/// 字句の外側と自身の要素の名前。
pub(crate) fn path<'a>(all: &'a [Token], token: &Token) -> Vec<&'a str> {
    token
        .ancestors
        .iter()
        .map(|&i| match &all[i].kind {
            Kind::Start { name, .. } => name.as_str(),
            _ => "",
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_text_and_comments_are_told_apart() {
        let source = "<?xml version=\"1.0\"?><a b='1' c=\"x>y\"><!-- <z> --><br/>字</a>";
        let all = tokens(source);
        assert_eq!(all.len(), 6);
        let Kind::Start { name, attrs, empty } = &all[1].kind else {
            panic!("{:?}", all[1]);
        };
        assert_eq!((name.as_str(), *empty, attrs.len()), ("a", false, 2));
        assert_eq!(&source[attrs[1].value.clone()], "x>y");
        assert_eq!(all[1].end, source.len());
        assert_eq!(all[4].kind, Kind::Text);
        assert_eq!(path(&all, &all[4]), ["a"]);
    }
}
