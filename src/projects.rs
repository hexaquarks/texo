use std::{
    path::{Path, PathBuf},
    time::Instant,
};

use anyhow::Result;
use ratatui::{
    Frame,
    layout::{Margin, Position, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, List, ListItem, ListState, Paragraph},
};
use texo::theme;

use crate::{
    hover::hover_background,
    resume_project::{self, Catalog, Project},
};

const HEADER_HEIGHT: u16 = 4;
const SECTION_HEADER_GAP: u16 = 1;
const CONTENT_INSET: u16 = 1;
const ITEM_HEIGHT: u16 = 1;
const PROJECT_MARKER_WIDTH: u16 = 3;
const PROJECT_MARKER_OFFSET: u16 = 1;
const MANAGE_BUTTON_WIDTH: u16 = 10;

const BUILD_SPINNER_FRAME_MS: u128 = 100;
const BUILD_SPINNER_FRAMES: [&str; 4] = ["◐", "◓", "◑", "◒"];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BuildState {
    #[default]
    Empty,
    Building,
    Ready,
    Failed,
}

impl BuildState {
    fn marker(self, animation_frame: usize, theme: &theme::Theme) -> Span<'static> {
        // Choose the marker color once for every row state so hovering never changes it.
        let surfaces = [
            theme.background,
            theme.selection,
            hover_background(theme.background, theme.hover, theme),
            hover_background(theme.selection, theme.hover, theme),
        ];
        let (symbol, candidates): (&str, &[Color]) = match self {
            Self::Empty => ("○", &[theme.subdued]),
            Self::Building => (
                BUILD_SPINNER_FRAMES[animation_frame % BUILD_SPINNER_FRAMES.len()],
                &[theme.secondary, theme.primary],
            ),
            Self::Ready => ("●", &[theme.success, theme.tertiary, theme.primary]),
            Self::Failed => ("●", &[theme.error, theme.warning, theme.secondary]),
        };
        let color = theme.indicator_ink(candidates, &surfaces);

        Span::styled(format!(" {symbol} "), Style::default().fg(color))
    }
}

pub struct Projects {
    root: PathBuf,
    animation_started: Instant,
    pub catalog: Catalog,
    state: ListState,
    pub history_focused: bool,
}

