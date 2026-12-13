use std::{fs, io::ErrorKind, path::PathBuf, sync::OnceLock};

use anyhow::{Context, Result, ensure};
use ratatui::{
    Frame,
    crossterm::{
        cursor::SetCursorStyle,
        event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind},
    },
    layout::{Constraint, Layout, Position, Rect},
    style::{Color, Style},
    text::{Line, Span},
    widgets::{Block, Padding, Paragraph},
};
use ratatui_textarea::{CursorMove, DataCursor, TextArea, WrapMode};

use crate::{
    clipboard::{ClipboardAccess, SystemClipboard},
    config::{EditingMode, EditorPreferences},
};
use syntect::{
    easy::HighlightLines,
    highlighting::{StyleModifier, Theme, ThemeItem},
    parsing::SyntaxSet,
};
use texo::theme;

#[path = "editor_edits.rs"]
mod edits;
#[path = "editor_format.rs"]
mod format;
#[path = "vim_repeat.rs"]
mod repeat;
#[path = "editor_search.rs"]
mod search;
#[path = "editor_vim.rs"]
mod vim;

use edits::GroupedEdits;
use repeat::{EditInput, Repeat};
use search::Search;
use vim::{Vim, VimInput};

const TAB_WIDTH: u8 = 4;
const HORIZONTAL_SCROLL_COLUMNS: i16 = 4;
pub const STARTER_DOCUMENT: &str =
    "\\documentclass{article}\n\\begin{document}\nYour resume starts here.\n\\end{document}\n";

#[derive(Clone, Copy)]
enum ClipboardAction {
    Copy,
    Cut,
    Paste,
}

#[derive(Clone, Copy)]
enum Indentation {
    Increase,
    Decrease,
}

impl Indentation {
    fn shift(self, line: &str, unit: &str) -> (String, usize) {
        match self {
            Self::Increase => (format!("{unit}{line}"), unit.len()),
            Self::Decrease => {
                let prefix = leading_indentation(line);
                let first_level = &prefix[..prefix.len().min(usize::from(TAB_WIDTH))];
                let remove = first_level
                    .find('\t')
                    .map_or(first_level.len(), |column| column + 1);
                (line[remove..].to_owned(), remove)
            }
        }
    }
}

fn leading_indentation(line: &str) -> &str {
    let content = line.trim_start_matches([' ', '\t']);
    &line[..line.len() - content.len()]
}

fn column_before_line_ending(line: &str, column: usize) -> usize {
    line.strip_suffix('\r')
        .map_or(column, |content| column.min(content.chars().count()))
}

fn move_to(text: &mut TextArea<'static>, position: DataCursor) {
    text.move_cursor(CursorMove::Jump(
        u16::try_from(position.0).unwrap_or(u16::MAX),
        u16::try_from(position.1).unwrap_or(u16::MAX),
    ));
}

fn new_text_area(lines: Vec<String>) -> TextArea<'static> {
    let mut text = TextArea::new(lines);
    text.set_tab_length(TAB_WIDTH);
    text.set_wrap_mode(WrapMode::WordOrGlyph);
    text.set_cursor_line_style(Style::default());
    text.set_cursor_style(Style::default());
    text
}

#[derive(Debug, PartialEq, Eq)]
pub enum DiskState {
    Unchanged,
    Changed,
    Missing,
}

pub struct Editor {
    pub path: PathBuf,
    pub text: TextArea<'static>,
    saved_source: Option<String>,
    highlighting: Highlighting,
    dragging: bool,
    search: Search,
    clipboard: Box<dyn ClipboardAccess>,
    notice: String,
    vim: Option<Vim>,
    repeat: Repeat,
    grouped_edits: GroupedEdits,
    viewport_height: u16,
}

impl Editor {
    pub fn open(path: PathBuf) -> Result<Self> {
        ensure!(
            path.extension().is_some_and(|extension| extension == "tex"),
            "Choose a document with a .tex extension"
        );
        let path = std::env::current_dir()?.join(path);
        let saved_source = match fs::read_to_string(&path) {
            Ok(source) => Some(source),
            Err(error) if error.kind() == ErrorKind::NotFound => None,
            Err(error) => return Err(error).context("Could not open the TeX document"),
        };

        Self::from_source(path, saved_source)
    }

    pub fn placeholder(path: PathBuf) -> Result<Self> {
        Self::from_source(path, None)
    }

    fn from_source(path: PathBuf, saved_source: Option<String>) -> Result<Self> {
        let source = saved_source.as_deref().unwrap_or(STARTER_DOCUMENT);
        // Keep the final empty line so opening and saving preserves a trailing newline.
        let text = new_text_area(source.split('\n').map(String::from).collect());

        Ok(Self {
            path,
            text,
            saved_source,
            highlighting: Highlighting::new()?,
            dragging: false,
            search: Search::default(),
            clipboard: Box::<SystemClipboard>::default(),
            notice: String::new(),
            vim: None,
            repeat: Repeat::default(),
            grouped_edits: GroupedEdits::default(),
            viewport_height: 0,
        })
    }

    pub fn source(&self) -> String {
        self.text.lines().join("\n")
    }

    pub fn is_modified(&self) -> bool {
        self.saved_source.as_deref() != Some(self.source().as_str())
    }

    pub fn apply_preferences(&mut self, preferences: EditorPreferences) {
        match preferences.mode {
            EditingMode::Vim if self.vim.is_none() => {
                self.text.cancel_selection();
                self.vim = Some(Vim::default());
            }
            EditingMode::Standard if self.vim.is_some() => {
                self.text.cancel_selection();
                self.vim = None;
                self.repeat = Repeat::default();
            }
            _ => {}
        }

        self.text.set_wrap_mode(if preferences.soft_wrap {
            WrapMode::WordOrGlyph
        } else {
            WrapMode::None
        });
    }

    pub fn handle_key(&mut self, key: KeyEvent) {
        if !self.search.open
            && let Some(vim) = &mut self.vim
            && let Some(count) = vim.repeat_count(key)
        {
            let inputs = self.repeat.for_count(count);
            self.repeat.cancel();
            for input in &inputs {
                match input {
                    EditInput::Key(key) => self.handle_key_inner(*key),
                    EditInput::Paste(text) => self.paste_text_inner(text),
                }
            }
            return;
        }

        let normal = self
            .vim
            .as_ref()
            .is_some_and(|vim| vim.mode == vim::Mode::Normal);
        let history_command = normal
            && (key.code == KeyCode::Char('u')
                || (key.code == KeyCode::Char('r')
                    && key.modifiers.contains(KeyModifiers::CONTROL)));
        if history_command {
            self.repeat.cancel();
        }
        let recording = !self.search.open
            && !history_command
            && self.vim.as_ref().is_some_and(|vim| {
                !vim.is_visual() && (vim.mode != vim::Mode::Insert || self.repeat.is_recording())
            });
        let before = recording.then(|| self.source());
        self.handle_key_inner(key);
        if let Some(before) = before {
            self.record_vim_edit(EditInput::Key(key), before);
        }
    }

    fn record_vim_edit(&mut self, input: EditInput, before: String) {
        let Some(vim) = &self.vim else {
            return;
        };
        if vim.is_visual() || self.search.open {
            self.repeat.cancel();
            return;
        }
        let finished = vim.mode != vim::Mode::Insert && !vim.command_pending();
        let changed = self.source() != before;
        self.repeat.record(input, changed, finished);
    }

    fn handle_key_inner(&mut self, key: KeyEvent) {
        let before = self.grouped_edits.has_redo().then(|| self.source());
        let moved_in_history = self.route_key(key);
        if !moved_in_history && before.is_some_and(|before| before != self.source()) {
            self.grouped_edits.discard_redo();
        }
    }

    fn route_key(&mut self, mut key: KeyEvent) -> bool {
        if key.modifiers.contains(KeyModifiers::CONTROL)
            && let KeyCode::Char(character) = key.code
        {
            key.code = KeyCode::Char(character.to_ascii_lowercase());
        }

        if self.search.open {
            self.handle_search_key(key);
            return false;
        }

        self.notice.clear();
        // Ctrl+Shift+F stays available for search; Ctrl+F pages in Vim Normal/Visual.
        let search_shortcut = key.code == KeyCode::Char('f')
            && key.modifiers == (KeyModifiers::CONTROL | KeyModifiers::SHIFT);
        if search_shortcut {
            self.cancel_pending_commands();
            self.search.start(&mut self.text);
            return false;
        }
        if key.modifiers == (KeyModifiers::ALT | KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Left | KeyCode::Right)
        {
            self.cancel_pending_commands();
            self.scroll_horizontal(key.code == KeyCode::Left);
            return false;
        }

        let insert_clipboard_shortcut = key.code == KeyCode::Insert
            && [
                KeyModifiers::CONTROL,
                KeyModifiers::SHIFT,
                KeyModifiers::ALT,
            ]
            .contains(&key.modifiers);
        let shifted_clipboard_shortcut = (key.code == KeyCode::Delete
            && key.modifiers == KeyModifiers::SHIFT)
            || (key.modifiers == (KeyModifiers::CONTROL | KeyModifiers::SHIFT)
                && matches!(key.code, KeyCode::Char('c' | 'x' | 'v')));
        let clipboard_shortcut = insert_clipboard_shortcut || shifted_clipboard_shortcut;
        if clipboard_shortcut {
            self.cancel_pending_commands();
            if let Some(vim) = &mut self.vim
                && vim.is_visual()
            {
                vim.leave_visual();
            }
            self.handle_editor_command(key);
            return false;
        }

        if let Some(vim) = &mut self.vim {
            match vim.handle_key(key, &mut self.text) {
                VimInput::Consumed => return false,
                VimInput::Edited => {
                    // Replacements can record native edits even when the bytes match.
                    self.grouped_edits.discard_redo();
                    return false;
                }
                VimInput::Center => {
                    self.center_cursor();
                    return false;
                }
                VimInput::Clipboard(action) => {
                    self.clipboard_action(action);
                    return false;
                }
                VimInput::Search(backwards) => {
                    self.cancel_pending_commands();
                    self.search.start_vim(&mut self.text, backwards);
                    return false;
                }
                VimInput::SearchNext { reverse, count } => {
                    let from = self.text.cursor();
                    self.search.repeat_vim(&mut self.text, reverse, count);
                    if let Some(vim) = &mut self.vim {
                        vim.record_jump(from, self.text.cursor());
                    }
                    return false;
                }
                VimInput::History { redo, count } => {
                    vim.move_history(&mut self.text, count, |text| {
                        if redo {
                            self.grouped_edits.redo(text)
                        } else {
                            self.grouped_edits.undo(text)
                        }
                    });
                    return true;
                }
                VimInput::Insert => {}
            }
        }

        if self.handle_editor_command(key) {
            return false;
        }

        self.handle_standard_key(key)
    }

