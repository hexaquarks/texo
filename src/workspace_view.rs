use ratatui::{
    Frame,
    buffer::CellDiffOption,
    layout::{Constraint, Layout, Position, Rect},
    style::Style,
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph, Wrap},
};
use texo::theme;

use crate::hover::Hover;

use super::{App, Focus, PaneSizes, pdf_toolbar::TOOLBAR_HEIGHT};

const MULTIPANE_WIDTH: u16 = 100;
pub(super) const MIN_PANE_WIDTH: u16 = 8;
pub(super) const MIN_EDITOR_HEIGHT: u16 = 3;
const MULTIPANE_HEIGHT: u16 = 20;
const SIDEBAR_WIDTH: u16 = 24;
const PREVIEW_PERCENT: u16 = 38;
const EDITOR_PERCENT: u16 = 55;
// Borders, padding, header, and composer must fit even with the status row visible.
pub(super) const MIN_CHAT_HEIGHT: u16 = 11;
const INLINE_PROBLEM_HEIGHT: u16 = 5;
const MIN_EDITOR_TITLE_WIDTH: u16 = 20;
const PREVIEW_TAB_WIDTH: u16 = 13;

impl App {
    pub(super) fn workspace_layout(&self, area: Rect) -> WorkspaceLayout {
        let mut layout =
            WorkspaceLayout::with_sizes(area, self.projects_visible, self.focus, &self.pane_sizes);

        if !self.session.assistant.login_open()
            && self.pane_sizes.editor.is_none()
            && !layout.editor.is_empty()
            && !layout.assistant.is_empty()
        {
            let assistant = &self.session.assistant;
            let chat = pane_content(layout.assistant);
            let combined_height = layout.editor.height + layout.assistant.height;
            let chat_height = if let Some(needed) = assistant.required_permission_height(chat) {
                // Show the approved scope while keeping the editor visible above the request.
                let available = combined_height - MIN_EDITOR_HEIGHT.min(layout.editor.height);
                needed
                    .saturating_add(2)
                    .clamp(layout.assistant.height, available)
            } else if self.session.proposal_review.is_some() {
                // Give unused chat rows back to the source during review.
                assistant
                    .review_height(chat)
                    .saturating_add(2)
                    .min(combined_height / 2)
            } else {
                layout.assistant.height
            };

            layout.editor.height = combined_height - chat_height;
            layout.assistant.y = layout.editor.bottom();
            layout.assistant.height = chat_height;
        }

        // Column expansion keeps the PDF and sidebar in place.
        if !layout.editor.is_empty() && !layout.assistant.is_empty() {
            let column = layout.editor.union(layout.assistant);
            match self.session.column_expansion {
                Some(Focus::Editor) if self.focus != Focus::Assistant => {
                    layout.editor = column;
                    layout.assistant = Rect::default();
                }
                Some(Focus::Assistant) if self.focus != Focus::Editor => {
                    layout.assistant = column;
                    layout.editor = Rect::default();
                }
                _ => {}
            }
        }

        if let Some(focus) = self
            .workspace_expansion
            .filter(|focus| *focus == self.focus)
        {
            let content = [layout.editor, layout.assistant, layout.preview]
                .into_iter()
                .filter(|pane| !pane.is_empty())
                .reduce(|area, pane| area.union(pane))
                .unwrap_or_default();
            layout.editor = Rect::default();
            layout.assistant = Rect::default();
            layout.preview = Rect::default();

            match focus {
                Focus::Editor => layout.editor = content,
                Focus::Assistant => layout.assistant = content,
                Focus::Preview => layout.preview = content,
                Focus::Projects => {}
            }
        }

        if self.session.history.view.is_none()
            && self.session.diagnostics.is_some()
            && self.session.build_diagnostics.as_ref().is_some()
            && !self.session.summary_hidden
            && !layout.editor.is_empty()
        {
            let content = pane_content(layout.editor);
            let height = INLINE_PROBLEM_HEIGHT.min(content.height / 2);
            layout.diagnostics =
                Rect::new(content.x, content.bottom() - height, content.width, height);
        }

        layout
    }

    pub(super) fn editor_text_area(&self, layout: &WorkspaceLayout) -> Rect {
        let mut content = pane_content(layout.editor);
        if content.intersects(layout.diagnostics) {
            content.height = layout.diagnostics.y.saturating_sub(content.y);
        }
        content
    }

    pub(super) fn preview_area(&self, area: Rect) -> Rect {
        self.workspace_layout(area).preview
    }

