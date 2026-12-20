use std::time::Duration;

use ratatui::{
    Frame,
    buffer::Buffer,
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind},
    layout::{Alignment, Constraint, Layout, Margin, Position, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, List, ListState, Padding, Paragraph, Widget},
};
use ratatui_textarea::{CursorMove, TextArea};
use texo::{auth::Provider, theme};
use unicode_segmentation::UnicodeSegmentation;

use crate::hover::Hover;

use super::{
    Assistant, CHAT_COMMANDS, TranscriptGesture,
    chat_transcript::{grapheme_width, pending_marker, transcript_rows},
};

const MIN_INPUT_HEIGHT: u16 = 3;
const INPUT_VERTICAL_PADDING: u16 = 1;
pub(super) const MAX_INPUT_ROWS: u16 = 6;
const MIN_HISTORY_ROWS: u16 = 2;
const CHAT_VERTICAL_PADDING: u16 = 1;
const HEADER_HEIGHT: u16 = 1;
const HEADER_GAP: u16 = 1;
const REVIEW_CONTROLS_HEIGHT: u16 = 2;

const CHAT_TITLE_WIDTH: u16 = 13;

const MODEL_LABEL_HEIGHT: u16 = 1;
const COMPOSER_FOOTER_GAP: usize = 2;

const PROMPT_WIDTH: u16 = 2;

const REQUEST_VERTICAL_PADDING: u16 = 1;
const PENDING_REQUEST_HEIGHT: u16 = 1 + REQUEST_VERTICAL_PADDING * 2;

fn maximize_hint(maximized: bool, prefix: &str, theme: &theme::Theme) -> Line<'static> {
    let shortcut = format!("{prefix} u");
    let action = if maximized { "Restore" } else { "Maximize" };

    theme.shortcuts(&[(&shortcut, action)])
}

pub(super) fn request_activity(
    elapsed: Duration,
    width: u16,
    theme: &theme::Theme,
) -> Line<'static> {
    let available = usize::from(width);
    let marker = pending_marker(theme);
    let cancel = theme.shortcuts(&[("Esc", "cancel")]);

    let seconds = elapsed.as_secs();
    let mut status = format!("Working ({seconds}s)  ");
    if marker.width() + status.len() + cancel.width() > available {
        status = format!("{seconds}s  ");
    }

    let mut label = Line::from(vec![marker, Span::styled(status, theme.muted())]);
    if label.width() + cancel.width() <= available {
        label.extend(cancel.spans);
    }

    label
}

impl Assistant {
    pub fn input_area(&self, area: Rect) -> Rect {
        if self.permission_pending() {
            return Rect::default();
        }

        composer_rows(self.composer_layout(area))[0]
    }

    pub fn permission_area(&self, area: Rect) -> Rect {
        if self.permission_pending() {
            self.composer_layout(area)
        } else {
            Rect::default()
        }
    }

    pub fn required_permission_height(&self, area: Rect) -> Option<u16> {
        let width = area.width.saturating_sub(theme::PANEL_PADDING * 2);
        let chrome = HEADER_HEIGHT + HEADER_GAP + CHAT_VERTICAL_PADDING * 2;

        if let Some(prompt) = &self.permission {
            let height = prompt.desired_height(width);
            return Some(height.saturating_add(chrome + MIN_HISTORY_ROWS));
        }

        let height = self.permissions_panel.as_ref()?.required_height(width)?;
        Some(height.saturating_add(chrome))
    }

    pub fn review_area(&self, area: Rect) -> Rect {
        if area.is_empty() || area.height < MIN_INPUT_HEIGHT + 2 {
            return Rect::default();
        }

        let composer = self.input_area(area);
        Rect::new(
            composer.x,
            composer
                .y
                .saturating_sub(REVIEW_CONTROLS_HEIGHT)
                .max(area.y),
            composer.width,
            1,
        )
    }

    fn model_label(&self) -> &str {
        match self.profile.provider {
            Provider::Codex if self.profile.model.is_empty() => "Codex · auto",
            Provider::Disconnected => "Not connected",
            _ => &self.profile.model,
        }
    }

