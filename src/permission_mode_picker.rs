use std::{
    ops::Range,
    path::{Path, PathBuf},
};

use ratatui::{
    Frame,
    crossterm::event::{Event, KeyCode, KeyEventKind, MouseButton, MouseEventKind},
    layout::{Constraint, Layout, Position, Rect},
    text::Line,
    widgets::{List, ListItem, Paragraph, Wrap},
};
use texo::theme;

use crate::{
    config::{FilePermissionMode, Settings},
    hover::Hover,
};

const TITLE: &str = "Resume file permissions";
const SCOPE: &str = concat!(
    "For Texo resume tools outside the workspace.\n",
    "Name the folder for automatic searches.\n",
    "Your provider receives filenames and sizes.",
);
const ROW_HEIGHT: u16 = 2;
const MIN_PICKER_WIDTH: u16 = 26;
const HEADING_CURRENT_AND_FOOTER_ROWS: u16 = 3;
const OPTIONS: [FilePermissionMode; 4] = [
    FilePermissionMode::Ask,
    FilePermissionMode::ApproveSearches,
    FilePermissionMode::FullAccess,
    FilePermissionMode::WorkspaceOnly,
];
const SAVED_APPROVALS: usize = OPTIONS.len();
const CHOICE_COUNT: usize = OPTIONS.len() + 1;

impl FilePermissionMode {
    fn picker_copy(self) -> (&'static str, &'static str) {
        match self {
            Self::Ask => ("Ask for approval", "Ask for new searches and imports"),
            Self::ApproveSearches => ("Approve searches", "Ask before new imports"),
            Self::FullAccess => ("Full resume file access", "Search & import without prompts"),
            Self::WorkspaceOnly => ("Workspace only", "Block outside search and import"),
        }
    }
}

pub(super) enum PickerAction {
    Stay,
    Close,
    SavedApprovals,
}

pub(super) struct PermissionModePicker {
    pub(super) path: PathBuf,
    current: Option<FilePermissionMode>,
    selected: usize,
    error: String,
}

impl PermissionModePicker {
    pub(super) fn new(path: &Path) -> Self {
        let (current, error) = match Settings::load(path) {
            Ok(settings) => (Some(settings.file_permission_mode), String::new()),
            Err(error) => (None, error.to_string()),
        };
        let selected = OPTIONS
            .iter()
            .position(|mode| Some(*mode) == current)
            .unwrap_or(0);

        Self {
            path: path.into(),
            current,
            selected,
            error,
        }
    }

    fn activate(&mut self) -> PickerAction {
        if self.selected == SAVED_APPROVALS {
            return PickerAction::SavedApprovals;
        }

        let mode = OPTIONS[self.selected];
        match Settings::save_file_permission_mode(&self.path, mode) {
            Ok(()) => PickerAction::Close,
            Err(error) => {
                self.error = error.to_string();
                PickerAction::Stay
            }
        }
    }

    pub(super) fn handle(&mut self, event: &Event, area: Rect) -> PickerAction {
        match event {
            Event::Key(key) if key.kind == KeyEventKind::Press => match key.code {
                KeyCode::Esc => return PickerAction::Close,
                KeyCode::Enter if key.modifiers.is_empty() => {
                    let options = self.layout(area).options;
                    if options.width >= MIN_PICKER_WIDTH
                        && self.visible(options).contains(&self.selected)
                    {
                        return self.activate();
                    }
                }
                KeyCode::Up | KeyCode::BackTab | KeyCode::Char('k') => {
                    self.selected = (self.selected + CHOICE_COUNT - 1) % CHOICE_COUNT;
                }
                KeyCode::Down | KeyCode::Tab | KeyCode::Char('j') => {
                    self.selected = (self.selected + 1) % CHOICE_COUNT;
                }
                _ => {}
            },
            Event::Mouse(mouse) if mouse.kind == MouseEventKind::Down(MouseButton::Left) => {
                let layout = self.layout(area);
                let position = Position::new(mouse.column, mouse.row);
                if layout.options.contains(position) {
                    let offset = usize::from((mouse.row - layout.options.y) / ROW_HEIGHT);
                    if let Some(index) = self.visible(layout.options).nth(offset) {
                        self.selected = index;
                        // A pointer selects a mode row. Enter commits it, as with keyboard movement.
                        if index == SAVED_APPROVALS {
                            return PickerAction::SavedApprovals;
                        }
                    }
                }
            }
            _ => {}
        }
        PickerAction::Stay
    }

    pub(super) fn required_height(&self, width: u16) -> u16 {
        HEADING_CURRENT_AND_FOOTER_ROWS
            + self.scope_rows(width)
            + self.error_rows()
            + CHOICE_COUNT as u16 * ROW_HEIGHT
    }