    pub fn refocus_search(&mut self) {
        if self.search.open {
            crate::terminal::move_to_input_end(&mut self.search.input);
        }
    }

    fn handle_search_key(&mut self, key: KeyEvent) {
        let before = self.text.cursor();
        self.search.handle_key(key, &mut self.text);

        // Incremental query updates are one search, rather than a jump for every typed character.
        let navigated = matches!(key.code, KeyCode::Enter | KeyCode::Esc)
            || (key.code == KeyCode::Char('g') && key.modifiers.contains(KeyModifiers::CONTROL));
        if navigated {
            let from = self.search.take_jump_origin().unwrap_or(before);
            if let Some(vim) = &mut self.vim {
                vim.record_jump(from, self.text.cursor());
            }
        }
    }

    fn handle_editor_command(&mut self, key: KeyEvent) -> bool {
        if key.code == KeyCode::Insert && key.modifiers == KeyModifiers::ALT {
            self.paste_yank();
            return true;
        }

        if key.modifiers.contains(KeyModifiers::CONTROL)
            && !key.modifiers.contains(KeyModifiers::ALT)
        {
            match key.code {
                KeyCode::Char('f') => {
                    self.search.start(&mut self.text);
                    return true;
                }
                KeyCode::Char('g') => {
                    self.search.find(
                        &mut self.text,
                        key.modifiers.contains(KeyModifiers::SHIFT),
                        false,
                    );
                    return true;
                }
                KeyCode::Char('c') | KeyCode::Insert => {
                    self.clipboard_action(ClipboardAction::Copy);
                    return true;
                }
                KeyCode::Char('x') => {
                    self.clipboard_action(ClipboardAction::Cut);
                    return true;
                }
                KeyCode::Char('v') => {
                    self.clipboard_action(ClipboardAction::Paste);
                    return true;
                }
                _ => {}
            }
        } else if key.modifiers == KeyModifiers::SHIFT {
            match key.code {
                KeyCode::Delete => {
                    self.clipboard_action(ClipboardAction::Cut);
                    return true;
                }
                KeyCode::Insert => {
                    self.clipboard_action(ClipboardAction::Paste);
                    return true;
                }
                _ => {}
            }
        }

        false
    }

    fn handle_standard_key(&mut self, mut key: KeyEvent) -> bool {
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            match key.code {
                KeyCode::Char('a') => {
                    self.text.select_all();
                    return false;
                }
                KeyCode::Char('z' | 'y') => {
                    if key.code == KeyCode::Char('y') || key.modifiers.contains(KeyModifiers::SHIFT)
                    {
                        self.grouped_edits.redo(&mut self.text);
                    } else {
                        self.grouped_edits.undo(&mut self.text);
                    }
                    return true;
                }
                KeyCode::Char('u') if !key.modifiers.contains(KeyModifiers::ALT) => {
                    self.grouped_edits.undo(&mut self.text);
                    return true;
                }
                KeyCode::Char('r') if !key.modifiers.contains(KeyModifiers::ALT) => {
                    self.grouped_edits.redo(&mut self.text);
                    return true;
                }
                KeyCode::Home | KeyCode::End => {
                    // The component uses Ctrl+Alt+Up/Down for document boundaries.
                    key.code = if key.code == KeyCode::Home {
                        KeyCode::Up
                    } else {
                        KeyCode::Down
                    };
                    key.modifiers.insert(KeyModifiers::ALT);
                }
                _ => {}
            }
        } else if key.modifiers.contains(KeyModifiers::ALT)
            && matches!(key.code, KeyCode::Left | KeyCode::Right)
        {
            // Accept terminal Option/Alt arrows as word motions, including selection.
            key.modifiers.remove(KeyModifiers::ALT);
            key.modifiers.insert(KeyModifiers::CONTROL);
        }

