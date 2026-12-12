//! The colour type used across the public API.

/// An sRGB colour with 8 bits per channel, **not** premultiplied by alpha.
///
/// `a` is the opacity: `0` is fully transparent and `255` is opaque. A
/// colour with `a` below 255 is blended over what is under it. Convert
/// from and to `[r, g, b, a]` with `From`.
///
/// ```
/// use hayate_kumihan::Color;
///
/// let red = Color::rgb(255, 0, 0);
/// assert_eq!(red, Color::from([255, 0, 0, 255]));
/// assert_eq!(<[u8; 4]>::from(red), [255, 0, 0, 255]);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[allow(
    clippy::exhaustive_structs,
    reason = "a colour is always these four channels"
)]
pub struct Color {
    /// Red.
    pub r: u8,
    /// Green.
    pub g: u8,
    /// Blue.
    pub b: u8,
    /// Opacity: 0 is transparent, 255 is opaque.
    pub a: u8,
}

impl Color {
    /// Opaque black.
    pub const BLACK: Color = Color::rgb(0, 0, 0);
    /// Opaque white.
    pub const WHITE: Color = Color::rgb(255, 255, 255);
    /// Fully transparent (black with `a` of 0).
    pub const TRANSPARENT: Color = Color::rgba(0, 0, 0, 0);

    /// A colour from its four channels.
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    /// An opaque colour (`a` is 255).
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    /// The channels as `[r, g, b, a]`.
    pub const fn to_array(self) -> [u8; 4] {
        [self.r, self.g, self.b, self.a]
    }
}

impl From<[u8; 4]> for Color {
    fn from([r, g, b, a]: [u8; 4]) -> Self {
        Self { r, g, b, a }
    }
}

impl From<Color> for [u8; 4] {
    fn from(color: Color) -> Self {
        color.to_array()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_to_and_from_an_array() {
        let color = Color::rgba(1, 2, 3, 4);
        assert_eq!(color.to_array(), [1, 2, 3, 4]);
        assert_eq!(Color::from([1, 2, 3, 4]), color);
        assert_eq!(<[u8; 4]>::from(color), [1, 2, 3, 4]);
        assert_eq!(Color::rgb(9, 8, 7).a, 255);
        assert_eq!(Color::default(), Color::TRANSPARENT);
    }

    #[test]
    fn is_as_small_as_the_array_it_replaces() {
        assert_eq!(std::mem::size_of::<Color>(), 4);
        assert_eq!(std::mem::align_of::<Color>(), 1);
    }
}
