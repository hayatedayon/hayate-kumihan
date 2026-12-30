//! 要素の名前などの短い文字列と、それを 1 つの確保に集める表。

use std::collections::HashSet;
use std::sync::Arc;

/// 要素の名前・`class`・`id`・リンク先などの短い文字列。`Arc<str>` を持ち、複製は参照の数を 1 つ増やすだけ。
/// 章の読みは、同じ名前（タグ・class）を 1 つの確保に集めて共有する（`Interner`）。
/// `Option<Tag>` は、欄が無いこと（`None`）と、空の値（`Some("")`）を分けて 16 バイトで持つ。
#[derive(Clone)]
pub struct Tag(Arc<str>);

fn empty_tag() -> Arc<str> {
    static EMPTY: std::sync::LazyLock<Arc<str>> = std::sync::LazyLock::new(|| Arc::from(""));
    EMPTY.clone()
}

impl Default for Tag {
    fn default() -> Self {
        Tag(empty_tag())
    }
}

impl Tag {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<&str> for Tag {
    fn from(s: &str) -> Self {
        if s.is_empty() {
            Tag(empty_tag())
        } else {
            Tag(Arc::from(s))
        }
    }
}

impl From<String> for Tag {
    fn from(s: String) -> Self {
        Tag::from(s.as_str())
    }
}

impl From<&String> for Tag {
    fn from(s: &String) -> Self {
        Tag::from(s.as_str())
    }
}

impl std::ops::Deref for Tag {
    type Target = str;
    fn deref(&self) -> &str {
        self.as_str()
    }
}

impl std::borrow::Borrow<str> for Tag {
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

impl AsRef<str> for Tag {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl std::fmt::Debug for Tag {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(self.as_str(), f)
    }
}

impl std::fmt::Display for Tag {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl PartialEq for Tag {
    fn eq(&self, other: &Self) -> bool {
        self.as_str() == other.as_str()
    }
}

impl Eq for Tag {}

impl std::hash::Hash for Tag {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.as_str().hash(state);
    }
}

impl PartialEq<str> for Tag {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for Tag {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

impl PartialEq<String> for Tag {
    fn eq(&self, other: &String) -> bool {
        self.as_str() == other.as_str()
    }
}

/// 同じ文字列を 1 つの確保に集める表。タグ名と class は何万個の要素が同じ値を持つので、行ごとに確保しない。
/// 集める文字列の数と長さに上限があり（超えたら、その文字列は集めずに確保する）、表自身は大きくならない。
#[derive(Default)]
pub(crate) struct Interner {
    /// 本の文字列が鍵なので、種を持つ。
    set: HashSet<Tag, foldhash::fast::RandomState>,
}

impl Interner {
    const MAX_ENTRIES: usize = 1 << 16;
    const MAX_LEN: usize = 128;

    pub(crate) fn tag(&mut self, s: &str) -> Tag {
        if s.is_empty() {
            return Tag::default();
        }
        if s.len() > Self::MAX_LEN {
            return Tag::from(s);
        }
        if let Some(t) = self.set.get(s) {
            return t.clone();
        }
        let t = Tag::from(s);
        if self.set.len() < Self::MAX_ENTRIES {
            self.set.insert(t.clone());
        }
        t
    }

    pub(crate) fn opt<S: AsRef<str>>(&mut self, s: Option<S>) -> Option<Tag> {
        s.map(|s| self.tag(s.as_ref()))
    }
}
