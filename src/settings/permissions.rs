use std::{ops::Range, path::Path};

use ratatui::{
    Frame,
    crossterm::event::{Event, KeyCode, KeyEventKind, MouseButton, MouseEventKind},
    layout::{Alignment, Constraint, Layout, Margin, Position, Rect},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, List, ListItem, Paragraph, Wrap},
};
use texo::{
    file_permissions::{FileOperation, FilePermission, FilePermissions},
    theme,
};

use super::SettingsDialog;

const MAX_LIST_ROWS: u16 = 5;
const EMPTY_DIALOG_HEIGHT: u16 = 7;
const DETAILS_DIALOG_HEIGHT: u16 = 12;
const REVOKE_BUTTON_WIDTH: u16 = 13;
const ROOMY_PANEL_ROWS: u16 = 12;

pub(super) struct PermissionsDialog {
    store: FilePermissions,
    grants: Vec<FilePermission>,
    selected: usize,
    detail_offset: usize,
    notice: String,
    error: String,
}

impl PermissionsDialog {
    pub(super) fn new(settings_path: &Path) -> Self {
        let mut dialog = Self {
            store: FilePermissions::new(settings_path),
            grants: Vec::new(),
            selected: 0,
            detail_offset: 0,
            notice: String::new(),
            error: String::new(),
        };
        dialog.refresh();
        dialog
    }

    fn refresh(&mut self) {
        match self.store.list() {
            Ok(grants) => {
                self.grants = grants;
                self.select(self.selected);
                self.error.clear();
            }
            Err(error) => {
                self.grants.clear();
                self.error = error.to_string();
            }
        }
    }

    fn select(&mut self, index: usize) {
        self.selected = index.min(self.grants.len().saturating_sub(1));
        self.detail_offset = 0;
    }

    fn revoke_selected(&mut self) {
        let Some(grant) = self.grants.get(self.selected) else {
            return;
        };

        match self.store.revoke(grant) {
            Ok(()) => {
                self.notice = "Permission revoked.".into();
                self.refresh();
            }
            Err(error) => {
                self.notice.clear();
                self.error = error.to_string();
            }
        }
    }

