use ratatui::{
    Frame,
    crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEventKind},
    layout::{Alignment, Constraint, Layout, Margin, Rect},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap},
};
use texo::{preview::Preview, theme};

use super::{App, Focus};
use crate::{
    actions::{Action, ActionMenu},
    history::{self, Revision},
    projects::Projects,
    render_job::RenderJob,
};

const SCROLL_ROWS: u16 = 3;
const DIALOG_WIDTH: u16 = 62;
const DIALOG_HEIGHT: u16 = 9;
const HISTORY_ERROR_ROWS: u16 = 3;
const REVISION_ROWS: u16 = 2;

#[derive(Default)]
pub(super) struct HistoryState {
    pub revisions: Vec<Revision>,
    pub selection: ListState,
    pub error: Option<String>,
    pub view: Option<HistoricalView>,
    pub dialog: Option<HistoryDialog>,
}

pub(super) struct HistoricalView {
    pub revision: Revision,
    scroll: (u16, u16),
    pub preview: Preview,
    pub job: Option<RenderJob>,
    build: Option<texo::sandbox::CompiledDraft>,
    error: Option<String>,
}

pub(super) enum HistoryDialog {
    Menu(ActionMenu),
    Restore(Revision),
    Delete { revision: Revision, number: usize },
}

impl HistoricalView {
    pub(super) fn pdf_path(&self) -> Option<&std::path::Path> {
        if self.job.is_some() || self.error.is_some() {
            return None;
        }

        self.build.as_ref().map(|build| build.pdf_path.as_path())
    }

    fn source_lines(&self, theme: &theme::Theme) -> Vec<Line<'static>> {
        self.revision
            .source
            .lines()
            .enumerate()
            .map(|(index, line)| {
                Line::from(vec![
                    Span::styled(format!("{:>4} ", index + 1), theme.muted()),
                    Span::raw(line.to_owned()),
                ])
            })
            .collect()
    }
}

impl App {
    pub(super) fn refresh_history(&mut self) {
        let selected = self.selected_revision().map(|revision| revision.id);
        match history::revisions(&self.session.editor.path) {
            Ok(revisions) => {
                self.session.history.revisions = revisions.into_iter().rev().collect();
                self.session.history.error = None;
                let index = selected
                    .and_then(|id| {
                        self.session
                            .history
                            .revisions
                            .iter()
                            .position(|revision| revision.id == id)
                    })
                    .map_or(0, |index| index + 1);
                self.session.history.selection.select(Some(index));
            }
            Err(error) => self.session.history.error = Some(format!("History: {error:#}")),
        }
    }

    pub(super) fn open_history(&mut self) {
        if self.session.empty_workspace {
            self.session.status = "Create or import a resume first.".into();
            return;
        }

        self.refresh_history();
        self.projects_visible = true;
        self.projects.history_focused = true;
        self.focus = Focus::Projects;
    }

    pub(super) fn return_to_working_copy(&mut self) {
        self.session.history.view = None;
        self.session.status.clear();
        self.session.history.selection.select(Some(0));
    }

    fn selected_revision(&self) -> Option<Revision> {
        self.session
            .history
            .selection
            .selected()
            .and_then(|index| index.checked_sub(1))
            .and_then(|index| self.session.history.revisions.get(index))
            .cloned()
    }

    pub(super) fn open_selected_revision(&mut self) {
        let Some(revision) = self.selected_revision() else {
            self.return_to_working_copy();
            self.focus = Focus::Editor;
            return;
        };

        self.session.status.clear();
        self.session.editor.cancel_pending_commands();
        self.session.history.view = Some(HistoricalView {
            revision,
            scroll: (0, 0),
            preview: self.session.preview.empty_like(),
            job: None,
            build: None,
            error: None,
        });

        self.build_history_preview();
    }

    pub(super) fn build_history_preview(&mut self) {
        self.workspace_expansion = None;
        let Some(view) = &mut self.session.history.view else {
            return;
        };
        view.job = None;
        view.preview.clear();
        view.build = None;
        view.error = None;
        match RenderJob::draft(
            view.revision.source.clone(),
            self.session.editor.path.clone(),
        ) {
            Ok(job) => view.job = Some(job),
            Err(error) => view.error = Some(error.to_string()),
        }
    }

    pub(super) fn history_preview_loading(&self) -> bool {
        self.session
            .history
            .view
            .as_ref()
            .is_some_and(|view| view.job.is_some())
    }

