use ratatui::{
    Frame,
    layout::{Position, Rect},
    style::Color,
};
use texo::theme;

#[derive(Clone, Copy, Default)]
pub(crate) struct Hover(Option<Position>);

impl Hover {
    pub(crate) fn at(position: Position) -> Self {
        Self(Some(position))
    }

    pub(crate) fn position(self) -> Option<Position> {
        self.0
    }

    pub(crate) fn when(self, enabled: bool) -> Self {
        if enabled { self } else { Self::default() }
    }

    pub(crate) fn contains(self, area: Rect) -> bool {
        self.position()
            .is_some_and(|position| area.contains(position))
    }

    pub(crate) fn surface(self, area: Rect, resting: Color, theme: &theme::Theme) -> Color {
        if self.contains(area) {
            hover_background(resting, theme.hover, theme)
        } else {
            resting
        }
    }

    pub(crate) fn paint(self, frame: &mut Frame, area: Rect, theme: &theme::Theme) {
        self.paint_preserving_text_style(frame, area, theme, None);
    }

    pub(crate) fn paint_preserving_text_style(
        self,
        frame: &mut Frame,
        area: Rect,
        theme: &theme::Theme,
        passive_cell: Option<Position>,
    ) {
        if !self.contains(area) {
            return;
        }

        let buffer = frame.buffer_mut();
        for position in area.intersection(buffer.area).positions() {
            let cell = &mut buffer[position];
            // Prefer the matching hover color for filled actions.
            let action_hover = if cell.bg == theme.primary {
                Some(theme.hover_primary)
            } else if cell.bg == theme.success {
                Some(theme.hover_success)
            } else if cell.bg == theme.secondary {
                Some(theme.hover_secondary)
            } else if cell.bg == theme.error {
                Some(theme.hover_error)
            } else {
                None
            };

            // When a palette supplies one chip for an action, invert the readable
            // pair so hover keeps the action's hue and its text contrast.
            if action_hover == Some(cell.bg)
                && passive_cell != Some(position)
                && cell.fg != cell.bg
                && matches!((cell.fg, cell.bg), (Color::Rgb(..), Color::Rgb(..)))
            {
                (cell.fg, cell.bg) = (cell.bg, cell.fg);
                continue;
            }

            let preferred_background = action_hover.unwrap_or(theme.hover);
            cell.bg = hover_background(cell.bg, preferred_background, theme);
            if passive_cell == Some(position) {
                continue;
            }

            if cell.fg == theme.subdued {
                cell.fg = theme.foreground;
            }
            cell.fg = theme.ink(cell.fg, cell.bg);
        }
    }

    pub(crate) fn paint_shortcut(self, frame: &mut Frame, area: Rect, theme: &theme::Theme) {
        if !self.contains(area) {
            return;
        }

        let buffer = frame.buffer_mut();
        for position in area.intersection(buffer.area).positions() {
            let cell = &mut buffer[position];
            if cell.bg == theme.keycap {
                cell.bg = hover_background(cell.bg, theme.hover_keycap, theme);
                // The Terminal theme uses a light ANSI chip on hover. Its default ink may be light too.
                cell.fg = if theme.background == Color::Reset && cell.bg == Color::Gray {
                    Color::Black
                } else {
                    theme.ink(cell.fg, cell.bg)
                };
            } else if cell.fg == theme.subdued {
                cell.fg = theme.ink(theme.foreground, cell.bg);
            }
        }
    }

    pub(crate) fn paint_each(
        self,
        frame: &mut Frame,
        areas: impl IntoIterator<Item = Rect>,
        theme: &theme::Theme,
    ) {
        for area in areas {
            self.paint(frame, area, theme);
        }
    }

    pub(crate) fn rows(
        self,
        frame: &mut Frame,
        area: Rect,
        offset: usize,
        count: usize,
        theme: &theme::Theme,
    ) {
        let visible = count.saturating_sub(offset).min(usize::from(area.height));
        self.row(
            frame,
            Rect {
                height: visible as u16,
                ..area
            },
            theme,
        );
    }

    pub(crate) fn row(self, frame: &mut Frame, area: Rect, theme: &theme::Theme) {
        if let Some(position) = self.position().filter(|&position| area.contains(position)) {
            self.paint(frame, Rect::new(area.x, position.y, area.width, 1), theme);
        }
    }
}

pub(crate) fn hover_background(current: Color, preferred: Color, theme: &theme::Theme) -> Color {
    // Some palettes share a color across selection and hover. Use a distinct
    // surface from the same palette so hover stays visible without changing text.
    [
        preferred,
        theme.hover,
        theme.elevated,
        theme.selection,
        theme.background,
    ]
    .into_iter()
    .find(|&color| color != current)
    .unwrap_or(current)
}

#[cfg(test)]
mod tests {
    use ratatui::{Terminal, backend::TestBackend, style::Style, widgets::Paragraph};

    use super::*;
    use texo::theme::ThemeName;

    type HoverPainter = fn(Hover, &mut Frame, Rect, &theme::Theme);

    #[test]
    fn hovering_a_filled_action_keeps_its_semantic_color() -> anyhow::Result<()> {
        let theme = ThemeName::CatppuccinMocha.palette();
        let area = Rect::new(0, 0, 8, 1);
        let mut terminal = Terminal::new(TestBackend::new(area.width, area.height))?;

        terminal.draw(|frame| {
            frame.render_widget(
                Paragraph::new("Compile").style(theme.filled(theme.success)),
                area,
            );
            Hover::at(Position::new(0, 0)).paint(frame, area, theme);
        })?;

        let cell = &terminal.backend().buffer()[(0, 0)];
        assert_eq!(cell.fg, theme.success);
        assert_eq!(cell.bg, theme.background);
        Ok(())
    }

    #[test]
    fn both_hover_painters_change_colors_without_changing_text_style() -> anyhow::Result<()> {
        for name in ThemeName::ALL {
            let theme = name.palette();
            let cases: [(Style, HoverPainter); 7] = [
                (theme.text(), Hover::paint),
                (theme.dialog().bg(theme.selection), Hover::paint),
                (theme.filled(theme.primary), Hover::paint),
                (theme.filled(theme.success), Hover::paint),
                (theme.filled(theme.error), Hover::paint),
                (theme.text().bg(theme.keycap), Hover::paint_shortcut),
                (theme.text().underlined().italic(), Hover::paint),
            ];
            let mut terminal = Terminal::new(TestBackend::new(cases.len() as u16, 1))?;
            let draw = |frame: &mut Frame, hovered: bool| {
                for (column, &(style, paint)) in cases.iter().enumerate() {
                    let area = Rect::new(column as u16, 0, 1, 1);
                    frame.render_widget(Paragraph::new("X").style(style), area);
                    if hovered {
                        paint(Hover::at(Position::new(area.x, area.y)), frame, area, theme);
                    }
                }
            };

            terminal.draw(|frame| draw(frame, false))?;
            let initial = terminal.backend().buffer().content().to_vec();
            terminal.draw(|frame| draw(frame, true))?;
            let hovered = terminal.backend().buffer().content();

            for (index, (before, after)) in initial.iter().zip(hovered).enumerate() {
                assert_ne!(
                    (before.fg, before.bg),
                    (after.fg, after.bg),
                    "{} hover at column {index}",
                    name.label()
                );
                assert_eq!(
                    before.modifier,
                    after.modifier,
                    "{} hover changed text style at column {index}",
                    name.label(),
                );
            }
        }
        Ok(())
    }
}