    pub fn click(&mut self, area: Rect, column: u16, row: u16) -> bool {
        if self.permissions_panel_open() {
            return false;
        }

        let position = Position::new(column, row);
        if let Some(&(_, name)) = self
            .command_rows
            .iter()
            .find(|(row, _)| row.contains(position))
            && self.command_matches().iter().any(|choice| choice.0 == name)
        {
            // A click completes the draft like Tab. Enter still runs the command.
            self.fill_command(name);
            return true;
        }

        let content = self.input_hit_area(area);
        if !content.contains(position) {
            return false;
        }

        self.transcript.clear_selection();
        self.input.cancel_selection();
        self.move_input_cursor(content, position);
        self.input_drag = Some(content);
        true
    }

    fn move_input_cursor(&mut self, content: Rect, position: Position) {
        let (scroll_row, scroll_column) = self.input.scroll_offset();
        let row = position.y.clamp(content.y, content.bottom() - 1);
        let column = position.x.clamp(content.x, content.right());
        let display_row = usize::from(scroll_row) + usize::from(row - content.y);
        let display_column = usize::from(scroll_column) + usize::from(column - content.x);

        // Use TextArea's wrap boundaries, but count cells as rendered. Joined emoji
        // occupy fewer cells than the sum of their individual characters.
        let start = self.input.screen_to_data(display_row, 0);
        let end = self.input.screen_to_data(display_row, usize::MAX);
        let tab = usize::from(self.input.tab_length()).max(1);
        let mut offset = 0;
        let mut cell = 0;

        for grapheme in self.input.lines()[start.0].graphemes(true) {
            let next = offset + grapheme.chars().count();
            if next <= start.1 {
                offset = next;
                continue;
            }

            let width = if grapheme == "\t" {
                tab - cell % tab
            } else {
                grapheme_width(grapheme)
            };
            if offset >= end.1 || cell + width > display_column {
                break;
            }

            cell += width;
            offset = next;
        }

        self.jump_to_boundary(start.0, offset);
    }

    // TextArea counts characters. A cell boundary can land before a combining mark.
    fn jump_to_grapheme(&mut self, row: usize, column: usize, backwards: bool) {
        let mut boundary = 0;
        for grapheme in self.input.lines()[row].graphemes(true) {
            if boundary >= column {
                break;
            }

            let next = boundary + grapheme.chars().count();
            if backwards && next > column {
                break;
            }
            boundary = next;
        }

        self.jump_to_boundary(row, boundary);
    }

    fn jump_to_boundary(&mut self, row: usize, boundary: usize) {
        if self.input.cursor() == (row, boundary) {
            return;
        }

        self.input.move_cursor(CursorMove::Jump(
            u16::try_from(row).unwrap_or(u16::MAX),
            u16::try_from(boundary).unwrap_or(u16::MAX),
        ));
    }

    pub fn drag_input_selection(&mut self, mouse: MouseEvent) -> bool {
        let Some(content) = self.input_drag else {
            return false;
        };
        let released = mouse.kind == MouseEventKind::Up(MouseButton::Left);
        if !released && mouse.kind != MouseEventKind::Drag(MouseButton::Left) {
            return false;
        }

        if !self.input.is_selecting() {
            self.input.start_selection();
        }
        self.move_input_cursor(content, Position::new(mouse.column, mouse.row));
        self.cancel_empty_selection();

        if released {
            self.input_drag = None;
            if self.input.is_selecting() {
                // TextArea::copy consumes the selection. Keep the live draft ready for replacement.
                let mut selected = self.input.clone();
                selected.copy();
                self.transcript.copy(selected.yank_text());
            }
        }
        true
    }

    fn cancel_empty_selection(&mut self) {
        if self
            .input
            .selection_range()
            .is_some_and(|(start, end)| start == end)
        {
            self.input.cancel_selection();
        }
    }

    fn input_hit_area(&self, area: Rect) -> Rect {
        input_block().inner(self.input_area(area))
    }

