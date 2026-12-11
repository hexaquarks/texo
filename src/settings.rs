use std::path::{Path, PathBuf};

use ratatui::{
    Frame,
    crossterm::event::{Event, KeyCode, KeyModifiers, MouseButton, MouseEventKind},
    layout::{Alignment, Margin, Position, Rect},
    style::{Modifier, Style},
    text::Line,
    widgets::{
        Block, Borders, Clear, Paragraph, Scrollbar, ScrollbarOrientation, ScrollbarState, Wrap,
    },
};
use ratatui_textarea::TextArea;
use texo::theme::{Theme, ThemeName};

use crate::{
    config::{EditingMode, EditorPreferences},
    dialog_ui::{ButtonFocus, FormLayout, buttons, field},
    path_completion::{CompletionEvent, PathCompletion, PathField},
};

const DIALOG_WIDTH: u16 = 76;
const DIALOG_HEIGHT: u16 = 23;
const PAGE_ROWS: u16 = 19;
const EDITOR_HEADING_ROW: u16 = 0;
const MODE_ROW: u16 = 1;
const WRAP_ROW: u16 = 2;
const APPEARANCE_HEADING_ROW: u16 = 4;
const THEME_ROW: u16 = 5;
const BUTTON_WIDTH: u16 = 22;
const BUTTON_GAP: u16 = 2;
const LABEL_COLUMN_MIN_WIDTH: u16 = 12;
const WORKSPACE_HEADING_ROW: u16 = 7;
const WORKSPACE_ROW: u16 = 8;
const ADVANCED_HEADING_ROW: u16 = 10;
const PREFIX_ROW: u16 = 11;
const CONFIG_PATH_ROW: u16 = 12;
const CONFIG_BUTTONS_ROW: u16 = 13;
const ACTIONS_ROW: u16 = 15;
const MESSAGE_ROW: u16 = 17;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SettingsControl {
    Mode,
    Wrap,
    Theme,
    ChangeFolder,
    OpenConfig,
    ReloadConfig,
    Cancel,
    Apply,
}

const CONTROLS: [SettingsControl; 8] = [
    SettingsControl::Mode,
    SettingsControl::Wrap,
    SettingsControl::Theme,
    SettingsControl::ChangeFolder,
    SettingsControl::OpenConfig,
    SettingsControl::ReloadConfig,
    SettingsControl::Cancel,
    SettingsControl::Apply,
];

#[derive(Clone, Copy)]
pub enum SettingsAction {
    Apply,
    Cancel,
    ChangeFolder,
    OpenConfig,
    ReloadConfig,
    PrepareFolder,
    SwitchFolder,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FolderControl {
    Destination,
    Cancel,
    Continue,
}

const FOLDER_CONTROLS: [FolderControl; 3] = [
    FolderControl::Destination,
    FolderControl::Cancel,
    FolderControl::Continue,
];
const MODE_CHOICES: [(&str, EditingMode); 2] = [
    ("Standard", EditingMode::Standard),
    ("Vim", EditingMode::Vim),
];

pub struct FolderConfirmation {
    pub destination: PathBuf,
    pub input: String,
    pub losses: Vec<&'static str>,
}

pub struct SettingsDialog {
    pub input: TextArea<'static>,
    pub error: String,
    pub notice: String,
    pub config_path: PathBuf,
    pub prefix_label: String,
    pub editor_preferences: EditorPreferences,
    pub original_preferences: EditorPreferences,
    pub theme: ThemeName,
    pub original_theme: ThemeName,
    theme_highlight: Option<usize>,
    theme_scroll: usize,
    pub folder_open: bool,
    pub confirmation: Option<FolderConfirmation>,
    pub reload_folder: bool,
    pub focus: SettingsControl,
    root: PathBuf,
    completion: PathCompletion,
    folder_focus: FolderControl,
}

impl SettingsDialog {
    pub fn new(root: &Path, config_path: &Path, prefix_label: String) -> Self {
        let input = TextArea::new(vec![crate::workspace::display_path(root)]);
        Self {
            input,
            error: String::new(),
            notice: String::new(),
            config_path: config_path.to_path_buf(),
            prefix_label,
            editor_preferences: EditorPreferences::default(),
            original_preferences: EditorPreferences::default(),
            theme: ThemeName::default(),
            original_theme: ThemeName::default(),
            theme_highlight: None,
            theme_scroll: 0,
            folder_open: false,
            confirmation: None,
            reload_folder: false,
            focus: SettingsControl::Mode,
            root: root.to_path_buf(),
            completion: PathCompletion::default(),
            folder_focus: FolderControl::Destination,
        }
    }

