use std::path::Path;

use ratatui::{
    Frame,
    crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind},
    layout::{Constraint, Layout, Margin, Position, Rect},
    widgets::{Block, Paragraph, Wrap},
};
use texo::{file_permissions::FileOperation, theme};

use crate::{
    assistant_permission::{PermissionDecision, PermissionRequest},
    dialog_ui,
};

const CHOICES: [(PermissionDecision, &str); 3] = [
    (PermissionDecision::Deny, "Deny"),
    (PermissionDecision::AllowOnce, "Allow once"),
    (PermissionDecision::Remember, "Allow and remember"),
];

const CARD_MARGIN: Margin = Margin::new(1, 0);
const MIN_CHOICE_WIDTH: u16 = 26;
const COMPACT_HINTS_WIDTH: u16 = 52;
const MIN_DETAILS_ROWS: u16 = 1;
const TITLE_ROWS: u16 = 1;

pub struct FilePermissionPrompt {
    request: PermissionRequest,
    selection: usize,
    scroll: u16,
}

impl FilePermissionPrompt {
    pub fn new(request: PermissionRequest) -> Self {
        Self {
            request,
            selection: 0,
            scroll: 0,
        }
    }

    pub fn respond(self, decision: PermissionDecision) {
        self.request.respond(decision);
    }

    fn is_pdf_import(&self) -> bool {
        let permission = &self.request.permission;
        permission.operation() == FileOperation::ReadFile
            && texo::pdf_import::has_pdf_extension(permission.path())
    }

    fn operation_label(&self) -> &'static str {
        match self.request.permission.operation() {
            FileOperation::ListDirectory => "Search for resume files",
            FileOperation::ReadFile if self.is_pdf_import() => "Import .pdf file",
            FileOperation::ReadFile => "Import .tex file",
        }
    }

    fn details(&self, width: u16) -> String {
        let wrap = textwrap::Options::new(usize::from(width.max(1)))
            .word_splitter(textwrap::WordSplitter::NoHyphenation);

        textwrap::fill(&self.scope_message(), wrap)
    }

    fn scope_message(&self) -> String {
        let permission = &self.request.permission;
        if self.is_pdf_import() {
            return format!(
                "{:?} in workspace {:?}",
                path_name(permission.path()),
                path_name(permission.workspace()),
            );
        }

        let disclosure = match permission.operation() {
            FileOperation::ListDirectory => {
                "Matching names and file sizes go to the selected provider."
            }
            FileOperation::ReadFile => {
                "Imported text may be sent to the selected provider in a later chat request."
            }
        };
        format!(
            "Path {:?}\nWorkspace {:?}\n{disclosure}",
            permission.path(),
            permission.workspace(),
        )
    }

    pub fn desired_height(&self, width: u16) -> u16 {
        let width = width.saturating_sub(CARD_MARGIN.horizontal * 2);
        let details = self.details(width);
        let rows = u16::try_from(details.lines().count()).unwrap_or(u16::MAX);

        rows.saturating_add(
            TITLE_ROWS + choice_rows(width) + hint_rows(width, self.is_pdf_import()),
        )
    }

    pub fn handle(&mut self, event: Event, area: Rect) -> Option<PermissionDecision> {
        let layout = PromptLayout::new(area, self.is_pdf_import());
        let can_choose = !layout.choices[0].is_empty();
        self.scroll = self.scroll.min(self.max_scroll(layout.details));

        match event {
            Event::Key(key) if key.kind == KeyEventKind::Press => match (key.code, key.modifiers) {
                (KeyCode::Esc, _) => return Some(PermissionDecision::Deny),
                (KeyCode::Enter, KeyModifiers::NONE) => {
                    return Some(if can_choose {
                        CHOICES[self.selection].0
                    } else {
                        PermissionDecision::Deny
                    });
                }
                (KeyCode::Tab, _) | (KeyCode::Char('n'), KeyModifiers::CONTROL) if can_choose => {
                    self.selection = (self.selection + 1) % CHOICES.len();
                }
                (KeyCode::BackTab, _) | (KeyCode::Char('p'), KeyModifiers::CONTROL)
                    if can_choose =>
                {
                    self.selection = (self.selection + CHOICES.len() - 1) % CHOICES.len();
                }
                (KeyCode::Up, _) => self.scroll = self.scroll.saturating_sub(1),
                (KeyCode::Down, _) => self.scroll = self.scroll.saturating_add(1),
                _ => {}
            },
            Event::Mouse(mouse) if mouse.kind == MouseEventKind::ScrollUp => {
                self.scroll = self.scroll.saturating_sub(1);
            }
            Event::Mouse(mouse) if mouse.kind == MouseEventKind::ScrollDown => {
                self.scroll = self.scroll.saturating_add(1);
            }
            Event::Mouse(mouse) if mouse.kind == MouseEventKind::Down(MouseButton::Left) => {
                let position = Position::new(mouse.column, mouse.row);
                if let Some(index) = layout
                    .choices
                    .iter()
                    .position(|choice| choice.contains(position))
                {
                    return Some(CHOICES[index].0);
                }
            }
            _ => {}
        }

        self.scroll = self.scroll.min(self.max_scroll(layout.details));
        None
    }

    fn max_scroll(&self, area: Rect) -> u16 {
        let count = self.details(area.width).lines().count();
        let rows = u16::try_from(count).unwrap_or(u16::MAX);

        rows.saturating_sub(area.height)
    }

    pub fn draw(
        &self,
        frame: &mut Frame,
        area: Rect,
        focused: bool,
        hover: crate::hover::Hover,
        theme: &theme::Theme,
    ) {
        let compact = self.is_pdf_import();
        let layout = PromptLayout::new(area, compact);
        frame.render_widget(
            Block::default().style(theme.text().bg(theme.elevated)),
            area,
        );
        frame.render_widget(
            Paragraph::new(self.operation_label()).style(theme.pane_title(true)),
            layout.title,
        );

        if layout.choices[0].is_empty() {
            let message = if compact {
                "Enlarge chat to allow access."
            } else {
                "Enlarge chat to allow access. Esc denies."
            };
            frame.render_widget(
                Paragraph::new(message)
                    .style(theme.muted())
                    .wrap(Wrap { trim: true }),
                layout.details,
            );
            return;
        }

        let max_scroll = self.max_scroll(layout.details);
        let scroll = self.scroll.min(max_scroll);
        frame.render_widget(
            Paragraph::new(self.details(layout.details.width)).scroll((scroll, 0)),
            layout.details,
        );

        let draw_choice = if compact {
            dialog_ui::left_aligned_choice
        } else {
            dialog_ui::choice_button
        };
        for (index, &(_, label)) in CHOICES.iter().enumerate() {
            let choice = layout.choices[index];
            draw_choice(
                frame,
                choice,
                label,
                focused && self.selection == index,
                theme,
            );
            hover.paint(frame, choice, theme);
        }

        if layout.hints.is_empty() {
            return;
        }

        let hints = if layout.hints.height > 1 {
            let mut navigation = theme.shortcuts(&[("Tab", "move")]);
            if max_scroll > 0 {
                navigation.push_span("  ");
                navigation.extend(theme.shortcuts(&[("↑/↓", "scroll")]).spans);
            }

            vec![
                navigation,
                theme.shortcuts(&[("Enter", "choose"), ("Esc", "deny")]),
            ]
        } else {
            let mut hints =
                theme.shortcuts(&[("Tab", "move"), ("Enter", "choose"), ("Esc", "deny")]);
            if max_scroll > 0 {
                hints.push_span("  ");
                hints.extend(theme.shortcuts(&[("↑/↓", "scroll")]).spans);
            }

            vec![hints]
        };
        frame.render_widget(Paragraph::new(hints), layout.hints);
    }
}

