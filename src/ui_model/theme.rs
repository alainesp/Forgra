use std::collections::BTreeMap;

use super::{ColorToken, ColorValue, SemanticTone, TextStyle, ThemeId};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DiffTint {
    Dark,
    Light,
    Token,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ReviewFocusColorsSpec {
    pub(crate) background: ColorValue,
    pub(crate) text: ColorValue,
    pub(crate) high: ColorValue,
    pub(crate) medium: ColorValue,
    pub(crate) low: ColorValue,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ThemeSpec {
    pub(crate) background: ColorValue,
    pub(crate) markdown_accent: ColorValue,
    pub(crate) markdown_renamed: ColorValue,
    pub(crate) markdown_warning: ColorValue,
    pub(crate) markdown_link: ColorValue,
    pub(crate) markdown_light_syntax: bool,
    pub(crate) diff_add_tint: DiffTint,
    pub(crate) diff_delete_tint: DiffTint,
    pub(crate) text: ColorValue,
    pub(crate) muted: ColorValue,
    pub(crate) activity_summary: ColorValue,
    pub(crate) border: ColorValue,
    pub(crate) separator: ColorValue,
    pub(crate) accent: ColorValue,
    pub(crate) composer_bg: ColorValue,
    pub(crate) composer_hint: ColorValue,
    pub(crate) footer_bg: ColorValue,
    pub(crate) selection_fg: ColorValue,
    pub(crate) selection_bg: ColorValue,
    pub(crate) review_focus: ReviewFocusColorsSpec,
    pub(crate) success: ColorValue,
    pub(crate) warning: ColorValue,
    pub(crate) error: ColorValue,
    pub(crate) renamed: ColorValue,
    pub(crate) skipped: ColorValue,
    pub(crate) diff_row_tint_percent: u16,
    pub(crate) diff_add_bg: ColorValue,
    pub(crate) diff_modify_bg: ColorValue,
    pub(crate) diff_delete_bg: ColorValue,
}

impl Default for ThemeSpec {
    fn default() -> Self {
        Self::default_theme()
    }
}

impl ThemeSpec {
    pub(crate) fn from_theme_id(theme: ThemeId) -> Self {
        match theme {
            ThemeId::Default => Self::default_theme(),
            ThemeId::Dark => Self::dark(),
            ThemeId::Light => Self::light(),
            ThemeId::HighContrast => Self::high_contrast(),
        }
    }

    pub(crate) fn default_theme() -> Self {
        Self {
            background: ColorValue::Reset,
            markdown_accent: ColorValue::Rgb(71, 210, 193),
            markdown_renamed: ColorValue::Rgb(192, 166, 255),
            markdown_warning: ColorValue::Rgb(245, 199, 95),
            markdown_link: ColorValue::Rgb(108, 197, 255),
            markdown_light_syntax: false,
            text: ColorValue::Reset,
            muted: ColorValue::Gray,
            activity_summary: ColorValue::DarkGray,
            border: ColorValue::DarkGray,
            separator: ColorValue::DarkGray,
            accent: ColorValue::Cyan,
            composer_bg: ColorValue::Rgb(22, 22, 22),
            composer_hint: ColorValue::DarkGray,
            footer_bg: ColorValue::Rgb(16, 16, 16),
            selection_fg: ColorValue::Black,
            selection_bg: ColorValue::Cyan,
            review_focus: ReviewFocusColorsSpec {
                background: ColorValue::Rgb(48, 71, 102),
                text: ColorValue::Rgb(244, 248, 255),
                high: ColorValue::Rgb(255, 180, 180),
                medium: ColorValue::Rgb(255, 224, 137),
                low: ColorValue::Rgb(193, 221, 255),
            },
            success: ColorValue::Green,
            warning: ColorValue::Yellow,
            error: ColorValue::Red,
            renamed: ColorValue::Magenta,
            skipped: ColorValue::Gray,
            diff_add_tint: DiffTint::Dark,
            diff_delete_tint: DiffTint::Dark,
            diff_row_tint_percent: 25,
            diff_add_bg: ColorValue::Rgb(18, 75, 35),
            diff_modify_bg: ColorValue::Rgb(84, 70, 22),
            diff_delete_bg: ColorValue::Rgb(88, 35, 35),
        }
    }

    pub(crate) fn dark() -> Self {
        Self {
            background: ColorValue::Rgb(14, 14, 14),
            text: ColorValue::Gray,
            muted: ColorValue::DarkGray,
            activity_summary: ColorValue::DarkGray,
            accent: ColorValue::LightCyan,
            composer_bg: ColorValue::Rgb(18, 18, 18),
            composer_hint: ColorValue::DarkGray,
            footer_bg: ColorValue::Rgb(12, 12, 12),
            selection_bg: ColorValue::LightCyan,
            success: ColorValue::LightGreen,
            warning: ColorValue::LightYellow,
            error: ColorValue::LightRed,
            renamed: ColorValue::LightMagenta,
            skipped: ColorValue::DarkGray,
            diff_add_bg: ColorValue::Rgb(21, 68, 39),
            diff_modify_bg: ColorValue::Rgb(77, 64, 28),
            diff_delete_bg: ColorValue::Rgb(76, 37, 37),
            ..Self::default_theme()
        }
    }

    pub(crate) fn light() -> Self {
        Self {
            background: ColorValue::Rgb(248, 248, 248),
            markdown_accent: ColorValue::Rgb(0, 106, 108),
            markdown_renamed: ColorValue::Rgb(102, 65, 165),
            markdown_warning: ColorValue::Rgb(143, 85, 0),
            markdown_link: ColorValue::Rgb(0, 89, 170),
            markdown_light_syntax: true,
            text: ColorValue::Black,
            muted: ColorValue::DarkGray,
            activity_summary: ColorValue::DarkGray,
            border: ColorValue::Gray,
            separator: ColorValue::Gray,
            accent: ColorValue::Blue,
            composer_bg: ColorValue::Rgb(238, 238, 238),
            composer_hint: ColorValue::Gray,
            footer_bg: ColorValue::Rgb(230, 230, 230),
            selection_fg: ColorValue::White,
            selection_bg: ColorValue::Blue,
            review_focus: ReviewFocusColorsSpec {
                background: ColorValue::Rgb(207, 228, 255),
                text: ColorValue::Rgb(17, 35, 57),
                high: ColorValue::Rgb(152, 33, 47),
                medium: ColorValue::Rgb(116, 67, 0),
                low: ColorValue::Rgb(49, 76, 103),
            },
            diff_add_tint: DiffTint::Light,
            diff_delete_tint: DiffTint::Light,
            diff_add_bg: ColorValue::Rgb(211, 242, 218),
            diff_modify_bg: ColorValue::Rgb(250, 236, 190),
            diff_delete_bg: ColorValue::Rgb(255, 218, 218),
            ..Self::default_theme()
        }
    }

    pub(crate) fn high_contrast() -> Self {
        Self {
            background: ColorValue::Black,
            markdown_accent: ColorValue::LightCyan,
            markdown_renamed: ColorValue::LightMagenta,
            markdown_warning: ColorValue::LightYellow,
            markdown_link: ColorValue::Rgb(108, 197, 255),
            text: ColorValue::White,
            muted: ColorValue::White,
            activity_summary: ColorValue::White,
            border: ColorValue::White,
            separator: ColorValue::White,
            accent: ColorValue::LightCyan,
            composer_bg: ColorValue::Black,
            composer_hint: ColorValue::White,
            footer_bg: ColorValue::Black,
            selection_bg: ColorValue::LightYellow,
            review_focus: ReviewFocusColorsSpec {
                background: ColorValue::LightYellow,
                text: ColorValue::Black,
                high: ColorValue::Black,
                medium: ColorValue::Black,
                low: ColorValue::Black,
            },
            success: ColorValue::LightGreen,
            warning: ColorValue::LightYellow,
            error: ColorValue::LightRed,
            renamed: ColorValue::LightMagenta,
            diff_add_tint: DiffTint::Token,
            diff_delete_tint: DiffTint::Token,
            diff_row_tint_percent: 50,
            diff_add_bg: ColorValue::Green,
            diff_modify_bg: ColorValue::Yellow,
            diff_delete_bg: ColorValue::Red,
            ..Self::default_theme()
        }
    }

    pub(crate) fn apply_color_override(&mut self, token: ColorToken, color: ColorValue) {
        match token {
            ColorToken::Background => self.background = color,
            ColorToken::Text => self.text = color,
            ColorToken::Muted => {
                self.muted = color;
                self.activity_summary = color;
            }
            ColorToken::Border => self.border = color,
            ColorToken::Separator => self.separator = color,
            ColorToken::Accent => {
                self.accent = color;
                self.markdown_accent = color;
            }
            ColorToken::ComposerBg => self.composer_bg = color,
            ColorToken::ComposerHint => self.composer_hint = color,
            ColorToken::FooterBg => self.footer_bg = color,
            ColorToken::SelectionFg => self.selection_fg = color,
            ColorToken::SelectionBg => self.selection_bg = color,
            ColorToken::Success => self.success = color,
            ColorToken::Warning => {
                self.warning = color;
                self.markdown_warning = color;
            }
            ColorToken::Error => self.error = color,
            ColorToken::Renamed => {
                self.renamed = color;
                self.markdown_renamed = color;
            }
            ColorToken::Skipped => self.skipped = color,
            ColorToken::DiffAddBg => {
                self.diff_add_tint = DiffTint::Token;
                self.diff_add_bg = color;
            }
            ColorToken::DiffModifyBg => self.diff_modify_bg = color,
            ColorToken::DiffDeleteBg => {
                self.diff_delete_tint = DiffTint::Token;
                self.diff_delete_bg = color;
            }
        }
    }

    pub(crate) fn resolve(theme: ThemeId, overrides: &BTreeMap<ColorToken, ColorValue>) -> Self {
        let mut spec = Self::from_theme_id(theme);
        for (&token, &value) in overrides {
            spec.apply_color_override(token, value);
        }
        spec
    }
}

#[allow(dead_code)] // Wave 1/2 presentation builders consume ThemeSpec semantic style helpers.
impl ThemeSpec {
    pub(crate) fn document(self) -> Self {
        Self {
            accent: self.markdown_accent,
            renamed: self.markdown_renamed,
            warning: self.markdown_warning,
            ..self
        }
    }

    pub(crate) fn tone_color(self, tone: SemanticTone) -> ColorValue {
        match tone {
            SemanticTone::Default => self.text,
            SemanticTone::Muted => self.muted,
            SemanticTone::Accent => self.accent,
            SemanticTone::Success => self.success,
            SemanticTone::Warning => self.warning,
            SemanticTone::Error => self.error,
            SemanticTone::Renamed => self.renamed,
            SemanticTone::Skipped => self.skipped,
        }
    }

    pub(crate) fn tone_style(self, tone: SemanticTone) -> TextStyle {
        TextStyle::new().fg(self.tone_color(tone))
    }

    pub(crate) fn surface_style(self) -> TextStyle {
        TextStyle::new().fg(self.text).bg(self.background)
    }

    pub(crate) fn text_style(self) -> TextStyle {
        TextStyle::new().fg(self.text)
    }

    pub(crate) fn muted_style(self) -> TextStyle {
        TextStyle::new().fg(self.muted)
    }

    pub(crate) fn border_style(self) -> TextStyle {
        TextStyle::new().fg(self.border)
    }

    pub(crate) fn focus_border_style(self) -> TextStyle {
        TextStyle::new().fg(self.accent)
    }

    pub(crate) fn selection_style(self) -> TextStyle {
        TextStyle::new()
            .fg(self.selection_fg)
            .bg(self.selection_bg)
            .bold()
    }

    pub(crate) fn composer_style(self) -> TextStyle {
        TextStyle::new().fg(self.text).bg(self.composer_bg)
    }

    pub(crate) fn composer_hint_style(self) -> TextStyle {
        TextStyle::new().fg(self.composer_hint).bg(self.composer_bg)
    }

    pub(crate) fn composer_accent_style(self) -> TextStyle {
        TextStyle::new().fg(self.accent).bg(self.composer_bg)
    }

    pub(crate) fn footer_style(self, tone: SemanticTone) -> TextStyle {
        TextStyle::new()
            .fg(self.tone_color(tone))
            .bg(self.footer_bg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui_model::TextModifiers;

    #[test]
    fn built_in_themes_match_theme_id_and_default() {
        assert_eq!(ThemeSpec::default(), ThemeSpec::default_theme());
        assert_eq!(
            ThemeSpec::from_theme_id(ThemeId::Default),
            ThemeSpec::default_theme()
        );
        assert_eq!(ThemeSpec::from_theme_id(ThemeId::Dark), ThemeSpec::dark());
        assert_eq!(ThemeSpec::from_theme_id(ThemeId::Light), ThemeSpec::light());
        assert_eq!(
            ThemeSpec::from_theme_id(ThemeId::HighContrast),
            ThemeSpec::high_contrast()
        );

        assert!(!ThemeSpec::default_theme().markdown_light_syntax);
        assert!(!ThemeSpec::dark().markdown_light_syntax);
        assert!(ThemeSpec::light().markdown_light_syntax);
        assert!(!ThemeSpec::high_contrast().markdown_light_syntax);

        assert_eq!(ThemeSpec::default_theme().diff_add_tint, DiffTint::Dark);
        assert_eq!(ThemeSpec::light().diff_add_tint, DiffTint::Light);
        assert_eq!(ThemeSpec::high_contrast().diff_add_tint, DiffTint::Token);
        assert_eq!(ThemeSpec::high_contrast().diff_row_tint_percent, 50);
    }

    #[test]
    fn apply_color_override_updates_all_tokens_and_coupled_fields() {
        let mut overrides = BTreeMap::new();
        let entries = [
            (ColorToken::Background, ColorValue::Rgb(1, 2, 3)),
            (ColorToken::Text, ColorValue::Rgb(4, 5, 6)),
            (ColorToken::Muted, ColorValue::Rgb(7, 8, 9)),
            (ColorToken::Border, ColorValue::Rgb(10, 11, 12)),
            (ColorToken::Separator, ColorValue::Rgb(13, 14, 15)),
            (ColorToken::Accent, ColorValue::Rgb(16, 17, 18)),
            (ColorToken::ComposerBg, ColorValue::Rgb(19, 20, 21)),
            (ColorToken::ComposerHint, ColorValue::Rgb(22, 23, 24)),
            (ColorToken::FooterBg, ColorValue::Rgb(25, 26, 27)),
            (ColorToken::SelectionFg, ColorValue::Rgb(28, 29, 30)),
            (ColorToken::SelectionBg, ColorValue::Rgb(31, 32, 33)),
            (ColorToken::Success, ColorValue::Rgb(34, 35, 36)),
            (ColorToken::Warning, ColorValue::Rgb(37, 38, 39)),
            (ColorToken::Error, ColorValue::Rgb(40, 41, 42)),
            (ColorToken::Renamed, ColorValue::Rgb(43, 44, 45)),
            (ColorToken::Skipped, ColorValue::Rgb(46, 47, 48)),
            (ColorToken::DiffAddBg, ColorValue::Rgb(49, 50, 51)),
            (ColorToken::DiffModifyBg, ColorValue::Rgb(52, 53, 54)),
            (ColorToken::DiffDeleteBg, ColorValue::Rgb(55, 56, 57)),
        ];
        for (token, color) in entries {
            overrides.insert(token, color);
        }

        let resolved = ThemeSpec::resolve(ThemeId::Light, &overrides);
        assert!(resolved.markdown_light_syntax);
        assert_eq!(resolved.background, ColorValue::Rgb(1, 2, 3));
        assert_eq!(resolved.text, ColorValue::Rgb(4, 5, 6));
        assert_eq!(resolved.muted, ColorValue::Rgb(7, 8, 9));
        assert_eq!(resolved.activity_summary, ColorValue::Rgb(7, 8, 9));
        assert_eq!(resolved.border, ColorValue::Rgb(10, 11, 12));
        assert_eq!(resolved.separator, ColorValue::Rgb(13, 14, 15));
        assert_eq!(resolved.accent, ColorValue::Rgb(16, 17, 18));
        assert_eq!(resolved.markdown_accent, ColorValue::Rgb(16, 17, 18));
        assert_eq!(resolved.composer_bg, ColorValue::Rgb(19, 20, 21));
        assert_eq!(resolved.composer_hint, ColorValue::Rgb(22, 23, 24));
        assert_eq!(resolved.footer_bg, ColorValue::Rgb(25, 26, 27));
        assert_eq!(resolved.selection_fg, ColorValue::Rgb(28, 29, 30));
        assert_eq!(resolved.selection_bg, ColorValue::Rgb(31, 32, 33));
        assert_eq!(resolved.success, ColorValue::Rgb(34, 35, 36));
        assert_eq!(resolved.warning, ColorValue::Rgb(37, 38, 39));
        assert_eq!(resolved.markdown_warning, ColorValue::Rgb(37, 38, 39));
        assert_eq!(resolved.error, ColorValue::Rgb(40, 41, 42));
        assert_eq!(resolved.renamed, ColorValue::Rgb(43, 44, 45));
        assert_eq!(resolved.markdown_renamed, ColorValue::Rgb(43, 44, 45));
        assert_eq!(resolved.skipped, ColorValue::Rgb(46, 47, 48));
        assert_eq!(resolved.diff_add_tint, DiffTint::Token);
        assert_eq!(resolved.diff_add_bg, ColorValue::Rgb(49, 50, 51));
        assert_eq!(resolved.diff_modify_bg, ColorValue::Rgb(52, 53, 54));
        assert_eq!(resolved.diff_delete_tint, DiffTint::Token);
        assert_eq!(resolved.diff_delete_bg, ColorValue::Rgb(55, 56, 57));
    }

    #[test]
    fn document_projection_and_semantic_style_helpers() {
        let theme = ThemeSpec::default_theme();
        let doc = theme.document();
        assert_eq!(doc.accent, theme.markdown_accent);
        assert_eq!(doc.renamed, theme.markdown_renamed);
        assert_eq!(doc.warning, theme.markdown_warning);
        assert_eq!(doc.text, theme.text);

        assert_eq!(theme.tone_color(SemanticTone::Default), theme.text);
        assert_eq!(theme.tone_color(SemanticTone::Muted), theme.muted);
        assert_eq!(theme.tone_color(SemanticTone::Accent), theme.accent);
        assert_eq!(theme.tone_color(SemanticTone::Success), theme.success);
        assert_eq!(theme.tone_color(SemanticTone::Warning), theme.warning);
        assert_eq!(theme.tone_color(SemanticTone::Error), theme.error);
        assert_eq!(theme.tone_color(SemanticTone::Renamed), theme.renamed);
        assert_eq!(theme.tone_color(SemanticTone::Skipped), theme.skipped);

        assert_eq!(
            theme.tone_style(SemanticTone::Error),
            TextStyle::new().fg(theme.error)
        );
        assert_eq!(
            theme.surface_style(),
            TextStyle::new().fg(theme.text).bg(theme.background)
        );
        assert_eq!(theme.text_style(), TextStyle::new().fg(theme.text));
        assert_eq!(theme.muted_style(), TextStyle::new().fg(theme.muted));
        assert_eq!(theme.border_style(), TextStyle::new().fg(theme.border));
        assert_eq!(
            theme.focus_border_style(),
            TextStyle::new().fg(theme.accent)
        );
        assert_eq!(
            theme.selection_style(),
            TextStyle::new()
                .fg(theme.selection_fg)
                .bg(theme.selection_bg)
                .add_modifier(TextModifiers::BOLD)
        );
        assert_eq!(
            theme.composer_style(),
            TextStyle::new().fg(theme.text).bg(theme.composer_bg)
        );
        assert_eq!(
            theme.composer_hint_style(),
            TextStyle::new()
                .fg(theme.composer_hint)
                .bg(theme.composer_bg)
        );
        assert_eq!(
            theme.composer_accent_style(),
            TextStyle::new().fg(theme.accent).bg(theme.composer_bg)
        );
        assert_eq!(
            theme.footer_style(SemanticTone::Warning),
            TextStyle::new().fg(theme.warning).bg(theme.footer_bg)
        );
    }
}