    pub fn value(&self) -> String {
        self.input.lines().join("\n")
    }

    pub fn has_staged_preferences(&self) -> bool {
        self.editor_preferences != self.original_preferences || self.theme != self.original_theme
    }

    pub fn preview_theme(&self) -> ThemeName {
        self.theme_highlight
            .map_or(self.theme, |highlight| ThemeName::ALL[highlight])
    }

    pub fn toggle_mode(&mut self) {
        self.editor_preferences.mode = match self.editor_preferences.mode {
            EditingMode::Standard => EditingMode::Vim,
            EditingMode::Vim => EditingMode::Standard,
        };
    }

    pub fn begin_folder_change(&mut self) {
        crate::terminal::move_to_input_end(&mut self.input);
        self.completion.refresh(PathField::Workspace, &self.input);
        self.folder_open = true;
        self.confirmation = None;
        self.folder_focus = FolderControl::Destination;
        self.error.clear();
    }

    pub fn confirm_folder(&mut self, destination: PathBuf, losses: Vec<&'static str>) {
        self.completion = PathCompletion::default();
        self.confirmation = Some(FolderConfirmation {
            destination,
            input: self.value(),
            losses,
        });
        // Enter after validation must cancel, not confirm a switch.
        self.folder_focus = FolderControl::Cancel;
    }

    pub fn area(screen: Rect) -> Rect {
        let width = DIALOG_WIDTH.min(screen.width);
        let height = DIALOG_HEIGHT.min(screen.height);
        Rect::new(
            screen.x + (screen.width - width) / 2,
            screen.y + (screen.height - height) / 2,
            width,
            height,
        )
    }

    fn inner(screen: Rect) -> Rect {
        let area = Self::area(screen);
        let vertical_padding = if area.height < DIALOG_HEIGHT { 1 } else { 2 };
        area.inner(Margin::new(2, vertical_padding))
    }

    fn control_row(control: SettingsControl) -> u16 {
        match control {
            SettingsControl::Mode => MODE_ROW,
            SettingsControl::Wrap => WRAP_ROW,
            SettingsControl::Theme => THEME_ROW,
            SettingsControl::ChangeFolder => WORKSPACE_ROW,
            SettingsControl::OpenConfig | SettingsControl::ReloadConfig => CONFIG_BUTTONS_ROW,
            SettingsControl::Cancel | SettingsControl::Apply => ACTIONS_ROW,
        }
    }

    fn row(&self, screen: Rect, row: u16, height: u16) -> Rect {
        let inner = Self::inner(screen);
        let focus_row = if self.folder_open {
            if self.folder_focus == FolderControl::Destination {
                2
            } else {
                12
            }
        } else {
            Self::control_row(self.focus)
        };
        let visible_end = if focus_row == ACTIONS_ROW && inner.height >= PAGE_ROWS - ACTIONS_ROW {
            PAGE_ROWS
        } else {
            focus_row.saturating_add(2)
        };
        let scroll = visible_end
            .saturating_sub(inner.height)
            .min(PAGE_ROWS.saturating_sub(inner.height));
        if row < scroll {
            return Rect::default();
        }
        Rect::new(
            inner.x,
            inner.y.saturating_add(row - scroll),
            inner.width,
            height,
        )
        .intersection(inner)
    }

    fn button_columns(row: Rect) -> [Rect; 2] {
        let available = row
            .width
            .saturating_sub(LABEL_COLUMN_MIN_WIDTH + BUTTON_GAP);
        let width = (available / 2).min(BUTTON_WIDTH);
        let right = row.right() - width;
        let left = right.saturating_sub(width + BUTTON_GAP).max(row.x);

        [
            Rect::new(left, row.y, width, row.height),
            Rect::new(right, row.y, width, row.height),
        ]
    }

    fn control_area(&self, screen: Rect, control: SettingsControl) -> Rect {
        let row = self.row(screen, Self::control_row(control), 1);
        let [left, right] = Self::button_columns(row);

        match control {
            SettingsControl::Mode => left.union(right),
            SettingsControl::OpenConfig | SettingsControl::Cancel => left,
            _ => right,
        }
    }

