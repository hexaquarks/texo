use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use ratatui::{
    Frame,
    crossterm::event::{Event, KeyCode, MouseButton, MouseEventKind},
    layout::Rect,
    text::Span,
    widgets::Paragraph,
};
use ratatui_textarea::TextArea;
use texo::theme;
use unicode_segmentation::UnicodeSegmentation;

use crate::dialog_ui::{FormLayout, PATH_CHOICE_MARKER_WIDTH};

#[derive(Clone, Copy)]
pub enum PathField<'a> {
    Import,
    Export { document: &'a Path },
    Workspace,
}

impl PathField<'_> {
    /// Both Tab and Submit use the same base directory and home expansion.
    pub fn resolve(self, input: &str) -> Result<PathBuf> {
        match self {
            Self::Export { document } => {
                if let Some(relative) = input.strip_prefix("~/") {
                    let home = std::env::var_os("HOME").context("Could not locate home")?;
                    return Ok(PathBuf::from(home).join(relative));
                }

                let parent = document.parent().context("Document has no directory")?;
                Ok(parent.join(input))
            }
            Self::Workspace => {
                let input = input.trim();
                if input == "~" {
                    return home_relative("");
                }
                if let Some(relative) = input.strip_prefix("~/") {
                    return home_relative(relative);
                }

                Ok(std::env::current_dir()?.join(input))
            }
            Self::Import => {
                if let Some(relative) = input.strip_prefix("~/") {
                    return home_relative(relative);
                }

                Ok(PathBuf::from(input.trim()))
            }
        }
    }

    fn accepts_file(self, resolved: &Path) -> bool {
        matches!(self, Self::Import)
            && (crate::resume_project::has_tex_extension(resolved)
                || texo::pdf_import::has_pdf_extension(resolved))
    }

    fn is_complete(self, typed: &str) -> bool {
        let Some(path) = self
            .resolve(typed)
            .ok()
            .and_then(|path| path.canonicalize().ok())
        else {
            return false;
        };
        path.is_dir() || (self.accepts_file(&path) && path.is_file())
    }

    fn choices(self, typed: &str, cache: &mut Option<DirectoryListing>) -> Vec<String> {
        let (parent, prefix) = split_path(typed);
        // A slash browses inside a directory. A lone dot starts a hidden name.
        if !prefix.is_empty() && prefix != "." && self.is_complete(typed) {
            return Vec::new();
        }

        let directory = if parent.is_empty() { "." } else { parent };
        let Ok(path) = self.resolve(directory) else {
            return Vec::new();
        };
        // Opening or revisiting a directory picks up filesystem changes since the last visit.
        let same_directory = cache.as_ref().is_some_and(|listing| listing.path == path);
        if prefix.is_empty() || !same_directory {
            *cache = DirectoryListing::read(path, self);
        }
        let Some(listing) = cache else {
            return Vec::new();
        };

        let folded_prefix = prefix.to_lowercase();
        let mut exact_case = Vec::new();
        let mut other_case = Vec::new();
        for name in &listing.names {
            if name.starts_with('.') && !prefix.starts_with('.') {
                continue;
            }

            if name.starts_with(prefix) {
                exact_case.push(name.clone());
            } else if name.to_lowercase().starts_with(&folded_prefix) {
                other_case.push(name.clone());
            }
        }

        exact_case.extend(other_case);
        exact_case
    }

    fn completed_path(self, parent: &str, name: &str) -> String {
        // A literal "~" directory or a leading space needs an explicit relative path.
        let trims_input = matches!(self, Self::Import | Self::Workspace);
        if parent.is_empty()
            && (name == "~/" || (trims_input && name.starts_with(char::is_whitespace)))
        {
            return format!("./{name}");
        }
        format!("{parent}{name}")
    }
}

// Keep one listing while editing so each keystroke only refilters the names.
struct DirectoryListing {
    path: PathBuf,
    names: Vec<String>,
}

impl DirectoryListing {
    fn read(path: PathBuf, field: PathField<'_>) -> Option<Self> {
        let entries = fs::read_dir(&path).ok()?;
        let mut names: Vec<_> = entries
            .flatten()
            .filter_map(|entry| Self::choice_name(entry, field))
            .collect();
        names.sort();
        Some(Self { path, names })
    }

    fn choice_name(entry: fs::DirEntry, field: PathField<'_>) -> Option<String> {
        let mut name = entry.file_name().into_string().ok()?;
        if name.chars().any(char::is_control) {
            return None;
        }

        let mut path = entry.path();
        let mut kind = entry.file_type().ok()?;
        if kind.is_symlink() {
            // Import validates the target's extension, but the user types the link's name.
            path = path.canonicalize().ok()?;
            kind = fs::metadata(&path).ok()?.file_type();
        }

        if kind.is_dir() {
            name.push('/');
        } else if !kind.is_file() || !field.accepts_file(&path) {
            return None;
        }
        Some(name)
    }
}