    pub fn begin_transcript_selection(&mut self, position: Position, extend: bool) {
        self.input.cancel_selection();
        self.input_drag = None;
        self.transcript.begin_drag(&self.messages, position, extend);
    }

    pub fn drag_transcript_selection(&mut self, mouse: MouseEvent) -> TranscriptGesture {
        self.transcript.handle_drag(&self.messages, mouse)
    }

    pub fn end_chat_drag(&mut self) {
        self.input_drag = None;
        self.transcript.end_drag();
    }

    pub fn clear_transcript_selection(&mut self) {
        self.transcript.clear_selection();
    }

    pub fn clear_chat_selection(&mut self) {
        self.input_drag = None;
        self.input.cancel_selection();
        self.transcript.clear_selection();
    }

    pub fn copy_chat_selection(&mut self) -> bool {
        let text = if let Some(text) = self.transcript.selected_text(&self.messages) {
            text
        } else if self.input.is_selecting() && !self.permission_pending() {
            self.input.copy();
            self.input.yank_text()
        } else {
            return false;
        };

        self.transcript.copy(text);
        true
    }

    #[cfg(test)]
    pub fn take_copied_text(&mut self) -> String {
        self.transcript.take_copied_text()
    }

    pub fn select_input(&mut self, mut key: KeyEvent) -> bool {
        if self.permission_pending() {
            return false;
        }

        if matches!(key.code, KeyCode::Char('a' | 'A'))
            && matches!(key.modifiers, KeyModifiers::CONTROL | KeyModifiers::SUPER)
        {
            self.select_entire_draft();
            self.cancel_empty_selection();
            return true;
        }

        if key.modifiers.is_empty()
            && let Some((start, end)) = self.input.selection_range()
        {
            let edge = match key.code {
                KeyCode::Esc => {
                    self.input.cancel_selection();
                    return false; // Escape must still cancel a running request.
                }
                KeyCode::Left => start,
                KeyCode::Right => end,
                _ => return false,
            };

            self.input.cancel_selection();
            self.jump_to_boundary(edge.0, edge.1);
            return true;
        }

        if !key.modifiers.contains(KeyModifiers::SHIFT)
            || !matches!(
                key.code,
                KeyCode::Left
                    | KeyCode::Right
                    | KeyCode::Up
                    | KeyCode::Down
                    | KeyCode::Home
                    | KeyCode::End
            )
        {
            return false;
        }

        if key.modifiers.contains(KeyModifiers::SUPER) {
            key.code = match key.code {
                KeyCode::Left => KeyCode::Home,
                KeyCode::Right => KeyCode::End,
                other => other,
            };
        } else if key.modifiers == (KeyModifiers::ALT | KeyModifiers::SHIFT)
            && matches!(key.code, KeyCode::Left | KeyCode::Right)
        {
            key.modifiers = KeyModifiers::CONTROL | KeyModifiers::SHIFT;
        }

        // Plain cursor movement can leave the anchor inside a grapheme.
        if !self.input.is_selecting() {
            let anchor = self.input.cursor();
            let forward = matches!(key.code, KeyCode::Right | KeyCode::Down | KeyCode::End);
            self.jump_to_grapheme(anchor.0, anchor.1, forward);
        }

        let previous = self.input.cursor();
        self.input.input(key);
        let cursor = self.input.cursor();

        // Crossing a newline lands after the previous line's final grapheme.
        let backwards = cursor.0 == previous.0 && cursor.1 < previous.1;
        self.jump_to_grapheme(cursor.0, cursor.1, backwards);
        self.cancel_empty_selection();
        true
    }

    pub fn maximize_button(area: Rect, maximized: bool, prefix: &str) -> Rect {
        if area.is_empty() || area.height < MIN_INPUT_HEIGHT + 2 {
            return Rect::default();
        }

        let inner = area.inner(Margin::new(theme::PANEL_PADDING, CHAT_VERTICAL_PADDING));
        let [_, button] =
            Layout::horizontal([Constraint::Length(CHAT_TITLE_WIDTH), Constraint::Min(0)]).areas(
                Rect::new(inner.x, inner.y, inner.width, inner.height.min(1)),
            );

        let width =
            (maximize_hint(maximized, prefix, &theme::TEXO).width() as u16).min(button.width);
        Rect::new(button.right() - width, button.y, width, button.height)
    }

