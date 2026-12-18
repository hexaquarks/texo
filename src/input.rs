use ratatui::{
    crossterm::event::{
        Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent,
        MouseEventKind,
    },
    layout::{Position, Rect},
};

use super::{
    App, Focus,
    workspace_view::{WorkspaceLayout, pane_content, preview_header},
};
use crate::{
    actions::Action,
    assistant::{Assistant, TranscriptGesture},
    keybindings::PrefixInput,
    projects::Projects,
};

fn is_chat_copy(key: KeyEvent) -> bool {
    match key.code {
        KeyCode::Char('c' | 'C') => [
            KeyModifiers::CONTROL,
            KeyModifiers::CONTROL | KeyModifiers::SHIFT,
            KeyModifiers::SUPER,
        ]
        .contains(&key.modifiers),
        KeyCode::Insert => key.modifiers == KeyModifiers::CONTROL,
        _ => false,
    }
}

impl App {
    pub(super) fn handle_event(&mut self, event: Event, area: Rect) -> bool {
        match &event {
            Event::Mouse(mouse) => {
                let position = Position::new(mouse.column, mouse.row);
                if mouse.kind == MouseEventKind::Moved {
                    self.hover = crate::hover::Hover::at(position);
                } else if matches!(mouse.kind, MouseEventKind::Drag(_))
                    || self.hover.position() != Some(position)
                {
                    self.hover = Default::default();
                }
            }
            Event::FocusLost | Event::Resize(_, _) => self.hover = Default::default(),
            _ => {}
        }

        let keyboard_event = matches!(event, Event::Key(_));
        let previous_focus = self.focus;
        let had_overlay = self.overlay_open() || self.session.assistant.login_open();

        // Escape must reach the editor so leaving insert mode can finish a repeatable edit.
        if matches!(&event, Event::FocusLost) {
            self.session.editor.cancel_pending_commands();
        }

        let quit = if self.quit_dialog.is_some() {
            self.handle_quit_dialog(event, area)
        } else if self.route_event(event, area) {
            self.request_quit()
        } else {
            false
        };

        if self.focus != previous_focus {
            self.workspace_expansion = None;
        }
        self.restore_hidden_column_pane();
        let has_overlay = self.overlay_open() || self.session.assistant.login_open();
        let regained_focus = self.focus != previous_focus || had_overlay;
        if keyboard_event && regained_focus && !has_overlay {
            match self.focus {
                Focus::Assistant => {
                    crate::terminal::move_to_input_end(&mut self.session.assistant.input)
                }
                Focus::Editor => self.session.editor.refocus_search(),
                _ => {}
            }
        }

        if self.focus != previous_focus || (has_overlay && !had_overlay) {
            self.session.editor.cancel_pending_commands();
        }

        if (previous_focus == Focus::Assistant && self.focus != Focus::Assistant)
            || (has_overlay && !had_overlay)
        {
            self.session.assistant.clear_chat_selection();
        }

        quit
    }

