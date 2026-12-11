use std::{borrow::Cow, path::Path};

use ratatui::{
    Frame,
    crossterm::event::{Event, KeyCode, MouseButton, MouseEventKind},
    layout::{Position, Rect},
    widgets::{List, ListItem, ListState, Paragraph, Wrap},
};
use ratatui_textarea::TextArea;
use texo::{preview::Preview, theme};

use crate::{
    actions::Action,
    dialog_ui::{ButtonFocus, DialogAction, FormLayout, buttons, field},
    path_completion::{CompletionEvent, PathCompletion, PathField},
    pdf_import_job::PdfImportJob,
    resume_project::{ImportPlan, Project, TRASH_DIRECTORY},
    resume_templates::ResumeTemplate,
    template_gallery::TemplateGallery,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Control {
    Templates,
    Source,
    Name,
    Choices,
    Cancel,
    Submit,
}

pub struct ProjectDialog {
    pub action: Action,
    pub deletion_target: Option<Project>,
    pub name: TextArea<'static>,
    pub source: TextArea<'static>,
    completion: PathCompletion,
    focus: Control,
    gallery: Option<TemplateGallery>,
    context: String,
    pub reviewed_disk_source: Option<String>,
    pub losses: Vec<&'static str>,
    pub plan: Option<ImportPlan>,
    pdf_import: Option<PdfImportJob>,
    pub selection: ListState,
    pub error: String,
}

impl ProjectDialog {
    pub fn new(
        action: Action,
        active: Option<&Project>,
        loose: Option<&Path>,
        theme: &theme::Theme,
    ) -> Self {
        let name = match action {
            Action::RenameResume => active
                .map(|project| project.manifest.name.clone())
                .unwrap_or_default(),
            Action::DuplicateResume => active
                .map(|project| format!("{} copy", project.manifest.name))
                .unwrap_or_default(),
            Action::ImportResume => "Imported resume".into(),
            _ => "New resume".into(),
        };
        let mut name = TextArea::new(vec![name]);
        let mut source = TextArea::new(vec![
            loose
                .map(crate::workspace::display_path)
                .unwrap_or_default(),
        ]);
        for input in [&mut name, &mut source] {
            crate::terminal::move_to_input_end(input);
            input.set_style(theme.dialog());
            input.set_cursor_line_style(theme.dialog());
            input.set_selection_style(theme.dialog().bg(theme.selection));
        }

        let mut completion = PathCompletion::default();
        if matches!(action, Action::ImportResume) {
            completion.refresh(PathField::Import, &source);
        }

        Self {
            action,
            deletion_target: active
                .filter(|_| matches!(action, Action::DeleteResume))
                .cloned(),
            name,
            source,
            completion,
            focus: match action {
                Action::DeleteResume | Action::ReloadSource | Action::RecoverSource => {
                    Control::Cancel
                }
                Action::ImportResume => Control::Source,
                Action::NewResume => Control::Templates,
                _ => Control::Name,
            },
            gallery: matches!(action, Action::NewResume).then(TemplateGallery::default),
            context: active
                .map(|project| {
                    format!(
                        "{} · {}",
                        project.manifest.name,
                        project.manifest.entrypoint.display()
                    )
                })
                .unwrap_or_default(),
            reviewed_disk_source: None,
            losses: Vec::new(),
            plan: None,
            pdf_import: None,
            selection: ListState::default().with_selected(Some(0)),
            error: String::new(),
        }
    }

    fn confirmation(&self) -> bool {
        matches!(
            self.action,
            Action::DeleteResume | Action::ReloadSource | Action::RecoverSource
        )
    }

    fn controls(&self) -> &[Control] {
        if self.confirmation() {
            &[Control::Cancel, Control::Submit]
        } else if self.plan.is_some() {
            &[Control::Choices, Control::Cancel, Control::Submit]
        } else if matches!(self.action, Action::ImportResume) {
            &[
                Control::Source,
                Control::Name,
                Control::Cancel,
                Control::Submit,
            ]
        } else {
            &[Control::Name, Control::Cancel, Control::Submit]
        }
    }

    pub fn input(&mut self) -> &mut TextArea<'static> {
        if self.focus == Control::Source {
            &mut self.source
        } else {
            &mut self.name
        }
    }

    fn action_label(&self) -> &str {
        match self.action {
            Action::ImportResume if self.is_importing_pdf() => "Converting PDF…",
            Action::ImportResume if self.plan.is_none() => "Review import",
            Action::ImportResume => "Import resume",
            Action::RenameResume => "Rename",
            Action::DuplicateResume => "Duplicate",
            Action::DeleteResume => "Delete",
            Action::ReloadSource if !self.losses.is_empty() => "Reload & discard",
            Action::ReloadSource => "Reload",
            Action::RecoverSource => "Restore source",
            _ => "Create resume",
        }
    }

    fn loss_rows(&self) -> u16 {
        // Each consequence has one text row and one row of separation.
        self.losses.len() as u16 * 2
    }

    fn content_rows(&self) -> u16 {
        if self.confirmation() {
            let error_rows = if self.error.is_empty() { 0 } else { 3 };
            5 + self.loss_rows() + error_rows
        } else if matches!(self.action, Action::ImportResume) {
            15
        } else {
            12
        }
    }

    fn layout(&self, screen: Rect) -> FormLayout {
        let focus_row = match self.focus {
            Control::Name if matches!(self.action, Action::ImportResume) => 8,
            Control::Source | Control::Name => 3,
            _ => 0,
        };
        FormLayout::with_path_choices(
            screen,
            self.content_rows(),
            focus_row,
            self.action_label(),
            self.completion.rows(),
        )
    }

    pub fn selected_template(&self) -> Option<&'static ResumeTemplate> {
        self.gallery.as_ref().map(TemplateGallery::selected)
    }

    pub fn is_preparing_thumbnail(&self) -> bool {
        self.focus == Control::Templates
            && self
                .gallery
                .as_ref()
                .is_some_and(TemplateGallery::is_preparing_thumbnail)
    }

    pub fn is_importing_pdf(&self) -> bool {
        self.pdf_import.is_some()
    }

    pub fn start_pdf_import(&mut self, job: PdfImportJob) {
        self.pdf_import = Some(job);
        self.completion = PathCompletion::default();
        self.error.clear();
    }

    pub fn receive_pdf_import(&mut self) {
        let Some(result) = self.pdf_import.as_ref().and_then(PdfImportJob::poll) else {
            return;
        };

        self.pdf_import = None;
        match result {
            Ok(plan) => {
                self.plan = Some(plan);
                self.review_import();
            }
            Err(error) => {
                self.edit_import();
                self.error = error.to_string();
            }
        }
    }

    pub fn handle_event(&mut self, event: Event, screen: Rect) -> Option<DialogAction> {
        if self.is_importing_pdf() {
            let cancel = match event {
                Event::Key(key) => key.code == KeyCode::Esc,
                Event::Mouse(mouse) if mouse.kind == MouseEventKind::Down(MouseButton::Left) => {
                    self.layout(screen).buttons[0].contains(Position::new(mouse.column, mouse.row))
                }
                _ => false,
            };
            return cancel.then_some(DialogAction::Cancel);
        }

        if self.focus == Control::Templates
            && let Some(gallery) = &mut self.gallery
        {
            return match gallery.handle_event(event, screen) {
                Some(DialogAction::Submit) => {
                    self.focus = Control::Name;
                    crate::terminal::move_to_input_end(&mut self.name);
                    None
                }
                action => action,
            };
        }

        let layout = self.layout(screen);
        let previous_focus = self.focus;
        let was_source = self.focus == Control::Source;
        if was_source {
            match self
                .completion
                .handle(&event, PathField::Import, &mut self.source, &layout)
            {
                CompletionEvent::Edited => {
                    self.error.clear();
                    return None;
                }
                CompletionEvent::Handled => return None,
                CompletionEvent::Pass => {}
            }
        }

        match event {
            Event::Key(key) if key.code == KeyCode::Esc => {
                if self.gallery.is_some() {
                    self.focus = Control::Templates;
                    self.error.clear();
                } else if self.plan.take().is_some() {
                    self.focus = Control::Source;
                } else {
                    return Some(DialogAction::Cancel);
                }
            }
            Event::Key(key) if matches!(key.code, KeyCode::Tab | KeyCode::BackTab) => {
                let controls = self.controls();
                let current = controls
                    .iter()
                    .position(|control| *control == self.focus)
                    .unwrap_or(0);
                let offset = if key.code == KeyCode::BackTab {
                    controls.len() - 1
                } else {
                    1
                };
                self.focus = controls[(current + offset) % controls.len()];
            }
            Event::Key(key) if key.code == KeyCode::Enter => {
                return Some(if self.focus == Control::Cancel {
                    DialogAction::Cancel
                } else {
                    DialogAction::Submit
                });
            }
            Event::Key(key) if self.focus == Control::Choices => {
                let count = self.plan.as_ref().map_or(0, |plan| plan.candidates.len());
                let current = self.selection.selected().unwrap_or(0);
                match key.code {
                    KeyCode::Up | KeyCode::Char('k') => {
                        self.selection.select(Some(current.saturating_sub(1)))
                    }
                    KeyCode::Down | KeyCode::Char('j') => self
                        .selection
                        .select(Some((current + 1).min(count.saturating_sub(1)))),
                    _ => {}
                }
            }
            Event::Key(key) if matches!(self.focus, Control::Cancel | Control::Submit) => {
                match key.code {
                    KeyCode::Left | KeyCode::Char('h') => self.focus = Control::Cancel,
                    KeyCode::Right | KeyCode::Char('l') => self.focus = Control::Submit,
                    KeyCode::Up | KeyCode::Char('k') => self.focus = self.controls()[0],
                    KeyCode::Char(' ') => {
                        return Some(if self.focus == Control::Cancel {
                            DialogAction::Cancel
                        } else {
                            DialogAction::Submit
                        });
                    }
                    _ => {}
                }
            }
            Event::Key(key) => {
                let edited = self.input().input(key);
                if edited && was_source {
                    self.completion.refresh(PathField::Import, &self.source);
                }
            }
            Event::Paste(text) if matches!(self.focus, Control::Source | Control::Name) => {
                self.input().insert_str(text.replace(['\n', '\r'], ""));
                if was_source {
                    self.completion.refresh(PathField::Import, &self.source);
                }
            }
            Event::Mouse(mouse) if mouse.kind == MouseEventKind::Down(MouseButton::Left) => {
                let position = Position::new(mouse.column, mouse.row);
                for (index, area) in layout.buttons.iter().enumerate() {
                    if area.contains(position) {
                        return Some(if index == 0 {
                            DialogAction::Cancel
                        } else {
                            DialogAction::Submit
                        });
                    }
                }
                if let Some(plan) = &self.plan {
                    let choices = layout.row(3, 8);
                    if choices.contains(position) {
                        let index = self.selection.offset() + usize::from(position.y - choices.y);
                        if index < plan.candidates.len() {
                            self.selection.select(Some(index));
                            self.focus = Control::Choices;
                        }
                    }
                } else if !self.confirmation() {
                    if layout.row(3, 3).contains(position) {
                        self.focus = if matches!(self.action, Action::ImportResume) {
                            Control::Source
                        } else {
                            Control::Name
                        };
                    } else if matches!(self.action, Action::ImportResume)
                        && layout.row(8, 3).contains(position)
                    {
                        self.focus = Control::Name;
                    }
                }
            }
            _ => {}
        }

        if previous_focus != self.focus {
            match self.focus {
                Control::Source => {
                    crate::terminal::move_to_input_end(&mut self.source);
                    self.completion.refresh(PathField::Import, &self.source);
                }
                Control::Name => crate::terminal::move_to_input_end(&mut self.name),
                _ => {}
            }
        }
        None
    }

    pub fn reset_confirmation(&mut self) {
        self.focus = Control::Cancel;
        self.error = if matches!(self.action, Action::DeleteResume) {
            "Session changed. Review the consequences before deleting."
        } else {
            "Session changed. Review the consequences before reloading."
        }
        .into();
    }

    pub fn review_import(&mut self) {
        self.completion = PathCompletion::default();
        self.focus = Control::Choices;
    }

    pub fn edit_import(&mut self) {
        self.plan = None;
        self.selection.select(Some(0));
        if self.focus != Control::Source {
            self.focus = Control::Source;
            crate::terminal::move_to_input_end(&mut self.source);
        }
        self.completion.refresh(PathField::Import, &self.source);
    }

    pub fn draw(
        &mut self,
        frame: &mut Frame,
        preview: &Preview,
        hover: crate::hover::Hover,
        theme: &theme::Theme,
    ) {
        if self.focus == Control::Templates
            && let Some(gallery) = &mut self.gallery
        {
            gallery.draw(frame, preview, hover, theme);
            return;
        }

        let importing_pdf = self.is_importing_pdf();
        let field_hover = hover.when(!importing_pdf);
        let layout = self.layout(frame.area());
        let title = match self.action {
            Action::ImportResume => "Import resume",
            Action::RenameResume => "Rename resume",
            Action::DuplicateResume => "Duplicate resume",
            Action::DeleteResume => "Delete resume?",
            Action::ReloadSource => "Reload from disk?",
            Action::RecoverSource => "Restore missing source?",
            _ => "New resume",
        };
        let intro = if let Some(template) = self.selected_template() {
            layout.draw_with_help(
                frame,
                title,
                &[("Tab", "move"), ("Enter", "activate"), ("Esc", "templates")],
                theme,
            );
            format!("Template · {}", template.name).into()
        } else {
            self.completion.draw_form(
                frame,
                &layout,
                title,
                self.focus == Control::Source,
                field_hover,
                theme,
            );

            if matches!(self.action, Action::ImportResume) {
                "Choose a .tex file, .pdf file, or project folder.".into()
            } else {
                Cow::Borrowed(self.context.as_str())
            }
        };
        frame.render_widget(
            Paragraph::new(intro.as_ref()).style(theme.muted()),
            layout.row(0, 1),
        );

        if let Some(plan) = &self.plan {
            frame.render_widget(
                Paragraph::new("Choose the TeX entrypoint"),
                layout.row(2, 1),
            );
            let items = plan
                .candidates
                .iter()
                .map(|path| ListItem::new(path.display().to_string()));
            frame.render_stateful_widget(
                List::new(items)
                    .highlight_style(theme.dialog().bg(theme.selection))
                    .highlight_symbol("› "),
                layout.row(3, 8),
                &mut self.selection,
            );
            field_hover.rows(
                frame,
                layout.row(3, 8),
                self.selection.offset(),
                plan.candidates.len(),
                theme,
            );
            if !plan.is_converted_pdf() {
                frame.render_widget(
                    Paragraph::new("Supporting files are copied; originals stay untouched.")
                        .style(theme.muted()),
                    layout.row(11, 2),
                );
            }
        } else if self.confirmation() {
            let prompt = match self.action {
                Action::DeleteResume => "Move the resume folder to the workspace trash?",
                Action::ReloadSource => "Replace the working copy with the file on disk?",
                _ => "Restore the missing source file from the working copy?",
            };
            frame.render_widget(
                Paragraph::new(prompt).wrap(Wrap { trim: false }),
                layout.row(2, 2),
            );
            frame.render_widget(
                Paragraph::new(self.losses.join("\n\n")).wrap(Wrap { trim: false }),
                layout.row(4, self.loss_rows()),
            );
            let note = match self.action {
                Action::DeleteResume => Some(format!(
                    "Saved files can be recovered from {TRASH_DIRECTORY}."
                )),
                Action::ReloadSource => Some("The on-disk file will not be changed.".into()),
                _ => None,
            };
            if let Some(note) = note {
                frame.render_widget(
                    Paragraph::new(note).style(theme.muted()),
                    layout.row(4 + self.loss_rows(), 1),
                );
            }
        } else {
            let importing = matches!(self.action, Action::ImportResume);
            frame.render_widget(
                Paragraph::new(if importing { "Source" } else { "Resume name" }),
                layout.row(2, 1),
            );
            if importing {
                field(
                    frame,
                    layout.row(3, 3),
                    &self.source,
                    self.focus == Control::Source,
                    field_hover.contains(layout.row(3, 3)),
                    theme,
                );
                frame.render_widget(Paragraph::new("Resume name"), layout.row(7, 1));
                field(
                    frame,
                    layout.row(8, 3),
                    &self.name,
                    self.focus == Control::Name,
                    field_hover.contains(layout.row(8, 3)),
                    theme,
                );
                frame.render_widget(
                    Paragraph::new("Review the files before copying.").style(theme.muted()),
                    layout.row(11, 1),
                );
            } else {
                field(
                    frame,
                    layout.row(3, 3),
                    &self.name,
                    self.focus == Control::Name,
                    field_hover.contains(layout.row(3, 3)),
                    theme,
                );
                let note = if matches!(self.action, Action::DuplicateResume) {
                    "Copies the working copy and supporting files into a new resume."
                } else {
                    ""
                };
                frame.render_widget(
                    Paragraph::new(note)
                        .wrap(Wrap { trim: false })
                        .style(theme.muted()),
                    layout.row(7, 3),
                );
            }
        }
        if !self.error.is_empty() {
            frame.render_widget(
                Paragraph::new(self.error.as_str())
                    .style(theme.on(theme.error, theme.elevated))
                    .wrap(Wrap { trim: false }),
                layout.row(self.content_rows() - 2, 2),
            );
        }
        let focus = match self.focus {
            Control::Cancel => ButtonFocus::Cancel,
            Control::Submit => ButtonFocus::Action,
            _ => ButtonFocus::Field,
        };
        buttons(
            frame,
            layout.buttons,
            self.action_label(),
            focus,
            matches!(self.action, Action::DeleteResume)
                || (matches!(self.action, Action::ReloadSource) && !self.losses.is_empty()),
            theme,
        );
        let [cancel, submit] = layout.buttons;
        hover.paint(frame, cancel, theme);
        field_hover.paint(frame, submit, theme);
    }
}