    fn activate(&mut self, control: SettingsControl) -> Option<SettingsAction> {
        match control {
            SettingsControl::Mode => self.toggle_mode(),
            SettingsControl::Wrap => {
                self.editor_preferences.soft_wrap = !self.editor_preferences.soft_wrap
            }
            SettingsControl::Theme => {
                self.theme_highlight = ThemeName::ALL.iter().position(|&name| name == self.theme);
                self.theme_scroll = 0;
            }
            SettingsControl::ChangeFolder => return Some(SettingsAction::ChangeFolder),
            SettingsControl::OpenConfig => return Some(SettingsAction::OpenConfig),
            SettingsControl::ReloadConfig => return Some(SettingsAction::ReloadConfig),
            SettingsControl::Cancel => return Some(SettingsAction::Cancel),
            SettingsControl::Apply => return Some(SettingsAction::Apply),
        }
        None
    }

    fn navigate(&mut self, direction: char) {
        use SettingsControl::*;

        if self.focus == Mode && matches!(direction, 'h' | 'l') {
            self.editor_preferences.mode = if direction == 'h' {
                EditingMode::Standard
            } else {
                EditingMode::Vim
            };
            return;
        }

        self.focus = match (self.focus, direction) {
            (Mode, 'j') => Wrap,
            (Wrap, 'j') => Theme,
            (Theme, 'j') => ChangeFolder,
            (ChangeFolder, 'j') => OpenConfig,
            (OpenConfig, 'j') => Cancel,
            (ReloadConfig, 'j') => Apply,
            (Wrap, 'k') => Mode,
            (Theme, 'k') => Wrap,
            (ChangeFolder, 'k') => Theme,
            (OpenConfig | ReloadConfig, 'k') => ChangeFolder,
            (Cancel, 'k') => OpenConfig,
            (Apply, 'k') => ReloadConfig,
            (OpenConfig, 'l') => ReloadConfig,
            (ReloadConfig, 'h') => OpenConfig,
            (Cancel, 'l') => Apply,
            (Apply, 'h') => Cancel,
            _ => self.focus,
        };
    }

    pub fn handle_event(&mut self, event: Event, screen: Rect) -> Option<SettingsAction> {
        if self.folder_open {
            return self.handle_folder_event(event, screen);
        }
        if let Some(highlight) = self.theme_highlight {
            self.handle_theme_menu(event, screen, highlight);
            return None;
        }

        match event {
            Event::Key(key) if key.modifiers.contains(KeyModifiers::CONTROL) => match key.code {
                KeyCode::Char('o') => return Some(SettingsAction::OpenConfig),
                KeyCode::Char('r') => return Some(SettingsAction::ReloadConfig),
                _ => {}
            },
            Event::Key(key) => match key.code {
                KeyCode::Esc => return Some(SettingsAction::Cancel),
                KeyCode::Tab | KeyCode::BackTab => {
                    let current = CONTROLS
                        .iter()
                        .position(|control| *control == self.focus)
                        .unwrap();
                    let next = if key.code == KeyCode::BackTab {
                        (current + CONTROLS.len() - 1) % CONTROLS.len()
                    } else {
                        (current + 1) % CONTROLS.len()
                    };
                    self.focus = CONTROLS[next];
                }
                KeyCode::Up | KeyCode::Char('k') => self.navigate('k'),
                KeyCode::Down | KeyCode::Char('j') => self.navigate('j'),
                KeyCode::Left | KeyCode::Char('h') => self.navigate('h'),
                KeyCode::Right | KeyCode::Char('l') => self.navigate('l'),
                KeyCode::Enter | KeyCode::Char(' ') => return self.activate(self.focus),
                _ => {}
            },
            Event::Mouse(mouse) if mouse.kind == MouseEventKind::Down(MouseButton::Left) => {
                let position = Position::new(mouse.column, mouse.row);
                for control in CONTROLS {
                    let area = self.control_area(screen, control);
                    if area.contains(position) {
                        if control == SettingsControl::Mode {
                            let row = self.row(screen, MODE_ROW, 1);
                            for (button, (_, mode)) in
                                Self::button_columns(row).into_iter().zip(MODE_CHOICES)
                            {
                                if button.contains(position) {
                                    self.focus = control;
                                    self.editor_preferences.mode = mode;
                                    break;
                                }
                            }
                            return None;
                        }

                        self.focus = control;
                        return self.activate(control);
                    }
                }
            }
            _ => {}
        }
        None
    }