        match (key.code, key.modifiers) {
            (KeyCode::Esc, _) => self.text.cancel_selection(),
            (KeyCode::Enter, KeyModifiers::NONE) => self.insert_indented_newline(),
            (KeyCode::BackTab, KeyModifiers::NONE | KeyModifiers::SHIFT)
            | (KeyCode::Tab, KeyModifiers::SHIFT) => self.shift_indentation(Indentation::Decrease),
            (KeyCode::Tab, KeyModifiers::NONE) if self.has_selected_text() => {
                self.shift_indentation(Indentation::Increase);
            }
            (KeyCode::Tab, KeyModifiers::NONE) => self.insert_tab_at_caret(),
            _ => {
                if self.text.input(key) {
                    self.grouped_edits.discard_redo();
                }
            }
        }
        false
    }

    fn insert_tab_at_caret(&mut self) {
        let caret = self.text.cursor();
        let line = &self.text.lines()[caret.0];
        if column_before_line_ending(line, caret.1) != caret.1 {
            self.text.cancel_selection();
            self.text.move_cursor(CursorMove::Back);
        }

        if self.text.insert_tab() {
            self.grouped_edits.discard_redo();
        }
    }

    fn has_selected_text(&self) -> bool {
        self.text
            .selection_range()
            .is_some_and(|(start, end)| start != end)
    }

    fn insert_indented_newline(&mut self) {
        let selection = self
            .text
            .selection_range()
            .filter(|(start, end)| start != end);
        let start = selection.map_or(self.text.cursor(), |(start, _)| start.into());
        let lines = self.text.lines();
        let line = &lines[start.0];
        let start_column = column_before_line_ending(line, start.1);
        let leading = leading_indentation(line);
        let indentation = &leading[..leading.len().min(start_column)];

        let after_crlf =
            start.0 == lines.len() - 1 && start.0 > 0 && lines[start.0 - 1].ends_with('\r');
        let use_crlf = line.ends_with('\r') || after_crlf;
        if selection.is_none() && !use_crlf {
            self.text.insert_str(format!("\n{indentation}"));
            self.grouped_edits.discard_redo();
            return;
        }

        // Split before any stored carriage returns. The new break gets the starting
        // line's ending, and the suffix keeps the ending of its original line.
        let end = selection.map_or(start, |(_, end)| end.into());
        let following = &lines[end.0];
        let end_column = column_before_line_ending(following, end.1);
        let mut before_break: String = line.chars().take(start_column).collect();
        if use_crlf {
            before_break.push('\r');
        }
        let after_break: String = indentation
            .chars()
            .chain(following.chars().skip(end_column))
            .collect();

        let mut updated = lines.to_vec();
        updated.splice(start.0..=end.0, [before_break, after_break]);
        let mut next = new_text_area(updated);
        move_to(&mut next, DataCursor(start.0 + 1, indentation.len()));
        self.grouped_edits.replace(&mut self.text, next);
    }

    fn shift_indentation(&mut self, direction: Indentation) {
        let caret = self.text.cursor();
        let selection = self
            .text
            .selection_range()
            .filter(|(start, end)| start != end);
        let position = (caret.0, caret.1);
        let ((first, _), (end_row, end_column)) = selection.unwrap_or((position, position));

        // A selection ending at column zero does not include text on that row.
        let last = if end_column == 0 && end_row > first {
            end_row - 1
        } else {
            end_row
        };
        let mut lines = self.text.lines().to_vec();
        let mut offsets = Vec::new();
        for line in &mut lines[first..=last] {
            let (shifted, offset) = direction.shift(line, self.text.indent());
            *line = shifted;
            offsets.push(offset);
        }

        if offsets.iter().all(|offset| *offset == 0) {
            return;
        }

        let shift_position = |position: DataCursor| {
            let Some(&offset) = offsets.get(position.0 - first) else {
                return position;
            };
            let column = match direction {
                Indentation::Increase => position.1 + offset,
                Indentation::Decrease => position.1.saturating_sub(offset),
            };
            DataCursor(position.0, column)
        };
        let anchor = selection.map(|(start, end)| {
            let anchor = if caret == start { end } else { start };
            shift_position(anchor.into())
        });
        let mut next = new_text_area(lines);
        if let Some(anchor) = anchor {
            move_to(&mut next, anchor);
            next.start_selection();
        }
        move_to(&mut next, shift_position(caret));
        self.grouped_edits.replace(&mut self.text, next);
    }

    pub fn paste_text(&mut self, text: &str) {
        let recording = !self.search.open
            && self
                .vim
                .as_ref()
                .is_some_and(|vim| vim.mode != vim::Mode::Insert || self.repeat.is_recording());
        let before = recording.then(|| self.source());
        self.paste_text_inner(text);
        if let Some(before) = before {
            self.record_vim_edit(EditInput::Paste(text.to_owned()), before);
        }
    }

    fn paste_text_inner(&mut self, text: &str) {
        if self.search.open {
            self.search.paste(text, &mut self.text);
        } else {
            // Bracketed paste is literal text; keep an active Insert session's repeat recording.
            if self
                .vim
                .as_ref()
                .is_none_or(|vim| vim.mode != vim::Mode::Insert)
            {
                self.cancel_pending_commands();
            }
            let replaces_selection = self.has_selected_text();
            if self.text.insert_str(text) || replaces_selection {
                self.grouped_edits.discard_redo();
            }
        }
    }

    fn paste_yank(&mut self) {
        let replaces_selection = self.has_selected_text();
        if self.text.paste() || replaces_selection {
            self.grouped_edits.discard_redo();
        }
    }

    pub fn cancel_pending_commands(&mut self) {
        self.repeat.cancel();
        if let Some(vim) = &mut self.vim {
            vim.cancel_pending(&mut self.text);
        }
    }

    fn clipboard_action(&mut self, action: ClipboardAction) {
        match action {
            ClipboardAction::Copy | ClipboardAction::Cut => {
                if !self
                    .text
                    .selection_range()
                    .is_some_and(|(from, to)| from != to)
                {
                    if let Some(vim) = &mut self.vim {
                        vim.finish_clipboard(&mut self.text);
                    }
                    return;
                }

                if matches!(action, ClipboardAction::Cut) {
                    self.text.cut();
                } else {
                    self.text.copy();
                }

                if let Some(vim) = &mut self.vim {
                    vim.finish_clipboard(&mut self.text);
                }

                self.notice = if self.clipboard.write(self.text.yank_text()).is_err() {
                    "System copy failed; internal copy retained (Alt+Insert to paste).".into()
                } else {
                    "Copied to clipboard".into()
                };
            }
            ClipboardAction::Paste => {
                let result = self.clipboard.read();
                match result {
                    Ok(text) => self.text.set_yank_text(text),
                    Err(_) => {
                        self.notice = if self.text.yank_text().is_empty() {
                            "System paste failed; internal copy is empty.".into()
                        } else {
                            "System paste failed; pasted internal copy.".into()
                        };
                    }
                }
                self.paste_yank();
            }
        }
    }

    fn draw_status(&mut self, frame: &mut Frame, area: Rect, focused: bool, theme: &theme::Theme) {
        if area.height < 3 {
            return;
        }

        let footer = Rect::new(
            area.x + theme::PANEL_PADDING,
            area.bottom() - 1,
            area.width.saturating_sub(theme::PANEL_PADDING * 2),
            1,
        );
        if self.search.open {
            self.search.draw(frame, footer, focused, theme);
            return;
        }

        let cursor = self.text.cursor();
        let modified = if self.is_modified() {
            " · unsaved"
        } else {
            ""
        };
        let position = format!("{}:{}{}", cursor.0 + 1, cursor.1 + 1, modified);
        let status = match &self.vim {
            Some(vim) => Line::from(vec![
                Span::styled("VIM", theme.on(theme.success, theme.background)),
                Span::raw(format!(" {} {position}", vim.label())),
            ]),
            None => Line::from(position),
        };
        let [position, controls] = Layout::horizontal([
            Constraint::Length(status.width() as u16 + 2),
            Constraint::Min(0),
        ])
        .areas(footer);
        frame.render_widget(Paragraph::new(status).style(theme.muted()), position);

        if !self.notice.is_empty() {
            frame.render_widget(
                Paragraph::new(self.notice.as_str()).style(theme.muted()),
                controls,
            );
        }
    }

    // Adapted from ratatui-textarea 0.9.3 examples/minimal.rs (MIT).
    // See LICENSE for attribution.
    fn clicked_cursor(&self, area: Rect, column: u16, row: u16) -> Option<CursorMove> {
        let content = self.text.block().map_or(area, |block| block.inner(area));
        if !content.contains(Position::new(column, row)) {
            return None;
        }

        let (scroll_row, scroll_column) = self.text.scroll_offset();
        let display_row = usize::from(row - content.y) + usize::from(scroll_row);
        // Horizontal scrolling also moves the gutter, so subtract it after the offset.
        let display_column = usize::from(column - content.x) + usize::from(scroll_column);
        let text_column = display_column.saturating_sub(usize::from(self.text.line_number_width()));
        let position = self.text.screen_to_data(display_row, text_column);

        Some(CursorMove::Jump(
            u16::try_from(position.0).unwrap_or(u16::MAX),
            u16::try_from(position.1).unwrap_or(u16::MAX),
        ))
    }

    pub fn handle_mouse(&mut self, area: Rect, mouse: MouseEvent) {
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                self.cancel_pending_commands();
                if let Some(cursor) = self.clicked_cursor(area, mouse.column, mouse.row) {
                    self.text.cancel_selection();
                    self.text.move_cursor(cursor);
                    self.text.start_selection();
                    self.dragging = true;
                }
            }
            MouseEventKind::Drag(MouseButton::Left) if self.dragging => {
                if let Some(cursor) = self.clicked_cursor(area, mouse.column, mouse.row) {
                    self.text.move_cursor(cursor);
                }
            }
            MouseEventKind::Up(MouseButton::Left) => self.end_drag(),
            MouseEventKind::ScrollLeft => self.scroll_horizontal(true),
            MouseEventKind::ScrollRight => self.scroll_horizontal(false),
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                self.text.input(mouse);
            }
            _ => {}
        }
    }

    pub fn is_dragging(&self) -> bool {
        self.dragging
    }

    pub fn end_drag(&mut self) {
        let was_dragging = std::mem::take(&mut self.dragging);
        if self
            .text
            .selection_range()
            .is_some_and(|(from, to)| from == to)
        {
            self.text.cancel_selection();
        }
        if was_dragging && let Some(vim) = &mut self.vim {
            vim.finish_mouse_selection(&mut self.text);
        }
    }

    fn scroll_horizontal(&mut self, left: bool) {
        if self.text.wrap_mode() != WrapMode::None {
            return;
        }

        let columns = if left {
            -HORIZONTAL_SCROLL_COLUMNS
        } else {
            HORIZONTAL_SCROLL_COLUMNS
        };
        self.text.scroll((0, columns));
    }

    pub fn replace_source(&mut self, source: &str) -> bool {
        if self.source() == source {
            return false;
        }

        self.grouped_edits.discard_redo();
        self.cancel_pending_commands();
        self.repeat = Repeat::default();
        self.end_drag();
        if let Some(vim) = &mut self.vim {
            vim.reset_document_state();
        }
        self.text.select_all();
        self.text.insert_str(source);
        true
    }

    pub fn format_latex(&mut self) -> Result<bool> {
        let Some(formatted) = self.formatted_source()? else {
            return Ok(false);
        };

        self.apply_formatted_source(&formatted);
        Ok(true)
    }

    pub fn formatted_source(&self) -> Result<Option<String>> {
        let source = self.source();
        let formatted = format::format(&source, &self.path, TAB_WIDTH)?;
        Ok((formatted != source).then_some(formatted))
    }

    fn apply_formatted_source(&mut self, formatted: &str) {
        let caret = self.text.cursor();
        self.cancel_pending_commands();
        self.repeat = Repeat::default();
        self.end_drag();
        if let Some(vim) = &mut self.vim {
            let was_insert = vim.mode == vim::Mode::Insert;
            vim.reset_document_state();
            if was_insert {
                vim.mode = vim::Mode::Insert;
            }
        }

        let mut next = new_text_area(formatted.split('\n').map(String::from).collect());
        move_to(&mut next, caret);
        self.grouped_edits.replace(&mut self.text, next);
    }

    pub fn disk_state(&self) -> Result<DiskState> {
        match fs::read_to_string(&self.path) {
            Ok(source) if self.saved_source.as_deref() == Some(source.as_str()) => {
                Ok(DiskState::Unchanged)
            }
            Ok(_) => Ok(DiskState::Changed),
            Err(error) if error.kind() == ErrorKind::NotFound => {
                Ok(if self.saved_source.is_some() {
                    DiskState::Missing
                } else {
                    DiskState::Unchanged
                })
            }
            Err(error) => Err(error).context("Could not read the source on disk"),
        }
    }

    pub fn reload(&mut self, reviewed: Option<&str>) -> Result<()> {
        let source = fs::read_to_string(&self.path)
            .context("Could not reload source; your editor text is preserved")?;

        if reviewed.is_some_and(|expected| expected != source) {
            return Err(anyhow::Error::msg(crate::history::SourceChanged {
                disk_source: source,
            }));
        }

        self.replace_source(&source);
        self.saved_source = Some(source);
        Ok(())
    }

    pub fn recover_missing(&mut self) -> Result<Option<String>> {
        let source = self.source();
        let warning = crate::history::save(
            &self.path,
            None,
            &source,
            crate::history::RevisionKind::Save,
            None,
        )?;
        self.saved_source = Some(source);
        Ok(warning)
    }

    pub fn save(&mut self) -> Result<Option<String>> {
        let source = self.source();
        let warning = self.write_source(&source)?;
        self.saved_source = Some(source);
        Ok(warning)
    }

    pub fn save_formatted_source(&mut self, source: String) -> Result<Option<String>> {
        // Keep the original draft and caret if a conflict or write error prevents saving.
        let warning = self.write_source(&source)?;
        self.apply_formatted_source(&source);
        self.saved_source = Some(source);
        Ok(warning)
    }

    fn write_source(&self, source: &str) -> Result<Option<String>> {
        crate::history::save(
            &self.path,
            self.saved_source.as_deref(),
            source,
            crate::history::RevisionKind::Save,
            None,
        )
    }

    pub fn restore_revision(
        &mut self,
        revision: &crate::history::Revision,
    ) -> Result<Option<String>> {
        let recovery = self.is_modified().then(|| self.source());
        let warning = crate::history::save(
            &self.path,
            self.saved_source.as_deref(),
            &revision.source,
            crate::history::RevisionKind::Restore { from: revision.id },
            recovery.as_deref(),
        )?;
        self.replace_source(&revision.source);
        self.saved_source = Some(revision.source.clone());
        Ok(warning)
    }

    fn center_cursor(&mut self) {
        if self.viewport_height == 0 {
            return;
        }

        // Use display rows from the component so wrapped text and tabs share its mapping.
        let cursor = self.text.cursor();
        let screen_row = self.text.screen_cursor().row;
        let target_top = screen_row.saturating_sub(usize::from(self.viewport_height / 2));
        let mut delta = target_top as i64 - i64::from(self.text.scroll_offset().0);
        while delta != 0 {
            let step = delta.clamp(i64::from(i16::MIN), i64::from(i16::MAX)) as i16;
            self.text.scroll((step, 0));
            delta -= i64::from(step);
        }
        self.text.move_cursor(CursorMove::Jump(
            u16::try_from(cursor.0).unwrap_or(u16::MAX),
            u16::try_from(cursor.1).unwrap_or(u16::MAX),
        ));
    }

    pub fn terminal_cursor_style(&self) -> SetCursorStyle {
        if self.search.open
            || self
                .vim
                .as_ref()
                .is_none_or(|vim| vim.mode == vim::Mode::Insert)
        {
            SetCursorStyle::BlinkingBar
        } else {
            SetCursorStyle::SteadyBlock
        }
    }

    pub fn draw(&mut self, frame: &mut Frame, area: Rect, focused: bool, theme: &theme::Theme) {
        self.text.set_style(theme.text());
        self.text
            .set_line_number_style(theme.muted_on(theme.background));
        self.text
            .set_selection_style(Style::new().bg(theme.selection));
        self.text
            .set_search_style(theme.on(theme.foreground, theme.keycap));

        let panel = Block::default()
            .style(Style::default().bg(theme.background))
            .padding(Padding::new(
                theme::PANEL_PADDING,
                theme::PANEL_PADDING,
                1,
                1,
            ));
        let content = panel.inner(area);
        self.viewport_height = content.height;
        self.text.set_block(panel);
        frame.render_widget(&self.text, area);
        if focused && !self.search.open {
            crate::terminal::show_text_cursor(frame, &self.text, area);
        }

        self.highlighting.update(self.text.lines(), theme);
        self.draw_highlighting(frame, content, theme);
        self.draw_status(frame, area, focused, theme);
    }

    pub fn go_to_line(&mut self, line: usize) {
        self.cancel_pending_commands();
        self.text.cancel_selection();
        self.text.move_cursor(CursorMove::Jump(
            line.saturating_sub(1).min(u16::MAX as usize) as u16,
            0,
        ));
    }

    pub fn draw_problems(
        &self,
        frame: &mut Frame,
        area: Rect,
        lines: &[usize],
        theme: &theme::Theme,
    ) {
        let content = area.inner(ratatui::layout::Margin::new(theme::PANEL_PADDING, 1));
        let (scroll_row, _) = self.text.scroll_offset();
        for y in 0..content.height {
            let row = usize::from(scroll_row) + usize::from(y);
            let position = self.text.screen_to_data(row, 0);
            // Use the textarea's wrap mapping, so a marker follows its source line.
            let starts_line =
                position.1 == 0 && (row == 0 || self.text.screen_to_data(row - 1, 0) != position);
            if content.width > 0 && starts_line && lines.contains(&(position.0 + 1)) {
                for x in 0..content.width {
                    let cell = &mut frame.buffer_mut()[(content.x + x, content.y + y)];
                    if cell.bg == theme.background {
                        cell.set_bg(theme.elevated);
                        cell.set_fg(theme.ink(cell.fg, theme.elevated));
                    }
                }

                let cell = &mut frame.buffer_mut()[(content.x, content.y + y)];
                cell.set_symbol("!");
                cell.set_fg(theme.ink(theme.error, cell.bg));
                let number_width = self.text.line_number_width().min(content.width);
                for x in 1..number_width {
                    let cell = &mut frame.buffer_mut()[(content.x + x, content.y + y)];
                    cell.set_fg(theme.ink(theme.error, cell.bg));
                }
            }
        }
    }

    fn draw_highlighting(&self, frame: &mut Frame, content: Rect, theme: &theme::Theme) {
        let (scroll_row, scroll_column) = self.text.scroll_offset();
        let number_width = self.text.line_number_width();

        // Let the textarea own glyphs, scrolling, tabs, and selection backgrounds.
        // Only recolor the text cells, using its screen mapping for wide Unicode characters.
        for y in 0..content.height {
            let row = usize::from(scroll_row) + usize::from(y);
            for x in 0..content.width {
                let display_column = usize::from(scroll_column) + usize::from(x);
                let Some(column) = display_column.checked_sub(usize::from(number_width)) else {
                    continue;
                };
                let position = self.text.screen_to_data(row, column);
                if let Some(color) = self
                    .highlighting
                    .colors
                    .get(position.0)
                    .and_then(|colors| colors.get(position.1))
                {
                    let cell = &mut frame.buffer_mut()[(content.x + x, content.y + y)];
                    cell.set_fg(theme.ink(*color, cell.bg));
                }
            }
        }
    }
}