    pub(super) fn preview_body_area(&self, area: Rect) -> Rect {
        let header_rows = if self.session.history.view.is_some() {
            2
        } else {
            1
        };
        below_header(pane_content(area), header_rows + TOOLBAR_HEIGHT)
    }

    pub(super) fn draw(&mut self, frame: &mut Frame) {
        let theme = self.theme();
        self.restore_hidden_column_pane();

        let area = frame.area();
        frame.render_widget(Block::default().style(theme.text()), area);

        let layout = self.workspace_layout(area);
        let hover = self.workspace_hover();
        if self.projects_visible {
            self.projects.draw(
                frame,
                layout.projects,
                layout.files,
                self.focus == Focus::Projects,
                hover,
                |path| {
                    if path == self.session.editor.path {
                        self.session.build_state()
                    } else {
                        self.sessions
                            .get(path)
                            .map(|session| session.build_state())
                            .unwrap_or_default()
                    }
                },
                theme,
            );
            self.draw_history_sidebar(frame, layout.files);
        }
        draw_pane_border(frame, layout.editor, self.focus == Focus::Editor, theme);
        let editor = self.editor_text_area(&layout);
        let assistant = draw_pane_border(
            frame,
            layout.assistant,
            self.focus == Focus::Assistant,
            theme,
        );
        let preview = draw_pane_border(frame, layout.preview, self.focus == Focus::Preview, theme);

        let source_state = self.session.editor.disk_state();
        self.draw_editor(frame, editor, &source_state);
        if !self.session.assistant.login_open() {
            self.draw_assistant(frame, assistant, hover);
        }
        self.draw_preview(frame, preview, &source_state);
        self.draw_diagnostics(frame, &layout);

        self.draw_status_bar(frame, &layout);

        self.draw_dialogs(frame, assistant);
    }

    fn draw_dialogs(&mut self, frame: &mut Frame, assistant: Rect) {
        let theme = self.theme();
        // Paint from the bottom of the input router's stack to the dialog that owns input.
        let hover = self.hover;
        let above_conflict = self.quit_dialog.is_some();
        let above_history = above_conflict || self.save_conflict.is_some();
        let above_shortcuts = above_history || self.session.history.dialog.is_some();
        let above_details = above_shortcuts || self.shortcuts_open;
        let details = self.diagnostic_details_open();
        let above_label = above_details || details;
        let above_project = above_label || self.label_dialog.is_some();
        let above_settings = above_project || self.project_dialog.is_some();
        let above_login = above_settings || self.settings.is_some();
        let above_export = above_login || self.session.assistant.login_open();
        let above_actions = above_export || self.export.is_some();

        if let Some(menu) = &mut self.actions {
            let hover = dialog_layer(frame, hover, !above_actions);
            menu.draw(frame, hover, theme);
        }
        if let Some(export) = &mut self.export {
            let hover = dialog_layer(frame, hover, !above_export);
            export.draw(frame, hover, theme);
        }
        if self.session.assistant.login_open() {
            let hover = dialog_layer(frame, hover, !above_login);
            // Login occupies the chat pane, including while model choices are loading.
            frame.render_widget(Clear, assistant);
            self.draw_assistant(frame, assistant, hover);
        }
        if let Some(settings) = &self.settings {
            let hover = dialog_layer(frame, hover, !above_settings);
            settings.draw(frame, hover, theme);
        }
        if let Some(dialog) = &mut self.project_dialog {
            let hover = dialog_layer(frame, hover, !above_project);
            dialog.draw(frame, &self.session.preview, hover, theme);
        }
        if let Some(dialog) = &mut self.label_dialog {
            let hover = dialog_layer(frame, hover, !above_label);
            dialog.draw(frame, hover, theme);
        }
        if details {
            let hover = dialog_layer(frame, hover, !above_details);
            self.draw_diagnostic_details(frame, hover);
        }
        if self.shortcuts_open {
            let hover = dialog_layer(frame, hover, !above_shortcuts);
            self.draw_shortcut_help(frame, hover);
        }
        if self.session.history.dialog.is_some() {
            let hover = dialog_layer(frame, hover, !above_history);
            self.draw_history_dialog(frame, hover);
        }
        if let Some(conflict) = &self.save_conflict {
            let hover = dialog_layer(frame, hover, !above_conflict);
            conflict.draw(frame, hover, theme);
        }
        if let Some(dialog) = &self.quit_dialog {
            let hover = dialog_layer(frame, hover, true);
            dialog.draw(frame, hover, theme);
        }
    }

