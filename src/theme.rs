use ratatui::{
    style::{Color, Style},
    text::{Line, Span},
};

use serde::{Deserialize, Serialize};

pub const PANEL_PADDING: u16 = 2;

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum ThemeName {
    #[default]
    Texo,
    CatppuccinMocha,
    CatppuccinLatte,
    Dracula,
    Nord,
}

impl ThemeName {
    pub const ALL: [Self; 5] = [
        Self::Texo,
        Self::CatppuccinMocha,
        Self::CatppuccinLatte,
        Self::Dracula,
        Self::Nord,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Texo => "Texo",
            Self::CatppuccinMocha => "Catppuccin Mocha",
            Self::CatppuccinLatte => "Catppuccin Latte",
            Self::Dracula => "Dracula",
            Self::Nord => "Nord",
        }
    }

    pub fn palette(self) -> &'static Theme {
        match self {
            Self::Texo => &TEXO,
            Self::CatppuccinMocha => &MOCHA,
            Self::CatppuccinLatte => &LATTE,
            Self::Dracula => &DRACULA,
            Self::Nord => &NORD,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Theme {
    pub background: Color,
    pub elevated: Color,
    pub selection: Color,
    pub divider: Color,
    pub foreground: Color,
    pub subdued: Color,
    pub primary: Color,
    pub secondary: Color,
    pub tertiary: Color,
    pub success: Color,
    pub error: Color,
    pub warning: Color,
    pub label_blue: Color,
    pub label_teal: Color,
    pub label_lavender: Color,
    pub button: Color,
    pub keycap: Color,
    pub hover: Color,
    pub hover_keycap: Color,
    pub hover_primary: Color,
    pub hover_secondary: Color,
    pub hover_success: Color,
    pub hover_error: Color,
    pub syntax_command: Color,
    pub syntax_argument: Color,
}

pub static TEXO: Theme = Theme {
    background: Color::Rgb(0, 0, 0),
    elevated: Color::Rgb(24, 24, 37),
    selection: Color::Rgb(30, 30, 46),
    divider: Color::Rgb(49, 50, 68),
    foreground: Color::Rgb(205, 214, 244),
    subdued: Color::Rgb(127, 132, 156),
    primary: Color::Rgb(137, 180, 250),
    secondary: Color::Rgb(203, 166, 247),
    tertiary: Color::Rgb(148, 226, 213),
    success: Color::Rgb(166, 227, 161),
    error: Color::Rgb(243, 139, 168),
    warning: Color::Rgb(249, 226, 175),
    label_blue: Color::Rgb(137, 180, 250),
    label_teal: Color::Rgb(148, 226, 213),
    label_lavender: Color::Rgb(203, 166, 247),
    button: Color::Rgb(32, 32, 32),
    keycap: Color::Rgb(40, 42, 48),
    hover: Color::Rgb(54, 61, 83),
    hover_keycap: Color::Rgb(51, 54, 64),
    hover_primary: Color::Rgb(154, 192, 252),
    hover_secondary: Color::Rgb(215, 183, 251),
    hover_success: Color::Rgb(180, 235, 175),
    hover_error: Color::Rgb(248, 157, 181),
    syntax_command: Color::Rgb(137, 180, 250),
    syntax_argument: Color::Rgb(203, 166, 247),
};

// Catppuccin Mocha and Latte: <https://catppuccin.com/palette/>.
static MOCHA: Theme = Theme {
    background: Color::Rgb(30, 30, 46),
    elevated: Color::Rgb(24, 24, 37),
    selection: Color::Rgb(49, 50, 68),
    divider: Color::Rgb(69, 71, 90),
    foreground: Color::Rgb(205, 214, 244),
    subdued: Color::Rgb(166, 173, 200),
    primary: Color::Rgb(137, 180, 250),
    secondary: Color::Rgb(180, 190, 254),
    tertiary: Color::Rgb(148, 226, 213),
    success: Color::Rgb(166, 227, 161),
    error: Color::Rgb(243, 139, 168),
    warning: Color::Rgb(249, 226, 175),
    label_blue: Color::Rgb(137, 180, 250),
    label_teal: Color::Rgb(148, 226, 213),
    label_lavender: Color::Rgb(180, 190, 254),
    button: Color::Rgb(49, 50, 68),
    keycap: Color::Rgb(49, 50, 68),
    hover: Color::Rgb(69, 71, 90),
    hover_keycap: Color::Rgb(69, 71, 90),
    hover_primary: Color::Rgb(180, 190, 254),
    hover_secondary: Color::Rgb(203, 166, 247),
    hover_success: Color::Rgb(166, 227, 161),
    hover_error: Color::Rgb(243, 139, 168),
    syntax_command: Color::Rgb(137, 180, 250),
    syntax_argument: Color::Rgb(180, 190, 254),
};

static LATTE: Theme = Theme {
    background: Color::Rgb(239, 241, 245),
    elevated: Color::Rgb(230, 233, 239),
    selection: Color::Rgb(220, 224, 232),
    divider: Color::Rgb(172, 176, 190),
    foreground: Color::Rgb(76, 79, 105),
    subdued: Color::Rgb(92, 95, 119),
    primary: Color::Rgb(30, 102, 245),
    secondary: Color::Rgb(136, 57, 239),
    tertiary: Color::Rgb(23, 146, 153),
    success: Color::Rgb(64, 160, 43),
    error: Color::Rgb(210, 15, 57),
    warning: Color::Rgb(223, 142, 29),
    label_blue: Color::Rgb(30, 102, 245),
    label_teal: Color::Rgb(23, 146, 153),
    label_lavender: Color::Rgb(136, 57, 239),
    button: Color::Rgb(220, 224, 232),
    keycap: Color::Rgb(220, 224, 232),
    hover: Color::Rgb(204, 208, 218),
    hover_keycap: Color::Rgb(204, 208, 218),
    hover_primary: Color::Rgb(30, 102, 245),
    hover_secondary: Color::Rgb(136, 57, 239),
    hover_success: Color::Rgb(64, 160, 43),
    hover_error: Color::Rgb(210, 15, 57),
    syntax_command: Color::Rgb(30, 102, 245),
    syntax_argument: Color::Rgb(136, 57, 239),
};

// Dracula standard and ANSI colors: <https://spec.draculatheme.com/>.
static DRACULA: Theme = Theme {
    background: Color::Rgb(40, 42, 54),
    elevated: Color::Rgb(33, 34, 44),
    selection: Color::Rgb(68, 71, 90),
    divider: Color::Rgb(98, 114, 164),
    foreground: Color::Rgb(248, 248, 242),
    subdued: Color::Rgb(248, 248, 242),
    primary: Color::Rgb(189, 147, 249),
    secondary: Color::Rgb(255, 121, 198),
    tertiary: Color::Rgb(139, 233, 253),
    success: Color::Rgb(80, 250, 123),
    error: Color::Rgb(255, 85, 85),
    warning: Color::Rgb(241, 250, 140),
    label_blue: Color::Rgb(98, 114, 164),
    label_teal: Color::Rgb(139, 233, 253),
    label_lavender: Color::Rgb(189, 147, 249),
    button: Color::Rgb(68, 71, 90),
    keycap: Color::Rgb(40, 42, 54),
    hover: Color::Rgb(68, 71, 90),
    hover_keycap: Color::Rgb(68, 71, 90),
    hover_primary: Color::Rgb(214, 172, 255),
    hover_secondary: Color::Rgb(255, 146, 223),
    hover_success: Color::Rgb(105, 255, 148),
    hover_error: Color::Rgb(255, 110, 110),
    syntax_command: Color::Rgb(189, 147, 249),
    syntax_argument: Color::Rgb(255, 121, 198),
};

// Nord Polar Night, Snow Storm, Frost, and Aurora: <https://www.nordtheme.com/docs/colors-and-palettes/>.
static NORD: Theme = Theme {
    background: Color::Rgb(46, 52, 64),
    elevated: Color::Rgb(59, 66, 82),
    selection: Color::Rgb(67, 76, 94),
    divider: Color::Rgb(76, 86, 106),
    foreground: Color::Rgb(236, 239, 244),
    subdued: Color::Rgb(216, 222, 233),
    primary: Color::Rgb(136, 192, 208),
    secondary: Color::Rgb(129, 161, 193),
    tertiary: Color::Rgb(143, 188, 187),
    success: Color::Rgb(163, 190, 140),
    error: Color::Rgb(191, 97, 106),
    warning: Color::Rgb(235, 203, 139),
    label_blue: Color::Rgb(129, 161, 193),
    label_teal: Color::Rgb(143, 188, 187),
    label_lavender: Color::Rgb(180, 142, 173),
    button: Color::Rgb(59, 66, 82),
    keycap: Color::Rgb(67, 76, 94),
    hover: Color::Rgb(76, 86, 106),
    hover_keycap: Color::Rgb(76, 86, 106),
    hover_primary: Color::Rgb(143, 188, 187),
    hover_secondary: Color::Rgb(136, 192, 208),
    hover_success: Color::Rgb(163, 190, 140),
    hover_error: Color::Rgb(191, 97, 106),
    syntax_command: Color::Rgb(136, 192, 208),
    syntax_argument: Color::Rgb(129, 161, 193),
};

const MODAL_BACKDROP_BRIGHTNESS_PERCENT: u16 = 50;

pub fn modal_backdrop_color(color: Color) -> Color {
    let shade = |channel| (u16::from(channel) * MODAL_BACKDROP_BRIGHTNESS_PERCENT / 100) as u8;

    match color {
        Color::Rgb(red, green, blue) => Color::Rgb(shade(red), shade(green), shade(blue)),
        _ => color,
    }
}

impl Theme {
    pub fn text(&self) -> Style {
        Style::default().fg(self.foreground).bg(self.background)
    }

    pub fn dialog(&self) -> Style {
        Style::default().fg(self.foreground).bg(self.elevated)
    }

    pub fn dialog_title(&self) -> Style {
        self.dialog().fg(self.ink(self.primary, self.elevated))
    }

    pub fn muted(&self) -> Style {
        Style::default().fg(self.subdued)
    }

    pub fn on(&self, color: Color, surface: Color) -> Style {
        Style::new().fg(self.ink(color, surface)).bg(surface)
    }

    pub fn muted_on(&self, surface: Color) -> Style {
        self.on(self.subdued, surface)
    }

    pub fn pane_title(&self, focused: bool) -> Style {
        Style::default().fg(if focused {
            self.ink(self.primary, self.background)
        } else {
            self.subdued
        })
    }

    pub fn keycap(&self, key: &str) -> Span<'static> {
        Span::styled(
            format!(" {key} "),
            Style::default().fg(self.foreground).bg(self.keycap),
        )
    }

    pub fn shortcuts(&self, bindings: &[(&str, &str)]) -> Line<'static> {
        let mut spans = Vec::new();

        for (index, (key, description)) in bindings.iter().enumerate() {
            if index > 0 {
                spans.push(Span::raw("  "));
            }

            spans.push(self.keycap(key));
            // Descriptions inherit the panel background; only the key gets a shaded box.
            spans.push(Span::styled(
                format!(" {description}"),
                Style::default().fg(self.subdued),
            ));
        }

        Line::from(spans)
    }

    /// Preserve palette hues when readable, and use the palette's neutrals for low-contrast labels.
    pub fn ink(&self, color: Color, surface: Color) -> Color {
        if contrast(color, surface) >= MIN_TEXT_CONTRAST {
            return color;
        }

        if contrast(self.foreground, surface) >= contrast(self.background, surface) {
            self.foreground
        } else {
            self.background
        }
    }

    pub fn filled(&self, color: Color) -> Style {
        if contrast(self.background, color) >= MIN_TEXT_CONTRAST {
            return Style::new().fg(self.background).bg(color);
        }

        if contrast(self.foreground, color) >= MIN_TEXT_CONTRAST {
            return Style::new().fg(self.foreground).bg(color);
        }

        Style::new().fg(self.foreground).bg(self.selection).bold()
    }
}