    pub(super) fn permissions_panel_area(chat_area: Rect) -> Rect {
        let inner = chat_area.inner(Margin::new(theme::PANEL_PADDING, CHAT_VERTICAL_PADDING));
        let header_rows = (HEADER_HEIGHT + HEADER_GAP).min(inner.height);
        Rect::new(
            inner.x,
            inner.y.saturating_add(header_rows),
            inner.width,
            inner.height.saturating_sub(header_rows),
        )
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Keeps workspace state and pointer feedback distinct"
    )]
    pub fn draw(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        focused: bool,
        maximized: bool,
        prefix: &str,
        reviewing: bool,
        can_maximize: bool,
        hover: Hover,
        theme: &theme::Theme,
    ) {
        self.transcript.hide();
        self.command_rows.clear();

        if let Some(login) = &self.login
            && !login.is_loading_models()
        {
            login.draw(frame, area, hover, theme);
            return;
        }
        let hover = hover.when(self.login.is_none());

        if area.is_empty() || area.height < MIN_INPUT_HEIGHT + 2 {
            return;
        }

        frame.render_widget(Block::default().style(theme.text()), area);
        let inner = area.inner(Margin {
            horizontal: theme::PANEL_PADDING,
            vertical: CHAT_VERTICAL_PADDING,
        });
        if inner.is_empty() {
            return;
        }

        let activity_height = self.activity_height();
        let composer_height = self.composer_height(inner);

        let review_height = if reviewing { REVIEW_CONTROLS_HEIGHT } else { 0 };
        let [header, _, history, activity, _, composer] = Layout::vertical([
            Constraint::Length(HEADER_HEIGHT),
            Constraint::Length(HEADER_GAP),
            Constraint::Min(0),
            Constraint::Length(activity_height),
            Constraint::Length(review_height),
            Constraint::Length(composer_height),
        ])
        .areas(inner);
        let hint = maximize_hint(maximized, prefix, theme);
        let [label, _] =
            Layout::horizontal([Constraint::Length(CHAT_TITLE_WIDTH), Constraint::Min(0)])
                .areas(header);
        frame.render_widget(
            Paragraph::new("texo / chat").style(theme.pane_title(focused)),
            label,
        );
        if can_maximize {
            let maximize = Self::maximize_button(area, maximized, prefix);
            frame.render_widget(
                Paragraph::new(hint)
                    .alignment(Alignment::Right)
                    .style(theme.muted()),
                maximize,
            );
            hover.paint_shortcut(frame, maximize, theme);
        }
        if !self.permission_pending()
            && let Some(panel) = &self.permissions_panel
        {
            panel.draw(frame, Self::permissions_panel_area(area), hover, theme);
            return;
        }

        let choices = if focused && !self.permission_pending() {
            self.command_matches()
        } else {
            Vec::new()
        };
        let covered_rows = u16::try_from(choices.len())
            .unwrap_or(u16::MAX)
            .min(history.height);
        self.draw_transcript(frame, history, reviewing, covered_rows, theme);
        self.transcript
            .paint_hovered_link(frame, &self.messages, hover, theme);

        if let Some(permission) = &self.permission {
            permission.draw(frame, composer, focused, hover, theme);
            return;
        }

        self.draw_activity(frame, activity, focused, theme);

        if !choices.is_empty() {
            let suggestion_area = Rect::new(
                history.x,
                history.bottom().saturating_sub(covered_rows),
                history.width,
                covered_rows,
            );
            self.draw_commands(frame, suggestion_area, &choices, hover, theme);
        }

        let [input, model] = composer_rows(composer);
        let surface = theme.button;
        let input_style = theme.on(theme.foreground, surface);

        frame.render_widget(Block::default().style(input_style), input);
        self.draw_composer_footer(frame, model, focused, prefix, theme);
        self.input.set_style(input_style);
        self.input.set_placeholder_style(theme.muted_on(surface));
        self.input.set_selection_style(theme.input_selection());
        self.input.set_block(input_block().style(input_style));
        self.input
            .set_cursor_style(if focused && !self.input.is_selecting() {
                Style::default().add_modifier(Modifier::REVERSED)
            } else {
                Style::default()
            });
        frame.render_widget(&self.input, input);
        let prompt = Rect::new(input.x + 1, input.y + 1, PROMPT_WIDTH, 1);
        frame.render_widget(
            Paragraph::new("› ").style(theme.on(theme.tertiary, surface)),
            prompt,
        );
    }

    fn draw_commands(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        choices: &[(&'static str, &'static str)],
        hover: Hover,
        theme: &theme::Theme,
    ) {
        // Keep the description column fixed as the user filters the menu.
        let name_width = CHAT_COMMANDS
            .iter()
            .map(|(name, _)| name.len())
            .max()
            .unwrap_or_default();

        let rows = choices.iter().map(|(name, description)| {
            Line::from(vec![
                Span::styled(format!("{name:<name_width$}  "), Modifier::BOLD),
                Span::styled(*description, theme.muted_on(theme.elevated)),
            ])
        });

        let selected = self.command_selection.min(choices.len() - 1);
        let mut state = ListState::default().with_selected(Some(selected));

        // The list applies its highlight last. Keep bold local to the command span.
        let mut highlight = theme.filled(theme.primary);
        highlight.add_modifier.remove(Modifier::BOLD);

        let list = List::new(rows)
            .style(theme.dialog())
            .highlight_symbol(" › ")
            .highlight_style(highlight);
        frame.render_stateful_widget(list, area, &mut state);

        let visible = choices.iter().skip(state.offset());
        for (row, &(name, _)) in area.rows().zip(visible) {
            self.command_rows.push((row, name));
            hover.paint(frame, row, theme);
        }
    }

    fn draw_composer_footer(
        &self,
        frame: &mut Frame,
        area: Rect,
        focused: bool,
        prefix: &str,
        theme: &theme::Theme,
    ) {
        let model = Line::from(format!(" {}", self.model_label()));
        let width = model.width();
        frame.render_widget(Paragraph::new(model).style(theme.muted()), area);

        if !focused
            || !self.can_clear_draft()
            || self.transcript.has_selection()
            || prefix.eq_ignore_ascii_case("Ctrl-c")
        {
            return;
        }

        let hint = theme.shortcuts(&[("Ctrl+C", "Clear draft")]);
        if width + COMPOSER_FOOTER_GAP + hint.width() <= usize::from(area.width) {
            frame.render_widget(Paragraph::new(hint).alignment(Alignment::Right), area);
        }
    }

    #[cfg(test)]
    pub(super) fn draw_history(&mut self, frame: &mut Frame, area: Rect) {
        self.draw_transcript(frame, area, false, 0, &texo::theme::TEXO);
    }

    pub fn review_height(&self, area: Rect) -> u16 {
        let inner = area.inner(Margin::new(theme::PANEL_PADDING, CHAT_VERTICAL_PADDING));
        let rows = transcript_rows(&self.messages, inner.width, true).len();
        let transcript_rows = u16::try_from(rows).unwrap_or(u16::MAX);
        let composer = self.composer_height(inner);

        transcript_rows.saturating_add(
            HEADER_HEIGHT
                + HEADER_GAP
                + self.activity_height()
                + REVIEW_CONTROLS_HEIGHT
                + composer
                + CHAT_VERTICAL_PADDING * 2,
        )
    }

    fn draw_transcript(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        compact: bool,
        covered_rows: u16,
        theme: &theme::Theme,
    ) {
        if area.is_empty() {
            return;
        }

        if self.messages.is_empty() {
            let introduction = vec![
                Line::from("Ask Texo to refine the open resume."),
                Line::from("Review proposed edits before accepting."),
                Line::from("Save accepted text with the save shortcut."),
            ];
            frame.render_widget(Paragraph::new(introduction).style(theme.muted()), area);
            return;
        }

        let rows = transcript_rows(&self.messages, area.width, compact);
        self.transcript.draw(
            frame,
            area,
            rows,
            covered_rows,
            &self.messages,
            &mut self.scroll_from_bottom,
            theme,
        );
    }

    fn draw_activity(&self, frame: &mut Frame, area: Rect, focused: bool, theme: &theme::Theme) {
        if let Some(job) = &self.job {
            let label = request_activity(job.elapsed(), area.width, theme);
            frame.render_widget(
                Paragraph::new(label),
                area.inner(Margin::new(0, REQUEST_VERTICAL_PADDING)),
            );
        }

        if !focused || area.is_empty() {
            return;
        }

        let Some(notice) = self.transcript.copy_notice() else {
            return;
        };

        let last_row = Rect::new(area.x, area.bottom() - 1, area.width, 1);
        frame.render_widget(Paragraph::new(notice).style(theme.muted()), last_row);
    }

    fn activity_height(&self) -> u16 {
        if self.permission_pending() {
            0
        } else if self.is_running() {
            PENDING_REQUEST_HEIGHT
        } else {
            1
        }
    }

    fn composer_layout(&self, area: Rect) -> Rect {
        let inner = area.inner(Margin::new(theme::PANEL_PADDING, CHAT_VERTICAL_PADDING));
        let [_, composer] = Layout::vertical([
            Constraint::Min(0),
            Constraint::Length(self.composer_height(inner)),
        ])
        .areas(inner);

        composer
    }

    fn composer_height(&self, inner: Rect) -> u16 {
        if let Some(permission) = &self.permission {
            let available = inner
                .height
                .saturating_sub(HEADER_HEIGHT + HEADER_GAP + MIN_HISTORY_ROWS);

            return permission.desired_height(inner.width).min(available);
        }

        let width = input_block().inner(inner).width;
        let reserved = HEADER_HEIGHT
            + HEADER_GAP
            + self.activity_height()
            + MODEL_LABEL_HEIGHT
            + MIN_HISTORY_ROWS
            + INPUT_VERTICAL_PADDING * 2;
        let maximum_rows = inner
            .height
            .saturating_sub(reserved)
            .clamp(1, MAX_INPUT_ROWS);
        let rows = self.wrapped_input_rows(width, maximum_rows);

        rows + INPUT_VERTICAL_PADDING * 2 + MODEL_LABEL_HEIGHT
    }

    fn wrapped_input_rows(&self, width: u16, maximum: u16) -> u16 {
        let width = usize::from(width.max(1));
        // Long pastes can reach the height cap without copying or wrapping the draft twice.
        let minimum_rows: usize = self
            .input
            .lines()
            .iter()
            .take(usize::from(maximum))
            .map(|line| Line::raw(line.as_str()).width().div_ceil(width).max(1))
            .sum();
        if minimum_rows >= usize::from(maximum) {
            return maximum;
        }

        // The textarea owns word/grapheme wrapping and cursor mapping. Measure a text-only
        // copy so layout never changes the live cursor, selection, scroll position, or undo.
        let mut measure = TextArea::new(self.input.lines().to_vec());
        measure.set_wrap_mode(self.input.wrap_mode());
        measure.set_tab_length(self.input.tab_length());
        measure.move_cursor(CursorMove::Bottom);
        measure.move_cursor(CursorMove::End);
        let area = Rect::new(0, 0, width as u16, 1);
        (&measure).render(area, &mut Buffer::empty(area));

        u16::try_from(measure.screen_cursor().row + 1)
            .unwrap_or(u16::MAX)
            .min(maximum)
    }
}

fn composer_rows(area: Rect) -> [Rect; 2] {
    Layout::vertical([Constraint::Min(0), Constraint::Length(MODEL_LABEL_HEIGHT)]).areas(area)
}

fn input_block() -> Block<'static> {
    Block::default().padding(Padding::new(
        PROMPT_WIDTH + 1,
        1,
        INPUT_VERTICAL_PADDING,
        INPUT_VERTICAL_PADDING,
    ))
}
