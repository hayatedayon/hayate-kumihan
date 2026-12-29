//! 字形（`Glyph`）の小さな印。

use super::Kept;

/// 字形の小さな印。`Glyph` を大きくしないように 2 バイトにまとめる。
#[derive(Clone, Copy, Default)]
pub(super) struct GlyphMarks(u16);

impl GlyphMarks {
    /// 本文でこの字形の直後がソフトハイフンで、`hyphens: none` なのでそこでは折り返さない。
    const BEFORE_SOFT_HYPHEN: u16 = 1;
    const KEPT_SPACE: u16 = 2;
    const TAB: u16 = 4;
    /// ルビの親の字と読みで、組の始まる字形。
    const PAIR_START: u16 = 8;
    /// ルビの親の字で、読みの無い組の始まる字形。
    const UNREAD_PAIR: u16 = 16;
    /// 描かない親の字。読みだけを次の行へ続けるとき、読みを置く高さのために残す。
    const NOT_DRAWN: u16 = 32;
    /// ルビの読み、圏点、行末に足すハイフンなど、本文でない字。
    const ANNOTATION: u16 = 256;
    /// 縦組みで 90 度回して描くと、字形を引く所で決めた字（ダッシュ、縦用の字形を持たない
    /// リーダーと `“”`）。
    const TURNED: u16 = 512;
    /// 直前の字形との間で行を折り返さない（`word_joins`）。
    const JOINED: u16 = 1024;

    pub(super) fn annotation(self) -> bool {
        self.0 & Self::ANNOTATION != 0
    }

    pub(super) fn set_annotation(&mut self, on: bool) {
        self.set(Self::ANNOTATION, on);
    }

    /// 読みの字なら印を立てた値。
    pub(super) fn with_annotation(mut self, on: bool) -> Self {
        self.set_annotation(on);
        self
    }

    /// 回して描く字なら印を立てた値（試験の字形を作るのに使う）。
    #[cfg(test)]
    pub(super) fn with_turned(mut self, on: bool) -> Self {
        self.set_turned(on);
        self
    }

    /// 前とつなぐ字なら印を立てた値（試験の字形を作るのに使う）。
    #[cfg(test)]
    pub(super) fn with_joined(mut self, on: bool) -> Self {
        self.set_joined(on);
        self
    }

    pub(super) fn turned(self) -> bool {
        self.0 & Self::TURNED != 0
    }

    pub(super) fn set_turned(&mut self, on: bool) {
        self.set(Self::TURNED, on);
    }

    pub(super) fn joined(self) -> bool {
        self.0 & Self::JOINED != 0
    }

    pub(super) fn set_joined(&mut self, on: bool) {
        self.set(Self::JOINED, on);
    }

    fn set(&mut self, mark: u16, on: bool) {
        if on {
            self.0 |= mark;
        } else {
            self.0 &= !mark;
        }
    }

    /// 描かない親の字の印。読みの字か、回して描くかは、元の字のまま。
    pub(super) fn not_drawn_stand(self) -> Self {
        Self(self.0 & (Self::ANNOTATION | Self::TURNED) | Self::NOT_DRAWN)
    }

    pub(super) fn before_soft_hyphen(self) -> bool {
        self.0 & Self::BEFORE_SOFT_HYPHEN != 0
    }

    pub(super) fn pair_start(self) -> bool {
        self.0 & Self::PAIR_START != 0
    }

    pub(super) fn set_pair_start(&mut self) {
        self.0 |= Self::PAIR_START;
    }

    pub(super) fn unread_pair(self) -> bool {
        self.0 & Self::UNREAD_PAIR != 0
    }

    pub(super) fn set_unread_pair(&mut self) {
        self.0 |= Self::UNREAD_PAIR;
    }

    pub(super) fn not_drawn(self) -> bool {
        self.0 & Self::NOT_DRAWN != 0
    }

    /// 組の始まりと、読みの無い組の印を消す。
    pub(super) fn clear_pair(&mut self) {
        self.0 &= !(Self::PAIR_START | Self::UNREAD_PAIR);
    }

    /// 組の頭の印を、前に足した字 `first` へ移す。
    pub(super) fn move_pair_marks(&mut self, first: &mut Self) {
        let marks = Self::PAIR_START | Self::UNREAD_PAIR;
        first.0 |= self.0 & marks;
        self.0 &= !marks;
    }

    pub(super) fn set_before_soft_hyphen(&mut self) {
        self.0 |= Self::BEFORE_SOFT_HYPHEN;
    }

    pub(super) fn kept(self) -> Kept {
        if self.0 & Self::TAB != 0 {
            Kept::Tab
        } else if self.0 & Self::KEPT_SPACE != 0 {
            Kept::Space
        } else {
            Kept::No
        }
    }

    pub(super) fn set_kept(&mut self, kept: Kept) {
        self.0 &= !(Self::KEPT_SPACE | Self::TAB);
        self.0 |= match kept {
            Kept::No => 0,
            Kept::Space => Self::KEPT_SPACE,
            Kept::Tab => Self::TAB,
        };
    }
}

/// 立っている印の名前を並べる（箱の木の道との突き合わせは、この形で比べる）。
#[cfg(test)]
impl std::fmt::Debug for GlyphMarks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names = [
            (Self::BEFORE_SOFT_HYPHEN, "BEFORE_SOFT_HYPHEN"),
            (Self::KEPT_SPACE, "KEPT_SPACE"),
            (Self::TAB, "TAB"),
            (Self::PAIR_START, "PAIR_START"),
            (Self::UNREAD_PAIR, "UNREAD_PAIR"),
            (Self::NOT_DRAWN, "NOT_DRAWN"),
            (Self::ANNOTATION, "ANNOTATION"),
            (Self::TURNED, "TURNED"),
            (Self::JOINED, "JOINED"),
        ];
        let mut set = f.debug_set();
        for (mark, name) in names {
            if self.0 & mark != 0 {
                set.entry(&format_args!("{name}"));
            }
        }
        set.finish()
    }
}