impl Projects {
    pub fn new(root: PathBuf, active_file: &Path) -> Result<Self> {
        let mut projects = Self {
            root,
            animation_started: Instant::now(),
            catalog: Catalog::default(),
            state: ListState::default(),
            history_focused: false,
        };
        projects.refresh()?;
        projects.select_path(active_file);
        Ok(projects)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn refresh(&mut self) -> Result<()> {
        let selected = self.selected_path();
        self.catalog = resume_project::discover(&self.root)?;
        if let Some(path) = selected {
            self.select_path(&path);
        }
        if self
            .state
            .selected()
            .is_none_or(|index| index >= self.catalog.projects.len())
        {
            self.state
                .select((!self.catalog.projects.is_empty()).then_some(0));
        }
        Ok(())
    }

    pub fn remove_project(&mut self, root: &Path) {
        self.catalog.projects.retain(|project| project.root != root);
        let selected = self.state.selected().unwrap_or(0);
        let last = self.catalog.projects.len().checked_sub(1);
        self.state.select(last.map(|last| selected.min(last)));
    }

    pub fn project_for(&self, path: &Path) -> Option<&Project> {
        self.catalog
            .projects
            .iter()
            .find(|project| path.starts_with(&project.root))
    }

    pub fn select_path(&mut self, path: &Path) {
        if let Some(index) = self
            .catalog
            .projects
            .iter()
            .position(|project| path.starts_with(&project.root))
        {
            self.state.select(Some(index));
        }
    }

    pub fn selected_path(&self) -> Option<PathBuf> {
        self.state
            .selected()
            .and_then(|index| self.catalog.projects.get(index))
            .map(Project::document)
    }

    pub fn move_selection(&mut self, down: bool) {
        if self.catalog.projects.is_empty() {
            return;
        }
        let current = self.state.selected().unwrap_or(0);
        let next = if down {
            (current + 1).min(self.catalog.projects.len() - 1)
        } else {
            current.saturating_sub(1)
        };
        self.state.select(Some(next));
    }

    pub fn select_at(&mut self, area: Rect, row: u16) -> bool {
        let Some((index, _)) = self.row_at(area, row) else {
            return false;
        };
        self.state.select(Some(index));
        self.history_focused = false;
        true
    }

    fn row_at(&self, area: Rect, row: u16) -> Option<(usize, Rect)> {
        let content = list_area(area);
        if row < content.y || row >= content.bottom() {
            return None;
        }
        let mut item_row = content.y;
        for (index, project) in self
            .catalog
            .projects
            .iter()
            .enumerate()
            .skip(self.state.offset())
        {
            let height = project_height(project);
            if item_row.saturating_add(height) > content.bottom() {
                break;
            }
            if row < item_row.saturating_add(height) {
                let item = Rect::new(content.x, item_row, content.width, height);
                return Some((index, item));
            }
            item_row = item_row.saturating_add(height);
        }
        None
    }

    pub fn manage_button(&self, area: Rect) -> Rect {
        let inner = area.inner(Margin::new(CONTENT_INSET, 1));
        if self.selected_path().is_none() || inner.height <= HEADER_HEIGHT {
            return Rect::default();
        }

        Rect::new(
            inner.x,
            inner.bottom() - 1,
            MANAGE_BUTTON_WIDTH.min(inner.width),
            1,
        )
    }

    pub fn new_button(area: Rect) -> Rect {
        Rect::new(
            area.right().saturating_sub(3),
            area.y.saturating_add(HEADER_HEIGHT),
            area.width.min(1),
            area.height.saturating_sub(HEADER_HEIGHT).min(1),
        )
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "The project list shares pane geometry and build state with the workspace."
    )]
    pub fn draw(
        &mut self,
        frame: &mut Frame,
        resumes: Rect,
        files: Rect,
        focused: bool,
        hover: crate::hover::Hover,
        build_state: impl Fn(&Path) -> BuildState,
        theme: &theme::Theme,
    ) {
        let animation_frame =
            (self.animation_started.elapsed().as_millis() / BUILD_SPINNER_FRAME_MS) as usize;

        let sidebar = if files.is_empty() {
            resumes
        } else {
            resumes.union(files)
        };
        frame.render_widget(Block::default().style(theme.text()), sidebar);

        let inner = resumes.inner(Margin::new(CONTENT_INSET, 1));
        let header = Rect {
            height: HEADER_HEIGHT.min(inner.height),
            ..inner
        };
        frame.render_widget(
            Paragraph::new(vec![
                Line::styled(" texo", theme.pane_title(true)),
                Line::styled(
                    format!(" {}", crate::workspace::display_path(&self.root)),
                    theme.muted(),
                ),
                Line::default(),
                Line::styled(
                    "RESUMES",
                    theme.pane_title(focused && !self.history_focused),
                ),
            ]),
            header,
        );
        frame.render_widget(
            Paragraph::new("+").style(theme.pane_title(true)),
            Self::new_button(resumes),
        );

        let text_width = list_area(resumes)
            .width
            .saturating_sub(PROJECT_MARKER_WIDTH);
        let items: Vec<_> = self
            .catalog
            .projects
            .iter()
            .enumerate()
            .map(|(index, project)| {
                let selected = self.state.selected() == Some(index);
                let surface = if selected {
                    theme.selection
                } else {
                    theme.background
                };
                let name_style = if selected {
                    Style::default().add_modifier(Modifier::BOLD)
                } else {
                    Style::default()
                };
                let mut lines = vec![Line::from(vec![
                    build_state(&project.document()).marker(animation_frame, theme),
                    Span::styled(sidebar_text(&project.manifest.name, text_width), name_style),
                ])];
                if let Some(label) = &project.manifest.label {
                    lines.push(label.color.line(
                        sidebar_text(&label.name, text_width),
                        usize::from(PROJECT_MARKER_WIDTH),
                        surface,
                        theme,
                    ));
                }
                ListItem::new(lines).style(Style::new().bg(surface))
            })
            .collect();
        frame.render_stateful_widget(
            List::new(items).style(theme.text()),
            list_area(resumes),
            &mut self.state,
        );

        if let Some(position) = hover.position()
            && let Some((_, row)) = self.row_at(resumes, position.y)
        {
            let marker = Position::new(row.x + PROJECT_MARKER_OFFSET, row.y);
            hover.paint_preserving_text_style(frame, row, theme, Some(marker));
        }
        hover.paint(frame, Self::new_button(resumes), theme);

        let manage = self.manage_button(resumes);
        if !manage.is_empty() {
            frame.render_widget(
                Paragraph::new(theme.shortcuts(&[("m", "Manage")])).style(theme.text()),
                manage,
            );
            hover.paint_shortcut(frame, manage, theme);
        } else if inner.height > HEADER_HEIGHT {
            let note = if !self.catalog.warnings.is_empty() {
                format!("{} invalid projects", self.catalog.warnings.len())
            } else {
                "No resumes yet".into()
            };
            frame.render_widget(
                Paragraph::new(note).style(theme.muted()),
                Rect::new(inner.x, inner.bottom() - 1, inner.width, 1),
            );
        }
    }

