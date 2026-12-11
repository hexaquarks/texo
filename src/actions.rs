use std::path::{Path, PathBuf};

use crate::dialog_ui::{ButtonFocus, DialogAction, FormLayout, buttons, field};
use crate::path_completion::{CompletionEvent, PathCompletion, PathField};
use crate::resume_project::{Project, outputs};
use anyhow::{Context, Result, ensure};
use ratatui::{
    Frame,
    crossterm::event::{Event, KeyCode, MouseButton, MouseEventKind},
    layout::{Constraint, Layout, Rect},
    style::Style,
    text::Line,
    widgets::{Block, BorderType, Borders, Clear, List, ListItem, ListState, Padding, Paragraph},
};
use ratatui_textarea::TextArea;
use texo::theme;

const DIALOG_WIDTH: u16 = 64;
const RESUME_MENU_WIDTH: u16 = 76;
const RESUME_MENU_HEIGHT: u16 = 16;
const MENU_FRAME_HEIGHT: u16 = 6;

#[derive(Clone, Copy)]
pub enum Action {
    NewResume,
    ImportResume,
    RenameResume,
    LabelResume,
    DuplicateResume,
    DeleteResume,
    ReloadSource,
    RecoverSource,
    OpenRevision,
    RestoreRevision,
    DeleteRevision,
}

const RESUME_ACTIONS: [(Action, &str); 5] = [
    (Action::RenameResume, "Rename"),
    (Action::LabelResume, "Change label"),
    (Action::DuplicateResume, "Duplicate"),
    (Action::ReloadSource, "Reload from disk"),
    (Action::DeleteResume, "Delete"),
];

pub struct ActionMenu {
    state: ListState,
    entries: &'static [(Action, &'static str)],
    title: String,
    pub context: Option<String>,
}

const REVISION_ACTIONS: [(Action, &str); 3] = [
    (Action::OpenRevision, "Open"),
    (Action::RestoreRevision, "Restore"),
    (Action::DeleteRevision, "Delete"),
];

impl ActionMenu {
    pub fn for_revision(number: usize) -> Self {
        Self {
            state: ListState::default().with_selected(Some(0)),
            entries: &REVISION_ACTIONS,
            title: format!("revision-{number}"),
            context: None,
        }
    }

    pub fn for_resume(name: &str) -> Self {
        Self {
            state: ListState::default().with_selected(Some(0)),
            entries: &RESUME_ACTIONS,
            title: "Manage resume".into(),
            context: Some(name.into()),
        }
    }

    pub fn move_selection(&mut self, down: bool) {
        let current = self.state.selected().unwrap_or(0);
        let next = if down {
            (current + 1).min(self.entries.len() - 1)
        } else {
            current.saturating_sub(1)
        };
        self.state.select(Some(next));
    }

    pub fn selected(&self) -> Action {
        self.entries[self.state.selected().unwrap_or(0)].0
    }

