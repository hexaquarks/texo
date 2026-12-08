use std::{ops::Range, path::Path};

use ratatui::{
    Frame,
    crossterm::event::{Event, KeyCode, KeyEventKind, MouseButton, MouseEventKind},
    layout::{Alignment, Constraint, Layout, Position, Rect},
    text::{Line, Span},
    widgets::{List, ListItem, Paragraph, Wrap},
};
use texo::{
    file_permissions::{FileOperation, FilePermission, FilePermissions},
    theme,
};

use crate::hover::Hover;

use super::{
    Assistant,
    permission_mode_picker::{PermissionModePicker, PickerAction},
};

const MAX_LIST_ROWS: u16 = 5;
const REVOKE_BUTTON_WIDTH: u16 = 13;
const ROOMY_PANEL_ROWS: u16 = 12;

impl Assistant {
    pub fn open_permissions_panel(&mut self, settings_path: &Path) {
        self.clear_transcript_selection();
        self.clear_input();
        self.permissions_panel = Some(PermissionsPanel::Mode(PermissionModePicker::new(
            settings_path,
        )));
    }

    pub fn permissions_panel_open(&self) -> bool {
        self.permissions_panel.is_some()
    }

    pub fn handle_permissions_panel(&mut self, event: &Event, chat_area: Rect) -> bool {
        let area = Self::permissions_panel_area(chat_area);
        match event {
            Event::Mouse(mouse) if area.contains(Position::new(mouse.column, mouse.row)) => {}
            Event::Key(_) | Event::Paste(_) => {}
            _ => return false,
        }

        let Some(panel) = self.permissions_panel.take() else {
            return false;
        };

        self.permissions_panel = match panel {
            PermissionsPanel::Mode(mut picker) => match picker.handle(event, area) {
                PickerAction::Stay => Some(PermissionsPanel::Mode(picker)),
                PickerAction::Close => None,
                PickerAction::SavedApprovals => {
                    let grants = ChatPermissions::new(&picker.path);
                    Some(PermissionsPanel::Saved { picker, grants })
                }
            },
            PermissionsPanel::Saved { picker, mut grants } => {
                if grants.handle(event, area) {
                    Some(PermissionsPanel::Mode(picker))
                } else {
                    Some(PermissionsPanel::Saved { picker, grants })
                }
            }
        };
        true
    }
}

pub(super) enum PermissionsPanel {
    Mode(PermissionModePicker),
    Saved {
        picker: PermissionModePicker,
        grants: ChatPermissions,
    },
}

impl PermissionsPanel {
    pub(super) fn required_height(&self, width: u16) -> Option<u16> {
        match self {
            Self::Mode(picker) => Some(picker.required_height(width)),
            Self::Saved { .. } => None,
        }
    }

    pub(super) fn draw(&self, frame: &mut Frame, area: Rect, hover: Hover, theme: &theme::Theme) {
        match self {
            Self::Mode(picker) => picker.draw(frame, area, hover, theme),
            Self::Saved { grants, .. } => grants.draw(frame, area, hover, theme),
        }
    }
}

pub(super) struct ChatPermissions {
    store: FilePermissions,
    grants: Vec<FilePermission>,
    selected: usize,
    detail_offset: usize,
    notice: String,
    error: String,
}

impl ChatPermissions {
    fn new(settings_path: &Path) -> Self {
        let mut panel = Self {
            store: FilePermissions::new(settings_path),
            grants: Vec::new(),
            selected: 0,
            detail_offset: 0,
            notice: String::new(),
            error: String::new(),
        };
        panel.refresh();
        panel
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

    // Return true when Esc should go back to the mode picker.
    fn handle(&mut self, event: &Event, area: Rect) -> bool {
        let layout = PermissionLayout::new(area, self.grants.len());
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

    fn detail_lines(&self, width: u16, theme: &theme::Theme) -> Vec<Line<'static>> {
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
            let scope = format!("{label} {path:?}");
            let wrapped = textwrap::wrap(&scope, &options);

            for (index, line) in wrapped.into_iter().enumerate() {
                if index == 0
                    && let Some(value) = line.strip_prefix(label)
                {
                    lines.push(Line::from(vec![
                        Span::styled(label, theme.muted()),
                        Span::raw(value.to_owned()),
                    ]));
                } else {
                    lines.push(Line::raw(line.into_owned()));
                }
            }
        }
        lines
    }

