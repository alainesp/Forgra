use std::ops::{BitOr, BitOrAssign};

use super::ColorValue;

#[allow(dead_code)] // Wave 1/2 presentation consumers adopt full semantic tone set.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum SemanticTone {
    #[default]
    Default,
    Muted,
    Accent,
    Success,
    Warning,
    Error,
    Renamed,
    Skipped,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct TextModifiers(u8);

#[allow(dead_code)] // Wave 1/2 consumers compose all six text modifiers.
impl TextModifiers {
    pub(crate) const EMPTY: Self = Self(0);
    pub(crate) const BOLD: Self = Self(1 << 0);
    pub(crate) const DIM: Self = Self(1 << 1);
    pub(crate) const ITALIC: Self = Self(1 << 2);
    pub(crate) const UNDERLINED: Self = Self(1 << 3);
    pub(crate) const REVERSED: Self = Self(1 << 4);
    pub(crate) const CROSSED_OUT: Self = Self(1 << 5);

    pub(crate) const fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub(crate) const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    pub(crate) const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub(crate) fn insert(&mut self, other: Self) {
        self.0 |= other.0;
    }

    pub(crate) fn remove(&mut self, other: Self) {
        self.0 &= !other.0;
    }

    pub(crate) const fn bits(self) -> u8 {
        self.0
    }
}

impl BitOr for TextModifiers {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        self.union(rhs)
    }
}

impl BitOrAssign for TextModifiers {
    fn bitor_assign(&mut self, rhs: Self) {
        self.insert(rhs);
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TextStyle {
    pub(crate) fg: Option<ColorValue>,
    pub(crate) bg: Option<ColorValue>,
    pub(crate) modifiers: TextModifiers,
}

#[allow(dead_code)] // Wave 1/2 presentation builders compose styles using these methods.
impl TextStyle {
    pub(crate) const fn new() -> Self {
        Self {
            fg: None,
            bg: None,
            modifiers: TextModifiers::EMPTY,
        }
    }

    pub(crate) const fn is_default(self) -> bool {
        self.fg.is_none() && self.bg.is_none() && self.modifiers.is_empty()
    }

    pub(crate) const fn fg(mut self, color: ColorValue) -> Self {
        self.fg = Some(color);
        self
    }

    pub(crate) const fn bg(mut self, color: ColorValue) -> Self {
        self.bg = Some(color);
        self
    }

    pub(crate) const fn add_modifier(mut self, modifier: TextModifiers) -> Self {
        self.modifiers = self.modifiers.union(modifier);
        self
    }

    pub(crate) fn remove_modifier(mut self, modifier: TextModifiers) -> Self {
        self.modifiers.remove(modifier);
        self
    }

    pub(crate) const fn bold(self) -> Self {
        self.add_modifier(TextModifiers::BOLD)
    }

    pub(crate) const fn dim(self) -> Self {
        self.add_modifier(TextModifiers::DIM)
    }

    pub(crate) const fn italic(self) -> Self {
        self.add_modifier(TextModifiers::ITALIC)
    }

    pub(crate) const fn underlined(self) -> Self {
        self.add_modifier(TextModifiers::UNDERLINED)
    }

    pub(crate) const fn reversed(self) -> Self {
        self.add_modifier(TextModifiers::REVERSED)
    }

    pub(crate) const fn crossed_out(self) -> Self {
        self.add_modifier(TextModifiers::CROSSED_OUT)
    }

    pub(crate) const fn patch(self, other: Self) -> Self {
        Self {
            fg: match other.fg {
                Some(color) => Some(color),
                None => self.fg,
            },
            bg: match other.bg {
                Some(color) => Some(color),
                None => self.bg,
            },
            modifiers: self.modifiers.union(other.modifiers),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_modifiers_bitmask_operations_cover_all_six_flags() {
        let all_flags = [
            TextModifiers::BOLD,
            TextModifiers::DIM,
            TextModifiers::ITALIC,
            TextModifiers::UNDERLINED,
            TextModifiers::REVERSED,
            TextModifiers::CROSSED_OUT,
        ];

        assert!(TextModifiers::EMPTY.is_empty());
        assert_eq!(TextModifiers::default(), TextModifiers::EMPTY);
        assert_eq!(TextModifiers::EMPTY.bits(), 0);

        let mut combined = TextModifiers::EMPTY;
        for (idx, flag) in all_flags.into_iter().enumerate() {
            assert!(!flag.is_empty());
            assert_eq!(flag.bits(), 1 << idx);
            assert!(!combined.contains(flag));
            combined |= flag;
            assert!(combined.contains(flag));
        }

        let via_bitor = TextModifiers::BOLD
            | TextModifiers::DIM
            | TextModifiers::ITALIC
            | TextModifiers::UNDERLINED
            | TextModifiers::REVERSED
            | TextModifiers::CROSSED_OUT;
        assert_eq!(combined, via_bitor);
        assert_eq!(combined.bits(), 0b0011_1111);
        assert!(combined.contains(TextModifiers::BOLD | TextModifiers::ITALIC));
        assert!(combined.contains(TextModifiers::EMPTY));

        combined.remove(TextModifiers::DIM | TextModifiers::REVERSED);
        assert!(!combined.contains(TextModifiers::DIM));
        assert!(!combined.contains(TextModifiers::REVERSED));
        assert!(combined.contains(TextModifiers::BOLD));
        assert!(combined.contains(TextModifiers::CROSSED_OUT));

        combined.insert(TextModifiers::DIM);
        assert!(combined.contains(TextModifiers::DIM));
    }

    #[test]
    fn text_style_builders_and_patch_precedence() {
        let empty = TextStyle::new();
        assert!(empty.is_default());
        assert_eq!(empty, TextStyle::default());

        let styled = TextStyle::new()
            .fg(ColorValue::Cyan)
            .bg(ColorValue::Rgb(16, 16, 16))
            .bold()
            .dim()
            .italic()
            .underlined()
            .reversed()
            .crossed_out();
        assert!(!styled.is_default());
        assert_eq!(styled.fg, Some(ColorValue::Cyan));
        assert_eq!(styled.bg, Some(ColorValue::Rgb(16, 16, 16)));
        assert_eq!(styled.modifiers.bits(), 0b0011_1111);

        let without_italic = styled.remove_modifier(TextModifiers::ITALIC);
        assert!(!without_italic.modifiers.contains(TextModifiers::ITALIC));
        assert!(without_italic.modifiers.contains(TextModifiers::BOLD));

        let base = TextStyle::new()
            .fg(ColorValue::Gray)
            .bg(ColorValue::Black)
            .bold();
        let overlay = TextStyle::new().fg(ColorValue::Yellow).underlined();
        let patched = base.patch(overlay);
        assert_eq!(patched.fg, Some(ColorValue::Yellow));
        assert_eq!(patched.bg, Some(ColorValue::Black));
        assert_eq!(
            patched.modifiers,
            TextModifiers::BOLD | TextModifiers::UNDERLINED
        );

        let bg_only_overlay = TextStyle::new().bg(ColorValue::Blue);
        let patched_bg = base.patch(bg_only_overlay);
        assert_eq!(patched_bg.fg, Some(ColorValue::Gray));
        assert_eq!(patched_bg.bg, Some(ColorValue::Blue));
        assert_eq!(patched_bg.modifiers, TextModifiers::BOLD);
    }
}