    fn route_event(&mut self, event: Event, area: Rect) -> bool {
        let continues_pointer_gesture = matches!(&event, Event::Mouse(mouse) if matches!(
            mouse.kind,
            MouseEventKind::Drag(MouseButton::Left) | MouseEventKind::Up(MouseButton::Left)
        ));
        if !continues_pointer_gesture {
            self.finish_pane_drag();
            self.session.preview.end_drag();
            self.session.proposed_preview.end_drag();
            self.session.editor.end_drag();
        }

        let continues_chat_drag = continues_pointer_gesture
            || matches!(&event, Event::Mouse(mouse) if matches!(
                mouse.kind, MouseEventKind::ScrollUp | MouseEventKind::ScrollDown
            ));
        if !continues_chat_drag
            && !matches!(&event, Event::Key(key) if key.kind == KeyEventKind::Release)
        {
            self.session.assistant.end_chat_drag();
        }

        // A motion report without a pressed button also ends an abandoned drag.
        // It must not cancel an armed keyboard prefix or reach control handlers.
        if matches!(&event, Event::Mouse(mouse) if mouse.kind == MouseEventKind::Moved) {
            return false;
        }

        if let Event::Key(key) = &event {
            if key.kind == KeyEventKind::Release {
                return false;
            }
            if self.is_quit_shortcut(*key) {
                return true;
            }
        }

        if self.save_conflict.is_some() {
            self.handle_save_conflict(event, area);
            return false;
        }

        if self.session.history.dialog.is_some() {
            self.handle_history_dialog(event, area);
            return false;
        }

        if self.shortcuts_open {
            self.handle_shortcut_help(event, area);
            return false;
        }

        if self.diagnostic_details_open() {
            self.handle_diagnostic_details(event, area);
            return false;
        }

        if self.label_dialog.is_some() {
            self.handle_label_event(event, area);
            return false;
        }

        if self.project_dialog.is_some() {
            self.handle_project_dialog(event, area);
            return false;
        }

        if self.settings.is_some() {
            self.handle_settings_event(event, area);
            return false;
        }

        if self.session.assistant.login_open() {
            let layout = self.workspace_layout(area);
            self.session
                .assistant
                .handle_login_event(event, pane_content(layout.assistant));
            return false;
        }
        if self.overlay_open() {
            return self.handle_overlay(event, area);
        }

        // A click cancels the prefix, but must use the footer layout that was on screen.
        let prefix_was_armed = self.prefix.armed;
        if let Event::Key(key) = event {
            match self.prefix.handle(key) {
                PrefixInput::Pending => {
                    self.session.editor.cancel_pending_commands();
                    return false;
                }
                PrefixInput::Action(code) => {
                    self.session.editor.cancel_pending_commands();
                    if code == KeyCode::Char('q') {
                        return true;
                    }

                    self.handle_prefix_action(code, area);
                    return false;
                }
                PrefixInput::Pass => {}
            }

            if !matches!(self.focus, Focus::Editor | Focus::Assistant)
                && key.code == KeyCode::Char('?')
                && !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
            {
                self.open_settings();
                return false;
            }
        } else if !matches!(event, Event::Resize(_, _)) {
            self.prefix.cancel();
        }

        if self.focus == Focus::Assistant && self.session.assistant.permission_pending() {
            match &event {
                Event::Key(key) => {
                    let control_navigation = key.modifiers == KeyModifiers::CONTROL
                        && matches!(key.code, KeyCode::Char('n' | 'p'));
                    if control_navigation
                        || !key
                            .modifiers
                            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                    {
                        let chat = pane_content(self.workspace_layout(area).assistant);
                        self.session.assistant.handle_permission_event(event, chat);
                        return false;
                    }
                }
                Event::Paste(_) => return false,
                _ => {}
            }
        }

        if !self.session.assistant.permission_pending()
            && self.route_permissions_panel(&event, area)
        {
            return false;
        }

        if self.session.history.view.is_some()
            && matches!(event, Event::Key(key) if key.code == KeyCode::Esc)
        {
            self.return_to_working_copy();
            return false;
        }

        match event {
            Event::Key(key)
                if self.focus == Focus::Preview
                    && !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                    && matches!(key.code, KeyCode::Char('+' | '=' | '-' | '0')) =>
            {
                let body = self.inline_preview_area(self.preview_area(area));
                if key.code == KeyCode::Char('0') {
                    self.active_preview().reset_zoom(body);
                } else {
                    let center = Position::new(body.x + body.width / 2, body.y + body.height / 2);
                    self.active_preview()
                        .zoom_at(key.code != KeyCode::Char('-'), body, center);
                }
            }
            Event::Key(key) if key.kind != KeyEventKind::Release => return self.handle_key(key),
            Event::Paste(text) => {
                // Some terminals send carriage returns for pasted line breaks.
                let text = text.replace("\r\n", "\n").replace('\r', "\n");

                if self.focus == Focus::Assistant {
                    self.session.assistant.clear_transcript_selection();
                    self.session.assistant.input.insert_str(text);
                } else if self.focus == Focus::Editor
                    && self.session.proposal_review.is_none()
                    && self.session.history.view.is_none()
                    && !self.session.empty_workspace
                {
                    self.session.editor.paste_text(&text);
                }
            }
            Event::Mouse(mouse) => self.handle_mouse(mouse, area, prefix_was_armed),
            _ => {}
        }
        false
    }