    // Return true when Esc should take the user back to Settings.
    pub(super) fn handle(&mut self, event: Event, screen: Rect) -> bool {
        let layout = PermissionLayout::new(screen, self.grants.len());
        match event {
            Event::Key(key) => match key.code {
                KeyCode::Esc => return true,
                KeyCode::Down | KeyCode::Char('j') => self.select(self.selected + 1),
                KeyCode::Up | KeyCode::Char('k') => self.select(self.selected.saturating_sub(1)),
                KeyCode::PageDown => self.scroll_details(layout.details, true),
                KeyCode::PageUp => self.scroll_details(layout.details, false),
                KeyCode::Delete if key.kind == KeyEventKind::Press => self.revoke_selected(),
                _ => {}
            },
            Event::Mouse(mouse) => {
                let position = Position::new(mouse.column, mouse.row);
                match mouse.kind {
                    MouseEventKind::Down(MouseButton::Left) if layout.revoke.contains(position) => {
                        self.revoke_selected();
                    }
                    MouseEventKind::Down(MouseButton::Left) if layout.list.contains(position) => {
                        let visible = self.visible_grants(layout.list);
                        self.select(visible.start + usize::from(position.y - layout.list.y));
                    }
                    MouseEventKind::ScrollDown if layout.details.contains(position) => {
                        self.scroll_details(layout.details, true);
                    }
                    MouseEventKind::ScrollUp if layout.details.contains(position) => {
                        self.scroll_details(layout.details, false);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        false
    }

    fn visible_grants(&self, area: Rect) -> Range<usize> {
        let rows = usize::from(area.height);
        let start = self.selected.saturating_add(1).saturating_sub(rows);
        start..self.grants.len().min(start + rows)
    }

    fn detail_lines(&self, width: u16) -> Vec<Line<'static>> {
        let Some(grant) = self.grants.get(self.selected).filter(|_| width > 0) else {
            return Vec::new();
        };

        let target_label = match grant.operation() {
            FileOperation::ReadFile => "File",
            FileOperation::ListDirectory => "Folder",
        };
        let options = textwrap::Options::new(usize::from(width))
            .word_splitter(textwrap::WordSplitter::NoHyphenation);
        let mut lines = Vec::new();

        for (label, path) in [
            (target_label, grant.path()),
            ("Workspace", grant.workspace()),
        ] {
            lines.push(Line::styled(label, theme::muted()));
            let path = format!("{path:?}");
            lines.extend(
                textwrap::wrap(&path, &options)
                    .into_iter()
                    .map(|line| Line::raw(line.into_owned())),
            );
        }
        lines
    }

    fn scroll_details(&mut self, area: Rect, forward: bool) {
        let page = usize::from(area.height);
        let max_offset = self.detail_lines(area.width).len().saturating_sub(page);
        let offset = self.detail_offset.min(max_offset);
        self.detail_offset = if forward {
            (offset + page).min(max_offset)
        } else {
            offset.saturating_sub(page)
        };
    }

    pub(super) fn draw(&self, frame: &mut Frame) {
        let layout = PermissionLayout::new(frame.area(), self.grants.len());
        frame.render_widget(Clear, layout.area);
        frame.render_widget(
            Block::default()
                .title(" Remembered file permissions ")
                .borders(Borders::ALL)
                .border_style(theme::dialog_title())
                .style(theme::dialog()),
            layout.area,
        );

        let details_scroll = if self.grants.is_empty() {
            if self.error.is_empty() {
                frame.render_widget(
                    Paragraph::new("No remembered file permissions.").wrap(Wrap { trim: true }),
                    layout.details,
                );
            }
            false
        } else {
            self.draw_grants(frame, &layout)
        };

        let (message, color) = if self.error.is_empty() {
            (&self.notice, theme::GREEN)
        } else {
            (&self.error, theme::ERROR)
        };
        frame.render_widget(
            Paragraph::new(message.as_str())
                .style(theme::dialog().fg(color))
                .wrap(Wrap { trim: true }),
            layout.status,
        );
        self.draw_footer(frame, &layout, details_scroll);
    }

    fn draw_grants(&self, frame: &mut Frame, layout: &PermissionLayout) -> bool {
        let entries = self.visible_grants(layout.list).map(|index| {
            let grant = &self.grants[index];
            let operation = match grant.operation() {
                FileOperation::ReadFile => "Read file",
                FileOperation::ListDirectory => "List names",
            };
            let name = grant
                .path()
                .file_name()
                .unwrap_or_else(|| grant.path().as_os_str());
            let style = if index == self.selected {
                theme::dialog().fg(theme::BACKGROUND).bg(theme::ACCENT)
            } else {
                theme::dialog()
            };

            let text = format!("{operation:<11} {name:?}");
            let label = crate::projects::sidebar_text(&text, layout.list.width);
            ListItem::new(label).style(style)
        });
        frame.render_widget(List::new(entries), layout.list);

        let mut lines = self.detail_lines(layout.details.width);
        let visible_rows = usize::from(layout.details.height);
        let max_offset = lines.len().saturating_sub(visible_rows);
        let offset = self.detail_offset.min(max_offset);
        lines.drain(..offset);
        frame.render_widget(Paragraph::new(lines), layout.details);
        max_offset > 0
    }

    fn draw_footer(&self, frame: &mut Frame, layout: &PermissionLayout, details_scroll: bool) {
        let mut hints = vec![("Esc", "Back")];
        if self.grants.len() > 1 {
            hints.push(("↑↓", "Select"));
        }
        if details_scroll {
            hints.push(("PgUp/PgDn", "Scroll"));
        }
        while hints.len() > 1 && theme::shortcuts(&hints).width() > usize::from(layout.hints.width)
        {
            hints.pop();
        }

        frame.render_widget(Paragraph::new(theme::shortcuts(&hints)), layout.hints);
        if !self.grants.is_empty() {
            let label = Line::from(vec![Span::raw(" Revoke "), theme::keycap("Del")]);
            frame.render_widget(
                Paragraph::new(label)
                    .alignment(Alignment::Center)
                    .style(theme::dialog().bg(theme::SELECTION)),
                layout.revoke,
            );
        }
    }
}

struct PermissionLayout {
    area: Rect,
    list: Rect,
    details: Rect,
    status: Rect,
    hints: Rect,
    revoke: Rect,
}

impl PermissionLayout {
    fn new(screen: Rect, grants: usize) -> Self {
        let list_rows = grants.min(usize::from(MAX_LIST_ROWS)) as u16;
        let desired_height = if grants == 0 {
            EMPTY_DIALOG_HEIGHT
        } else {
            DETAILS_DIALOG_HEIGHT + list_rows
        };

        let bounds = SettingsDialog::area(screen);
        let height = bounds.height.min(desired_height);
        let area = Rect::new(
            bounds.x,
            bounds.y + (bounds.height - height) / 2,
            bounds.width,
            height,
        );
        let inner = area.inner(Margin::new(2, 1));
        let list_rows = list_rows.min(inner.height / 3);
        let roomy = inner.height >= ROOMY_PANEL_ROWS;
        let gap = u16::from(list_rows > 0 && roomy);
        let status_rows = if roomy { 2 } else { 1 };
        let [_, list, _, details, status, footer] = Layout::vertical([
            Constraint::Length(gap),
            Constraint::Length(list_rows),
            Constraint::Length(gap),
            Constraint::Fill(1),
            Constraint::Length(status_rows),
            Constraint::Length(1),
        ])
        .areas(inner);

        let button_width = if grants == 0 { 0 } else { REVOKE_BUTTON_WIDTH };
        let [hints, revoke] =
            Layout::horizontal([Constraint::Fill(1), Constraint::Length(button_width)])
                .areas(footer);
        Self {
            area,
            list,
            details,
            status,
            hints,
            revoke,
        }
    }
}