    fn theme_menu(&self, screen: Rect, highlight: usize) -> (Rect, usize) {
        let anchor = self.control_area(screen, SettingsControl::Theme);
        let inner = Self::inner(screen);
        if anchor.is_empty() {
            return (Rect::default(), highlight);
        }

        let actions = self.row(screen, ACTIONS_ROW, 1);
        let menu_bottom = if actions.is_empty() {
            inner.bottom()
        } else {
            actions.top()
        };
        let last_row = anchor.bottom();
        let below = menu_bottom.saturating_sub(last_row);
        let above = anchor.y.saturating_sub(inner.y);
        let options = ThemeName::ALL.len() as u16;
        let open_down = below >= options || below >= above;
        let height = if open_down { below } else { above }.min(options);
        let y = if open_down {
            last_row
        } else {
            anchor.y - height
        };
        let height_in_rows = usize::from(height);
        let first_with_highlight = highlight.saturating_add(1).saturating_sub(height_in_rows);
        let first = self
            .theme_scroll
            .min(highlight)
            .max(first_with_highlight)
            .min(ThemeName::ALL.len() - height_in_rows);

        (Rect::new(anchor.x, y, anchor.width, height), first)
    }

    fn handle_theme_menu(&mut self, event: Event, screen: Rect, highlight: usize) {
        let (area, first) = self.theme_menu(screen, highlight);
        self.theme_scroll = first;
        let last = ThemeName::ALL.len() - 1;
        match event {
            Event::Key(key) if key.modifiers.is_empty() => match key.code {
                KeyCode::Esc | KeyCode::Tab => self.theme_highlight = None,
                KeyCode::Up | KeyCode::Char('k') => {
                    self.theme_highlight = Some(highlight.saturating_sub(1));
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    self.theme_highlight = Some((highlight + 1).min(last));
                }
                KeyCode::Home => self.theme_highlight = Some(0),
                KeyCode::End => self.theme_highlight = Some(last),
                KeyCode::Enter | KeyCode::Char(' ') => self.select_theme(highlight),
                _ => {}
            },
            Event::Key(key) if key.code == KeyCode::BackTab => self.theme_highlight = None,
            Event::Mouse(mouse) if mouse.kind == MouseEventKind::Down(MouseButton::Left) => {
                if area.contains(Position::new(mouse.column, mouse.row)) {
                    self.select_theme(first + usize::from(mouse.row - area.y));
                } else {
                    self.theme_highlight = None;
                }
            }
            Event::Mouse(mouse)
                if area.contains(Position::new(mouse.column, mouse.row))
                    && matches!(
                        mouse.kind,
                        MouseEventKind::ScrollUp | MouseEventKind::ScrollDown
                    ) =>
            {
                let visible = usize::from(area.height);
                self.theme_scroll = match mouse.kind {
                    MouseEventKind::ScrollUp => first.saturating_sub(1),
                    _ => (first + 1).min(ThemeName::ALL.len() - visible),
                };
                self.theme_highlight =
                    Some(highlight.clamp(self.theme_scroll, self.theme_scroll + visible - 1));
            }
            _ => {}
        }
    }

    fn select_theme(&mut self, index: usize) {
        self.theme = ThemeName::ALL[index];
        self.theme_highlight = None;
        self.error.clear();
    }

    fn folder_action(&self) -> &str {
        match &self.confirmation {
            Some(confirmation) if !confirmation.losses.is_empty() => "Switch & discard",
            Some(_) => "Switch workspace",
            None => "Continue",
        }
    }

    fn folder_layout(&self, screen: Rect) -> FormLayout {
        FormLayout::with_path_choices(screen, 12, 3, self.folder_action(), self.completion.rows())
    }

    fn folder_edited(&mut self) {
        self.confirmation = None;
        self.reload_folder = false;
        self.error.clear();
    }