/// Reuse the editor's LaTeX palette when rendering read-only proposal lines.
pub fn source_colors(source: &str, theme: &theme::Theme) -> Vec<Vec<Color>> {
    let Ok(mut highlighting) = Highlighting::new() else {
        return Vec::new();
    };
    let lines: Vec<String> = source.lines().map(str::to_owned).collect();
    highlighting.update(&lines, theme);

    highlighting.colors
}

struct Highlighting {
    syntax_theme: Theme,
    palette: [Color; 4],
    source: Vec<String>,
    colors: Vec<Vec<Color>>,
}

impl Highlighting {
    fn new() -> Result<Self> {
        let mut syntax_theme = Theme::default();
        // These scopes come from Syntect's bundled LaTeX grammar.
        for scope in [
            "support.function, keyword, storage",
            "string, entity.name, variable.parameter",
            "comment",
            "punctuation",
        ] {
            syntax_theme.scopes.push(ThemeItem {
                scope: scope.parse()?,
                style: StyleModifier::default(),
            });
        }

        Ok(Self {
            syntax_theme,
            palette: [Color::Reset; 4],
            source: Vec::new(),
            colors: Vec::new(),
        })
    }

    fn update(&mut self, lines: &[String], theme: &theme::Theme) {
        let palette = [
            theme.syntax_command,
            theme.syntax_argument,
            theme.subdued,
            theme.foreground,
        ];
        if self.source == lines && self.palette == palette {
            return;
        }

        self.palette = palette;
        // Syntect emits RGB. Use the original Texo colors to identify syntax roles
        // so their display colors can also come from the host's ANSI palette.
        let role_colors = [
            theme::TEXO.syntax_command,
            theme::TEXO.syntax_argument,
            theme::TEXO.subdued,
            theme::TEXO.foreground,
        ]
        .map(syntax_color);
        self.syntax_theme.settings.foreground = role_colors.last().copied();
        for (scope, role_color) in self.syntax_theme.scopes.iter_mut().zip(role_colors) {
            scope.style.foreground = Some(role_color);
        }

        static SYNTAXES: OnceLock<SyntaxSet> = OnceLock::new();
        let syntaxes = SYNTAXES.get_or_init(SyntaxSet::load_defaults_newlines);
        let syntax = syntaxes
            .find_syntax_by_extension("tex")
            .unwrap_or_else(|| syntaxes.find_syntax_plain_text());
        let mut highlighter = HighlightLines::new(syntax, &self.syntax_theme);

        // Preserve parser state across lines, including multiline comments and arguments.
        self.colors = lines
            .iter()
            .map(|line| {
                let terminated = format!("{line}\n");
                match highlighter.highlight_line(&terminated, syntaxes) {
                    Ok(tokens) => tokens
                        .into_iter()
                        .flat_map(|(style, text)| {
                            let color = role_colors
                                .iter()
                                .position(|&role| role == style.foreground)
                                .map_or(theme.foreground, |index| palette[index]);
                            text.chars().map(move |_| color)
                        })
                        .take(line.chars().count())
                        .collect(),
                    Err(_) => vec![theme.foreground; line.chars().count()],
                }
            })
            .collect();
        self.source = lines.to_vec();
    }
}

