use ratatui::{
    Frame,
    layout::{Alignment, Margin, Rect},
    style::Modifier,
    widgets::{Block, BorderType, Borders, Clear, Padding, Paragraph},
};
use ratatui_textarea::TextArea;
use texo::theme;

use crate::hover::hover_background;

const FORM_WIDTH: u16 = 76;
const FORM_MARGIN: Margin = Margin::new(2, 1);
const FOOTER_HEIGHT: u16 = 4;

// All three path forms place the menu immediately below the first text field.
const PATH_MENU_ROW: u16 = 6;
const MAX_PATH_CHOICES: u16 = 4;
const PATH_LABEL_AND_FIELD_HEIGHT: u16 = 4;
pub const PATH_CHOICE_MARKER_WIDTH: u16 = 3;

#[derive(Clone, Copy)]
pub enum DialogAction {
    Cancel,
    Submit,
}

/// Keep the actions visible while the focused field scrolls into a short terminal.
pub struct FormLayout {
    pub area: Rect,
    pub body: Rect,
    pub buttons: [Rect; 2],
    pub help: Rect,
    scroll: u16,
    menu_rows: u16,
}

impl FormLayout {
    pub fn new(screen: Rect, rows: u16, focus_row: u16, action: &str) -> Self {
        Self::with_path_choices(screen, rows, focus_row, action, 0)
    }

    pub fn with_path_choices(
        screen: Rect,
        rows: u16,
        focus_row: u16,
        action: &str,
        choices: usize,
    ) -> Self {
        let inner_bounds = screen.inner(FORM_MARGIN);
        let menu_capacity = if inner_bounds.width > PATH_CHOICE_MARKER_WIDTH {
            inner_bounds
                .height
                .saturating_sub(FOOTER_HEIGHT + PATH_LABEL_AND_FIELD_HEIGHT)
                .min(MAX_PATH_CHOICES)
        } else {
            0
        };
        let menu_rows = choices.min(usize::from(menu_capacity)) as u16;

        let rows = rows + menu_rows;
        let focus_row = focus_row + menu_rows;
        let width = screen.width.min(FORM_WIDTH);
        let height = screen.height.min(rows + FOOTER_HEIGHT + 4);
        let area = Rect::new(
            screen.x + (screen.width - width) / 2,
            screen.y + (screen.height - height) / 2,
            width,
            height,
        );
        let inner = area.inner(FORM_MARGIN);
        let body = Rect {
            height: inner.height.saturating_sub(FOOTER_HEIGHT),
            ..inner
        };
        let button_row = Rect::new(inner.x, body.bottom(), inner.width, inner.height.min(1));
        let action_width = (action.chars().count() as u16 + 4).min(button_row.width / 2);
        let cancel_width = 12.min(button_row.width.saturating_sub(action_width + 2));
        let buttons = [
            Rect::new(
                button_row
                    .right()
                    .saturating_sub(action_width + cancel_width + 2),
                button_row.y,
                cancel_width,
                button_row.height,
            ),
            Rect::new(
                button_row.right().saturating_sub(action_width),
                button_row.y,
                action_width,
                button_row.height,
            ),
        ];
        let help = Rect::new(
            inner.x,
            inner.bottom().saturating_sub(1),
            inner.width,
            inner.height.min(1),
        );
        let scroll = focus_row
            .saturating_add(3)
            .saturating_sub(body.height)
            .min(rows.saturating_sub(body.height));

        Self {
            area,
            body,
            buttons,
            help,
            scroll,
            menu_rows,
        }
    }

    pub fn row(&self, row: u16, height: u16) -> Rect {
        let offset = if row >= PATH_MENU_ROW {
            self.menu_rows
        } else {
            0
        };
        self.visible_row(row + offset, height)
    }

    pub fn path_menu(&self) -> Rect {
        self.visible_row(PATH_MENU_ROW, self.menu_rows)
    }

    fn visible_row(&self, row: u16, height: u16) -> Rect {
        if row < self.scroll {
            return Rect::default();
        }
        Rect::new(
            self.body.x,
            self.body.y + row - self.scroll,
            self.body.width,
            height,
        )
        .intersection(self.body)
    }

    pub fn draw(&self, frame: &mut Frame, title: &str, theme: &theme::Theme) {
        self.draw_with_help(
            frame,
            title,
            &[("Tab", "move"), ("Enter", "activate"), ("Esc", "cancel")],
            theme,
        );
    }