    fn handle_folder_event(&mut self, event: Event, screen: Rect) -> Option<SettingsAction> {
        let layout = self.folder_layout(screen);
        let was_destination = self.folder_focus == FolderControl::Destination;
        if was_destination {
            match self
                .completion
                .handle(&event, PathField::Workspace, &mut self.input, &layout)
            {
                CompletionEvent::Edited => {
                    self.folder_edited();
                    return None;
                }
                CompletionEvent::Handled => return None,
                CompletionEvent::Pass => {}
            }
        }

        match event {
            Event::Key(key) if key.code == KeyCode::Esc => {
                self.folder_open = false;
                self.confirmation = None;
                self.error.clear();
            }
            Event::Key(key) if matches!(key.code, KeyCode::Tab | KeyCode::BackTab) => {
                let current = FOLDER_CONTROLS
                    .iter()
                    .position(|control| *control == self.folder_focus)
                    .unwrap();
                let next = if key.code == KeyCode::BackTab {
                    (current + FOLDER_CONTROLS.len() - 1) % FOLDER_CONTROLS.len()
                } else {
                    (current + 1) % FOLDER_CONTROLS.len()
                };
                self.folder_focus = FOLDER_CONTROLS[next];
            }
            // Vim navigation is only active on buttons; the destination keeps literal typing.
            Event::Key(key)
                if self.folder_focus != FolderControl::Destination
                    && key.modifiers.is_empty()
                    && matches!(
                        key.code,
                        KeyCode::Char('h' | 'j' | 'k' | 'l')
                            | KeyCode::Left
                            | KeyCode::Right
                            | KeyCode::Up
                            | KeyCode::Down
                    ) =>
            {
                self.folder_focus = match key.code {
                    KeyCode::Char('h') | KeyCode::Left => FolderControl::Cancel,
                    KeyCode::Char('l') | KeyCode::Right => FolderControl::Continue,
                    KeyCode::Char('k') | KeyCode::Up => FolderControl::Destination,
                    _ => self.folder_focus,
                };
            }
            Event::Key(key) if key.code == KeyCode::Enter => return self.activate_folder_control(),
            Event::Mouse(mouse) if mouse.kind == MouseEventKind::Down(MouseButton::Left) => {
                let position = (mouse.column, mouse.row).into();
                if layout.row(3, 3).contains(position) {
                    self.folder_focus = FolderControl::Destination;
                }
                for (index, button) in layout.buttons.into_iter().enumerate() {
                    if button.contains(position) {
                        self.folder_focus = FOLDER_CONTROLS[index + 1];
                        return self.activate_folder_control();
                    }
                }
            }
            Event::Key(key) if self.folder_focus == FolderControl::Destination => {
                if self.input.input(key) {
                    self.completion.refresh(PathField::Workspace, &self.input);
                    self.folder_edited();
                }
            }
            Event::Paste(text) if self.folder_focus == FolderControl::Destination => {
                // Accept a path copied with a newline. Preserve spaces when pasting part of a name.
                let path = if text.contains(['\n', '\r']) {
                    text.trim()
                } else {
                    &text
                };
                if path.contains(['\n', '\r']) {
                    self.error = "Enter a single folder path".into();
                } else {
                    self.input.insert_str(path);
                    self.completion.refresh(PathField::Workspace, &self.input);
                    self.folder_edited();
                }
            }
            _ => {}
        }

        if !was_destination && self.folder_focus == FolderControl::Destination {
            crate::terminal::move_to_input_end(&mut self.input);
            self.completion.refresh(PathField::Workspace, &self.input);
        }
        None
    }

    fn activate_folder_control(&mut self) -> Option<SettingsAction> {
        if self.folder_focus == FolderControl::Cancel {
            self.folder_open = false;
            self.confirmation = None;
            self.error.clear();
            return None;
        }
        if self.confirmation.is_some() && self.folder_focus == FolderControl::Continue {
            Some(SettingsAction::SwitchFolder)
        } else {
            Some(SettingsAction::PrepareFolder)
        }
    }