    fn status_bar(&self, layout: &WorkspaceLayout, prefix_armed: bool) -> StatusBar {
        let theme = self.theme();
        let area = layout.status;
        let prefix = self.prefix.label();
        let control =
            |key, label| FooterItem::new(&format!("{prefix} {key}"), label, Some(key), theme);
        let tree_label = if self.projects_visible {
            "Hide tree"
        } else {
            "Show tree"
        };
        let tree = control('t', tree_label);
        let tree_width = tree.width() + FOOTER_GAP;

        let controls = if layout.preview.is_empty() && !self.session.empty_workspace {
            let mut controls = vec![control('p', "PDF"), control('?', "Help")];
            let settings = control('s', "Settings");
            // Keep space for the existing compact controls before adding Settings.
            if tree_width + footer_width(&controls) + FOOTER_GAP + settings.width() <= area.width {
                controls.insert(1, settings);
            } else if footer_width(&controls) > area.width {
                controls.pop();
            }
            controls
        } else {
            let controls = vec![
                FooterItem::new(&prefix, "Prefix", None, theme),
                control('s', "Settings"),
                control('?', "Shortcuts"),
            ];
            if tree_width + footer_width(&controls) <= area.width {
                controls
            } else {
                vec![control('?', "Help")]
            }
        };

        let controls_width = footer_width(&controls);
        let controls_start = area.right() - controls_width.min(area.width);
        let show_tree = tree_width + controls_width <= area.width;
        let left_width = if show_tree { tree_width } else { 0 };
        let available = controls_start - area.x - left_width;
        let mut status_start = area.x;
        let mut items = Vec::new();

        if prefix_armed
            && !self.overlay_open()
            && !self.session.assistant.login_open()
            && let Some(label) = prefix_indicator(available, theme)
        {
            let indicator = FooterItem {
                line: Line::from(label),
                action: None,
            };
            let width = indicator.width();
            let rect = Rect::new(area.x, area.y, width, area.height);
            items.push((rect, indicator));
            status_start += (width + FOOTER_GAP).min(available);
        }

        if show_tree {
            let rect = Rect::new(status_start, area.y, tree.width(), area.height);
            items.push((rect, tree));
            status_start += tree_width;
        }

        let mut x = controls_start;
        for item in controls {
            let width = item.width().min(area.right() - x);
            items.push((Rect::new(x, area.y, width, area.height), item));
            x = (x + width).saturating_add(FOOTER_GAP).min(area.right());
        }

        StatusBar {
            status: Rect::new(
                status_start,
                area.y,
                controls_start - status_start,
                area.height,
            ),
            items,
        }
    }

    pub(super) fn footer_action(
        &self,
        layout: &WorkspaceLayout,
        position: Position,
        prefix_armed: bool,
    ) -> Option<char> {
        if !layout.status.contains(position) {
            return None;
        }

        self.status_bar(layout, prefix_armed)
            .items
            .into_iter()
            .find_map(|(rect, item)| {
                // A clipped keycap or label does not expose the full action.
                if rect.width == item.width() && rect.contains(position) {
                    item.action
                } else {
                    None
                }
            })
    }

    pub(super) fn workspace_hover(&self) -> crate::hover::Hover {
        self.hover
            .when(!self.overlay_open() && !self.session.assistant.login_open())
    }

    fn draw_status_bar(&self, frame: &mut Frame, layout: &WorkspaceLayout) {
        let theme = self.theme();
        let bar = self.status_bar(layout, self.prefix.armed);
        frame.render_widget(
            Block::default().style(theme.muted_on(theme.elevated)),
            layout.status,
        );

        // Keep actionable errors visible when a review replaces the editor title.
        if self.session.proposal_review.is_some() || self.session.history.view.is_some() {
            frame.render_widget(
                Paragraph::new(self.session.status.as_str()).style(theme.muted()),
                bar.status,
            );
        }

        let hover = self.workspace_hover();
        for (rect, item) in bar.items {
            let actionable = item.action.is_some() && rect.width == item.width();
            frame.render_widget(Paragraph::new(item.line).style(theme.muted()), rect);
            hover.when(actionable).paint_shortcut(frame, rect, theme);
        }
    }