struct PromptLayout {
    title: Rect,
    details: Rect,
    choices: [Rect; CHOICES.len()],
    hints: Rect,
}

impl PromptLayout {
    fn new(area: Rect, compact: bool) -> Self {
        let area = area.inner(CARD_MARGIN);
        let row_count = choice_rows(area.width);
        let hint_count = hint_rows(area.width, compact);
        let can_show_choices = area.width >= MIN_CHOICE_WIDTH
            && area.height >= TITLE_ROWS + row_count + hint_count + MIN_DETAILS_ROWS;
        let [title, details, rows, hints] = Layout::vertical([
            Constraint::Length(TITLE_ROWS),
            Constraint::Min(0),
            Constraint::Length(if can_show_choices { row_count } else { 0 }),
            Constraint::Length(if can_show_choices { hint_count } else { 0 }),
        ])
        .areas(area);

        let choices = if !can_show_choices {
            [Rect::default(); CHOICES.len()]
        } else if row_count == 1 {
            Layout::horizontal(choice_widths().map(Constraint::Length))
                .spacing(1)
                .areas(rows)
        } else {
            let rows = Rect {
                width: MIN_CHOICE_WIDTH,
                ..rows
            };
            Layout::vertical([Constraint::Length(1); CHOICES.len()]).areas(rows)
        };

        Self {
            title,
            details,
            choices,
            hints,
        }
    }
}

fn choice_widths() -> [u16; CHOICES.len()] {
    const BUTTON_PADDING: u16 = 4;

    CHOICES.map(|(_, label)| label.len() as u16 + BUTTON_PADDING)
}

fn choice_rows(width: u16) -> u16 {
    let horizontal_width = choice_widths().iter().sum::<u16>() + CHOICES.len() as u16 - 1;
    if width >= horizontal_width {
        1
    } else {
        CHOICES.len() as u16
    }
}

fn path_name(path: &Path) -> &std::ffi::OsStr {
    path.file_name().unwrap_or(path.as_os_str())
}

fn hint_rows(width: u16, compact: bool) -> u16 {
    if compact {
        0
    } else if width >= COMPACT_HINTS_WIDTH {
        1
    } else {
        2
    }
}
