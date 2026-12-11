use std::ops::Range;

use ratatui::{
    Frame,
    layout::{Margin, Position, Rect},
    text::{Line, Span},
    widgets::{Block, Paragraph, Wrap},
};
use texo::{auth::Provider, theme};

use crate::{hover::Hover, projects::sidebar_text};

use super::{LoginDialog, Step};

pub(super) const MENU_HEADER_ROWS: u16 = 2;
const MASKED_KEY_CHARACTERS: usize = 32;

impl LoginDialog {
    pub fn draw(&self, frame: &mut Frame, area: Rect, hover: Hover, theme: &theme::Theme) {
        frame.render_widget(Block::default().style(theme.dialog()), area);
        let content = dialog_content(area);
        let title = match self.step {
            Step::Provider => "Connect an assistant",
            Step::Method => "Select a sign-in method",
            Step::Key => "Enter your API key",
            Step::Model | Step::LoadingModels => "Choose a model",
            Step::Waiting => "Complete sign-in",
        };
        let title = sidebar_text(title, content.width);
        let mut lines = vec![Line::styled(title, theme.dialog_title()), Line::default()];
        if matches!(self.step, Step::Provider | Step::Method) {
            for index in self.visible_choices(content) {
                let label = self.choices()[index].label(self.provider);
                lines.push(self.choice_line(index, label, content.width, theme));
            }
            if self.step == Step::Method && self.provider == Provider::Anthropic {
                lines.push(Line::default());
                lines.push(Line::styled(
                    "Claude subscription login is not supported in this version.",
                    theme.muted(),
                ));
            }
        } else if self.step == Step::Model {
            for index in self.visible_choices(content) {
                lines.push(self.choice_line(index, &self.models[index], content.width, theme));
            }
            if self.models.is_empty() {
                lines.push(theme.shortcuts(&[("Enter", "retry"), ("Esc", "cancel")]));
            }
        } else {
            let text = match self.step {
                Step::Key => {
                    if self.key.is_empty() {
                        "Paste your key here (hidden)".into()
                    } else {
                        "•".repeat(self.key.len().min(MASKED_KEY_CHARACTERS))
                    }
                }
                Step::LoadingModels => String::new(),
                Step::Waiting => {
                    if self.process.as_ref().is_some_and(|p| p.status_only) {
                        "Checking the existing Codex login…".into()
                    } else {
                        concat!(
                            "Finish signing in in your browser.\n",
                            "If no browser opened, run `codex login` in another terminal, ",
                            "then retry using the existing login.",
                        )
                        .into()
                    }
                }
                _ => String::new(),
            };
            lines.push(Line::styled(text, theme.dialog_title()));
            if self.step == Step::Key {
                lines.push(Line::default());
                lines.push(Line::styled(
                    "Saved in your OS credential store, never in the project.",
                    theme.muted(),
                ));
            }
        }
        lines.push(Line::default());
        let mut bindings = Vec::new();
        if matches!(self.step, Step::Provider | Step::Method | Step::Model) {
            bindings.push(("↑↓/jk", "navigate"));
        }
        bindings.extend([("Enter", "select"), ("Esc", "cancel")]);
        lines.push(theme.shortcuts(&bindings));
        if !self.error.is_empty() {
            lines.push(Line::default());
            lines.push(Line::from(Span::styled(
                &self.error,
                theme.on(theme.error, theme.elevated),
            )));
        }
        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), content);
        hover.row(frame, self.choice_area(content), theme);
    }

    fn choice_line(
        &self,
        index: usize,
        label: &str,
        width: u16,
        theme: &theme::Theme,
    ) -> Line<'static> {
        let selected = index == self.selection;
        let marker = if selected { "›" } else { " " };
        let style = if selected {
            theme.dialog_title()
        } else {
            theme.dialog()
        };

        // Clicks select by row, so a long menu label must fit on one line.
        Line::styled(sidebar_text(&format!("{marker} {label}"), width), style)
    }

    fn visible_choices(&self, content: Rect) -> Range<usize> {
        let available = usize::from(content.height.saturating_sub(MENU_HEADER_ROWS));
        if self.step == Step::Model {
            let visible = model_visible_rows(content).min(available);
            let first = self.selection.saturating_sub(visible.saturating_sub(1));
            first..(first + visible).min(self.models.len())
        } else {
            0..self.choices().len().min(available)
        }
    }

    fn choice_area(&self, content: Rect) -> Rect {
        Rect::new(
            content.x,
            content.y.saturating_add(MENU_HEADER_ROWS),
            content.width,
            self.visible_choices(content).len() as u16,
        )
    }

    pub(super) fn choice_at(&self, content: Rect, position: Position) -> Option<usize> {
        let area = self.choice_area(content);
        if !area.contains(position) {
            return None;
        }

        self.visible_choices(content)
            .nth(usize::from(position.y - area.y))
    }
}

pub(super) fn model_visible_rows(content: Rect) -> usize {
    const FOOTER_ROWS: u16 = 4;
    usize::from(
        content
            .height
            .saturating_sub(MENU_HEADER_ROWS + FOOTER_ROWS),
    )
    .max(1)
}

pub(super) fn dialog_content(area: Rect) -> Rect {
    area.inner(Margin {
        horizontal: theme::PANEL_PADDING,
        vertical: 1,
    })
}