    pub(super) fn draw_editor(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        source_state: &anyhow::Result<crate::editor::DiskState>,
    ) {
        let theme = self.theme();
        if self.session.history.view.is_some() {
            self.draw_historical_source(frame, area);
            return;
        }
        if self.session.empty_workspace {
            let prompt = vec![
                Line::from("Create or import a resume."),
                theme.shortcuts(&[
                    (&format!("{} n", self.prefix.label()), "New"),
                    (&format!("{} i", self.prefix.label()), "Import"),
                ]),
                Line::from("Existing loose TeX files stay untouched."),
            ];
            frame.render_widget(
                Paragraph::new(prompt)
                    .style(theme.muted())
                    .wrap(Wrap { trim: false }),
                area.inner(ratatui::layout::Margin::new(theme::PANEL_PADDING, 1)),
            );
            return;
        }

        if let Some(review) = &mut self.session.proposal_review {
            review.apply_theme(theme);
            if self.session.show_proposed {
                review.draw(frame, area);
            } else {
                review.draw_current(frame, area);
            }
        } else {
            let focused = self.editor_has_focus();
            self.session.editor.draw(frame, area, focused, theme);
            if self.diagnostics_current() {
                let lines: Vec<_> = self
                    .session
                    .build_diagnostics
                    .as_ref()
                    .into_iter()
                    .flat_map(|diagnostics| &diagnostics.problems)
                    .filter_map(|problem| problem.editor_line())
                    .collect();
                self.session
                    .editor
                    .draw_problems(frame, area, &lines, theme);
            }
        }

        if !area.is_empty() {
            let modified = if self.session.editor.is_modified() {
                " · unsaved"
            } else {
                ""
            };
            let label = if !self.session.editor.path.is_file() {
                "Source missing · Save to restore source".into()
            } else if matches!(source_state, Ok(crate::editor::DiskState::Changed)) {
                "Ctrl+s Compare disk changes".into()
            } else if source_state.is_err() {
                "Source unreadable · Your editor text is preserved".into()
            } else if self.session.proposal_review.is_some() {
                let name = self
                    .projects
                    .project_for(&self.session.editor.path)
                    .map(|project| project.manifest.name.as_str())
                    .unwrap_or("Resume");
                let filename = self
                    .session
                    .editor
                    .path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy();
                let label = format!("{name} · {filename} · Reviewing AI changes");
                let available = area.width.saturating_sub(theme::PANEL_PADDING * 2);
                if Line::raw(&label).width() <= usize::from(available) {
                    label
                } else {
                    format!("Reviewing AI changes · {filename}")
                }
            } else if self.session.status.is_empty() {
                format!(
                    "{}{}",
                    crate::workspace::display_path(&self.session.editor.path),
                    modified
                )
            } else {
                self.session.status.clone()
            };
            let title = Rect::new(
                area.x + theme::PANEL_PADDING,
                area.y,
                area.width.saturating_sub(theme::PANEL_PADDING * 2),
                1,
            );
            let button = self.editor_maximize_button(area);
            let label_area = Rect {
                width: button.x.saturating_sub(title.x),
                ..title
            };
            frame.render_widget(
                Paragraph::new(label).style(theme.pane_title(self.focus == Focus::Editor)),
                label_area,
            );
            frame.render_widget(
                Paragraph::new(self.editor_maximize_hint(area)).style(theme.muted()),
                button,
            );
            self.workspace_hover().paint_shortcut(frame, button, theme);
        }
    }

    fn editor_maximize_hint(&self, area: Rect) -> Line<'static> {
        let theme = self.theme();
        if self.session.proposal_review.is_some() {
            return Line::default();
        }

        let title = area.inner(ratatui::layout::Margin::new(theme::PANEL_PADDING, 0));
        let action = if self.pane_is_expanded(Focus::Editor) {
            "Restore"
        } else {
            "Maximize"
        };
        let shortcut = format!("{} u", self.prefix.label());
        let full = theme.shortcuts(&[(&shortcut, action)]);