    pub(super) fn receive_history_preview(&mut self) {
        let Some(view) = &mut self.session.history.view else {
            return;
        };
        let Some(result) = view.job.as_ref().and_then(RenderJob::poll) else {
            return;
        };
        view.job = None;
        match result {
            Ok(document) => {
                view.build = document.build;
                if let Err(error) = view.preview.set_pages(document.pages) {
                    view.error = Some(error.to_string());
                }
            }
            Err(error) => view.error = Some(format!("{error:#}")),
        }
    }

    pub(super) fn handle_history_key(&mut self, key: KeyEvent) {
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return;
        }
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                let current = self.session.history.selection.selected().unwrap_or(0);
                self.session
                    .history
                    .selection
                    .select(Some(current.saturating_sub(1)));
            }
            KeyCode::Down | KeyCode::Char('j') => {
                let current = self.session.history.selection.selected().unwrap_or(0);
                let last = self.session.history.revisions.len();
                self.session
                    .history
                    .selection
                    .select(Some((current + 1).min(last)));
            }
            KeyCode::Enter => self.open_selected_revision(),
            KeyCode::Char('m') => self.open_revision_menu(),
            KeyCode::Esc | KeyCode::Char('w') => self.return_to_working_copy(),
            KeyCode::Char('r') => {
                if self.session.proposal_review.is_some() {
                    self.session.status =
                        "Resolve the AI proposal before restoring a revision.".into();
                } else if let Some(revision) = self.selected_revision() {
                    self.session.history.dialog = Some(HistoryDialog::Restore(revision));
                }
            }
            KeyCode::Tab => {
                self.projects.history_focused = false;
            }
            _ => {}
        }
    }

    pub(super) fn open_revision_menu(&mut self) {
        if let Some(index) = self.session.history.selection.selected()
            && index > 0
            && index <= self.session.history.revisions.len()
        {
            let number = self.session.history.revisions.len() - index + 1;
            self.session.history.dialog =
                Some(HistoryDialog::Menu(ActionMenu::for_revision(number)));
        }
    }

    pub(super) fn handle_historical_source_key(&mut self, key: KeyEvent) {
        let theme = self.theme();
        if key.code == KeyCode::Char('m') && key.modifiers.is_empty() {
            if let Some(view) = &self.session.history.view {
                let index = self
                    .session
                    .history
                    .revisions
                    .iter()
                    .position(|revision| revision.id == view.revision.id);
                self.session
                    .history
                    .selection
                    .select(index.map(|index| index + 1));
            }
            self.open_revision_menu();
            return;
        }

        if key.code == KeyCode::Esc {
            self.return_to_working_copy();
            return;
        }
        let Some(view) = &mut self.session.history.view else {
            return;
        };
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => view.scroll.0 = view.scroll.0.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => view.scroll.0 = view.scroll.0.saturating_add(1),
            KeyCode::PageUp => view.scroll.0 = view.scroll.0.saturating_sub(SCROLL_ROWS),
            KeyCode::PageDown => view.scroll.0 = view.scroll.0.saturating_add(SCROLL_ROWS),
            KeyCode::Left => view.scroll.1 = view.scroll.1.saturating_sub(SCROLL_ROWS),
            KeyCode::Right => view.scroll.1 = view.scroll.1.saturating_add(SCROLL_ROWS),
            KeyCode::Home => view.scroll = (0, 0),
            _ => {}
        }

        let lines = view.source_lines(theme);
        let last_row = u16::try_from(lines.len().saturating_sub(1)).unwrap_or(u16::MAX);
        let last_column = lines.iter().map(Line::width).max().unwrap_or(0);
        view.scroll.0 = view.scroll.0.min(last_row);
        view.scroll.1 = view
            .scroll
            .1
            .min(u16::try_from(last_column).unwrap_or(u16::MAX));
    }

    pub(super) fn restore_history_revision(&mut self, revision: &Revision) -> anyhow::Result<()> {
        anyhow::ensure!(
            !self.session.assistant.is_running(),
            "Wait for or cancel the AI request before restoring"
        );
        anyhow::ensure!(
            self.session.proposal_review.is_none(),
            "Resolve the AI proposal before restoring"
        );

        let warning = self.session.editor.restore_revision(revision)?;

        self.session.assistant.cancel();
        self.session.job = None;
        self.return_to_working_copy();

        self.refresh_history();
        self.start_render();
        self.session.status = warning.unwrap_or_else(|| {
            format!(
                "Restored {}. Intervening revisions retained.",
                revision.label()
            )
        });
        Ok(())
    }

    fn delete_history_revision(&mut self, revision: &Revision) -> anyhow::Result<()> {
        history::delete(&self.session.editor.path, revision.id)?;

        let deleting_preview = self
            .session
            .history
            .view
            .as_ref()
            .is_some_and(|view| view.revision.id == revision.id);
        if deleting_preview {
            self.return_to_working_copy();
        }

        self.session.status = "Deleted revision. Working copy unchanged.".into();
        Ok(())
    }

    pub(super) fn handle_history_dialog(&mut self, event: Event, screen: Rect) {
        let Some(mut dialog) = self.session.history.dialog.take() else {
            return;
        };
        if let HistoryDialog::Menu(menu) = &mut dialog {
            let action = match event {
                Event::Key(key) => match key.code {
                    KeyCode::Esc => return,
                    KeyCode::Up | KeyCode::Char('k') => {
                        menu.move_selection(false);
                        None
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        menu.move_selection(true);
                        None
                    }
                    KeyCode::Enter => Some(menu.selected()),
                    _ => None,
                },
                Event::Mouse(mouse) if mouse.kind == MouseEventKind::Down(MouseButton::Left) => {
                    menu.click(screen, mouse.column, mouse.row)
                }
                _ => None,
            };
            if let Some(action) = action {
                match action {
                    Action::OpenRevision => self.open_selected_revision(),
                    Action::RestoreRevision => self
                        .handle_history_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE)),
                    Action::DeleteRevision => {
                        if let Some(revision) = self.selected_revision() {
                            let index = self.session.history.selection.selected().unwrap();
                            let number = self.session.history.revisions.len() - index + 1;
                            self.session.history.dialog =
                                Some(HistoryDialog::Delete { revision, number });
                        }
                    }
                    _ => {}
                }
                return;
            }
            self.session.history.dialog = Some(dialog);
            return;
        }

        match event {
            Event::Key(key) if key.code == KeyCode::Esc => return,
            Event::Key(key) if key.code == KeyCode::Enter => {
                let result = match &dialog {
                    HistoryDialog::Menu(_) => unreachable!(),
                    HistoryDialog::Restore(revision) => self.restore_history_revision(revision),
                    HistoryDialog::Delete { revision, .. } => {
                        self.delete_history_revision(revision)
                    }
                };
                match result {
                    Ok(()) => {
                        self.refresh_history();
                        return;
                    }
                    Err(error) => self.session.history.error = Some(format!("{error:#}")),
                }
            }
            _ => {}
        }
        self.session.history.dialog = Some(dialog);
    }

    pub(super) fn draw_history_sidebar(&mut self, frame: &mut Frame, area: Rect) {
        let theme = self.theme();
        frame.render_widget(Clear, area);
        frame.render_widget(Block::default().style(theme.text()), area);
        let inner = area.inner(Margin::new(1, 1));
        let filename = self
            .session
            .editor
            .path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy();
        let header = Rect {
            height: inner.height.min(1),
            ..inner
        };
        let [title, filename_area] = Layout::horizontal([
            Constraint::Length("History ".len() as u16),
            Constraint::Min(0),
        ])
        .areas(header);
        frame.render_widget(
            Paragraph::new("History").style(
                theme.pane_title(self.focus == Focus::Projects && self.projects.history_focused),
            ),
            title,
        );
        frame.render_widget(
            Paragraph::new(crate::projects::sidebar_text(
                &filename,
                filename_area.width,
            ))
            .alignment(Alignment::Right)
            .style(theme.muted()),
            filename_area,
        );
        if self.session.empty_workspace {
            return;
        }

        let content = Projects::history_content_area(area);
        let [working, entries, error_area] = self.history_entry_areas(content);
        let selected = self.session.history.selection.selected().unwrap_or(0);
        let working_surface = if selected == 0 && !self.session.show_proposed {
            theme.selection
        } else {
            theme.background
        };
        let working_status = if self.session.proposal_review.is_some() {
            if self.session.show_proposed {
                "Reviewing proposal"
            } else {
                "Reviewing current"
            }
        } else if self.session.editor.is_modified() {
            "Unsaved changes"
        } else {
            "Saved"
        };
        frame.render_widget(
            Paragraph::new(vec![
                Line::from("Working copy"),
                Line::styled(working_status, theme.muted_on(working_surface)),
            ])
            .style(theme.text().bg(working_surface)),
            working,
        );

        let count = self.session.history.revisions.len();
        let items = self
            .session
            .history
            .revisions
            .iter()
            .enumerate()
            .map(|(index, revision)| {
                let label = crate::projects::sidebar_text(
                    &format!("revision-{}", count - index),
                    entries.width.saturating_sub(2),
                );
                let padding = usize::from(entries.width).saturating_sub(label.len() + 1);
                let label = format!("{label}{}⋯", " ".repeat(padding));
                let timestamp = time::OffsetDateTime::from_unix_timestamp(revision.timestamp);
                let date = timestamp.map_or_else(
                    |_| "Unknown date".into(),
                    |date| {
                        format!(
                            "{:02}-{:02} {:02}:{:02}",
                            date.month() as u8,
                            date.day(),
                            date.hour(),
                            date.minute()
                        )
                    },
                );

                let surface = if selected == index + 1 {
                    theme.selection
                } else {
                    theme.background
                };
                ListItem::new(vec![
                    Line::from(label),
                    Line::styled(date, theme.muted_on(surface)),
                ])
            });
        // Keep the working copy outside the scrolling list so it always remains reachable.
        let mut state = ListState::default()
            .with_selected(selected.checked_sub(1))
            .with_offset(self.session.history.selection.offset());
        frame.render_stateful_widget(
            List::new(items).highlight_style(theme.text().bg(theme.selection)),
            entries,
            &mut state,
        );
        *self.session.history.selection.offset_mut() = state.offset();

        let hover = self.workspace_hover();
        hover.paint(frame, working, theme);
        if let Some(position) = hover.position()
            && let Some((_, row)) = revision_at(entries, position, state.offset(), count)
        {
            let menu = Rect::new(row.right() - 1, row.y, 1, row.height);
            let revision = Rect {
                width: row.width - 1,
                ..row
            };
            hover.paint_each(frame, [revision, menu], theme);
        }

        if let Some(error) = &self.session.history.error {
            frame.render_widget(
                Paragraph::new(error.as_str()).style(theme.on(theme.error, theme.background)),
                error_area,
            );
        }
    }

    fn history_entry_areas(&self, content: Rect) -> [Rect; 3] {
        let error_rows = if self.session.history.error.is_some() {
            HISTORY_ERROR_ROWS
        } else {
            0
        };
        Layout::vertical([
            Constraint::Length(REVISION_ROWS),
            Constraint::Min(0),
            Constraint::Length(error_rows),
        ])
        .areas(content)
    }

    pub(super) fn history_mouse(
        &mut self,
        mouse: ratatui::crossterm::event::MouseEvent,
        area: Rect,
    ) -> bool {
        let layout = self.workspace_layout(area);
        if layout.files.contains((mouse.column, mouse.row).into()) {
            if mouse.kind == MouseEventKind::Down(MouseButton::Left) {
                self.focus = Focus::Projects;
                self.projects.history_focused = true;
                let content = Projects::history_content_area(layout.files);
                let [working, entries, _] = self.history_entry_areas(content);
                let position = (mouse.column, mouse.row).into();
                if working.contains(position) {
                    self.return_to_working_copy();
                    self.focus = Focus::Editor;
                } else if let Some((index, row)) = revision_at(
                    entries,
                    position,
                    self.session.history.selection.offset(),
                    self.session.history.revisions.len(),
                ) {
                    self.session.history.selection.select(Some(index + 1));
                    if mouse.column == row.right() - 1 {
                        self.open_revision_menu();
                    } else {
                        self.open_selected_revision();
                    }
                }
            } else {
                let code = match mouse.kind {
                    MouseEventKind::ScrollUp => Some(KeyCode::Up),
                    MouseEventKind::ScrollDown => Some(KeyCode::Down),
                    _ => None,
                };
                if let Some(code) = code {
                    self.handle_history_key(KeyEvent::new(code, KeyModifiers::NONE));
                }
            }
            return true;
        }
        if self.session.history.view.is_some()
            && layout.editor.contains((mouse.column, mouse.row).into())
        {
            let code = match mouse.kind {
                MouseEventKind::ScrollUp => Some(KeyCode::PageUp),
                MouseEventKind::ScrollDown => Some(KeyCode::PageDown),
                MouseEventKind::Down(MouseButton::Left) => {
                    self.focus = Focus::Editor;
                    None
                }
                _ => None,
            };
            if let Some(code) = code {
                self.handle_historical_source_key(KeyEvent::new(code, KeyModifiers::NONE));
            }
            return true;
        }
        false
    }

    pub(super) fn draw_historical_source(&self, frame: &mut Frame, area: Rect) {
        let theme = self.theme();
        let Some(view) = &self.session.history.view else {
            return;
        };
        let [title, body] =
            Layout::vertical([Constraint::Length(2), Constraint::Min(0)]).areas(area);
        let label = format!(
            "History · read-only · {} · {} UTC",
            view.revision.label(),
            view.revision.date_label()
        );
        let subtitle = "m Actions · Esc Working copy";
        frame.render_widget(
            Paragraph::new(vec![
                Line::styled(label, theme.dialog_title()),
                Line::styled(subtitle, theme.muted()),
            ]),
            title,
        );
        let lines = view.source_lines(theme);
        frame.render_widget(Paragraph::new(lines).scroll(view.scroll), body);
    }

    pub(super) fn draw_history_pdf(&mut self, frame: &mut Frame, area: Rect) {
        let theme = self.theme();
        let overlay = self.overlay_open();
        let Some(view) = &mut self.session.history.view else {
            return;
        };
        let [title, body] =
            Layout::vertical([Constraint::Length(2), Constraint::Min(0)]).areas(area);
        let label = format!(
            "History PDF · {} · {}%",
            view.revision.label(),
            view.preview.zoom_percent()
        );
        if let Some(error) = &view.error {
            frame.render_widget(
                Paragraph::new(format!("Historical build failed\n{error}"))
                    .wrap(Wrap { trim: false })
                    .style(theme.on(theme.error, theme.background)),
                body,
            );
        } else if view.job.is_some() {
            view.preview.draw_loading(frame, body, theme);
        } else if view.preview.uses_basic_rendering() {
            self.draw_basic_preview(frame, body, overlay);
        } else if overlay {
            view.preview.draw_cached(frame, body, theme);
        } else {
            view.preview.draw_with_theme(frame, body, theme);
        }
        let heading = if let Some(destination) = self.hovered_pdf_link() {
            let label = crate::projects::sidebar_text(destination, title.width);
            Line::styled(label, super::workspace_view::pdf_link_style(theme))
        } else {
            Line::styled(label, theme.pane_title(true))
        };
        frame.render_widget(
            Paragraph::new(vec![
                heading,
                Line::styled("Current dependencies · source history only", theme.muted()),
            ]),
            title,
        );
    }

    pub(super) fn draw_history_dialog(&mut self, frame: &mut Frame, hover: crate::hover::Hover) {
        let theme = self.theme();
        if let Some(HistoryDialog::Menu(menu)) = &mut self.session.history.dialog {
            menu.draw(frame, hover, theme);
            return;
        }
        let Some(dialog) = &self.session.history.dialog else {
            return;
        };
        let screen = frame.area();
        let width = screen.width.min(DIALOG_WIDTH);
        let height = screen.height.min(DIALOG_HEIGHT);
        let area = Rect::new(
            (screen.width - width) / 2,
            (screen.height - height) / 2,
            width,
            height,
        );
        frame.render_widget(Clear, area);
        let title = match dialog {
            HistoryDialog::Menu(_) => unreachable!(),
            HistoryDialog::Restore(_) => "Restore revision?",
            HistoryDialog::Delete { .. } => "Delete revision?",
        };
        let block = Block::default()
            .borders(Borders::ALL)
            .title(title)
            .style(theme.dialog());
        let inner = block.inner(area).inner(Margin::new(1, 0));
        frame.render_widget(block, area);
        let [body, error, footer] = Layout::vertical([
            Constraint::Min(1),
            Constraint::Length(2),
            Constraint::Length(1),
        ])
        .areas(inner);
        match dialog {
            HistoryDialog::Menu(_) => unreachable!(),
            HistoryDialog::Restore(revision) => {
                let message = format!(
                    "Restore {}? Unsaved work will be kept as a recovery checkpoint. All revisions remain.",
                    revision.label()
                );
                frame.render_widget(Paragraph::new(message).wrap(Wrap { trim: false }), body);
            }
            HistoryDialog::Delete { number, .. } => {
                let message = format!(
                    "Permanently delete revision-{number}? This cannot be undone. Your working copy will not change."
                );
                frame.render_widget(Paragraph::new(message).wrap(Wrap { trim: false }), body);
            }
        }
        frame.render_widget(
            Paragraph::new(self.session.history.error.as_deref().unwrap_or(""))
                .wrap(Wrap { trim: false })
                .style(theme.muted()),
            error,
        );
        frame.render_widget(
            Paragraph::new("Enter Confirm · Esc Cancel").style(theme.muted()),
            footer,
        );
    }
}

fn revision_at(
    entries: Rect,
    point: ratatui::layout::Position,
    offset: usize,
    count: usize,
) -> Option<(usize, Rect)> {
    if !entries.contains(point) {
        return None;
    }
    let row = (point.y - entries.y) / REVISION_ROWS;
    let index = offset + usize::from(row);
    let area = Rect::new(
        entries.x,
        entries.y + row * REVISION_ROWS,
        entries.width,
        REVISION_ROWS,
    );
    (index < count && area.bottom() <= entries.bottom()).then_some((index, area))
}