fn syntax_color(color: Color) -> syntect::highlighting::Color {
    let (r, g, b) = match color {
        Color::Rgb(r, g, b) => (r, g, b),
        _ => unreachable!("The workspace syntax palette uses RGB colors"),
    };
    syntect::highlighting::Color {
        r,
        g,
        b,
        a: u8::MAX,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latex_indentation_preserves_a_reversed_unicode_selection_and_excludes_its_final_boundary()
    -> Result<()> {
        let mut editor =
            Editor::from_source("unused.tex".into(), Some("  李one\n\t two\nlast".into()))?;
        editor.text.move_cursor(CursorMove::Jump(2, 0));
        editor.handle_key(KeyEvent::new(KeyCode::Up, KeyModifiers::SHIFT));
        editor.handle_key(KeyEvent::new(KeyCode::Up, KeyModifiers::SHIFT));
        editor.handle_key(KeyEvent::new(KeyCode::Right, KeyModifiers::SHIFT));
        editor.handle_key(KeyEvent::new(KeyCode::Right, KeyModifiers::SHIFT));
        editor.handle_key(KeyEvent::new(KeyCode::Right, KeyModifiers::SHIFT));

        editor.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert_eq!(editor.source(), "      李one\n    \t two\nlast");
        assert_eq!(editor.text.cursor(), (0, 7));
        assert_eq!(editor.text.selection_range(), Some(((0, 7), (2, 0))));

        editor.handle_key(KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT));
        assert_eq!(editor.source(), "  李one\n\t two\nlast");
        assert_eq!(editor.text.cursor(), (0, 3));
        assert_eq!(editor.text.selection_range(), Some(((0, 3), (2, 0))));
        Ok(())
    }

    #[test]
    fn latex_indentation_removes_one_level_from_mixed_whitespace() -> Result<()> {
        let mut editor = Editor::from_source("unused.tex".into(), Some(" \t  李".into()))?;
        editor.text.move_cursor(CursorMove::End);

        editor.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::SHIFT));
        assert_eq!(editor.source(), "  李");
        assert_eq!(editor.text.cursor(), (0, 3));
        editor.handle_key(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL));
        assert_eq!(editor.source(), " \t  李");
        Ok(())
    }

    #[test]
    fn latex_indentation_preserves_crlf_across_selected_lines() -> Result<()> {
        let source = "one\r\n  two\r\nend\r\n";
        let mut editor = Editor::from_source("unused.tex".into(), Some(source.into()))?;
        editor.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::SHIFT));
        editor.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::SHIFT));

        editor.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert_eq!(editor.source(), "    one\r\n      two\r\nend\r\n");

        editor.handle_key(KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT));
        assert_eq!(editor.source(), source);
        Ok(())
    }

    #[test]
    fn latex_indentation_enter_after_end_preserves_both_crlf_breaks() -> Result<()> {
        let source = "  one\r\nnext\r\n";
        let mut editor = Editor::from_source("unused.tex".into(), Some(source.into()))?;
        editor.handle_key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE));
        editor.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        assert_eq!(editor.source(), "  one\r\n  \r\nnext\r\n");
        assert_eq!(editor.text.cursor(), (1, 2));
        editor.handle_key(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL));
        assert_eq!(editor.source(), source);
        Ok(())
    }

    #[test]
    fn latex_indentation_enter_keeps_crlf_when_the_selection_reaches_line_end() -> Result<()> {
        let source = "  one\r\nnext\r\n";
        let mut editor = Editor::from_source("unused.tex".into(), Some(source.into()))?;
        editor.text.move_cursor(CursorMove::Jump(0, 3));
        editor.handle_key(KeyEvent::new(KeyCode::End, KeyModifiers::SHIFT));
        editor.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        assert_eq!(editor.source(), "  o\r\n  \r\nnext\r\n");
        assert_eq!(editor.text.cursor(), (1, 2));
        Ok(())
    }

    #[test]
    fn latex_indentation_enter_replaces_selected_text_and_copies_the_leading_whitespace()
    -> Result<()> {
        let mut editor = Editor::from_source("unused.tex".into(), Some(" \t李selected字".into()))?;
        editor.text.move_cursor(CursorMove::Jump(0, 3));
        editor.text.start_selection();
        editor.text.move_cursor(CursorMove::Jump(0, 11));

        editor.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(editor.source(), " \t李\n \t字");
        assert_eq!(editor.text.cursor(), (1, 2));
        editor.handle_key(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL));
        assert_eq!(editor.source(), " \t李selected字");
        Ok(())
    }

    #[test]
    fn latex_indentation_works_in_vim_insert_and_keeps_normal_and_visual_mappings() -> Result<()> {
        let mut editor = Editor::from_source("unused.tex".into(), Some("李one".into()))?;
        editor.apply_preferences(EditorPreferences {
            mode: EditingMode::Vim,
            ..EditorPreferences::default()
        });
        let key = |editor: &mut Editor, code| {
            editor.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
        };

        key(&mut editor, KeyCode::Tab);
        key(&mut editor, KeyCode::Char('v'));
        key(&mut editor, KeyCode::Tab);
        assert_eq!(editor.source(), "李one");
        key(&mut editor, KeyCode::Esc);

        key(&mut editor, KeyCode::Char('i'));
        key(&mut editor, KeyCode::Tab);
        key(&mut editor, KeyCode::End);
        key(&mut editor, KeyCode::Enter);
        key(&mut editor, KeyCode::Char('字'));
        assert_eq!(editor.source(), "    李one\n    字");
        key(&mut editor, KeyCode::Esc);
        key(&mut editor, KeyCode::Char('u'));
        assert_eq!(editor.source(), "    李one\n    ");
        key(&mut editor, KeyCode::Char('u'));
        assert_eq!(editor.source(), "    李one");
        key(&mut editor, KeyCode::Char('u'));
        assert_eq!(editor.source(), "李one");
        Ok(())
    }

    #[test]
    fn plain_tab_inserts_spaces_at_the_caret_in_standard_and_vim_insert() -> Result<()> {
        for mode in [EditingMode::Standard, EditingMode::Vim] {
            let mut editor = Editor::from_source("unused.tex".into(), Some("李one".into()))?;
            editor.apply_preferences(EditorPreferences {
                mode,
                ..EditorPreferences::default()
            });
            if mode == EditingMode::Vim {
                editor.handle_key(KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE));
            }

            editor.text.move_cursor(CursorMove::Jump(0, 1));
            editor.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
            assert_eq!(editor.source(), "李  one");
            assert_eq!(editor.text.cursor(), (0, 3));
        }
        Ok(())
    }

    #[test]
    fn plain_tab_at_end_preserves_crlf_in_standard_and_vim_insert() -> Result<()> {
        for mode in [EditingMode::Standard, EditingMode::Vim] {
            let source = "one\r\nnext\r\n";
            let mut editor = Editor::from_source("unused.tex".into(), Some(source.into()))?;
            editor.apply_preferences(EditorPreferences {
                mode,
                ..EditorPreferences::default()
            });
            if mode == EditingMode::Vim {
                editor.handle_key(KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE));
            }

            editor.handle_key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE));
            editor.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
            assert_eq!(editor.source(), "one \r\nnext\r\n");
        }
        Ok(())
    }

    #[test]
    fn vim_replacing_text_with_itself_discards_formatting_redo() -> Result<()> {
        let source = "First\n\\begin{itemize}\n\\item Text\n\\end{itemize}\n";

        for (commands, register) in [("rF", ""), ("vp", "F"), ("VP", "First")] {
            let mut editor = Editor::from_source("unused.tex".into(), Some(source.into()))?;
            editor.apply_preferences(EditorPreferences {
                mode: EditingMode::Vim,
                ..EditorPreferences::default()
            });
            editor.text.set_yank_text(register);

            assert!(editor.format_latex()?);
            editor.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::NONE));
            assert_eq!(editor.source(), source);

            for character in "gg0".chars().chain(commands.chars()) {
                editor.handle_key(KeyEvent::new(KeyCode::Char(character), KeyModifiers::NONE));
            }
            assert_eq!(editor.source(), source, "{commands}");

            editor.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL));
            assert_eq!(editor.source(), source, "{commands} must clear redo");
        }
        Ok(())
    }

    #[test]
    fn replacing_source_preserves_native_undo_history() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("resume.tex");
        fs::write(&path, "Original résumé\n")?;
        let mut editor = Editor::open(path)?;
        editor.text.insert_str("Earlier edit\n");
        let before_proposal = editor.source();

        assert!(editor.replace_source("Revised résumé\nSecond line\n"));
        assert_eq!(editor.source(), "Revised résumé\nSecond line\n");
        assert!(editor.text.undo());
        assert!(editor.text.undo());
        assert_eq!(editor.source(), before_proposal);
        assert!(editor.text.undo());
        assert_eq!(editor.source(), "Original résumé\n");
        Ok(())
    }

    #[test]
    fn clicking_maps_tabs_unicode_and_scrolled_rows_to_characters() -> Result<()> {
        use ratatui::{Terminal, backend::TestBackend};

        let directory = tempfile::tempdir()?;
        let path = directory.path().join("resume.tex");
        fs::write(&path, ["李\t\\section{Résumé}"; 8].join("\n"))?;
        let mut editor = Editor::open(path)?;
        editor.text.move_cursor(CursorMove::Bottom);
        let mut terminal = Terminal::new(TestBackend::new(40, 4))?;
        terminal.draw(|frame| editor.draw(frame, frame.area(), true, &texo::theme::TEXO))?;
        let (scroll_row, _) = editor.text.scroll_offset();
        assert!(scroll_row > 0);

        let text_start = theme::PANEL_PADDING + editor.text.line_number_width();
        editor.handle_mouse(
            Rect::new(0, 0, 40, 4),
            MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: text_start + u16::from(TAB_WIDTH),
                row: 1,
                modifiers: KeyModifiers::NONE,
            },
        );
        assert_eq!(editor.text.cursor(), (usize::from(scroll_row), 2));
        editor.text.insert_str("CLICK");
        assert!(editor.text.lines()[usize::from(scroll_row)].starts_with("李\tCLICK\\section"));
        Ok(())
    }

    #[test]
    fn syntax_colors_follow_tex_commands_and_comments_after_edits() -> Result<()> {
        let mut highlighting = Highlighting::new()?;
        let source = [r"\section{Experience} % Notes".to_owned()];
        highlighting.update(&source, &theme::TEXO);
        assert_eq!(highlighting.colors[0][1], theme::TEXO.syntax_command);
        assert_eq!(highlighting.colors[0][9], theme::TEXO.syntax_argument);
        assert_eq!(*highlighting.colors[0].last().unwrap(), theme::TEXO.subdued);

        let dracula = theme::ThemeName::Dracula.palette();
        highlighting.update(&source, dracula);
        assert_eq!(highlighting.colors[0][1], dracula.syntax_command);
        assert_eq!(highlighting.colors[0][9], dracula.syntax_argument);

        let terminal = theme::ThemeName::Terminal.palette();
        highlighting.update(&source, terminal);
        assert_eq!(highlighting.colors[0][1], Color::Blue);
        assert_eq!(highlighting.colors[0][9], Color::Magenta);
        assert_eq!(*highlighting.colors[0].last().unwrap(), Color::Reset);

        highlighting.update(&["Plain resume".to_owned()], &theme::TEXO);
        assert_eq!(highlighting.colors[0], vec![theme::TEXO.foreground; 12]);
        Ok(())
    }

    #[test]
    fn problem_line_keeps_syntax_readable_on_its_raised_surface() -> Result<()> {
        use ratatui::{Terminal, backend::TestBackend};

        let directory = tempfile::tempdir()?;
        let path = directory.path().join("resume.tex");
        let source = r"\section{Experience}";
        fs::write(&path, source)?;
        let mut editor = Editor::open(path)?;
        let mut terminal = Terminal::new(TestBackend::new(40, 6))?;
        let theme = theme::ThemeName::Nord.palette();

        terminal.draw(|frame| {
            editor.draw(frame, frame.area(), false, theme);
            editor.draw_problems(frame, frame.area(), &[1], theme);
        })?;

        let x = theme::PANEL_PADDING + editor.text.line_number_width() + r"\section{".len() as u16;
        let argument = &terminal.backend().buffer()[(x, 1)];
        assert_eq!(argument.symbol(), "E");
        assert_eq!(argument.bg, theme.elevated);
        assert_eq!(
            argument.fg,
            theme.ink(theme.syntax_argument, theme.elevated)
        );
        Ok(())
    }

    #[test]
    fn rendering_preserves_selection_and_maps_scrolled_unicode() -> Result<()> {
        use ratatui::{Terminal, backend::TestBackend};
        use ratatui_textarea::CursorMove;

        let directory = tempfile::tempdir()?;
        let path = directory.path().join("resume.tex");
        fs::write(&path, "李\t\\section{Résumé} % Notes")?;
        let mut editor = Editor::open(path)?;
        editor.apply_preferences(EditorPreferences {
            soft_wrap: false,
            ..EditorPreferences::default()
        });
        editor.text.select_all();
        editor.text.move_cursor(CursorMove::End);
        let mut terminal = Terminal::new(TestBackend::new(18, 4))?;
        terminal.draw(|frame| editor.draw(frame, frame.area(), true, &texo::theme::TEXO))?;

        assert!(editor.text.scroll_offset().1 > 0);
        let buffer = terminal.backend().buffer();
        assert!(
            buffer
                .content()
                .iter()
                .any(|cell| cell.bg == theme::TEXO.selection)
        );
        assert!(
            buffer
                .content()
                .iter()
                .any(|cell| cell.fg == theme::TEXO.subdued)
        );
        assert_eq!(editor.source(), "李\t\\section{Résumé} % Notes");
        Ok(())
    }

    #[test]
    fn opening_and_saving_preserves_unicode_and_trailing_newlines() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("resume.tex");
        let source = "Résumé — 李\n\n";
        fs::write(&path, source)?;
        let mut editor = Editor::open(path.clone())?;

        assert!(!editor.is_modified());
        editor.save()?;
        assert_eq!(fs::read_to_string(path)?, source);
        Ok(())
    }

    #[test]
    fn undo_restores_the_saved_document() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("resume.tex");
        fs::write(&path, "Original")?;
        let mut editor = Editor::open(path)?;

        editor.text.insert_str("Changed ");
        assert!(editor.is_modified());
        editor.text.undo();
        assert!(!editor.is_modified());
        Ok(())
    }

    #[test]
    fn a_new_document_is_not_written_until_saved() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("new.tex");
        let mut editor = Editor::open(path.clone())?;

        assert!(!path.exists());
        assert!(editor.is_modified());
        editor.save()?;
        assert!(path.exists());
        assert!(!editor.is_modified());
        Ok(())
    }
}