        // Keep short operation results readable beside the control in narrow panes.
        let compact = Line::from(theme.keycap(&shortcut));
        let available = title.width.saturating_sub(MIN_EDITOR_TITLE_WIDTH) as usize;
        if available >= full.width() {
            full
        } else if available >= compact.width() {
            compact
        } else {
            Line::default()
        }
    }

    pub(super) fn editor_maximize_button(&self, area: Rect) -> Rect {
        let title = area.inner(ratatui::layout::Margin::new(theme::PANEL_PADDING, 0));
        let width = (self.editor_maximize_hint(area).width() as u16).min(title.width);
        Rect::new(title.right() - width, title.y, width, title.height.min(1))
    }

    pub(super) fn review_buttons(&self, area: Rect) -> [Rect; 3] {
        Layout::horizontal([Constraint::Ratio(1, 3); 3])
            .areas(self.session.assistant.review_area(area))
    }

    fn draw_assistant(&mut self, frame: &mut Frame, area: Rect, hover: Hover) {
        let theme = self.theme();
        let reviewing = self.session.proposal_review.is_some()
            && !self.session.assistant.login_open()
            && !self.session.assistant.permissions_panel_open()
            && !self.session.assistant.permission_pending();
        let can_maximize = self.session.proposal_review.is_none();
        self.session.assistant.draw(
            frame,
            area,
            self.focus == Focus::Assistant,
            self.pane_is_expanded(Focus::Assistant),
            &self.prefix.label(),
            reviewing,
            can_maximize,
            hover,
            theme,
        );

        if reviewing {
            let actions = [
                ('a', "Accept", theme.tertiary),
                ('m', "Modify", theme.primary),
                ('d', "Discard", theme.error),
            ];
            for (button, (key, label, color)) in self.review_buttons(area).into_iter().zip(actions)
            {
                let shortcut = format!("{} {key}", self.prefix.label());
                let mut text = Line::from(vec![
                    Span::raw(format!(" {label} ")),
                    theme.keycap(&shortcut),
                ]);
                if text.width() > usize::from(button.width) {
                    text = Line::from(format!(" {label} "));
                }
                frame.render_widget(
                    Paragraph::new(text).style(theme.on(color, theme.selection).bold()),
                    button,
                );
                self.workspace_hover().paint(frame, button, theme);
            }
        }
    }

    pub(super) fn draw_preview(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        source_state: &anyhow::Result<crate::editor::DiskState>,
    ) {
        let theme = self.theme();
        if area.is_empty() {
            return;
        }

        self.draw_pdf_toolbar(frame, area);

        if self.session.history.view.is_some() {
            self.draw_history_pdf(frame, below_header(area, TOOLBAR_HEIGHT));
            return;
        }
        let body = below_header(area, TOOLBAR_HEIGHT + 1);
        let proposed = self.session.show_proposed && self.session.proposal_review.is_some();
        let building = if proposed {
            self.session.proposed_job.is_some()
        } else {
            self.session.job.is_some()
        };

        if building {
            self.active_preview().draw_loading(frame, body, theme);
        } else if self.active_preview().uses_basic_rendering() {
            self.draw_basic_preview(frame, body, self.overlay_open());
        } else if self.overlay_open() {
            // A finished proposal may switch versions while a dialog covers the upload cell.
            // Keep this resume's current image visible until the new version can be presented.
            let preview = if proposed && !self.session.proposed_preview.has_presented_image() {
                &mut self.session.preview
            } else {
                self.active_preview()
            };
            preview.draw_cached(frame, body, theme);
        } else {
            self.active_preview().draw_with_theme(frame, body, theme);
        }

        let is_loading = building || self.active_preview().is_preparing();
        let state = if self.session.empty_workspace {
            "PDF missing"
        } else if is_loading {
            "PDF loading"
        } else if (proposed && self.session.proposed_render_failed)
            || (!proposed && self.session.render_failed)
        {
            if !proposed && self.session.rendered_pdf.is_some() {
                "PDF failed · showing previous build"
            } else {
                "PDF failed"
            }
        } else if self.session.rendered_pdf.is_none() && !proposed {
            "PDF missing"
        } else if !proposed
            && (self.session.rendered_source.as_deref()
                != Some(self.session.editor.source().as_str())
                || !matches!(source_state, Ok(crate::editor::DiskState::Unchanged)))
        {
            "PDF outdated"
        } else if proposed {
            "PDF proposed"
        } else {
            "PDF current"
        };
        let page = self.active_preview().page_status().unwrap_or_default();
        let [label, current_tab, proposed_tab] = preview_header(area);
        let title_area = if self.session.proposal_review.is_some() {
            label
        } else {
            Rect {
                height: 1,
                ..below_header(area, TOOLBAR_HEIGHT)
            }
        };
        let zoom = self.active_preview().zoom_percent();
        let title = format!(" {state}  {page} · {zoom}%");
        let link_destination = self.hovered_pdf_link().map(str::to_owned);

        let compact_title = if state == "PDF failed" {
            " PDF failed".into()
        } else if state.starts_with("PDF failed") {
            " PDF failed · stale".into()
        } else {
            format!(" PDF {} {zoom}%", page.replace(' ', ""))
        };
        draw_preview_title(
            frame,
            title_area,
            title,
            compact_title,
            self.focus == Focus::Preview && !self.active_preview().uses_basic_rendering(),
            link_destination.as_deref(),
            theme,
        );

        if self.session.proposal_review.is_some() {
            for (tab, text, selected) in [
                (current_tab, "[ Current ]", !proposed),
                (proposed_tab, "[ Proposed ]", proposed),
            ] {
                let style = if selected {
                    theme.filled(theme.secondary)
                } else {
                    theme.muted()
                };
                frame.render_widget(Paragraph::new(text).style(style), tab);
                self.workspace_hover().paint(frame, tab, theme);
            }
        }
    }

    pub(super) fn hovered_pdf_link(&mut self) -> Option<&str> {
        let position = self.workspace_hover().position()?;
        self.active_preview().link_at(position)
    }

    pub(super) fn draw_diagnostics(&self, frame: &mut Frame, layout: &WorkspaceLayout) {
        if !self.session.summary_hidden
            && let Some(problems) = &self.session.build_diagnostics
        {
            self.draw_problems(frame, layout.diagnostics, problems);
        }
    }

    pub(super) fn problem_action_areas(&self, area: Rect) -> Vec<(Rect, char, String)> {
        let Some(diagnostics) = &self.session.build_diagnostics else {
            return Vec::new();
        };
        let mut actions = Vec::new();
        let current = self.diagnostics_current();
        if current {
            if diagnostics.selected().editor_line().is_some()
                && self.session.proposal_review.is_none()
            {
                actions.push(('G', "Go to line"));
            }
            if diagnostics.selected().resource.is_some() {
                actions.push(('R', "Download & retry"));
            }
            actions.push(('F', "Ask AI"));
        }
        actions.push(('E', "Details"));
        if diagnostics.problems.len() > 1 {
            actions.push(('[', "Previous"));
            actions.push((']', "Next"));
        }
        actions.push(('D', "Hide"));

        let mut result = Vec::new();
        let mut x = 0;
        let mut row = 0;
        for (key, label) in actions {
            let text = if result.is_empty() {
                format!(" {} {key} {label}  ", self.prefix.label())
            } else {
                format!(" {key} {label}  ")
            };
            let width = (Line::from(text.as_str()).width() as u16).min(area.width);
            if x > 0 && x + width > area.width {
                row += 1;
                x = 0;
            }
            result.push((Rect::new(area.x + x, row, width, 1), key, text));
            x += width;
        }

        let top = area.bottom().saturating_sub(row + 1).max(area.y);
        for (rect, _, _) in &mut result {
            rect.y += top;
            *rect = rect.intersection(area);
        }
        result
    }

    fn draw_problems(
        &self,
        frame: &mut Frame,
        area: Rect,
        diagnostics: &crate::build_diagnostics::BuildDiagnostics,
    ) {
        let theme = self.theme();
        let current = self.diagnostics_current();
        let problem = diagnostics.selected();
        let version = if diagnostics.proposed {
            "Proposed"
        } else {
            "Current"
        };
        let state = if current {
            ""
        } else {
            " · outdated — rebuild to update"
        };
        let title = format!(
            " Problems · {version} · {}/{}{state}",
            diagnostics.selected + 1,
            diagnostics.problems.len()
        );
        let location = problem.location.as_deref().unwrap_or("Build process");
        let origin = problem
            .import_line
            .map(|line| format!("Imported at line {line} → "))
            .unwrap_or_default();
        let body = format!("{origin}{location}: {}", problem.message);
        let actions = self.problem_action_areas(area);
        let action_top = actions.first().map_or(area.bottom(), |(rect, _, _)| rect.y);
        let body_area = Rect {
            height: action_top.saturating_sub(area.y),
            ..area
        };
        let block =
            Block::default().title(Line::from(title).style(theme.on(theme.error, theme.elevated)));
        frame.render_widget(
            Paragraph::new(body)
                .block(block)
                .style(theme.text().bg(theme.elevated))
                .wrap(Wrap { trim: false }),
            body_area,
        );
        let hover = self.workspace_hover();
        hover
            .when(
                current
                    && problem.editor_line().is_some()
                    && self.session.proposal_review.is_none(),
            )
            .paint(frame, body_area, theme);
        for (rect, _, label) in actions {
            frame.render_widget(
                Paragraph::new(label).style(theme.muted_on(theme.elevated)),
                rect,
            );
            hover.paint(frame, rect, theme);
        }
    }
}