    pub fn draw_with_help(
        &self,
        frame: &mut Frame,
        title: &str,
        bindings: &[(&str, &str)],
        theme: &theme::Theme,
    ) {
        frame.render_widget(Clear, self.area);
        frame.render_widget(
            Block::bordered()
                .border_type(BorderType::Rounded)
                .title(format!(" {title} "))
                .style(theme.dialog())
                .border_style(theme.dialog_title()),
            self.area,
        );
        let rule = Rect::new(
            self.help.x,
            self.help.y.saturating_sub(1),
            self.help.width,
            1,
        );
        frame.render_widget(
            Block::default()
                .borders(Borders::TOP)
                .border_style(theme.muted()),
            rule,
        );
        frame.render_widget(Paragraph::new(theme.shortcuts(bindings)), self.help);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ButtonFocus {
    Field,
    Cancel,
    Action,
}

pub fn buttons(
    frame: &mut Frame,
    areas: [Rect; 2],
    action: &str,
    focus: ButtonFocus,
    destructive: bool,
    theme: &theme::Theme,
) {
    button(
        frame,
        areas[0],
        "Cancel",
        focus == ButtonFocus::Cancel,
        ButtonStyle::Secondary,
        Alignment::Center,
        theme,
    );

    let action_style = if destructive {
        ButtonStyle::Destructive
    } else if focus == ButtonFocus::Cancel {
        ButtonStyle::Secondary
    } else {
        ButtonStyle::Primary
    };
    button(
        frame,
        areas[1],
        action,
        focus == ButtonFocus::Action,
        action_style,
        Alignment::Center,
        theme,
    );
}

pub fn choice_button(
    frame: &mut Frame,
    area: Rect,
    label: &str,
    focused: bool,
    theme: &theme::Theme,
) {
    button(
        frame,
        area,
        label,
        focused,
        ButtonStyle::Secondary,
        Alignment::Center,
        theme,
    );
}

pub fn left_aligned_choice(
    frame: &mut Frame,
    area: Rect,
    label: &str,
    focused: bool,
    theme: &theme::Theme,
) {
    button(
        frame,
        area,
        label,
        focused,
        ButtonStyle::Secondary,
        Alignment::Left,
        theme,
    );
}

enum ButtonStyle {
    Secondary,
    Primary,
    Destructive,
}

fn button(
    frame: &mut Frame,
    area: Rect,
    label: &str,
    focused: bool,
    kind: ButtonStyle,
    alignment: Alignment,
    theme: &theme::Theme,
) {
    let style = match kind {
        ButtonStyle::Destructive if focused => theme.filled(theme.error),
        ButtonStyle::Destructive => theme.on(theme.error, theme.dialog_control_surface()),
        ButtonStyle::Primary => theme.filled(theme.primary),
        ButtonStyle::Secondary if focused => theme.filled(theme.primary),
        ButtonStyle::Secondary => theme.dialog().bg(theme.dialog_control_surface()),
    };
    let label = if focused {
        format!("› {label}")
    } else if alignment == Alignment::Left {
        format!("  {label}")
    } else {
        label.to_owned()
    };
    let style = if focused {
        style.add_modifier(Modifier::BOLD)
    } else {
        style
    };

    // Use full-cell backgrounds for every button so their visible bounds match.
    frame.render_widget(
        Paragraph::new(label).alignment(alignment).style(style),
        area,
    );
}

pub fn field(
    frame: &mut Frame,
    area: Rect,
    input: &TextArea<'_>,
    focused: bool,
    hovered: bool,
    theme: &theme::Theme,
) {
    let surface = if hovered {
        hover_background(theme.elevated, theme.hover, theme)
    } else {
        theme.elevated
    };
    let style = theme.on(theme.foreground, surface);
    let outline = theme.input_outline(surface, focused);

    let mut input = input.clone();
    input.set_style(style);
    input.set_cursor_line_style(style);
    input.set_selection_style(theme.input_selection());
    input.set_cursor_style(if focused {
        theme.input_caret(surface)
    } else {
        style
    });
    if !focused {
        input.cancel_selection();
    }

    input.set_block(
        Block::bordered()
            .padding(Padding::horizontal(1))
            .style(style)
            .border_style(outline),
    );
    frame.render_widget(&input, area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    #[test]
    fn field_text_and_padding_share_a_surface_in_every_theme() -> anyhow::Result<()> {
        use texo::theme::ThemeName;

        for name in ThemeName::ALL {
            let theme = name.palette();
            let area = Rect::new(0, 0, 24, 3);
            let mut terminal = Terminal::new(TestBackend::new(area.width, area.height))?;
            let mut input = TextArea::new(vec!["Application.pdf".to_owned()]);
            crate::terminal::move_to_input_end(&mut input);

            for focused in [false, true] {
                let mut resting_surface = theme.elevated;

                for hovered in [false, true] {
                    terminal.draw(|frame| {
                        frame.render_widget(Block::default().style(theme.dialog()), area);
                        field(frame, area, &input, focused, hovered, theme);
                    })?;
                    let buffer = terminal.backend().buffer();
                    let text = &buffer[(2, 1)];
                    let padding = &buffer[(20, 1)];

                    assert_eq!(text.symbol(), "A");
                    assert_eq!(text.bg, padding.bg, "{}", name.label());
                    if hovered {
                        assert_ne!(text.bg, resting_surface, "{}", name.label());
                    } else {
                        resting_surface = text.bg;
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn button_pair_highlights_only_the_focused_action() -> anyhow::Result<()> {
        let areas = [Rect::new(0, 0, 12, 1), Rect::new(14, 0, 16, 1)];
        for focus in [ButtonFocus::Field, ButtonFocus::Cancel, ButtonFocus::Action] {
            let mut terminal = Terminal::new(TestBackend::new(30, 1))?;
            terminal
                .draw(|frame| buttons(frame, areas, "Rename", focus, false, &texo::theme::TEXO))?;
            let buffer = terminal.backend().buffer();
            let cancel_background = if focus == ButtonFocus::Cancel {
                theme::TEXO.primary
            } else {
                theme::TEXO.selection
            };
            let action_background = if focus == ButtonFocus::Cancel {
                theme::TEXO.selection
            } else {
                theme::TEXO.primary
            };

            assert_eq!(buffer[(0, 0)].bg, cancel_background);
            assert_eq!(buffer[(14, 0)].bg, action_background);
            assert!(
                buffer
                    .content
                    .iter()
                    .all(|cell| !cell.modifier.contains(Modifier::UNDERLINED))
            );
        }
        Ok(())
    }
}