#[cfg(test)]
mod external_change_tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn repointed_symlink_with_different_contents_blocks_save_and_preserves_draft() -> Result<()> {
        use std::os::unix::fs::symlink;

        let directory = tempfile::tempdir()?;
        let original = directory.path().join("original.tex");
        let replacement = directory.path().join("replacement.tex");
        let link = directory.path().join("main.tex");

        fs::write(&original, "Original")?;
        fs::write(&replacement, "Replacement")?;
        symlink(&original, &link)?;

        let mut editor = Editor::open(link.clone())?;
        editor.replace_source("Unsaved draft");

        fs::remove_file(&link)?;
        symlink(&replacement, &link)?;

        assert_eq!(editor.disk_state()?, DiskState::Changed);
        let error = editor.save().unwrap_err();
        let conflict = error.downcast::<crate::history::SourceChanged>()?;
        assert_eq!(conflict.disk_source, "Replacement");

        assert_eq!(fs::read_to_string(&original)?, "Original");
        assert_eq!(fs::read_to_string(&replacement)?, "Replacement");
        assert_eq!(fs::read_link(&link)?, replacement);

        assert_eq!(editor.source(), "Unsaved draft");
        assert!(editor.is_modified());
        Ok(())
    }

    #[test]
    fn external_changes_and_deletions_never_overwrite_unsaved_work() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("main.tex");
        fs::write(&path, "Original")?;
        let mut editor = Editor::open(path.clone())?;
        editor.text.insert_str("Unsaved ");
        fs::write(&path, "External")?;

        assert_eq!(editor.disk_state()?, DiskState::Changed);
        assert!(editor.save().is_err());
        assert_eq!(fs::read_to_string(&path)?, "External");
        assert!(editor.source().contains("Unsaved"));

        editor.reload(None)?;
        assert_eq!(editor.source(), "External");
        assert!(!editor.is_modified());

        fs::remove_file(&path)?;
        assert_eq!(editor.disk_state()?, DiskState::Missing);
        assert!(editor.save().is_err());
        editor.recover_missing()?;
        assert_eq!(fs::read_to_string(&path)?, "External");
        assert!(editor.recover_missing().is_err());
        Ok(())
    }
}