fn dialog_layer(frame: &mut Frame, hover: Hover, active: bool) -> Hover {
    if active {
        for cell in &mut frame.buffer_mut().content {
            // Leave image commands and Kitty's color-encoded image IDs intact.
            if matches!(
                cell.diff_option,
                CellDiffOption::Skip | CellDiffOption::ForcedWidth(_)
            ) {
                continue;
            }

            cell.fg = theme::modal_backdrop_color(cell.fg);
            cell.bg = theme::modal_backdrop_color(cell.bg);
        }
    }

    hover.when(active)
}

fn draw_preview_title(
    frame: &mut Frame,
    area: Rect,
    title: String,
    compact_title: String,
    focused: bool,
    link_destination: Option<&str>,
    theme: &theme::Theme,
) {
    let mut title_area = area;
    if focused {
        let full_hint = theme.shortcuts(&[("Ctrl+wheel / +/-", "zoom"), ("0", "fit")]);
        let compact_hint = theme.shortcuts(&[("+/-", "zoom"), ("0", "fit")]);
        let hint = if Line::from(title.as_str()).width() + full_hint.width() + 2
            <= usize::from(area.width)
        {
            full_hint
        } else if compact_hint.width() + 2 <= usize::from(area.width) {
            compact_hint
        } else {
            theme.shortcuts(&[("0", "fit")])
        };

        // Reserve room for the controls; a split layout can give the PDF a narrow pane
        // even when the overall terminal is wide.
        let [label, controls] =
            Layout::horizontal([Constraint::Min(0), Constraint::Length(hint.width() as u16)])
                .spacing(2)
                .areas(area);
        title_area = label;
        frame.render_widget(Paragraph::new(hint).style(theme.muted()), controls);
    }

    // Keep the link destination in the heading, outside the terminal image.
    if let Some(destination) = link_destination {
        let label = crate::projects::sidebar_text(destination, title_area.width);
        frame.render_widget(
            Paragraph::new(label).style(pdf_link_style(theme)),
            title_area,
        );
        return;
    }

    let title = if Line::from(title.as_str()).width() <= usize::from(title_area.width) {
        title
    } else {
        compact_title
    };
    frame.render_widget(
        Paragraph::new(title).style(theme.pane_title(focused)),
        title_area,
    );
}