    pub fn draw(&self, frame: &mut Frame, hover: crate::hover::Hover, theme: &Theme) {
        if self.folder_open {
            self.draw_folder(frame, hover, theme);
            return;
        }

        let screen = frame.area();
        let area = Self::area(screen);
        frame.render_widget(Clear, area);
        frame.render_widget(
            Block::default()
                .title(Line::styled(" Settings ", theme.dialog_title()))
                .borders(Borders::ALL)
                .border_style(Style::new().fg(theme.primary))
                .style(theme.dialog()),
            area,
        );

        for (row, title) in [
            (EDITOR_HEADING_ROW, "EDITOR"),
            (APPEARANCE_HEADING_ROW, "APPEARANCE"),
            (WORKSPACE_HEADING_ROW, "WORKSPACE"),
            (ADVANCED_HEADING_ROW, "ADVANCED"),
        ] {
            frame.render_widget(
                Paragraph::new(title).style(theme.muted()),
                self.row(screen, row, 1),
            );
        }
        for (row, text) in [
            (MODE_ROW, "Input mode"),
            (WRAP_ROW, "Soft wrap"),
            (THEME_ROW, "Theme"),
            (PREFIX_ROW, "Prefix key"),
        ] {
            frame.render_widget(Paragraph::new(text), self.row(screen, row, 1));
        }

        let folder_row = self.row(screen, WORKSPACE_ROW, 1);
        let change_folder = self.control_area(screen, SettingsControl::ChangeFolder);
        let path_width = folder_row
            .width
            .saturating_sub(change_folder.width + BUTTON_GAP);
        let folder_text =
            crate::projects::sidebar_text(&crate::workspace::display_path(&self.root), path_width);
        frame.render_widget(Paragraph::new(folder_text), folder_row);
        frame.render_widget(
            Paragraph::new(format!("{} in config file", self.prefix_label))
                .alignment(Alignment::Right)
                .style(theme.muted()),
            self.row(screen, PREFIX_ROW, 1),
        );
        frame.render_widget(
            Paragraph::new(crate::workspace::display_path(&self.config_path)).style(theme.muted()),
            self.row(screen, CONFIG_PATH_ROW, 1),
        );

        let control_hover = hover.when(self.theme_highlight.is_none());
        let theme_width = self.control_area(screen, SettingsControl::Theme).width;
        let theme_name =
            crate::projects::sidebar_text(self.theme.label(), theme_width.saturating_sub(2));
        let theme_label = format!("{theme_name} ▾");
        for control in CONTROLS {
            let label = match control {
                SettingsControl::Mode => {
                    self.draw_mode(frame, control_hover, theme);
                    continue;
                }
                SettingsControl::Cancel | SettingsControl::Apply => continue,
                SettingsControl::Wrap => {
                    if self.editor_preferences.soft_wrap {
                        "[x] Enabled"
                    } else {
                        "[ ] Disabled"
                    }
                }
                SettingsControl::Theme => &theme_label,
                SettingsControl::ChangeFolder => "Change…",
                SettingsControl::OpenConfig => "Open config",
                SettingsControl::ReloadConfig => "Reload config",
            };
            let style = if self.focus == control {
                focused_control(theme)
            } else {
                theme.dialog().bg(theme.dialog_control_surface())
            };
            let area = self.control_area(screen, control);
            frame.render_widget(
                Paragraph::new(label)
                    .alignment(Alignment::Center)
                    .style(style),
                area,
            );
            control_hover.paint(frame, area, theme);
        }

        let footer = Self::button_columns(self.row(screen, ACTIONS_ROW, 1));
        let focus = match self.focus {
            SettingsControl::Cancel => ButtonFocus::Cancel,
            SettingsControl::Apply => ButtonFocus::Action,
            _ => ButtonFocus::Field,
        };
        buttons(frame, footer, "Apply changes", focus, false, theme);
        control_hover.paint_each(frame, footer, theme);

        let notice = if self.preview_theme() != self.theme || self.theme != self.original_theme {
            "Theme preview"
        } else if self.has_staged_preferences() {
            "Preference changes are not applied yet."
        } else {
            &self.notice
        };
        let message = if self.error.is_empty() {
            notice
        } else {
            &self.error
        };
        let message_style = if self.error.is_empty() {
            theme.dialog()
        } else {
            theme.on(theme.error, theme.elevated).bold()
        };
        frame.render_widget(
            Paragraph::new(message)
                .wrap(Wrap { trim: false })
                .style(message_style),
            self.row(screen, MESSAGE_ROW, 2),
        );

        if let Some(highlight) = self.theme_highlight {
            self.draw_theme_menu(frame, hover, theme, highlight);
        }
    }

    fn draw_theme_menu(
        &self,
        frame: &mut Frame,
        hover: crate::hover::Hover,
        theme: &Theme,
        highlight: usize,
    ) {
        let (area, first) = self.theme_menu(frame.area(), highlight);
        frame.render_widget(Clear, area);

        let visible = usize::from(area.height);
        let scrollable = visible < ThemeName::ALL.len() && area.width >= BUTTON_WIDTH;
        let surface = theme.dialog_control_surface();

        for (offset, &name) in ThemeName::ALL.iter().skip(first).take(visible).enumerate() {
            let row = Rect::new(area.x, area.y + offset as u16, area.width, 1);
            let marker = if name == self.theme { "›" } else { " " };
            let style = if first + offset == highlight {
                focused_control(theme)
            } else {
                theme.on(theme.foreground, surface)
            };

            frame.render_widget(
                Paragraph::new(format!(" {marker} {}", name.label())).style(style),
                row,
            );
            hover
                .when(first + offset != highlight)
                .paint(frame, row, theme);
        }

        if scrollable {
            let track = Rect::new(area.right() - 1, area.y, 1, area.height);
            let thumb = theme.on(theme.foreground, surface);
            let mut state = ScrollbarState::new(ThemeName::ALL.len() - visible + 1).position(first);
            frame.render_stateful_widget(
                Scrollbar::new(ScrollbarOrientation::VerticalRight).style(thumb),
                track,
                &mut state,
            );
        }
    }