    fn layout(&self, screen: Rect) -> [Rect; 3] {
        if self.context.is_some() {
            let area = centered(screen, RESUME_MENU_WIDTH, RESUME_MENU_HEIGHT);
            let inner = dialog_block("").padding(Padding::uniform(1)).inner(area);
            let [_, choices, _, help] = Layout::vertical([
                Constraint::Length(3),
                Constraint::Min(0),
                Constraint::Length(3),
                Constraint::Length(1),
            ])
            .areas(inner);
            return [area, choices, help];
        }

        let area = centered(
            screen,
            DIALOG_WIDTH,
            self.entries.len() as u16 + MENU_FRAME_HEIGHT,
        );
        let inner = dialog_block("").padding(Padding::uniform(1)).inner(area);
        let [choices, _, help] = Layout::vertical([
            Constraint::Min(0),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .areas(inner);
        [area, choices, help]
    }

    pub fn click(&mut self, screen: Rect, column: u16, row: u16) -> Option<Action> {
        let [_, choices, _] = self.layout(screen);
        if !choices.contains((column, row).into()) {
            return None;
        }
        let index = self.state.offset() + usize::from(row - choices.y);
        if index >= self.entries.len() {
            return None;
        }
        self.state.select(Some(index));
        Some(self.selected())
    }

    pub fn draw(&mut self, frame: &mut Frame, hover: crate::hover::Hover, theme: &theme::Theme) {
        let [area, choices, help] = self.layout(frame.area());
        frame.render_widget(Clear, area);
        let title = Line::styled(format!(" {} ", self.title), theme.dialog_title());
        frame.render_widget(
            dialog_block(title)
                .border_style(theme.dialog_title())
                .style(theme.dialog()),
            area,
        );
        if let Some(context) = &self.context {
            let inner = dialog_block("").padding(Padding::uniform(1)).inner(area);
            frame.render_widget(
                Paragraph::new(context.as_str()).style(theme.muted()),
                Rect { height: 2, ..inner },
            );
            if matches!(self.selected(), Action::ReloadSource) {
                frame.render_widget(
                    Paragraph::new("Replace the working copy with the source currently on disk.")
                        .style(theme.muted())
                        .wrap(ratatui::widgets::Wrap { trim: false }),
                    Rect::new(choices.x, choices.bottom(), choices.width, 2),
                );
            }
        }
        let selected = self.state.selected();
        let rows = self
            .entries
            .iter()
            .enumerate()
            .map(|(index, (_, description))| {
                let line = Line::from(format!(" {description}"));
                let style = if selected == Some(index) {
                    theme.on(theme.primary, theme.selection)
                } else {
                    theme.dialog()
                };

                ListItem::new(line).style(style)
            });

        let list = List::new(rows).style(theme.dialog()).highlight_symbol("› ");
        frame.render_stateful_widget(list, choices, &mut self.state);
        hover.rows(
            frame,
            choices,
            self.state.offset(),
            self.entries.len(),
            theme,
        );
        if self.context.is_some() {
            frame.render_widget(
                Block::default()
                    .borders(Borders::TOP)
                    .border_style(theme.muted()),
                Rect::new(help.x, help.y.saturating_sub(1), help.width, 1),
            );
        }

        frame.render_widget(
            Paragraph::new(theme.shortcuts(&[
                ("j/k", "move"),
                ("Enter", "select"),
                ("Esc", "close"),
            ]))
            .style(theme.dialog()),
            help,
        );
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ExportControl {
    Folder,
    Filename,
    Cancel,
    Submit,
}

pub struct ExportDialog {
    pub input: TextArea<'static>,
    pub folder: TextArea<'static>,
    pub context: String,
    completion: PathCompletion,
    document: PathBuf,
    focus: ExportControl,
    pub message: String,
    overwrite_path: Option<PathBuf>,
}

impl ExportDialog {
    pub fn new(document: &Path, project: Option<&Project>, theme: &theme::Theme) -> Self {
        let filename = outputs::default_filename(document, project);
        let mut input = TextArea::new(vec![filename]);
        input.set_style(theme.dialog());
        input.set_cursor_line_style(Style::default());
        input.set_cursor_style(theme.filled(theme.primary));
        crate::terminal::move_to_input_end(&mut input);

        let directory = project
            .map(|project| project.root.as_path())
            .or_else(|| document.parent());
        let mut folder = TextArea::new(vec![crate::workspace::display_path(
            directory.unwrap_or(Path::new(".")),
        )]);
        crate::terminal::move_to_input_end(&mut folder);

        Self {
            input,
            folder,
            context: document
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            completion: PathCompletion::default(),
            document: document.to_path_buf(),
            focus: ExportControl::Filename,
            message: String::new(),
            overwrite_path: None,
        }
    }

    pub fn edited(&mut self) {
        self.overwrite_path = None;
        self.message.clear();
    }

    pub fn export(&mut self, source: &Path) -> Result<Option<PathBuf>> {
        let filename = self.input.lines().join("");
        ensure!(!filename.trim().is_empty(), "Enter a filename");
        ensure!(
            Path::new(&filename)
                .file_name()
                .is_some_and(|name| name == filename.as_str()),
            "Filename must not contain a folder path"
        );

        let path = self.folder.lines().join("");
        ensure!(!path.trim().is_empty(), "Enter a destination folder");
        let field = PathField::Export {
            document: &self.document,
        };
        let destination = field.resolve(&path)?.join(filename);
        ensure!(
            destination
                .extension()
                .is_some_and(|extension| extension == "pdf"),
            "Use a .pdf destination"
        );

        let parent = destination
            .parent()
            .context("Destination has no directory")?
            .canonicalize()
            .context("The destination directory does not exist")?;
        let destination = parent.join(destination.file_name().context("Enter a filename")?);
        ensure!(
            !outputs::is_build_output(&destination, source),
            "Choose a destination different from the build output"
        );

        if destination.exists() && self.overwrite_path.as_ref() != Some(&destination) {
            self.overwrite_path = Some(destination);
            self.message = "File exists.".into();
            return Ok(None);
        }

        outputs::publish_export(source, &destination)?;
        Ok(Some(destination))
    }

    fn action_label(&self) -> &str {
        if self.overwrite_path.is_some() {
            "Replace PDF"
        } else {
            "Export PDF"
        }
    }

    fn layout(&self, screen: Rect) -> FormLayout {
        let row = if self.focus == ExportControl::Filename {
            8
        } else {
            3
        };
        FormLayout::with_path_choices(screen, 14, row, self.action_label(), self.completion.rows())
    }

    pub fn handle_event(&mut self, event: Event, screen: Rect) -> Option<DialogAction> {
        let layout = self.layout(screen);
        let previous_focus = self.focus;
        let was_folder = self.focus == ExportControl::Folder;
        let field = PathField::Export {
            document: &self.document,
        };
        if was_folder {
            match self
                .completion
                .handle(&event, field, &mut self.folder, &layout)
            {
                CompletionEvent::Edited => {
                    self.edited();
                    return None;
                }
                CompletionEvent::Handled => return None,
                CompletionEvent::Pass => {}
            }
        }

        let previous_folder = self.folder.lines().join("");
        let previous_filename = self.input.lines().join("");

        match event {
            Event::Key(key) if key.code == KeyCode::Esc => return Some(DialogAction::Cancel),
            Event::Key(key) if matches!(key.code, KeyCode::Tab | KeyCode::BackTab) => {
                let controls = [
                    ExportControl::Folder,
                    ExportControl::Filename,
                    ExportControl::Cancel,
                    ExportControl::Submit,
                ];
                let current = controls
                    .iter()
                    .position(|control| *control == self.focus)
                    .unwrap();
                let offset = if key.code == KeyCode::BackTab {
                    controls.len() - 1
                } else {
                    1
                };
                self.focus = controls[(current + offset) % controls.len()];
            }
            Event::Key(key) if key.code == KeyCode::Enter => {
                return Some(if self.focus == ExportControl::Cancel {
                    DialogAction::Cancel
                } else {
                    DialogAction::Submit
                });
            }
            Event::Key(key)
                if matches!(self.focus, ExportControl::Cancel | ExportControl::Submit) =>
            {
                match key.code {
                    KeyCode::Char('h') | KeyCode::Left => self.focus = ExportControl::Cancel,
                    KeyCode::Char('l') | KeyCode::Right => self.focus = ExportControl::Submit,
                    KeyCode::Char('k') | KeyCode::Up => self.focus = ExportControl::Filename,
                    KeyCode::Char(' ') => {
                        return Some(if self.focus == ExportControl::Cancel {
                            DialogAction::Cancel
                        } else {
                            DialogAction::Submit
                        });
                    }
                    _ => {}
                }
            }
            Event::Key(key) => {
                let input = if self.focus == ExportControl::Folder {
                    &mut self.folder
                } else {
                    &mut self.input
                };
                input.input(key);
            }
            Event::Paste(text)
                if matches!(self.focus, ExportControl::Folder | ExportControl::Filename) =>
            {
                let input = if self.focus == ExportControl::Folder {
                    &mut self.folder
                } else {
                    &mut self.input
                };
                input.insert_str(text.replace(['\n', '\r'], ""));
            }
            Event::Mouse(mouse) if mouse.kind == MouseEventKind::Down(MouseButton::Left) => {
                let position = (mouse.column, mouse.row).into();
                if layout.row(2, 4).contains(position) {
                    self.focus = ExportControl::Folder;
                }
                if layout.row(7, 4).contains(position) {
                    self.focus = ExportControl::Filename;
                }
                for (index, area) in layout.buttons.iter().enumerate() {
                    if area.contains(position) {
                        return Some(if index == 0 {
                            DialogAction::Cancel
                        } else {
                            DialogAction::Submit
                        });
                    }
                }
            }
            _ => {}
        }

        if previous_focus != self.focus {
            match self.focus {
                ExportControl::Folder => crate::terminal::move_to_input_end(&mut self.folder),
                ExportControl::Filename => crate::terminal::move_to_input_end(&mut self.input),
                _ => {}
            }
        }

        let folder_changed = previous_folder != self.folder.lines().join("");
        if self.focus == ExportControl::Folder && (!was_folder || folder_changed) {
            self.completion.refresh(field, &self.folder);
        }
        if folder_changed || previous_filename != self.input.lines().join("") {
            self.edited();
        }
        None
    }

    pub fn draw(&mut self, frame: &mut Frame, hover: crate::hover::Hover, theme: &theme::Theme) {
        let layout = self.layout(frame.area());
        self.completion.draw_form(
            frame,
            &layout,
            "Export PDF",
            self.focus == ExportControl::Folder,
            hover,
            theme,
        );
        frame.render_widget(
            Paragraph::new(self.context.as_str()).style(theme.muted()),
            layout.row(0, 1),
        );
        let folder = layout.row(3, 3);
        let filename = layout.row(8, 3);
        frame.render_widget(Paragraph::new("Folder"), layout.row(2, 1));
        field(
            frame,
            folder,
            &self.folder,
            self.focus == ExportControl::Folder,
            hover.contains(layout.row(2, 4)),
            theme,
        );
        frame.render_widget(Paragraph::new("Filename"), layout.row(7, 1));
        field(
            frame,
            filename,
            &self.input,
            self.focus == ExportControl::Filename,
            hover.contains(layout.row(7, 4)),
            theme,
        );
        frame.render_widget(
            Paragraph::new(self.message.as_str())
                .wrap(ratatui::widgets::Wrap { trim: false })
                .style(theme.on(theme.error, theme.elevated).bold()),
            layout.row(11, 3),
        );
        let focus = match self.focus {
            ExportControl::Cancel => ButtonFocus::Cancel,
            ExportControl::Submit => ButtonFocus::Action,
            _ => ButtonFocus::Field,
        };
        buttons(
            frame,
            layout.buttons,
            self.action_label(),
            focus,
            self.overwrite_path.is_some(),
            theme,
        );
        hover.paint_each(frame, layout.buttons, theme);
    }
}

fn dialog_block<'a>(title: impl Into<Line<'a>>) -> Block<'a> {
    Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
}

fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(area.width);
    let height = height.min(area.height);
    Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    )
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn resume_menu_selects_recovery_without_a_global_actions_menu() -> Result<()> {
        use ratatui::{Terminal, backend::TestBackend};

        let mut menu = ActionMenu::for_resume("Example");
        let mut terminal = Terminal::new(TestBackend::new(80, 30))?;
        terminal.draw(|frame| menu.draw(frame, Default::default(), &texo::theme::TEXO))?;
        let [_, choices, help] = menu.layout(terminal.backend().buffer().area);

        assert!(
            menu.click(terminal.backend().buffer().area, help.x, help.y)
                .is_none()
        );
        assert!(matches!(
            menu.click(terminal.backend().buffer().area, choices.x, choices.y + 3),
            Some(Action::ReloadSource)
        ));
        Ok(())
    }