fn home_relative(relative: &str) -> Result<PathBuf> {
    let home = directories::BaseDirs::new().context("Could not locate home")?;
    Ok(home.home_dir().join(relative))
}

fn split_path(typed: &str) -> (&str, &str) {
    let component_start = typed.rfind('/').map_or(0, |slash| slash + 1);
    typed.split_at(component_start)
}

#[derive(Default, PartialEq, Eq)]
enum TabAction {
    #[default]
    NextField,
    Complete,
    Browse,
}

#[derive(Default)]
pub struct PathCompletion {
    choices: Vec<String>,
    selected: Option<usize>,
    directory: Option<DirectoryListing>,
    tab: TabAction,
}

pub enum CompletionEvent {
    Handled,
    Edited,
    Pass,
}

impl PathCompletion {
    pub fn rows(&self) -> usize {
        self.choices.len()
    }

    pub fn refresh(&mut self, field: PathField<'_>, input: &TextArea<'_>) {
        self.selected = None;
        self.choices = match input.lines() {
            [typed] => field.choices(typed, &mut self.directory),
            _ => Vec::new(),
        };
        self.tab = match self.choices.len() {
            0 => TabAction::NextField,
            1 => TabAction::Complete,
            _ => TabAction::Browse,
        };
    }

    pub fn draw_form(
        &self,
        frame: &mut Frame,
        layout: &FormLayout,
        title: &str,
        focused: bool,
        hover: crate::hover::Hover,
        theme: &theme::Theme,
    ) {
        if !focused {
            layout.draw(frame, title, theme);
            return;
        }

        let area = layout.path_menu();
        if area.is_empty() {
            layout.draw_with_help(
                frame,
                title,
                &[
                    ("Tab", "next field"),
                    ("Enter", "activate"),
                    ("Esc", "cancel"),
                ],
                theme,
            );
            return;
        }

        let bindings: &[(&str, &str)] = if self.selected.is_some() {
            &[("Tab/↑↓", "move"), ("Enter", "choose"), ("Esc", "hide")]
        } else {
            match self.tab {
                TabAction::NextField => &[("Tab", "next field"), ("↑↓", "browse"), ("Esc", "hide")],
                TabAction::Complete => &[("Tab", "complete"), ("↑↓", "browse"), ("Esc", "hide")],
                TabAction::Browse => {
                    &[("Tab/↑↓", "browse"), ("Enter", "use path"), ("Esc", "hide")]
                }
            }
        };
        layout.draw_with_help(frame, title, bindings, theme);
        self.draw_choices(frame, area, theme);
        hover.rows(
            frame,
            area,
            self.first_visible(area.height),
            self.choices.len(),
            theme,
        );
    }

    fn draw_choices(&self, frame: &mut Frame, area: Rect, theme: &theme::Theme) {
        let first = self.first_visible(area.height);
        let visible = self.choices[first..].iter().take(usize::from(area.height));
        let label_width = area.width.saturating_sub(PATH_CHOICE_MARKER_WIDTH);

        for (row, choice) in visible.enumerate() {
            let selected = self.selected == Some(first + row);
            let (marker, style) = if selected {
                (" › ", theme.on(theme.primary, theme.selection))
            } else {
                ("   ", theme.dialog())
            };

            let label = choice_label(choice, label_width);
            frame.render_widget(
                Paragraph::new(format!("{marker}{label}")).style(style),
                Rect {
                    y: area.y + row as u16,
                    height: 1,
                    ..area
                },
            );
        }
    }

    fn first_visible(&self, height: u16) -> usize {
        (self.selected.unwrap_or(0) + 1).saturating_sub(usize::from(height))
    }