    fn route_permissions_panel(&mut self, event: &Event, area: Rect) -> bool {
        if !self.session.assistant.permissions_panel_open() {
            return false;
        }
        match event {
            Event::Mouse(_) => {}
            Event::Key(_) | Event::Paste(_) if self.focus == Focus::Assistant => {}
            _ => return false,
        }

        let layout = self.workspace_layout(area);
        let chat_area = pane_content(layout.assistant);
        if self
            .session
            .assistant
            .handle_permissions_panel(event, chat_area)
        {
            if matches!(event, Event::Mouse(mouse) if mouse.kind == MouseEventKind::Down(MouseButton::Left))
            {
                self.focus = Focus::Assistant;
            }
            return true;
        }
        false
    }

    fn open_link(&mut self, uri: &str, kind: &str) {
        #[cfg(not(test))]
        if open::that_detached(uri).is_err() {
            self.session.status = format!("Could not open {kind} link.");
        }

        #[cfg(test)]
        {
            self.session.status = format!("Opened {kind} link: {uri}");
        }
    }

    fn handle_mouse(&mut self, mouse: MouseEvent, area: Rect, prefix_was_armed: bool) {
        if self.handle_pane_drag(mouse, area) {
            return;
        }

        if self.session.assistant.permission_pending() {
            let chat = pane_content(self.workspace_layout(area).assistant);
            let position = Position::new(mouse.column, mouse.row);
            if self
                .session
                .assistant
                .permission_area(chat)
                .contains(position)
            {
                if mouse.kind == MouseEventKind::Down(MouseButton::Left) {
                    self.focus = Focus::Assistant;
                }
                self.session
                    .assistant
                    .handle_permission_event(Event::Mouse(mouse), chat);
                return;
            }
        }

        if self.focus == Focus::Assistant {
            if self.session.assistant.drag_input_selection(mouse) {
                return;
            }

            match self.session.assistant.drag_transcript_selection(mouse) {
                TranscriptGesture::Ignored => {}
                TranscriptGesture::Selection => return,
                TranscriptGesture::OpenLink(url) => {
                    self.open_link(url.as_str(), "chat");
                    return;
                }
            }
        }

        if self.history_mouse(mouse, area) {
            return;
        }

        let layout = self.workspace_layout(area);
        let position = Position::new(mouse.column, mouse.row);
        if self.focus == Focus::Preview && mouse.kind == MouseEventKind::Drag(MouseButton::Left) {
            self.active_preview().drag_to(position);
            return;
        }

        if mouse.kind == MouseEventKind::Up(MouseButton::Left) {
            let body = self.inline_preview_area(layout.preview);
            let uri = self.active_preview().release_link(body, position);
            if let Some(uri) = uri {
                self.open_link(&uri, "PDF");
            }

            self.session.preview.end_drag();
            self.session.proposed_preview.end_drag();
        }

        if self.focus == Focus::Editor
            && self.session.editor.is_dragging()
            && self.session.proposal_review.is_none()
            && matches!(
                mouse.kind,
                MouseEventKind::Drag(MouseButton::Left) | MouseEventKind::Up(MouseButton::Left)
            )
        {
            self.session
                .editor
                .handle_mouse(self.editor_text_area(&layout), mouse);
            return;
        }

        if mouse.kind == MouseEventKind::Down(MouseButton::Left) {
            if let Some(action) = self.footer_action(&layout, position, prefix_was_armed) {
                self.session.editor.cancel_pending_commands();
                self.handle_prefix_action(KeyCode::Char(action), area);
                return;
            }

            let [compile, export] = self.pdf_toolbar_buttons(layout.preview);
            if compile.contains(position) {
                self.focus = Focus::Preview;
                self.handle_prefix_action(KeyCode::Char('b'), area);
                return;
            }

            if export.contains(position) {
                self.focus = Focus::Preview;
                self.open_export();
                return;
            }

            if self.external_pdf_button(layout.preview).contains(position) {
                self.focus = Focus::Preview;
                self.open_pdf_externally();
                return;
            }

            if layout.diagnostics.contains(position) && self.session.build_diagnostics.is_some() {
                if let Some((_, key, _)) = self
                    .problem_action_areas(layout.diagnostics)
                    .into_iter()
                    .find(|(rect, _, _)| rect.contains(position))
                {
                    self.handle_prefix_action(KeyCode::Char(key), area);
                } else {
                    self.go_to_problem();
                }
                return;
            }

            if self
                .editor_maximize_button(self.editor_text_area(&layout))
                .contains(position)
            {
                self.focus = Focus::Editor;
                self.toggle_column_expansion();
                return;
            }

            let chat_body = pane_content(layout.assistant);
            if self.session.proposal_review.is_none()
                && Assistant::maximize_button(
                    chat_body,
                    self.pane_is_expanded(Focus::Assistant),
                    &self.prefix.label(),
                )
                .contains(position)
            {
                self.focus = Focus::Assistant;
                self.toggle_column_expansion();
                return;
            }

            if self.handle_review_click(position, &layout) {
                return;
            }

            if self
                .projects
                .manage_button(layout.projects)
                .contains(position)
            {
                self.open_resume_menu();
            } else if Projects::new_button(layout.projects).contains(position) {
                self.open_project_dialog(Action::NewResume);
            } else if layout.projects.contains(position) {
                self.focus = Focus::Projects;
                if self.projects.select_at(layout.projects, mouse.row) {
                    self.activate_projects();
                }
            } else if layout.assistant.contains(position) {
                self.focus = Focus::Assistant;
                self.session.assistant.begin_transcript_selection(
                    position,
                    mouse.modifiers.contains(KeyModifiers::SHIFT),
                );
                self.session.assistant.click(
                    pane_content(layout.assistant),
                    mouse.column,
                    mouse.row,
                );
            } else if layout.preview.contains(position) {
                self.focus = Focus::Preview;
                let body = self.inline_preview_area(layout.preview);
                self.active_preview().begin_drag(body, position);
            } else if layout.editor.contains(position) {
                self.focus = Focus::Editor;
                if self.session.proposal_review.is_none() && !self.session.empty_workspace {
                    self.session
                        .editor
                        .handle_mouse(self.editor_text_area(&layout), mouse);
                }
            }
        } else if layout.editor.contains(position) {
            if let Some(review) = &mut self.session.proposal_review {
                match mouse.kind {
                    MouseEventKind::ScrollUp => review.scroll(true),
                    MouseEventKind::ScrollDown => review.scroll(false),
                    _ => {}
                }
            } else if self.focus == Focus::Editor && !self.session.empty_workspace {
                self.session
                    .editor
                    .handle_mouse(self.editor_text_area(&layout), mouse);
            }
        } else if layout.assistant.contains(position) {
            match mouse.kind {
                MouseEventKind::ScrollDown => self.session.assistant.scroll(false),
                MouseEventKind::ScrollUp => self.session.assistant.scroll(true),
                _ => {}
            }
        } else if layout.preview.contains(position) {
            let body = self.inline_preview_area(layout.preview);
            match mouse.kind {
                MouseEventKind::ScrollUp | MouseEventKind::ScrollDown
                    if mouse.modifiers.contains(KeyModifiers::CONTROL) =>
                {
                    self.active_preview().zoom_from_wheel(
                        mouse.kind == MouseEventKind::ScrollUp,
                        body,
                        position,
                    );
                }
                MouseEventKind::ScrollDown => self.active_preview().scroll(false),
                MouseEventKind::ScrollUp => self.active_preview().scroll(true),
                MouseEventKind::ScrollLeft => self.active_preview().pan_horizontal(true),
                MouseEventKind::ScrollRight => self.active_preview().pan_horizontal(false),
                _ => {}
            }
        } else if layout.projects.contains(position)
            && matches!(
                mouse.kind,
                MouseEventKind::ScrollDown | MouseEventKind::ScrollUp
            )
        {
            self.focus = Focus::Projects;
            self.projects.history_focused = false;
            self.projects
                .move_selection(mouse.kind == MouseEventKind::ScrollDown);
            self.activate_projects();
        }
    }