#[cfg(test)]
mod viewport_tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    fn mouse(kind: MouseEventKind, column: u16, row: u16) -> MouseEvent {
        MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        }
    }

    #[test]
    fn wrapped_highlighting_and_unicode_drag_follow_the_rendered_text_after_resize() -> Result<()> {
        let source = "\\section{Résumé} 李\t% Notes on experience\n";
        let mut editor = Editor::placeholder(PathBuf::from("unused.tex"))?;
        editor.replace_source(source);

        for width in [26, 22, 24] {
            let mut terminal = Terminal::new(TestBackend::new(width, 14))?;
            editor.text.move_cursor(CursorMove::Jump(0, 0));
            let area = Rect::new(0, 0, width, 14);
            terminal.draw(|frame| editor.draw(frame, area, true, &texo::theme::TEXO))?;
            let buffer = terminal.backend().buffer();
            let find = |symbol: &str| {
                buffer
                    .content()
                    .iter()
                    .position(|cell| cell.symbol() == symbol)
                    .map(|index| (index as u16 % width, index as u16 / width))
                    .expect("Expected visible source character")
            };
            let (wide_x, wide_y) = find("李");
            let (comment_x, comment_y) = find("%");
            let (note_x, note_y) = find("N");
            assert!(comment_y > 1, "Comment should be on a continuation row");
            assert_eq!(buffer[(comment_x, comment_y)].fg, theme::TEXO.subdued);
            assert_eq!(buffer[(note_x, note_y)].fg, theme::TEXO.subdued);

            editor.handle_mouse(
                area,
                mouse(MouseEventKind::Down(MouseButton::Left), wide_x + 1, wide_y),
            );
            assert_eq!(editor.text.cursor(), (0, 17));
            editor.handle_mouse(
                area,
                mouse(MouseEventKind::Up(MouseButton::Left), wide_x + 1, wide_y),
            );
            assert!(!editor.text.is_selecting());

            editor.handle_mouse(
                area,
                mouse(
                    MouseEventKind::Down(MouseButton::Left),
                    comment_x,
                    comment_y,
                ),
            );
            editor.handle_mouse(
                area,
                mouse(MouseEventKind::Drag(MouseButton::Left), note_x, note_y),
            );
            editor.handle_mouse(
                area,
                mouse(MouseEventKind::Up(MouseButton::Left), note_x, note_y),
            );
            editor.text.copy();
            assert_eq!(editor.text.yank_text(), "% ");
            assert_eq!(editor.source(), source);
            editor.text.cancel_selection();
        }

        assert!(editor.text.undo());
        assert!(editor.text.undo());
        assert_eq!(editor.source(), STARTER_DOCUMENT);
        Ok(())
    }

    #[test]
    fn horizontal_pan_and_click_use_scrolled_gutter_coordinates() -> Result<()> {
        let mut editor = Editor::placeholder(PathBuf::from("unused.tex"))?;
        editor.replace_source("\\section{Experience} % Notes about work");
        editor.apply_preferences(EditorPreferences {
            soft_wrap: false,
            ..EditorPreferences::default()
        });
        editor.text.move_cursor(CursorMove::Top);
        editor.text.move_cursor(CursorMove::End);
        let area = Rect::new(0, 0, 22, 6);
        let mut terminal = Terminal::new(TestBackend::new(area.width, area.height))?;
        terminal.draw(|frame| editor.draw(frame, area, true, &texo::theme::TEXO))?;
        assert!(editor.text.scroll_offset().1 > 0);
        let buffer = terminal.backend().buffer();
        let index = buffer
            .content()
            .iter()
            .position(|cell| cell.symbol() == "N")
            .unwrap();
        let column = index as u16 % area.width;
        let row = index as u16 / area.width;
        assert_eq!(buffer[(column, row)].fg, theme::TEXO.subdued);
        editor.handle_mouse(
            area,
            mouse(MouseEventKind::Down(MouseButton::Left), column, row),
        );
        assert_eq!(editor.text.cursor(), (0, 23));
        editor.end_drag();

        let before = editor.text.scroll_offset().1;
        editor.handle_key(KeyEvent::new(
            KeyCode::Left,
            KeyModifiers::CONTROL | KeyModifiers::ALT,
        ));
        terminal.draw(|frame| editor.draw(frame, area, true, &texo::theme::TEXO))?;
        assert!(editor.text.scroll_offset().1 < before);
        editor.apply_preferences(EditorPreferences::default());
        terminal.draw(|frame| editor.draw(frame, area, true, &texo::theme::TEXO))?;
        assert_eq!(editor.text.scroll_offset().1, 0);
        assert_eq!(editor.source(), "\\section{Experience} % Notes about work");
        Ok(())
    }
}

#[cfg(test)]
mod editing_polish_tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    struct UnavailableClipboard;

    impl ClipboardAccess for UnavailableClipboard {
        fn read(&mut self) -> Result<String> {
            anyhow::bail!("No clipboard in this test")
        }

        fn write(&mut self, _text: String) -> Result<()> {
            anyhow::bail!("No clipboard in this test")
        }
    }

    #[test]
    fn unavailable_clipboard_keeps_native_cut_paste_and_history() -> Result<()> {
        let mut editor = Editor::placeholder(PathBuf::from("unused.tex"))?;
        editor.replace_source("Résumé 李\n\n");
        editor.clipboard = Box::new(UnavailableClipboard);
        editor.text.select_all();
        editor.handle_key(KeyEvent::new(KeyCode::Delete, KeyModifiers::SHIFT));
        assert_eq!(editor.source(), "");
        assert!(editor.notice.contains("System copy failed"));
        assert_eq!(editor.text.yank_text(), "Résumé 李\n\n");

        editor.handle_key(KeyEvent::new(KeyCode::Insert, KeyModifiers::SHIFT));
        assert_eq!(editor.source(), "Résumé 李\n\n");
        assert!(editor.notice.contains("pasted internal copy"));
        editor.handle_key(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL));
        assert_eq!(editor.source(), "");
        editor.handle_key(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL));
        assert_eq!(editor.source(), "Résumé 李\n\n");
        Ok(())
    }

    #[test]
    fn search_matches_before_wrapped_continuations_survive_redraw_and_resize() -> Result<()> {
        let source = format!("% Résumé 李 {}\n", "experience ".repeat(20));
        let mut editor = Editor::placeholder(PathBuf::from("unused.tex"))?;
        editor.replace_source(&source);
        editor.text.move_cursor(CursorMove::Jump(0, 0));
        editor.handle_key(KeyEvent::new(
            KeyCode::Char('f'),
            KeyModifiers::CONTROL | KeyModifiers::SHIFT,
        ));
        editor.paste_text("Résumé");

        for width in [40, 24, 60, 16] {
            let mut terminal = Terminal::new(TestBackend::new(width, 8))?;
            terminal.draw(|frame| editor.draw(frame, frame.area(), true, &texo::theme::TEXO))?;
            let buffer = terminal.backend().buffer();
            let highlighted = (1..7).any(|row| {
                (0..width).any(|column| {
                    let cell = &buffer[(column, row)];
                    cell.bg == theme::TEXO.keycap && cell.fg == theme::TEXO.foreground
                })
            });
            assert!(
                highlighted,
                "The leading match should remain highlighted at width {width}"
            );
            assert_eq!(editor.source(), source);
        }

        editor.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(editor.text.search_pattern().is_none());
        Ok(())
    }

    #[test]
    fn literal_search_wraps_matches_highlights_continuations_and_cancels_without_edits()
    -> Result<()> {
        let source = "\\section{Résumé} % [x] and 李 [x]\n";
        let mut editor = Editor::placeholder(PathBuf::from("unused.tex"))?;
        editor.replace_source(source);
        editor.text.move_cursor(CursorMove::Jump(0, 0));
        editor.handle_key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL));
        editor.paste_text("[x]");
        assert_eq!(editor.text.cursor(), (0, 19));
        editor.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(editor.text.cursor(), (0, 29));
        editor.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(editor.text.cursor(), (0, 19));
        editor.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT));
        assert_eq!(editor.text.cursor(), (0, 29));

        let mut terminal = Terminal::new(TestBackend::new(24, 10))?;
        terminal.draw(|frame| editor.draw(frame, frame.area(), true, &texo::theme::TEXO))?;
        let buffer = terminal.backend().buffer();
        let matches: Vec<_> = buffer
            .content()
            .iter()
            .enumerate()
            .filter(|(index, cell)| {
                index / 24 > 0
                    && index / 24 < 9
                    && (cell.bg == theme::TEXO.keycap || cell.bg == theme::TEXO.primary)
            })
            .collect();
        // The component leaves its source cursor cell unshaded; the terminal caret is in the query.
        assert_eq!(matches.len(), 5);
        assert!(terminal.backend().cursor_visible());
        assert_eq!(terminal.backend().cursor_position().y, 9);
        assert!(
            matches
                .iter()
                .filter(|(_, cell)| cell.bg == theme::TEXO.keycap)
                .all(|(_, cell)| cell.fg == theme::TEXO.foreground)
        );
        assert_eq!(editor.source(), source);

        editor.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(!editor.search.open);
        assert!(editor.text.search_pattern().is_none());
        assert!(editor.text.undo());
        assert!(editor.text.undo());
        assert_eq!(editor.source(), STARTER_DOCUMENT);
        Ok(())
    }
}

#[cfg(test)]
mod vim_navigation_tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    #[test]
    fn vim_is_optional_and_uses_the_existing_unicode_buffer_and_history() -> Result<()> {
        let mut editor = Editor::placeholder(PathBuf::from("unused.tex"))?;
        editor.replace_source("李 résumé words\nSecond line\n");
        assert!(editor.vim.is_none());
        editor.text.move_cursor(CursorMove::Jump(0, 0));
        editor.handle_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));
        editor.apply_preferences(EditorPreferences {
            mode: EditingMode::Vim,
            ..EditorPreferences::default()
        });
        let source = editor.source();
        for character in ['q', 'z', ':'] {
            editor.handle_key(KeyEvent::new(KeyCode::Char(character), KeyModifiers::NONE));
        }
        assert_eq!(editor.source(), source);

        editor.handle_key(KeyEvent::new(KeyCode::Char('A'), KeyModifiers::SHIFT));
        assert!(editor.vim.as_ref().unwrap().mode == vim::Mode::Insert);
        editor.paste_text(" new");
        editor.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        editor.handle_key(KeyEvent::new(KeyCode::Char('0'), KeyModifiers::NONE));
        editor.handle_key(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE));
        editor.handle_key(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::NONE));
        assert!(editor.text.is_selecting());
        assert!(editor.vim.as_ref().unwrap().mode == vim::Mode::Visual);

        let mut terminal = Terminal::new(TestBackend::new(60, 10))?;
        terminal.draw(|frame| editor.draw(frame, frame.area(), true, &texo::theme::TEXO))?;
        let visible: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(visible.contains("VISUAL"));
        editor.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(!editor.text.is_selecting());
        editor.apply_preferences(EditorPreferences::default());
        editor.handle_key(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL));
        assert_eq!(editor.source(), source);
        Ok(())
    }
}