    #[test]
    fn export_requires_confirming_replacement_and_preserves_build_output() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let source = directory.path().join("main.pdf");
        let document = directory.path().join("main.tex");
        let destination = directory.path().join("main-export.pdf");
        fs::write(&source, "new pdf")?;
        fs::write(&destination, "old pdf")?;

        let mut dialog = ExportDialog::new(&document, None, &texo::theme::TEXO);
        assert!(dialog.export(&source)?.is_none());
        assert_eq!(fs::read_to_string(&destination)?, "old pdf");

        assert_eq!(dialog.export(&source)?, Some(destination.canonicalize()?));
        assert_eq!(fs::read_to_string(destination)?, "new pdf");
        assert_eq!(fs::read_to_string(source)?, "new pdf");
        assert!(!directory.path().join(".texo-exports").exists());
        Ok(())
    }

    #[test]
    fn export_opens_with_both_carets_at_the_end_of_their_values() {
        let dialog = ExportDialog::new(
            Path::new("/tmp/Équipe/東京/cv.tex"),
            None,
            &texo::theme::TEXO,
        );
        for field in [&dialog.folder, &dialog.input] {
            assert_eq!(field.cursor(), (0, field.lines()[0].chars().count()));
            assert!(!field.is_selecting());
        }
    }

    #[test]
    fn export_navigation_preserves_confirmation_but_field_edits_invalidate_it() -> Result<()> {
        use ratatui::crossterm::event::{KeyEvent, KeyModifiers};

        let directory = tempfile::tempdir()?;
        let source = directory.path().join("main.pdf");
        let document = directory.path().join("main.tex");
        fs::write(&source, "pdf")?;
        fs::write(directory.path().join("main-export.pdf"), "existing")?;
        let mut dialog = ExportDialog::new(&document, None, &texo::theme::TEXO);
        assert!(dialog.export(&source)?.is_none());

        let screen = Rect::new(0, 0, 100, 30);
        let key = |code| Event::Key(KeyEvent::new(code, KeyModifiers::NONE));
        dialog.handle_event(key(KeyCode::Right), screen);
        assert!(dialog.overwrite_path.is_some());
        dialog.handle_event(key(KeyCode::Tab), screen);
        assert!(dialog.overwrite_path.is_some());
        dialog.handle_event(key(KeyCode::BackTab), screen);
        dialog.handle_event(Event::Paste("other.pdf".into()), screen);
        assert!(dialog.overwrite_path.is_none());
        assert!(dialog.message.is_empty());

        dialog.input.select_all();
        dialog.handle_event(Event::Paste("../outside.pdf".into()), screen);
        assert!(
            dialog
                .export(&source)
                .unwrap_err()
                .to_string()
                .contains("folder path")
        );
        assert_eq!(
            fs::read_to_string(directory.path().join("main-export.pdf"))?,
            "existing"
        );
        Ok(())
    }

    #[test]
    fn path_completion_in_export_uses_the_document_folder_then_tabs_to_filename() -> Result<()> {
        use ratatui::crossterm::event::{KeyEvent, KeyModifiers};

        let directory = tempfile::tempdir()?;
        let document = directory.path().join("main.tex");
        let source = directory.path().join("main.pdf");
        let folder = directory.path().join("Final PDFs");
        fs::create_dir(&folder)?;
        fs::create_dir(folder.join("Archive"))?;
        fs::write(directory.path().join("Final notes.tex"), "")?;
        fs::write(&source, "finished PDF")?;

        let screen = Rect::new(0, 0, 40, 16);
        let key = |code| Event::Key(KeyEvent::new(code, KeyModifiers::NONE));
        let mut dialog = ExportDialog::new(&document, None, &texo::theme::TEXO);
        dialog.handle_event(key(KeyCode::BackTab), screen);
        dialog.folder.select_all();
        dialog.handle_event(Event::Paste("./Fin".into()), screen);
        dialog.handle_event(key(KeyCode::Tab), screen);
        assert_eq!(dialog.folder.lines(), &["./Final PDFs/"]);
        assert_eq!(dialog.completion.rows(), 1);

        dialog.handle_event(key(KeyCode::Tab), screen);
        assert!(dialog.focus == ExportControl::Filename);
        assert_eq!(dialog.completion.rows(), 0);
        assert!(matches!(
            dialog.handle_event(key(KeyCode::Enter), screen),
            Some(DialogAction::Submit)
        ));
        dialog.export(&source)?;
        assert_eq!(
            fs::read_to_string(folder.join("main-export.pdf"))?,
            "finished PDF"
        );
        Ok(())
    }

    #[test]
    fn choosing_nested_folders_refreshes_visible_children_after_each_selection() -> Result<()> {
        use ratatui::{
            Terminal,
            backend::TestBackend,
            crossterm::event::{KeyEvent, KeyModifiers, MouseEvent},
        };

        let root = tempfile::tempdir()?;
        for folder in [
            "Reports/Current/January/Final",
            "Reports/Current/June",
            "Reports/Shared",
        ] {
            fs::create_dir_all(root.path().join(folder))?;
        }

        let mut terminal = Terminal::new(TestBackend::new(80, 28))?;
        let screen = terminal.backend().buffer().area;
        let key = |code| Event::Key(KeyEvent::new(code, KeyModifiers::NONE));
        let mut dialog = ExportDialog::new(&root.path().join("main.tex"), None, &texo::theme::TEXO);
        dialog.handle_event(key(KeyCode::BackTab), screen);
        dialog.folder.select_all();
        dialog.handle_event(Event::Paste("Rep".into()), screen);
        dialog.handle_event(key(KeyCode::Tab), screen);

        terminal.draw(|frame| dialog.draw(frame, Default::default(), &texo::theme::TEXO))?;
        let reports = terminal.backend().to_string();
        assert_eq!(dialog.folder.lines(), &["Reports/"]);
        assert!(
            reports.contains("Current/") && reports.contains("Shared/"),
            "{reports}"
        );
        assert!(reports.contains("next field"));

        dialog.handle_event(key(KeyCode::Up), screen);
        dialog.handle_event(key(KeyCode::Tab), screen);
        assert!(dialog.handle_event(key(KeyCode::Enter), screen).is_none());
        terminal.draw(|frame| dialog.draw(frame, Default::default(), &texo::theme::TEXO))?;
        let current = terminal.backend().to_string();
        assert_eq!(dialog.folder.lines(), &["Reports/Current/"]);
        assert!(
            current.contains("January/") && current.contains("June/"),
            "{current}"
        );
        assert!(!current.contains("Shared/"));

        let menu = dialog.layout(screen).path_menu();
        let click_january = Event::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: menu.x,
            row: menu.y,
            modifiers: KeyModifiers::NONE,
        });
        assert!(dialog.handle_event(click_january, screen).is_none());
        terminal.draw(|frame| dialog.draw(frame, Default::default(), &texo::theme::TEXO))?;
        assert_eq!(dialog.folder.lines(), &["Reports/Current/January/"]);
        assert!(terminal.backend().to_string().contains("Final/"));
        Ok(())
    }

    #[test]
    fn automatic_folder_suggestions_scroll_four_rows_and_show_distinct_endings() -> Result<()> {
        use ratatui::{
            Terminal,
            backend::TestBackend,
            crossterm::event::{KeyEvent, KeyModifiers},
        };

        let root = tempfile::tempdir()?;
        let prefix = "Senior engineer applications for the infrastructure team";
        for suffix in ["A", "B", "C", "D", "E", "F"] {
            fs::create_dir(root.path().join(format!("{prefix} {suffix}")))?;
        }

        let mut dialog = ExportDialog::new(&root.path().join("main.tex"), None, &texo::theme::TEXO);
        let mut terminal = Terminal::new(TestBackend::new(38, 22))?;
        let screen = terminal.backend().buffer().area;
        let key = |code| Event::Key(KeyEvent::new(code, KeyModifiers::NONE));
        dialog.handle_event(key(KeyCode::BackTab), screen);
        dialog.folder.select_all();
        dialog.handle_event(key(KeyCode::Char('S')), screen);
        terminal.draw(|frame| dialog.draw(frame, Default::default(), &texo::theme::TEXO))?;
        let initial = terminal.backend().to_string();
        for suffix in [" A/", " B/", " C/", " D/"] {
            assert!(initial.contains(suffix), "{initial}");
        }
        assert!(!initial.contains(" E/"));
        assert!(initial.contains("Export PDF"));

        for _ in 0..5 {
            dialog.handle_event(key(KeyCode::Down), screen);
        }
        terminal.draw(|frame| dialog.draw(frame, Default::default(), &texo::theme::TEXO))?;
        let scrolled = terminal.backend().to_string();
        assert!(scrolled.contains(" E/"));
        assert!(!scrolled.contains(" A/"));

        assert!(dialog.handle_event(key(KeyCode::Enter), screen).is_none());
        assert_eq!(dialog.folder.lines(), &[format!("{prefix} E/")]);
        dialog.handle_event(key(KeyCode::Tab), screen);
        assert!(dialog.focus == ExportControl::Filename);
        Ok(())
    }

    #[test]
    fn visible_children_allow_export_to_the_typed_directory_before_browsing() -> Result<()> {
        use ratatui::crossterm::event::{KeyEvent, KeyModifiers};

        let root = tempfile::tempdir()?;
        let document = root.path().join("main.tex");
        let source = root.path().join("main.pdf");
        fs::write(&source, "PDF")?;
        fs::create_dir_all(root.path().join("Exports/Archive"))?;

        let mut dialog = ExportDialog::new(&document, None, &texo::theme::TEXO);
        let screen = Rect::new(0, 0, 80, 24);
        let key = |code| Event::Key(KeyEvent::new(code, KeyModifiers::NONE));
        dialog.handle_event(key(KeyCode::BackTab), screen);
        dialog.folder.select_all();
        dialog.handle_event(Event::Paste("Exports/".into()), screen);
        assert_eq!(dialog.completion.rows(), 1);

        assert!(matches!(
            dialog.handle_event(key(KeyCode::Enter), screen),
            Some(DialogAction::Submit)
        ));
        let published = dialog.export(&source)?;
        let expected = root.path().join("Exports/main-export.pdf");
        assert_eq!(published, Some(expected.canonicalize()?));
        Ok(())
    }

    #[test]
    fn manage_and_export_fit_tiny_terminals_without_activating_the_footer() -> Result<()> {
        use ratatui::{Terminal, backend::TestBackend};

        let mut menu = ActionMenu::for_resume("Example");
        let mut export = ExportDialog::new(Path::new("/tmp/main.tex"), None, &texo::theme::TEXO);
        for (width, height) in [(100, 30), (40, 16), (20, 8), (1, 1)] {
            let mut terminal = Terminal::new(TestBackend::new(width, height))?;
            terminal.draw(|frame| menu.draw(frame, Default::default(), &texo::theme::TEXO))?;
            terminal.draw(|frame| export.draw(frame, Default::default(), &texo::theme::TEXO))?;
        }

        let screen = Rect::new(0, 0, 100, 30);
        let mut terminal = Terminal::new(TestBackend::new(screen.width, screen.height))?;
        terminal.draw(|frame| menu.draw(frame, Default::default(), &texo::theme::TEXO))?;
        let [_, choices, _] = menu.layout(screen);
        assert!(menu.click(screen, choices.x, choices.bottom()).is_none());
        Ok(())
    }
}