    pub fn history_content_area(area: Rect) -> Rect {
        let inner = area.inner(Margin::new(CONTENT_INSET, 1));
        let header = 1 + SECTION_HEADER_GAP;
        Rect {
            y: inner.y + header.min(inner.height),
            height: inner.height.saturating_sub(header),
            ..inner
        }
    }
}

pub(crate) fn sidebar_text(text: &str, width: u16) -> String {
    let width = usize::from(width);
    let span = Span::raw(text);
    if span.width() <= width {
        return text.into();
    }
    if width == 0 {
        return String::new();
    }

    let mut result = String::new();
    let mut used_width = 0;
    for grapheme in span.styled_graphemes(Style::default()) {
        let grapheme_width = Span::raw(grapheme.symbol).width();
        if used_width + grapheme_width > width - 1 {
            break;
        }
        result.push_str(grapheme.symbol);
        used_width += grapheme_width;
    }
    result.push('…');
    result
}

fn project_height(project: &Project) -> u16 {
    ITEM_HEIGHT + u16::from(project.manifest.label.is_some())
}

fn list_area(area: Rect) -> Rect {
    let inner = area.inner(Margin::new(CONTENT_INSET, 1));
    let header = (HEADER_HEIGHT + SECTION_HEADER_GAP).min(inner.height);
    Rect {
        y: inner.y + header,
        height: inner.height.saturating_sub(header + 1),
        ..inner
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    #[test]
    fn build_markers_show_status_independently_of_selection() -> Result<()> {
        let workspace = tempfile::tempdir()?;
        let project = resume_project::create(workspace.path(), "First")?;
        let mut projects = Projects::new(workspace.path().to_path_buf(), &project.document())?;
        let area = Rect::new(0, 0, 24, 18);
        let mut terminal = Terminal::new(TestBackend::new(area.width, area.height))?;

        for (state, symbol, color) in [
            (BuildState::Empty, "○", theme::TEXO.foreground),
            (BuildState::Ready, "●", theme::TEXO.success),
            (BuildState::Failed, "●", theme::TEXO.error),
        ] {
            terminal.draw(|frame| {
                projects.draw(
                    frame,
                    area,
                    Rect::default(),
                    true,
                    Default::default(),
                    |_| state,
                    &texo::theme::TEXO,
                );
            })?;
            let marker = &terminal.backend().buffer()[(CONTENT_INSET + 1, list_area(area).y)];
            assert_eq!(marker.symbol(), symbol);
            assert_eq!(marker.fg, color);
        }

        let first_frame = BuildState::Building.marker(0, &texo::theme::TEXO);
        let next_frame = BuildState::Building.marker(1, &texo::theme::TEXO);
        assert_ne!(first_frame.content, next_frame.content);
        assert_eq!(first_frame.style.fg, Some(theme::TEXO.secondary));
        Ok(())
    }

    #[test]
    fn selected_light_theme_label_uses_readable_text_without_a_swatch() -> Result<()> {
        use crate::resume_label::{LabelColor, ResumeLabel};
        use texo::theme::ThemeName;

        let workspace = tempfile::tempdir()?;
        let mut project = resume_project::create(workspace.path(), "Example")?;
        project.set_label(Some(ResumeLabel::new("Backend", LabelColor::Teal)?))?;
        let mut projects = Projects::new(workspace.path().to_path_buf(), &project.document())?;
        let mut terminal = Terminal::new(TestBackend::new(24, 18))?;
        let area = terminal.backend().buffer().area;
        let theme = ThemeName::CatppuccinLatte.palette();

        terminal.draw(|frame| {
            projects.draw(
                frame,
                area,
                Rect::default(),
                true,
                Default::default(),
                |_| BuildState::Empty,
                theme,
            )
        })?;

        let buffer = terminal.backend().buffer();
        let label_row = list_area(area).y + ITEM_HEIGHT;
        let text = &buffer[(CONTENT_INSET + 3, label_row)];
        assert_eq!(text.symbol(), "B");
        assert_eq!(text.fg, theme.foreground);
        assert_eq!(text.bg, theme.selection);
        assert_eq!(buffer[(CONTENT_INSET + 1, label_row)].bg, theme.selection);
        Ok(())
    }

    #[test]
    fn hovering_a_project_keeps_its_build_marker_color_in_every_theme() -> Result<()> {
        use crate::{
            hover::Hover,
            resume_label::{LabelColor, ResumeLabel},
        };
        use ratatui::layout::Position;
        use texo::theme::ThemeName;

        let workspace = tempfile::tempdir()?;
        let mut project = resume_project::create(workspace.path(), "Example")?;
        project.set_label(Some(ResumeLabel::new("Backend", LabelColor::Teal)?))?;
        let mut projects = Projects::new(workspace.path().to_path_buf(), &project.document())?;
        let mut terminal = Terminal::new(TestBackend::new(24, 18))?;
        let area = terminal.backend().buffer().area;
        let row = list_area(area).y;
        let marker = Position::new(CONTENT_INSET + 1, row);
        let name = Position::new(CONTENT_INSET + PROJECT_MARKER_WIDTH, row);
        let hover = Hover::at(Position::new(name.x, row + ITEM_HEIGHT));

        for theme_name in ThemeName::ALL {
            let theme = theme_name.palette();
            let mut ready_color = None;

            for state in [
                BuildState::Empty,
                BuildState::Building,
                BuildState::Ready,
                BuildState::Failed,
            ] {
                terminal.draw(|frame| {
                    projects.draw(
                        frame,
                        area,
                        Rect::default(),
                        true,
                        Hover::default(),
                        |_| state,
                        theme,
                    );
                })?;
                let resting = &terminal.backend().buffer()[marker];
                let marker_color = resting.fg;
                assert!(
                    theme::indicator_has_contrast(marker_color, resting.bg),
                    "{theme_name:?} {state:?} resting"
                );
                if state == BuildState::Ready {
                    ready_color = Some(marker_color);
                } else if state == BuildState::Failed {
                    assert_ne!(
                        ready_color,
                        Some(marker_color),
                        "{theme_name:?} ready and failed"
                    );
                }
                let name_before = terminal.backend().buffer()[name].clone();

                terminal.draw(|frame| {
                    projects.draw(frame, area, Rect::default(), true, hover, |_| state, theme);
                })?;
                let buffer = terminal.backend().buffer();
                assert_eq!(buffer[marker].fg, marker_color, "{theme_name:?} {state:?}");
                assert!(
                    theme::indicator_has_contrast(marker_color, buffer[marker].bg),
                    "{theme_name:?} {state:?} hovered"
                );
                assert_ne!(
                    buffer[name].bg, name_before.bg,
                    "{theme_name:?} hover background"
                );
                assert_eq!(
                    buffer[name].modifier, name_before.modifier,
                    "{theme_name:?} title style"
                );
                assert!(
                    !buffer[(name.x, row + ITEM_HEIGHT)]
                        .modifier
                        .contains(Modifier::UNDERLINED),
                    "{theme_name:?} label style"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn colored_labels_use_a_second_row_and_mouse_selection_tracks_variable_heights() -> Result<()> {
        use crate::resume_label::{LabelColor, ResumeLabel};

        let workspace = tempfile::tempdir()?;
        let first = resume_project::create(workspace.path(), "Alpha")?;
        let mut second = resume_project::create(workspace.path(), "Beta")?;
        second.set_label(Some(ResumeLabel::new("Backend", LabelColor::Teal)?))?;
        let third = resume_project::create(workspace.path(), "Gamma")?;
        let mut projects = Projects::new(workspace.path().to_path_buf(), &second.document())?;
        let area = Rect::new(0, 0, 24, 18);
        let mut terminal = Terminal::new(TestBackend::new(24, 18))?;
        terminal.draw(|frame| {
            projects.draw(
                frame,
                area,
                Rect::default(),
                true,
                Default::default(),
                |_| BuildState::Empty,
                &texo::theme::TEXO,
            )
        })?;
        let buffer = terminal.backend().buffer();
        let name_row = list_area(area).y + ITEM_HEIGHT;
        let label_row = name_row + ITEM_HEIGHT;
        assert_eq!(buffer[(CONTENT_INSET + 3, label_row)].symbol(), "B");
        assert_eq!(
            buffer[(CONTENT_INSET + 3, label_row)].fg,
            theme::TEXO.tertiary
        );
        assert_eq!(
            buffer[(CONTENT_INSET + 3, label_row)].bg,
            theme::TEXO.selection
        );
        assert!(
            buffer[(CONTENT_INSET + 3, name_row)]
                .modifier
                .contains(Modifier::BOLD)
        );

        assert!(projects.select_at(area, label_row));
        assert_eq!(projects.selected_path(), Some(second.document()));
        assert!(projects.select_at(area, label_row + ITEM_HEIGHT));
        assert_eq!(projects.selected_path(), Some(third.document()));
        assert!(projects.select_at(area, list_area(area).y));
        assert_eq!(projects.selected_path(), Some(first.document()));

        for index in 0..15 {
            let mut project =
                resume_project::create(workspace.path(), &format!("Project {index:02}"))?;
            project.set_label(Some(ResumeLabel::new("Custom role", LabelColor::Lavender)?))?;
        }
        projects.refresh()?;
        for _ in 0..20 {
            projects.move_selection(true);
        }
        for size in [(24, 12), (12, 9), (2, 2)] {
            let mut terminal = Terminal::new(TestBackend::new(size.0, size.1))?;
            let area = Rect::new(0, 0, size.0, size.1);
            terminal.draw(|frame| {
                projects.draw(
                    frame,
                    area,
                    Rect::default(),
                    true,
                    Default::default(),
                    |_| BuildState::Empty,
                    &texo::theme::TEXO,
                )
            })?;
            let list = list_area(area);
            if list.height > 0 && list.width > 1 {
                let marker = terminal.backend().buffer()[(list.x + 1, list.y)].symbol();
                if marker == "○" {
                    let expected = projects.catalog.projects[projects.state.offset()].document();
                    assert!(projects.select_at(area, list.y));
                    assert_eq!(projects.selected_path(), Some(expected));
                } else {
                    assert!(!projects.select_at(area, list.y));
                }
            }
        }
        Ok(())
    }

    #[test]
    fn narrow_sidebar_labels_keep_graphemes_and_show_ellipsis() -> Result<()> {
        use crate::resume_label::{LabelColor, ResumeLabel};

        let workspace = tempfile::tempdir()?;
        let mut project = resume_project::create(workspace.path(), "Very long project name")?;
        project.set_label(Some(ResumeLabel::new(
            "Senior systems engineer",
            LabelColor::Lavender,
        )?))?;
        let mut projects = Projects::new(workspace.path().to_path_buf(), &project.document())?;
        let area = Rect::new(0, 0, 16, 14);
        let mut terminal = Terminal::new(TestBackend::new(area.width, area.height))?;
        terminal.draw(|frame| {
            projects.draw(
                frame,
                area,
                Rect::default(),
                true,
                Default::default(),
                |_| BuildState::Empty,
                &texo::theme::TEXO,
            )
        })?;
        let buffer = terminal.backend().buffer();
        let row_text = |row| {
            (0..area.width)
                .map(|column| buffer[(column, row)].symbol())
                .collect::<String>()
        };
        assert_eq!(row_text(list_area(area).y), "  ○ Very long … ");
        assert_eq!(
            row_text(list_area(area).y + ITEM_HEIGHT),
            "    Senior sys… "
        );

        assert_eq!(sidebar_text("李明工程师", 6), "李明…");
        assert_eq!(sidebar_text("e\u{301}cole work", 5), "e\u{301}col…");
        assert_eq!(sidebar_text("Role", 1), "…");
        assert_eq!(sidebar_text("Role", 0), "");
        Ok(())
    }

    #[test]
    fn split_sidebar_keeps_selection_visible_without_keyboard_focus() -> Result<()> {
        let workspace = tempfile::tempdir()?;
        let active = resume_project::create(workspace.path(), "AI engineer")?;
        for name in ["General", "Backend", "C++ / Systems"] {
            resume_project::create(workspace.path(), name)?;
        }
        std::fs::write(active.root.join("notes.tex"), "supporting file")?;
        std::fs::write(active.root.join("main.pdf"), "generated PDF")?;
        std::fs::write(workspace.path().join("legacy.tex"), "legacy")?;
        let mut projects = Projects::new(workspace.path().to_path_buf(), &active.document())?;
        let resumes = Rect::new(0, 0, 24, 18);
        let files = Rect::new(0, 18, 24, 14);
        let mut terminal = Terminal::new(TestBackend::new(24, 32))?;

        terminal.draw(|frame| {
            projects.draw(
                frame,
                resumes,
                files,
                false,
                Default::default(),
                |_| BuildState::Empty,
                &texo::theme::TEXO,
            )
        })?;
        let buffer = terminal.backend().buffer();
        let rows: Vec<String> = (0..32)
            .map(|y| (0..24).map(|x| buffer[(x, y)].symbol()).collect())
            .collect();
        let text = rows.join("\n");
        assert!(text.contains("RESUMES"));
        assert!(!text.contains("FILES"));
        assert!(!text.contains("loose TeX") && !text.contains("Import"));
        assert!(
            rows[usize::from(list_area(resumes).y - 1)]
                .trim()
                .is_empty()
        );
        assert!(rows[usize::from(files.y + 2)].trim().is_empty());
        assert_eq!(
            buffer[(CONTENT_INSET + 1, list_area(resumes).y)].symbol(),
            "○"
        );
        assert_eq!(
            buffer[(CONTENT_INSET + 1, list_area(resumes).y)].fg,
            theme::TEXO.foreground
        );
        assert!(!text.contains("notes.tex") && !text.contains("main.pdf"));
        assert_eq!(
            buffer[(CONTENT_INSET, list_area(resumes).y)].bg,
            theme::TEXO.selection
        );
        assert_eq!(buffer[(0, 0)].symbol(), " ");
        assert_eq!(buffer[(0, files.y)].symbol(), " ");
        assert_eq!(buffer[(23, files.y)].symbol(), " ");
        assert_eq!(buffer[(0, files.y - 1)].symbol(), " ");
        assert_eq!(buffer[(CONTENT_INSET, list_area(resumes).y)].symbol(), " ");
        assert_eq!(
            buffer[(CONTENT_INSET + 3, list_area(resumes).y)].symbol(),
            "A"
        );
        assert_ne!(
            buffer[(CONTENT_INSET, list_area(resumes).y + ITEM_HEIGHT)].bg,
            theme::TEXO.selection
        );

        terminal.draw(|frame| {
            projects.draw(
                frame,
                resumes,
                files,
                true,
                Default::default(),
                |_| BuildState::Empty,
                &texo::theme::TEXO,
            )
        })?;
        let buffer = terminal.backend().buffer();
        assert_eq!(
            buffer[(CONTENT_INSET, list_area(resumes).y)].bg,
            theme::TEXO.selection
        );
        assert_eq!(buffer[(0, 0)].symbol(), " ");
        assert!(projects.select_at(resumes, list_area(resumes).y + ITEM_HEIGHT));
        assert_ne!(projects.selected_path(), Some(active.document()));
        Ok(())
    }
}
