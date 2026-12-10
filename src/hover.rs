use ratatui::{
    Frame,
    layout::{Position, Rect},
    style::Modifier,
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
            // Keep the selected hue on filled actions.
            let background = if cell.bg == theme.primary {
                theme.hover_primary
            } else if cell.bg == theme.success {
                theme.hover_success
            } else if cell.bg == theme.secondary {
                theme.hover_secondary
            } else if cell.bg == theme.error {
                theme.hover_error
            } else {
                theme.hover
            };

            let same_background = background == cell.bg;
            cell.bg = background;
            if passive_cell == Some(position) {
                continue;
            }

            if same_background {
                emphasize_hover(&mut cell.modifier);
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
                if cell.bg == theme.hover_keycap {
                    emphasize_hover(&mut cell.modifier);
                }
                cell.bg = theme.hover_keycap;
                cell.fg = theme.ink(cell.fg, cell.bg);
            } else if cell.fg == theme.subdued && cell.fg != theme.foreground {
                cell.fg = theme.foreground;
            } else {
                emphasize_hover(&mut cell.modifier);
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

fn emphasize_hover(modifier: &mut Modifier) {
    // Keep an existing underline visible when it signals focus or marks a link.
    if modifier.contains(Modifier::UNDERLINED) {
        modifier.toggle(Modifier::BOLD);
    } else {
        modifier.insert(Modifier::UNDERLINED);
    }
}

#[cfg(test)]
mod tests {
    use ratatui::{Terminal, backend::TestBackend, widgets::Paragraph};

    use super::*;
    use texo::theme::ThemeName;

    #[test]
    fn both_hover_painters_visibly_change_the_interactive_cells_in_every_theme()
    -> anyhow::Result<()> {
        let mut terminal = Terminal::new(TestBackend::new(3, 1))?;
        for name in ThemeName::ALL {
            let theme = name.palette();
            let choice = Rect::new(0, 0, 1, 1);
            let shortcut = Rect::new(1, 0, 1, 1);
            let focused = Rect::new(2, 0, 1, 1);
            let draw = |frame: &mut Frame, hovered: bool| {
                frame.render_widget(
                    Paragraph::new("X").style(theme.dialog().bg(theme.selection)),
                    choice,
                );
                frame.render_widget(
                    Paragraph::new("X").style(theme.text().bg(theme.keycap)),
                    shortcut,
                );
                frame.render_widget(
                    Paragraph::new("X").style(theme.filled(theme.primary)),
                    focused,
                );

                if hovered {
                    Hover::at(Position::new(choice.x, choice.y)).paint(frame, choice, theme);
                    Hover::at(Position::new(shortcut.x, shortcut.y))
                        .paint_shortcut(frame, shortcut, theme);
                    Hover::at(Position::new(focused.x, focused.y)).paint(frame, focused, theme);
                }
            };

            terminal.draw(|frame| draw(frame, false))?;
            let initial = terminal.backend().buffer().content().to_vec();
            terminal.draw(|frame| draw(frame, true))?;
            let hovered = terminal.backend().buffer().content();

            for (index, (before, after)) in initial.iter().zip(hovered).enumerate() {
                assert_ne!(before, after, "{} hover at column {index}", name.label());
                assert_eq!(
                    before.modifier.contains(Modifier::ITALIC),
                    after.modifier.contains(Modifier::ITALIC),
                    "{} hover changed italics at column {index}",
                    name.label(),
                );
            }
        }
        Ok(())
    }
}