    pub fn handle(
        &mut self,
        event: &Event,
        field: PathField<'_>,
        input: &mut TextArea<'_>,
        layout: &FormLayout,
    ) -> CompletionEvent {
        let area = layout.path_menu();
        let visible = !area.is_empty();
        if !visible {
            self.selected = None;
        }

        match event {
            Event::Key(key) if key.modifiers.is_empty() => match key.code {
                KeyCode::Tab if !visible || self.tab == TabAction::NextField => {}
                KeyCode::Tab if self.tab == TabAction::Complete => {
                    self.choose(input, field, 0);
                    // A one-key prefix completion leaves the next Tab free for the form.
                    self.tab = TabAction::NextField;
                    return CompletionEvent::Edited;
                }
                KeyCode::Tab | KeyCode::Down if visible => {
                    self.tab = TabAction::Browse;
                    self.selected = Some(self.selected.map_or(0, |i| (i + 1) % self.choices.len()));
                    return CompletionEvent::Handled;
                }
                KeyCode::Up if visible => {
                    self.tab = TabAction::Browse;
                    let last = self.choices.len() - 1;
                    self.selected =
                        Some(self.selected.and_then(|i| i.checked_sub(1)).unwrap_or(last));
                    return CompletionEvent::Handled;
                }
                KeyCode::Enter if let Some(index) = self.selected => {
                    self.choose(input, field, index);
                    return CompletionEvent::Edited;
                }
                // The form can reject the typed path and leave the user here to correct it.
                KeyCode::Enter => return CompletionEvent::Pass,
                KeyCode::Esc if visible => {
                    *self = Self::default();
                    return CompletionEvent::Handled;
                }
                KeyCode::BackTab => {}
                _ => return CompletionEvent::Pass,
            },
            Event::Mouse(mouse) if mouse.kind == MouseEventKind::Down(MouseButton::Left) => {
                let position = (mouse.column, mouse.row).into();
                if area.contains(position) {
                    let index = self.first_visible(area.height) + usize::from(mouse.row - area.y);
                    self.choose(input, field, index);
                    return CompletionEvent::Edited;
                }
                if layout.row(2, 4).contains(position) {
                    self.selected = None;
                    return CompletionEvent::Pass;
                }
            }
            Event::Key(key) if key.code == KeyCode::BackTab => {}
            _ => return CompletionEvent::Pass,
        }

        *self = Self::default();
        CompletionEvent::Pass
    }

    fn choose(&mut self, input: &mut TextArea<'_>, field: PathField<'_>, index: usize) {
        let (parent, _) = split_path(&input.lines()[0]);
        let value = field.completed_path(parent, &self.choices[index]);
        input.select_all();
        input.insert_str(value);

        self.refresh(field, input);
        // Keep explicit menu navigation active even when a folder has just one child.
        if !self.choices.is_empty() {
            self.tab = TabAction::Browse;
        }
    }
}