const MIN_TEXT_CONTRAST: f64 = 4.5;

fn contrast(foreground: Color, background: Color) -> f64 {
    let foreground = luminance(foreground);
    let background = luminance(background);
    (foreground.max(background) + 0.05) / (foreground.min(background) + 0.05)
}

// WCAG relative luminance for sRGB palette entries.
fn luminance(color: Color) -> f64 {
    let Color::Rgb(red, green, blue) = color else {
        return 0.0;
    };

    let linear = |channel| {
        let channel = f64::from(channel) / 255.0;
        if channel <= 0.04045 {
            channel / 12.92
        } else {
            ((channel + 0.055) / 1.055).powf(2.4)
        }
    };

    0.2126 * linear(red) + 0.7152 * linear(green) + 0.0722 * linear(blue)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{
        buffer::Buffer,
        layout::Rect,
        widgets::{Paragraph, Widget},
    };

    #[test]
    fn shortcut_keys_are_shaded_and_descriptions_keep_the_panel_background() {
        let hints = TEXO.shortcuts(&[("Ctrl+a u", "Maximize"), ("Esc", "cancel")]);
        let mut buffer = Buffer::empty(Rect::new(0, 0, 60, 1));

        Paragraph::new(hints)
            .style(Style::default().bg(TEXO.elevated))
            .render(buffer.area, &mut buffer);

        assert_eq!(buffer[(1, 0)].symbol(), "C");
        assert_eq!(buffer[(1, 0)].bg, TEXO.keycap);
        assert_eq!(buffer[(11, 0)].symbol(), "M");
        assert_eq!(buffer[(11, 0)].bg, TEXO.elevated);
        assert_eq!(buffer[(11, 0)].fg, TEXO.subdued);
    }
}