    fn scope_rows(&self, width: u16) -> u16 {
        textwrap::wrap(SCOPE, usize::from(width.max(1))).len() as u16
    }

    fn error_rows(&self) -> u16 {
        if self.error.is_empty() { 0 } else { 2 }
    }

    fn layout(&self, area: Rect) -> PickerLayout {
        let available_for_scope = area
            .height
            .saturating_sub(self.error_rows() + ROW_HEIGHT + HEADING_CURRENT_AND_FOOTER_ROWS);
        let scope_rows = self.scope_rows(area.width).min(available_for_scope);
        let [heading, current, scope, options, error, footer] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(scope_rows),
            Constraint::Min(0),
            Constraint::Length(self.error_rows()),
            Constraint::Length(1),
        ])
        .areas(area);

        PickerLayout {
            heading,
            current,
            scope,
            options,
            error,
            footer,
        }
    }

    fn visible(&self, area: Rect) -> Range<usize> {
        let capacity = usize::from(area.height / ROW_HEIGHT).min(CHOICE_COUNT);
        let first = self.selected.saturating_add(1).saturating_sub(capacity);
        first..(first + capacity).min(CHOICE_COUNT)
    }

    pub(super) fn draw(&self, frame: &mut Frame, area: Rect, hover: Hover, theme: &theme::Theme) {
        let layout = self.layout(area);
        frame.render_widget(
            Paragraph::new(TITLE).style(theme.pane_title(true)),
            layout.heading,
        );
        let current = self
            .current
            .map_or("Unavailable", |mode| mode.picker_copy().0);
        frame.render_widget(
            Paragraph::new(format!("Current: {current}")),
            layout.current,
        );
        frame.render_widget(
            Paragraph::new(SCOPE)
                .style(theme.muted())
                .wrap(Wrap { trim: true }),
            layout.scope,
        );

        let options = self
            .visible(layout.options)
            .map(|index| self.row(index, theme));
        frame.render_widget(List::new(options), layout.options);

        let visible = self.visible(layout.options);
        for row in 0..visible.len() as u16 {
            let area = Rect::new(
                layout.options.x,
                layout.options.y + row * ROW_HEIGHT,
                layout.options.width,
                ROW_HEIGHT,
            );
            hover.paint(frame, area, theme);
        }

        frame.render_widget(
            Paragraph::new(self.error.as_str())
                .style(theme.on(theme.error, theme.background))
                .wrap(Wrap { trim: true }),
            layout.error,
        );
        frame.render_widget(
            Paragraph::new(theme.shortcuts(&[
                ("↑↓", "Move"),
                ("Enter", "Select"),
                ("Esc", "Back"),
            ])),
            layout.footer,
        );
    }

    fn row(&self, index: usize, theme: &theme::Theme) -> ListItem<'static> {
        let (label, capability) = OPTIONS.get(index).map_or(
            ("Saved file approvals", "Review or revoke saved approvals"),
            |mode| mode.picker_copy(),
        );
        let selected = self.selected == index;
        let marker = if selected { "›" } else { " " };
        let selected_style = theme.filled(theme.primary);
        let capability_style = if selected {
            selected_style
        } else {
            theme.muted()
        };
        let lines = vec![
            Line::raw(format!("{marker} {label}")),
            Line::styled(format!("  {capability}"), capability_style),
        ];

        let style = if selected {
            selected_style
        } else {
            theme.text()
        };
        ListItem::new(lines).style(style)
    }
}

struct PickerLayout {
    heading: Rect,
    current: Rect,
    scope: Rect,
    options: Rect,
    error: Rect,
    footer: Rect,
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::crossterm::event::{KeyEvent, KeyModifiers};

    #[test]
    fn enter_cannot_save_a_mode_when_the_selected_choice_is_hidden() -> anyhow::Result<()> {
        let fixture = tempfile::tempdir()?;
        let path = fixture.path().join("config.toml");
        let mut picker = PermissionModePicker::new(&path);
        let tiny = Rect::new(0, 0, 24, 5);

        let key = |code| Event::Key(KeyEvent::new(code, KeyModifiers::NONE));
        picker.handle(&key(KeyCode::Down), tiny);
        picker.handle(&key(KeyCode::Down), tiny);
        assert!(matches!(
            picker.handle(&key(KeyCode::Enter), tiny),
            PickerAction::Stay
        ));
        assert_eq!(
            Settings::load(&path)?.file_permission_mode,
            FilePermissionMode::Ask
        );

        Ok(())
    }
}