pub(super) fn pdf_link_style(theme: &theme::Theme) -> Style {
    theme.on(theme.primary, theme.background).underlined()
}

pub(super) fn below_header(area: Rect, height: u16) -> Rect {
    let height = height.min(area.height);
    Rect {
        y: area.y + height,
        height: area.height - height,
        ..area
    }
}

pub(super) fn preview_header(area: Rect) -> [Rect; 3] {
    let area = below_header(area, TOOLBAR_HEIGHT);
    Layout::horizontal([
        Constraint::Min(0),
        Constraint::Length(PREVIEW_TAB_WIDTH),
        Constraint::Length(PREVIEW_TAB_WIDTH),
    ])
    .areas(Rect {
        height: area.height.min(1),
        ..area
    })
}

pub(super) fn pane_content(area: Rect) -> Rect {
    Block::bordered().inner(area)
}

fn draw_pane_border(frame: &mut Frame, area: Rect, focused: bool, theme: &theme::Theme) -> Rect {
    let color = if focused {
        theme.primary
    } else {
        theme.divider
    };
    frame.render_widget(
        Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(color)),
        area,
    );
    pane_content(area)
}

const FOOTER_GAP: u16 = 2;

fn prefix_indicator(available: u16, theme: &theme::Theme) -> Option<Span<'static>> {
    const LABEL: &str = "PREFIX";

    let highlight = theme.filled(theme.primary).bold();
    let padded = theme.keycap(LABEL).style(highlight);
    let available = usize::from(available);

    // Preserve the existing controls at widths that leave little room for the indicator.
    if padded.width() <= available {
        Some(padded)
    } else if LABEL.len() <= available {
        Some(Span::styled(LABEL, highlight))
    } else {
        None
    }
}

struct FooterItem {
    line: Line<'static>,
    action: Option<char>,
}

impl FooterItem {
    fn new(key: &str, label: &str, action: Option<char>, theme: &theme::Theme) -> Self {
        Self {
            line: theme.shortcuts(&[(key, label)]),
            action,
        }
    }

    fn width(&self) -> u16 {
        self.line.width() as u16
    }
}

fn footer_width(items: &[FooterItem]) -> u16 {
    let item_widths: u16 = items.iter().map(FooterItem::width).sum();
    let gaps = items.len().saturating_sub(1) as u16;
    item_widths + gaps * FOOTER_GAP
}

struct StatusBar {
    status: Rect,
    items: Vec<(Rect, FooterItem)>,
}

#[derive(Default)]
pub(super) struct WorkspaceLayout {
    pub(super) projects: Rect,
    pub(super) files: Rect,
    pub(super) editor: Rect,
    pub(super) assistant: Rect,
    pub(super) preview: Rect,
    pub(super) diagnostics: Rect,
    pub(super) status: Rect,
}