    fn scroll_details(&mut self, area: Rect, forward: bool) {
        let page = usize::from(area.height);
        let max_offset = self
            .detail_lines(area.width, &theme::TEXO)
            .len()
            .saturating_sub(page);
        let offset = self.detail_offset.min(max_offset);
        self.detail_offset = if forward {
            (offset + page).min(max_offset)
        } else {
            offset.saturating_sub(page)
        };
    }

    pub(super) fn draw(&self, frame: &mut Frame, area: Rect, hover: Hover, theme: &theme::Theme) {
        let layout = PermissionLayout::new(area, self.grants.len());
        frame.render_widget(
            Paragraph::new("Remembered file permissions").style(theme.pane_title(true)),
            layout.heading,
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
            self.draw_grants(frame, &layout, hover, theme)
        };

        let (message, color) = if self.error.is_empty() {
            (&self.notice, theme.success)
        } else {
            (&self.error, theme.error)
        };
        frame.render_widget(
            Paragraph::new(message.as_str())
                .style(theme.on(color, theme.background))
                .wrap(Wrap { trim: true }),
            layout.status,
        );
        self.draw_footer(frame, &layout, details_scroll, hover, theme);
    }

    fn draw_grants(
        &self,
        frame: &mut Frame,
        layout: &PermissionLayout,
        hover: Hover,
        theme: &theme::Theme,
    ) -> bool {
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
                theme.filled(theme.primary)
            } else {
                theme.text()
            };

            let text = format!("{operation:<11} {name:?}");
            let label = crate::projects::sidebar_text(&text, layout.list.width);
            ListItem::new(label).style(style)
        });
        frame.render_widget(List::new(entries), layout.list);
        let visible = self.visible_grants(layout.list);
        for row in 0..visible.len() as u16 {
            hover.paint(
                frame,
                Rect::new(layout.list.x, layout.list.y + row, layout.list.width, 1),
                theme,
            );
        }

        let mut lines = self.detail_lines(layout.details.width, theme);
        let visible_rows = usize::from(layout.details.height);
        let max_offset = lines.len().saturating_sub(visible_rows);
        let offset = self.detail_offset.min(max_offset);
        lines.drain(..offset);
        frame.render_widget(Paragraph::new(lines), layout.details);
        max_offset > 0
    }

    fn draw_footer(
        &self,
        frame: &mut Frame,
        layout: &PermissionLayout,
        details_scroll: bool,
        hover: Hover,
        theme: &theme::Theme,
    ) {
        let mut hints = vec![("Esc", "Back")];
        let optional_hints = [
            details_scroll.then_some(("PgUp/Dn", "Scroll")),
            (self.grants.len() > 1).then_some(("↑↓", "Select")),
        ];
        let hints_width = usize::from(layout.hints.width);
        for hint in optional_hints.into_iter().flatten() {
            hints.push(hint);
            if theme.shortcuts(&hints).width() > hints_width {
                hints.pop();
            }
        }

        frame.render_widget(Paragraph::new(theme.shortcuts(&hints)), layout.hints);
        if !self.grants.is_empty() {
            let label = Line::from(vec![Span::raw(" Revoke "), theme.keycap("Del")]);
            frame.render_widget(
                Paragraph::new(label)
                    .alignment(Alignment::Center)
                    .style(theme.text().bg(theme.selection)),
                layout.revoke,
            );
            hover.paint(frame, layout.revoke, theme);
        }
    }
}

struct PermissionLayout {
    heading: Rect,
    list: Rect,
    details: Rect,
    status: Rect,
    hints: Rect,
    revoke: Rect,
}

impl PermissionLayout {
    fn new(area: Rect, grants: usize) -> Self {
        let list_capacity = MAX_LIST_ROWS.min(area.height / 3);
        let list_rows = grants.min(usize::from(list_capacity)) as u16;
        let roomy = area.height >= ROOMY_PANEL_ROWS;
        let gap = u16::from(list_rows > 0 && roomy);
        let status_rows = if roomy { 2 } else { 1 };

        let [heading, list, _, details, status, footer] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(list_rows),
            Constraint::Length(gap),
            Constraint::Fill(1),
            Constraint::Length(status_rows),
            Constraint::Length(1),
        ])
        .areas(area);

        let button_width = if grants == 0 { 0 } else { REVOKE_BUTTON_WIDTH };
        let [hints, revoke] =
            Layout::horizontal([Constraint::Fill(1), Constraint::Length(button_width)])
                .areas(footer);
        Self {
            heading,
            list,
            details,
            status,
            hints,
            revoke,
        }
    }
}