    fn draw_mode(&self, frame: &mut Frame, hover: crate::hover::Hover, theme: &Theme) {
        let row = self.row(frame.area(), MODE_ROW, 1);
        for (choice, (label, mode)) in Self::button_columns(row).into_iter().zip(MODE_CHOICES) {
            let selected = self.editor_preferences.mode == mode;
            let style = if selected && self.focus == SettingsControl::Mode {
                focused_control(theme)
            } else if selected {
                theme
                    .on(theme.primary, theme.dialog_control_surface())
                    .bold()
            } else {
                theme.dialog().bg(theme.dialog_control_surface())
            };
            frame.render_widget(
                Paragraph::new(label)
                    .alignment(Alignment::Center)
                    .style(style),
                choice,
            );
            hover.paint(frame, choice, theme);
        }
    }

    fn draw_folder(&self, frame: &mut Frame, hover: crate::hover::Hover, theme: &Theme) {
        let layout = self.folder_layout(frame.area());
        self.completion.draw_form(
            frame,
            &layout,
            "Switch resume folder",
            self.folder_focus == FolderControl::Destination,
            hover,
            theme,
        );
        frame.render_widget(
            Paragraph::new("Choose another resume folder.").style(theme.muted()),
            layout.row(0, 1),
        );
        frame.render_widget(
            Paragraph::new(if self.confirmation.is_some() {
                "Folder · validated"
            } else {
                "Folder"
            }),
            layout.row(2, 1),
        );
        field(
            frame,
            layout.row(3, 3),
            &self.input,
            self.folder_focus == FolderControl::Destination,
            hover.contains(layout.row(3, 3)),
            theme,
        );
        let message = match &self.confirmation {
            Some(confirmation) if !confirmation.losses.is_empty() => {
                format!("This discards: {}.", confirmation.losses.join(", "))
            }
            Some(_) => "Switch to this workspace?".into(),
            None => "Resume files stay in their current folders.".into(),
        };
        frame.render_widget(
            Paragraph::new(message)
                .wrap(Wrap { trim: false })
                .style(theme.muted()),
            layout.row(7, 3),
        );
        frame.render_widget(
            Paragraph::new(self.error.as_str())
                .wrap(Wrap { trim: false })
                .style(theme.on(theme.error, theme.elevated)),
            layout.row(10, 2),
        );
        let focus = match self.folder_focus {
            FolderControl::Cancel => ButtonFocus::Cancel,
            FolderControl::Continue => ButtonFocus::Action,
            _ => ButtonFocus::Field,
        };
        buttons(
            frame,
            layout.buttons,
            self.folder_action(),
            focus,
            self.confirmation
                .as_ref()
                .is_some_and(|confirmation| !confirmation.losses.is_empty()),
            theme,
        );
        hover.paint_each(frame, layout.buttons, theme);
    }
}

fn focused_control(theme: &Theme) -> Style {
    let fill = theme.filled(theme.primary);
    if fill.add_modifier.contains(Modifier::REVERSED) {
        fill.bg(theme.selection)
    } else {
        fill.bold()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hover::Hover;
    use ratatui::{Terminal, backend::TestBackend};

    #[test]
    fn settings_footer_emphasizes_apply_and_pads_the_message_below() -> anyhow::Result<()> {
        let mut dialog = SettingsDialog::new(
            Path::new("/resumes"),
            Path::new("config.toml"),
            "Ctrl-x".into(),
        );
        dialog.editor_preferences.soft_wrap = !dialog.original_preferences.soft_wrap;
        let theme = &texo::theme::TEXO;

        for (width, height) in [(120, 28), (72, 21)] {
            let mut terminal = Terminal::new(TestBackend::new(width, height))?;
            let screen = terminal.backend().buffer().area;
            let cancel = dialog.control_area(screen, SettingsControl::Cancel);
            let apply = dialog.control_area(screen, SettingsControl::Apply);
            terminal.draw(|frame| dialog.draw(frame, Hover::default(), theme))?;
            let buffer = terminal.backend().buffer();

            assert_eq!(buffer[(apply.x, apply.y)].bg, theme.primary);
            assert_eq!(buffer[(cancel.x, cancel.y)].bg, theme.selection);

            let message_x = SettingsDialog::inner(screen).x;
            assert_eq!(buffer[(message_x, apply.y + 1)].symbol(), " ");
            assert_eq!(buffer[(message_x, apply.y + 2)].symbol(), "P");
            assert!(!terminal.backend().to_string().contains("h/j/k/l or Tab"));
        }

        Ok(())
    }

    #[test]
    fn settings_buttons_align_and_share_a_width() {
        let dialog = SettingsDialog::new(
            Path::new("/resumes"),
            Path::new("config.toml"),
            "Ctrl-x".into(),
        );

        for width in [120, 72, 50] {
            let screen = Rect::new(0, 0, width, 25);
            let bounds = |control| dialog.control_area(screen, control);
            let theme = bounds(SettingsControl::Theme);

            let mode_row = dialog.row(screen, MODE_ROW, 1);
            let [standard, vim] = SettingsDialog::button_columns(mode_row);
            assert_eq!(standard.width, theme.width, "{width} columns");
            assert_eq!(
                (vim.x, vim.width),
                (theme.x, theme.width),
                "{width} columns"
            );
            assert!(standard.right() < vim.x, "{width} columns");

            for (first, second) in [
                (SettingsControl::OpenConfig, SettingsControl::ReloadConfig),
                (SettingsControl::Cancel, SettingsControl::Apply),
            ] {
                let left = bounds(first);
                let right = bounds(second);
                assert_eq!(left.width, theme.width, "{width} columns");
                assert_eq!(right.width, theme.width, "{width} columns");
                assert_eq!(right.x, theme.x, "{width} columns");
                assert!(left.right() < right.x, "{width} columns");
            }

            for control in [SettingsControl::Wrap, SettingsControl::ChangeFolder] {
                let button = bounds(control);
                assert_eq!(
                    (button.x, button.width),
                    (theme.x, theme.width),
                    "{width} columns"
                );
            }
        }
    }

    #[test]
    fn clicking_the_gap_between_mode_buttons_does_not_change_focus_or_mode() {
        let mut dialog = SettingsDialog::new(
            Path::new("/resumes"),
            Path::new("config.toml"),
            "Ctrl-x".into(),
        );
        dialog.focus = SettingsControl::Wrap;

        let screen = Rect::new(0, 0, 72, 21);
        let row = dialog.row(screen, MODE_ROW, 1);
        let [standard, vim] = SettingsDialog::button_columns(row);
        let click = |column| {
            Event::Mouse(ratatui::crossterm::event::MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column,
                row: row.y,
                modifiers: KeyModifiers::NONE,
            })
        };

        dialog.handle_event(click(standard.right()), screen);
        assert!(dialog.focus == SettingsControl::Wrap);
        assert!(dialog.editor_preferences.mode == EditingMode::Standard);

        dialog.handle_event(click(vim.x), screen);
        assert!(dialog.focus == SettingsControl::Mode);
        assert!(dialog.editor_preferences.mode == EditingMode::Vim);
    }

    #[test]
    fn keyboard_focus_and_the_theme_highlight_are_visible_without_underlining() -> anyhow::Result<()>
    {
        let mut terminal = Terminal::new(TestBackend::new(80, 28))?;
        let screen = terminal.backend().buffer().area;

        for name in ThemeName::ALL {
            let theme = name.palette();
            let mut dialog = SettingsDialog::new(
                Path::new("/resumes"),
                Path::new("config.toml"),
                "Ctrl-x".into(),
            );
            dialog.theme = name;

            for control in [SettingsControl::Mode, SettingsControl::Theme] {
                dialog.focus = SettingsControl::Wrap;
                terminal.draw(|frame| dialog.draw(frame, Hover::default(), theme))?;
                let area = dialog.control_area(screen, control);
                let sample = Position::new(area.x + 4, area.y);
                let resting = terminal.backend().buffer()[sample].clone();

                dialog.focus = control;
                terminal.draw(|frame| dialog.draw(frame, Hover::default(), theme))?;
                let buffer = terminal.backend().buffer();
                assert_ne!(buffer[sample], resting, "{name:?} focus");
                assert!(
                    buffer
                        .content()
                        .iter()
                        .all(|cell| !cell.modifier.contains(Modifier::UNDERLINED)),
                    "{name:?} settings focus"
                );
            }

            dialog.activate(SettingsControl::Theme);
            terminal.draw(|frame| dialog.draw(frame, Hover::default(), theme))?;
            let buffer = terminal.backend().buffer();
            let highlight = dialog.theme_highlight.expect("theme picker is open");
            let (menu, first) = dialog.theme_menu(screen, highlight);
            let highlight_row = menu.y + (highlight - first) as u16;
            let other_row = if highlight_row == menu.y {
                menu.y + 1
            } else {
                menu.y
            };
            assert_ne!(
                buffer[(menu.x, highlight_row)].style(),
                buffer[(menu.x, other_row)].style(),
                "{name:?} theme picker highlight"
            );
            assert!(
                buffer
                    .content()
                    .iter()
                    .all(|cell| !cell.modifier.contains(Modifier::UNDERLINED)),
                "{name:?} theme picker highlight"
            );
        }

        Ok(())
    }
}