/// Keep the filename ending and directory slash visible when the row is too narrow.
fn choice_label(name: &str, width: u16) -> String {
    if Span::raw(name).width() <= usize::from(width) {
        return name.to_owned();
    }

    // Give the ending most of the space so variants like "draft.tex" stay distinct.
    let prefix = crate::projects::sidebar_text(name, (width / 3).max(1));
    let mut remaining = usize::from(width).saturating_sub(Span::raw(&prefix).width());
    let mut start = name.len();
    for (index, grapheme) in name.grapheme_indices(true).rev() {
        let cells = Span::raw(grapheme).width();
        if cells > remaining {
            break;
        }
        remaining -= cells;
        start = index;
    }
    format!("{prefix}{}", &name[start..])
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{
        crossterm::event::{KeyEvent, KeyModifiers},
        layout::Rect,
    };

    fn press(
        completion: &mut PathCompletion,
        field: PathField<'_>,
        input: &mut TextArea<'_>,
        screen: Rect,
        code: KeyCode,
    ) -> CompletionEvent {
        let layout = FormLayout::with_path_choices(screen, 14, 3, "Export PDF", completion.rows());
        completion.handle(
            &Event::Key(KeyEvent::new(code, KeyModifiers::NONE)),
            field,
            input,
            &layout,
        )
    }

    #[test]
    fn shrinking_the_form_never_accepts_an_invisible_choice() -> Result<()> {
        let root = tempfile::tempdir()?;
        let document = root.path().join("main.tex");
        for name in ["Draft A", "Draft B"] {
            fs::create_dir(root.path().join(name))?;
        }

        let field = PathField::Export {
            document: &document,
        };
        let mut completion = PathCompletion::default();
        let mut input = TextArea::new(vec!["Dr".into()]);
        completion.refresh(field, &input);
        press(
            &mut completion,
            field,
            &mut input,
            Rect::new(0, 0, 40, 16),
            KeyCode::Tab,
        );
        assert_eq!(completion.rows(), 2);

        let enter = press(
            &mut completion,
            field,
            &mut input,
            Rect::new(0, 0, 40, 8),
            KeyCode::Enter,
        );
        assert!(matches!(enter, CompletionEvent::Pass));
        assert_eq!(input.lines(), &["Dr"]);
        assert!(completion.selected.is_none());
        assert_eq!(completion.rows(), 2);
        Ok(())
    }

    #[test]
    fn completed_directory_can_be_browsed_after_revisiting_or_retyping_its_slash() -> Result<()> {
        let root = tempfile::tempdir()?;
        let document = root.path().join("main.tex");
        fs::create_dir_all(root.path().join("Drafts/Current"))?;
        let field = PathField::Export {
            document: &document,
        };
        let screen = Rect::new(0, 0, 40, 16);

        for revisit in [true, false] {
            let mut completion = PathCompletion::default();
            let mut input = TextArea::new(vec!["Dr".into()]);
            completion.refresh(field, &input);
            press(&mut completion, field, &mut input, screen, KeyCode::Tab);
            assert_eq!(input.lines(), &["Drafts/"]);

            if revisit {
                let tab = press(&mut completion, field, &mut input, screen, KeyCode::Tab);
                assert!(matches!(tab, CompletionEvent::Pass));
                completion.refresh(field, &input);
            } else {
                for code in [KeyCode::Backspace, KeyCode::Char('/')] {
                    let result = press(&mut completion, field, &mut input, screen, code);
                    assert!(matches!(result, CompletionEvent::Pass));
                    input.input(KeyEvent::new(code, KeyModifiers::NONE));
                    completion.refresh(field, &input);
                }
            }

            press(&mut completion, field, &mut input, screen, KeyCode::Tab);
            assert_eq!(input.lines(), &["Drafts/Current/"]);
        }
        Ok(())
    }

    #[test]
    fn a_directory_named_tilde_stays_relative_to_the_document() -> Result<()> {
        let root = tempfile::tempdir()?;
        let document = root.path().join("main.tex");
        let local_folder = root.path().join("~");
        fs::create_dir(&local_folder)?;

        let field = PathField::Export {
            document: &document,
        };
        let mut completion = PathCompletion::default();
        let mut input = TextArea::default();
        completion.refresh(field, &input);
        let screen = Rect::new(0, 0, 40, 16);
        press(&mut completion, field, &mut input, screen, KeyCode::Tab);

        assert_eq!(input.lines(), &["./~/"]);
        assert_eq!(
            field.resolve(&input.lines()[0])?.canonicalize()?,
            local_folder.canonicalize()?
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn import_aliases_follow_the_submit_rules_and_keep_the_alias_name() -> Result<()> {
        let root = tempfile::tempdir()?;
        let aliases = root.path().join("links");
        fs::create_dir(&aliases)?;
        for name in ["resume.tex", "notes.md"] {
            fs::write(root.path().join(name), "")?;
        }
        std::os::unix::fs::symlink("../resume.tex", aliases.join("Latest"))?;
        std::os::unix::fs::symlink("../notes.md", aliases.join("Latest notes.tex"))?;

        let typed = format!("{}/Lat", aliases.display());
        let field = PathField::Import;
        let mut completion = PathCompletion::default();
        let mut input = TextArea::new(vec![typed]);
        completion.refresh(field, &input);
        press(
            &mut completion,
            field,
            &mut input,
            Rect::new(0, 0, 80, 24),
            KeyCode::Tab,
        );
        assert_eq!(
            input.lines(),
            &[aliases.join("Latest").display().to_string()]
        );
        let plan = crate::resume_project::ImportPlan::inspect(&field.resolve(&input.lines()[0])?)?;
        assert_eq!(plan.candidates, [PathBuf::from("resume.tex")]);
        Ok(())
    }

    #[test]
    fn case_insensitive_prefixes_preserve_spelling_and_rank_exact_case_first() -> Result<()> {
        let root = tempfile::tempdir()?;
        fs::create_dir(root.path().join("ADA Archive"))?;
        fs::create_dir(root.path().join("Ada Rivera"))?;

        let field = PathField::Workspace;
        let prefix = |name| format!("{}/{name}", root.path().display());
        assert_eq!(
            field.choices(&prefix("Ada"), &mut None),
            ["Ada Rivera/", "ADA Archive/"]
        );
        assert_eq!(field.choices(&prefix("ada r"), &mut None), ["Ada Rivera/"]);
        Ok(())
    }

    #[test]
    fn home_paths_keep_their_spelling_and_only_show_hidden_names_after_a_dot() -> Result<()> {
        let home = directories::BaseDirs::new().unwrap();
        let root = tempfile::tempdir_in(home.home_dir())?;
        fs::create_dir(root.path().join("Visible"))?;
        fs::create_dir(root.path().join(".hidden"))?;
        let relative = root.path().strip_prefix(home.home_dir())?;
        let parent = format!("~/{}/", relative.display());

        let field = PathField::Workspace;
        assert_eq!(field.choices(&parent, &mut None), ["Visible/"]);
        assert_eq!(
            field.choices(&format!("{parent}."), &mut None),
            [".hidden/"]
        );

        let mut completion = PathCompletion::default();
        let mut input = TextArea::new(vec![format!("{parent}.h")]);
        completion.refresh(field, &input);
        press(
            &mut completion,
            field,
            &mut input,
            Rect::new(0, 0, 40, 16),
            KeyCode::Tab,
        );
        assert_eq!(input.lines(), &[format!("{parent}.hidden/")]);
        assert_eq!(
            crate::config::resume_folder(&input.lines()[0])?,
            root.path().join(".hidden").canonicalize()?
        );
        Ok(())
    }
}