#[cfg(test)]
mod vim_editing_tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    struct UnavailableClipboard;

    impl ClipboardAccess for UnavailableClipboard {
        fn read(&mut self) -> Result<String> {
            anyhow::bail!("Clipboard unavailable in this test")
        }

        fn write(&mut self, _text: String) -> Result<()> {
            anyhow::bail!("Clipboard unavailable in this test")
        }
    }

    fn vim_editor(path: PathBuf) -> Result<Editor> {
        let mut editor = Editor::open(path)?;
        editor.apply_preferences(EditorPreferences {
            mode: EditingMode::Vim,
            ..EditorPreferences::default()
        });
        editor.clipboard = Box::new(UnavailableClipboard);
        Ok(editor)
    }

    fn commands(editor: &mut Editor, keys: &str) {
        for character in keys.chars() {
            editor.handle_key(KeyEvent::new(KeyCode::Char(character), KeyModifiers::NONE));
        }
    }

    #[test]
    fn wrapped_line_operators_share_standard_history_and_preserve_saved_newlines() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("resume.tex");
        let first_line = "\\section{Résumé 李 and a very long description of experience}";
        let source = format!("{first_line}\nSecond\n\n");
        fs::write(&path, &source)?;
        let mut editor = vim_editor(path.clone())?;
        let mut terminal = Terminal::new(TestBackend::new(24, 12))?;
        terminal.draw(|frame| editor.draw(frame, frame.area(), true, &texo::theme::TEXO))?;

        editor.text.move_cursor(CursorMove::Jump(0, 12));
        commands(&mut editor, "dd");
        assert_eq!(editor.source(), "Second\n\n");
        assert_eq!(editor.text.yank_text(), format!("{first_line}\n"));
        assert!(editor.notice.contains("System copy failed"));
        commands(&mut editor, "u");
        assert_eq!(editor.source(), source);
        editor.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL));
        assert_eq!(editor.source(), "Second\n\n");
        editor.apply_preferences(EditorPreferences::default());
        editor.handle_key(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL));
        assert_eq!(editor.source(), source);

        editor.apply_preferences(EditorPreferences {
            mode: EditingMode::Vim,
            ..EditorPreferences::default()
        });
        editor.text.move_cursor(CursorMove::Jump(0, 0));
        commands(&mut editor, "yyp");
        assert_eq!(editor.source(), format!("{first_line}\n{source}"));
        commands(&mut editor, "u");
        editor.text.move_cursor(CursorMove::Jump(0, 0));
        commands(&mut editor, "cc");
        assert!(editor.vim.as_ref().unwrap().mode == vim::Mode::Insert);
        editor.paste_text("Replacement");
        editor.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        editor.save()?;
        assert_eq!(fs::read_to_string(path)?, "Replacement\nSecond\n\n");
        Ok(())
    }

    #[test]
    fn unicode_word_changes_and_reversed_visual_yanks_use_native_character_ranges() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("resume.tex");
        fs::write(&path, "李 résumé words\n")?;
        let mut editor = vim_editor(path)?;
        editor.text.move_cursor(CursorMove::Jump(0, 2));
        commands(&mut editor, "cw");
        editor.paste_text("CV");
        editor.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(editor.source(), "李 CV words\n");

        editor.text.move_cursor(CursorMove::Jump(0, 3));
        commands(&mut editor, "vhy");
        assert_eq!(editor.text.yank_text(), "CV");
        assert!(!editor.text.is_selecting());
        editor.text.move_cursor(CursorMove::End);
        commands(&mut editor, "p");
        assert_eq!(editor.source(), "李 CV wordsCV\n");
        commands(&mut editor, "u");
        editor.text.move_cursor(CursorMove::Jump(0, 2));
        commands(&mut editor, "de");
        assert_eq!(editor.source(), "李  words\n");
        Ok(())
    }

    #[test]
    fn invalid_and_cancelled_operators_never_turn_commands_into_source_text() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("resume.tex");
        fs::write(&path, "Résumé 李\n")?;
        let mut editor = vim_editor(path)?;
        let source = editor.source();
        commands(&mut editor, "dgi");
        assert_eq!(editor.source(), source);
        assert!(editor.vim.as_ref().unwrap().mode == vim::Mode::Normal);
        assert!(!editor.text.is_selecting());
        commands(&mut editor, "d");
        editor.cancel_pending_commands();
        commands(&mut editor, "w");
        assert_eq!(editor.source(), source);
        commands(&mut editor, "c");
        editor.paste_text("?\n");
        assert!(editor.source().contains("?\n"));
        assert!(editor.vim.as_ref().unwrap().mode == vim::Mode::Normal);
        Ok(())
    }
}

#[cfg(test)]
mod caret_tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    fn footer(terminal: &Terminal<TestBackend>) -> String {
        let buffer = terminal.backend().buffer();
        let row = buffer.area.bottom() - 1;
        (0..buffer.area.width)
            .map(|column| buffer[(column, row)].symbol())
            .collect()
    }

    #[test]
    fn status_and_terminal_caret_follow_standard_and_vim_modes() -> Result<()> {
        let mut editor = Editor::placeholder(PathBuf::from("unused.tex"))?;
        editor.replace_source("李\t\\section{Résumé}");
        editor.text.move_cursor(CursorMove::Jump(0, 3));
        let mut terminal = Terminal::new(TestBackend::new(60, 8))?;
        terminal.draw(|frame| editor.draw(frame, frame.area(), true, &texo::theme::TEXO))?;
        assert!(!footer(&terminal).contains("STANDARD"));
        assert!(!footer(&terminal).contains("VIM"));
        assert!(footer(&terminal).contains("1:4"));
        assert_eq!(editor.terminal_cursor_style(), SetCursorStyle::BlinkingBar);
        assert!(terminal.backend().cursor_visible());
        let position = terminal.backend().cursor_position();
        assert_eq!(
            position,
            Position::new(
                theme::PANEL_PADDING + editor.text.line_number_width() + u16::from(TAB_WIDTH) + 1,
                1
            )
        );
        assert_eq!(
            terminal.backend().buffer()[position].fg,
            theme::TEXO.syntax_command
        );
        assert_eq!(
            terminal.backend().buffer()[position].bg,
            theme::TEXO.background
        );

        editor.apply_preferences(EditorPreferences {
            mode: EditingMode::Vim,
            ..EditorPreferences::default()
        });
        terminal.draw(|frame| editor.draw(frame, frame.area(), true, &texo::theme::TEXO))?;
        assert!(footer(&terminal).contains("VIM NORMAL"));
        assert_eq!(editor.terminal_cursor_style(), SetCursorStyle::SteadyBlock);
        editor.handle_key(KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE));
        terminal.draw(|frame| editor.draw(frame, frame.area(), true, &texo::theme::TEXO))?;
        assert!(footer(&terminal).contains("VIM INSERT"));
        assert_eq!(editor.terminal_cursor_style(), SetCursorStyle::BlinkingBar);
        editor.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        editor.handle_key(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE));
        terminal.draw(|frame| editor.draw(frame, frame.area(), true, &texo::theme::TEXO))?;
        assert!(footer(&terminal).contains("VIM VISUAL"));
        assert_eq!(editor.terminal_cursor_style(), SetCursorStyle::SteadyBlock);
        terminal.draw(|frame| editor.draw(frame, frame.area(), false, &texo::theme::TEXO))?;
        assert!(!terminal.backend().cursor_visible());
        Ok(())
    }

    #[test]
    fn caret_stays_on_rendered_unicode_after_wrapping_scrolling_and_resize() -> Result<()> {
        let mut editor = Editor::placeholder(PathBuf::from("unused.tex"))?;
        let source = format!("李\t{}§XY", "experience ".repeat(12));
        editor.replace_source(&source);
        let target = u16::try_from(
            source
                .chars()
                .position(|character| character == '§')
                .unwrap(),
        )?;
        editor.text.move_cursor(CursorMove::Jump(0, target));

        for (width, soft_wrap) in [(24, true), (40, true), (18, true), (24, false)] {
            editor.apply_preferences(EditorPreferences {
                soft_wrap,
                ..EditorPreferences::default()
            });
            let mut terminal = Terminal::new(TestBackend::new(width, 6))?;
            terminal.draw(|frame| editor.draw(frame, frame.area(), true, &texo::theme::TEXO))?;
            let position = terminal.backend().cursor_position();
            assert!(terminal.backend().cursor_visible());
            assert_eq!(terminal.backend().buffer()[position].symbol(), "§");
            if soft_wrap {
                assert!(editor.text.scroll_offset().0 > 0);
            } else {
                assert!(editor.text.scroll_offset().1 > 0);
            }
            assert_eq!(editor.source(), source);
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "vim_features_tests.rs"]
mod vim_features_tests;