impl WorkspaceLayout {
    #[cfg(test)]
    pub(super) fn new(area: Rect, show_projects: bool, focus: Focus) -> Self {
        Self::with_sizes(area, show_projects, focus, &PaneSizes::default())
    }

    pub(super) fn with_sizes(
        area: Rect,
        show_projects: bool,
        focus: Focus,
        sizes: &PaneSizes,
    ) -> Self {
        let [area, status] =
            Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(area);

        let body = area;
        let diagnostics = Rect::default();

        // A narrow terminal can still fit a vertical workspace. Keep chat visible and
        // use the upper pane for the editor, preview, or projects as focus changes.
        if area.width < MULTIPANE_WIDTH && body.height >= MULTIPANE_HEIGHT {
            let [upper, assistant] = Layout::vertical([
                editor_constraint(sizes, body.height),
                Constraint::Min(MIN_CHAT_HEIGHT),
            ])
            .areas(body);
            let mut layout = Self {
                assistant,
                diagnostics,
                status,
                ..Self::default()
            };
            match focus {
                Focus::Preview => layout.preview = upper,
                Focus::Projects => {
                    let [resumes, files] =
                        Layout::vertical([Constraint::Percentage(50), Constraint::Min(1)])
                            .areas(upper);
                    layout.projects = resumes;
                    layout.files = files;
                }
                Focus::Editor | Focus::Assistant => layout.editor = upper,
            }
            return layout;
        }

        if area.width < MULTIPANE_WIDTH || body.height < MULTIPANE_HEIGHT {
            let mut layout = Self {
                diagnostics,
                status,
                ..Self::default()
            };
            match focus {
                Focus::Editor => layout.editor = body,
                Focus::Assistant => layout.assistant = body,
                Focus::Projects => layout.projects = body,
                Focus::Preview => layout.preview = body,
            }
            return layout;
        }

        let visible_sidebar_width = sidebar_width(body.width, sizes);
        let visible_content_width = body.width - visible_sidebar_width;
        let preview_width = sizes
            .preview
            .unwrap_or_else(|| (u32::from(body.width) * u32::from(PREVIEW_PERCENT) / 100) as u16);
        let preview_width = preview_width.min(visible_content_width);

        // Saved widths describe the layout with the tree visible. Share its space
        // proportionally between the center column and PDF when it is hidden.
        let (sidebar_width, preview_width) = if show_projects {
            (visible_sidebar_width, preview_width)
        } else {
            (
                0,
                scale_pane_width(preview_width, visible_content_width, body.width),
            )
        };
        let preview_width =
            preview_width.clamp(MIN_PANE_WIDTH, body.width - sidebar_width - MIN_PANE_WIDTH);
        let [sidebar, center, preview] = Layout::horizontal([
            Constraint::Length(sidebar_width),
            Constraint::Min(MIN_PANE_WIDTH),
            Constraint::Length(preview_width),
        ])
        .areas(body);
        let [editor, assistant] = Layout::vertical([
            editor_constraint(sizes, center.height),
            Constraint::Min(MIN_CHAT_HEIGHT),
        ])
        .areas(center);
        let [projects, files] = Layout::vertical([
            Constraint::Percentage(EDITOR_PERCENT),
            Constraint::Min(MIN_CHAT_HEIGHT),
        ])
        .areas(sidebar);
        Self {
            projects,
            files,
            editor,
            assistant,
            preview,
            diagnostics,
            status,
        }
    }
}

// Retain the default ratio until resized, then clamp saved dimensions on terminal resize.
fn editor_constraint(sizes: &PaneSizes, height: u16) -> Constraint {
    match sizes.editor {
        Some(rows) => Constraint::Length(rows.clamp(MIN_EDITOR_HEIGHT, height - MIN_CHAT_HEIGHT)),
        None => Constraint::Percentage(EDITOR_PERCENT),
    }
}

pub(super) fn sidebar_width(workspace_width: u16, sizes: &PaneSizes) -> u16 {
    sizes
        .sidebar
        .unwrap_or(SIDEBAR_WIDTH)
        .clamp(MIN_PANE_WIDTH, workspace_width - 2 * MIN_PANE_WIDTH)
}

pub(super) fn scale_pane_width(width: u16, old_total: u16, new_total: u16) -> u16 {
    let scaled = u32::from(width) * u32::from(new_total);
    let rounded = (scaled + u32::from(old_total) / 2) / u32::from(old_total);
    rounded as u16
}