    pub(super) fn handle_prefix_action(&mut self, code: KeyCode, area: Rect) {
        if self.session.history.view.is_some() {
            match code {
                KeyCode::Char('b') => {
                    self.build_history_preview();
                    return;
                }
                KeyCode::Char('w' | 'a' | 'm' | 'd' | 'G' | 'F' | 'R') => {
                    self.session.status =
                        "Return to Working copy before saving or changing it.".into();
                    return;
                }
                _ => {}
            }
        }
        match code {
            KeyCode::Char(character @ ('h' | 'j' | 'k' | 'l')) => {
                self.select_directional_pane(character, area);
            }
            KeyCode::Char(character @ ('H' | 'J' | 'K' | 'L')) => {
                self.resize_directional_pane(character, area);
            }
            KeyCode::Char('z') => self.toggle_workspace_expansion(),
            KeyCode::Char('u') => {
                self.toggle_column_expansion();
            }
            KeyCode::Char('n') => self.open_project_dialog(Action::NewResume),
            KeyCode::Char('i') => self.open_project_dialog(Action::ImportResume),
            KeyCode::Char('r') => {
                self.projects_visible = true;
                self.focus = Focus::Projects;
                self.projects.history_focused = false;
            }
            KeyCode::Char('y') => self.open_history(),
            KeyCode::Char('b') => self.start_render(),
            KeyCode::Char('f') => self.format_current_latex(),
            KeyCode::Char('e') => self.open_export(),
            KeyCode::Char('o') => self.open_pdf_externally(),
            KeyCode::Char('p') => self.focus = Focus::Preview,
            KeyCode::Char('v') => self.refresh_projects(),
            KeyCode::Char('w') => {
                self.handle_control_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL))
            }
            KeyCode::Char('t') => self.toggle_treeview(),
            KeyCode::Char('D') if self.session.build_diagnostics.is_some() => {
                self.toggle_problem_summary()
            }
            KeyCode::Char('G') if self.session.diagnostics.is_some() => self.go_to_problem(),
            KeyCode::Char('F') if self.session.diagnostics.is_some() => self.explain_problem(),
            KeyCode::Char('R') if self.session.diagnostics.is_some() => self.recover_resource(),
            KeyCode::Char('E') if self.session.diagnostics.is_some() => {
                self.session.details_open = true;
                self.session.diagnostic_scroll = 0;
            }
            KeyCode::Char(character @ ('[' | ']')) if self.session.build_diagnostics.is_some() => {
                self.select_problem(character == ']');
            }
            KeyCode::Char('a') => self.apply_proposal(),
            KeyCode::Char('m') => self.modify_proposal(),
            KeyCode::Char('d') if self.session.proposal_review.is_some() => self.discard_proposal(),
            KeyCode::Char('c') => {
                self.focus = match self.focus {
                    Focus::Editor => Focus::Assistant,
                    Focus::Assistant => Focus::Preview,
                    Focus::Preview if self.projects_visible => Focus::Projects,
                    Focus::Preview | Focus::Projects => Focus::Editor,
                };
            }
            KeyCode::Char('s') => self.open_settings(),
            KeyCode::Char('?') => {
                self.shortcuts_open = true;
                self.shortcut_query.clear();
                self.shortcut_searching = false;
                self.shortcut_scroll = 0;
            }
            _ => {}
        }
    }

    fn format_current_latex(&mut self) {
        if self.focus != Focus::Editor {
            return;
        }
        if self.session.history.view.is_some() {
            self.session.status = "Return to Working copy before formatting.".into();
            return;
        }
        if self.session.proposal_review.is_some() {
            self.session.status = "Finish the review before formatting.".into();
            return;
        }
        if !self.editor_has_focus() {
            return;
        }

        self.session.status = match self.session.editor.format_latex() {
            Ok(true) => "Formatted LaTeX.".into(),
            Ok(false) => "LaTeX is already formatted.".into(),
            Err(error) => {
                // The formatter can unwind. Redraw in case the panic hook wrote to the terminal.
                self.repaint_terminal = true;
                error.to_string()
            }
        };
    }

    pub(super) fn handle_review_click(
        &mut self,
        position: Position,
        layout: &WorkspaceLayout,
    ) -> bool {
        if self.session.history.view.is_some() || self.session.proposal_review.is_none() {
            return false;
        }

        let buttons = if self.session.assistant.login_open() {
            [Rect::default(); 3]
        } else {
            self.review_buttons(pane_content(layout.assistant))
        };
        if let Some(index) = buttons.iter().position(|button| button.contains(position)) {
            match index {
                0 => self.apply_proposal(),
                1 => self.modify_proposal(),
                _ => self.discard_proposal(),
            }
            return true;
        }

        let [_, current, proposed] = preview_header(pane_content(layout.preview));
        if current.contains(position) || proposed.contains(position) {
            self.session.show_proposed = proposed.contains(position);
            self.focus = Focus::Preview;
            return true;
        }

        false
    }

    fn is_quit_shortcut(&self, key: KeyEvent) -> bool {
        if !key.modifiers.contains(KeyModifiers::CONTROL) {
            return false;
        }

        key.code == KeyCode::Char('q')
            || (key.code == KeyCode::Char('c')
                && matches!(self.focus, Focus::Projects | Focus::Preview)
                && !self.overlay_open()
                && !self.session.assistant.login_open())
    }

    pub(super) fn handle_key(&mut self, key: KeyEvent) -> bool {
        if key.kind == KeyEventKind::Release {
            return false;
        }
        if key.modifiers.is_empty()
            && key.code == KeyCode::Char('q')
            && matches!(self.focus, Focus::Projects | Focus::Preview)
        {
            return true;
        }

        if self.is_quit_shortcut(key) {
            return true;
        }

        if self.session.history.view.is_some() && self.focus == Focus::Editor {
            self.handle_historical_source_key(key);
            return false;
        }
        if self.focus == Focus::Projects && self.projects.history_focused {
            self.handle_history_key(key);
            return false;
        }

        if let Some(review) = &mut self.session.proposal_review {
            match key.code {
                KeyCode::Char('[') if self.focus == Focus::Preview => {
                    self.session.show_proposed = false;
                    return false;
                }
                KeyCode::Char(']') if self.focus == Focus::Preview => {
                    self.session.show_proposed = true;
                    return false;
                }
                _ => {}
            }

            if self.focus == Focus::Editor && key.modifiers.is_empty() {
                match key.code {
                    KeyCode::Up | KeyCode::PageUp => review.scroll(true),
                    KeyCode::Down | KeyCode::PageDown => review.scroll(false),
                    KeyCode::Left => review.scroll_horizontal(true),
                    KeyCode::Right => review.scroll_horizontal(false),
                    _ => {}
                }

                if matches!(
                    key.code,
                    KeyCode::Up
                        | KeyCode::Down
                        | KeyCode::Left
                        | KeyCode::Right
                        | KeyCode::PageUp
                        | KeyCode::PageDown
                ) {
                    return false;
                }
            }
        }

        if self.focus == Focus::Editor
            && !(key.modifiers == KeyModifiers::CONTROL && key.code == KeyCode::Char('s'))
        {
            if self.session.proposal_review.is_none() && !self.session.empty_workspace {
                self.session.editor.handle_key(key);
            }

            self.restore_hidden_column_pane();
            return false;
        }

        if self.focus == Focus::Assistant {
            if is_chat_copy(key) {
                if key.kind != KeyEventKind::Press || self.session.assistant.copy_chat_selection() {
                    return false;
                }

                // Only plain Ctrl+C doubles as Clear draft.
                if key.modifiers != KeyModifiers::CONTROL || key.code != KeyCode::Char('c') {
                    return false;
                }
            }

            if !matches!(key.code, KeyCode::PageUp | KeyCode::PageDown) {
                self.session.assistant.clear_transcript_selection();
            }
            if self.session.assistant.select_input(key)
                || self.session.assistant.complete_command(key)
            {
                return false;
            }
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            self.handle_control_key(key);
        } else if key.modifiers.contains(KeyModifiers::ALT) {
            self.handle_alt_key(key);
        } else {
            self.handle_navigation_key(key);
        }
        self.restore_hidden_column_pane();

        false
    }

    pub(super) fn handle_control_key(&mut self, key: KeyEvent) {
        if self.session.history.view.is_some() && matches!(key.code, KeyCode::Char('s' | 'b' | 'e'))
        {
            if key.code == KeyCode::Char('b') {
                self.build_history_preview();
            } else {
                self.session.status = "Return to Working copy before saving or exporting.".into();
            }
            return;
        }

        match key.code {
            KeyCode::Char('c')
                if self.focus == Focus::Assistant
                    && key.modifiers == KeyModifiers::CONTROL
                    && key.kind == KeyEventKind::Press =>
            {
                if !self.session.assistant.clear_draft() {
                    self.session.assistant.input.input(key);
                }
            }
            KeyCode::Char('j') => {
                if self.focus == Focus::Assistant {
                    if !self.session.assistant.permission_pending() {
                        self.session.assistant.input.insert_newline();
                    }
                } else {
                    self.focus = Focus::Assistant;
                }
            }
            KeyCode::Char('b') => self.start_render(),
            KeyCode::Char('e') => self.open_export(),
            KeyCode::Char('t') => self.toggle_treeview(),
            KeyCode::Char('s') if self.session.empty_workspace => {
                self.open_project_dialog(Action::NewResume)
            }
            KeyCode::Char('s')
                if self
                    .projects
                    .project_for(&self.session.editor.path)
                    .is_some()
                    && !self.session.editor.path.exists() =>
            {
                self.open_project_dialog(Action::RecoverSource)
            }
            KeyCode::Char('s') => self.save_working_copy(),
            _ if self.focus == Focus::Assistant => {
                self.session.assistant.input.input(key);
            }
            _ => {}
        }
    }

    fn save_working_copy(&mut self) {
        let editor = &mut self.session.editor;
        let mut formatting_notice = None;
        let candidate = if self.session.proposal_review.is_none() {
            match editor.formatted_source() {
                Ok(candidate) => candidate,
                Err(error) => {
                    // A caught formatter panic may have written to the terminal.
                    self.repaint_terminal = true;
                    formatting_notice = Some(format!("Saved. Formatting skipped. {error}"));
                    None
                }
            }
        } else {
            None
        };

        let saved = match candidate {
            Some(source) => editor.save_formatted_source(source),
            None => editor.save(),
        };
        let warning = match saved {
            Ok(warning) => warning,
            Err(error) => {
                self.handle_save_error(error);
                return;
            }
        };

        self.session.status = match (formatting_notice, warning) {
            (Some(notice), Some(warning)) => format!("{notice} {warning}"),
            (Some(notice), None) | (None, Some(notice)) => notice,
            (None, None) => {
                let filename = editor
                    .path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy();
                format!("{filename} · Saved")
            }
        };

        self.refresh_projects();
        self.refresh_history();
        self.projects.select_path(&self.session.editor.path);
    }

    pub(super) fn handle_alt_key(&mut self, key: KeyEvent) {
        if self.focus == Focus::Assistant && key.code == KeyCode::Enter {
            self.session.assistant.input.insert_newline();
            return;
        }
        if self.focus != Focus::Preview {
            return;
        }

        let result = match key.code {
            KeyCode::Left => self.active_preview().previous_page(),
            KeyCode::Right => self.active_preview().next_page(),
            KeyCode::Up => {
                self.active_preview().scroll(true);
                Ok(())
            }
            KeyCode::Down => {
                self.active_preview().scroll(false);
                Ok(())
            }
            _ => Ok(()),
        };
        if let Err(error) = result {
            self.report_error(error);
        }
    }

    pub(super) fn handle_navigation_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Left if self.focus == Focus::Preview => {
                self.active_preview().pan_horizontal(true)
            }
            KeyCode::Right if self.focus == Focus::Preview => {
                self.active_preview().pan_horizontal(false)
            }
            KeyCode::Esc
                if self.focus == Focus::Assistant && self.session.assistant.is_running() =>
            {
                self.session.assistant.cancel()
            }
            KeyCode::Enter if self.focus == Focus::Assistant => self.send_message(),
            KeyCode::PageUp if self.focus == Focus::Assistant => {
                self.session.assistant.scroll(true)
            }
            KeyCode::PageDown if self.focus == Focus::Assistant => {
                self.session.assistant.scroll(false)
            }
            _ if self.focus == Focus::Assistant => {
                self.session.assistant.input.input(key);
            }
            _ if self.focus == Focus::Projects => self.handle_projects_key(key),
            _ => {}
        }
    }

    pub(super) fn handle_projects_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('m') if !self.projects.history_focused => self.open_resume_menu(),
            KeyCode::Char('l') if !self.projects.history_focused => self.open_label_dialog(),
            KeyCode::Tab => self.open_history(),
            KeyCode::Up | KeyCode::Char('k') => {
                self.projects.move_selection(false);
                self.activate_projects();
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.projects.move_selection(true);
                self.activate_projects();
            }
            KeyCode::Enter => self.activate_projects(),
            _ => {}
        }
    }
}
