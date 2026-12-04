use std::path::{Path, PathBuf};

use crate::login::{LoginDialog, LoginResult, MODEL_LOGIN_REQUIRED};
use anyhow::{Result, ensure};
use ratatui::{
    crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers},
    layout::Rect,
    style::Style,
};
use ratatui_textarea::{CursorMove, TextArea, WrapMode};
use texo::{
    auth::{Keychain, Profile, Provider, disconnect},
    resume_tools::{DocumentSummary, DocumentWorkspace},
    theme,
};

use crate::{
    assistant_job::{AssistantJob, ConversationMessage, MAX_CONTEXT_BYTES, request_context},
    file_permission_prompt::FilePermissionPrompt,
};

const SCROLL_LINES: usize = 3;
const CHAT_COMMANDS: [(&str, &str); 7] = [
    ("/settings", "Configure the resume folder"),
    ("/permissions", "Review or revoke remembered file access"),
    ("/login", "Connect or switch an assistant provider"),
    ("/model", "Choose a model for the current provider"),
    ("/new", "Start a new chat for this resume"),
    ("/context", "Show the current chat context"),
    (
        "/logout",
        "Disconnect Texo and remove the selected saved API key",
    ),
];

#[derive(Clone)]
pub struct ProposedEdit {
    pub source_before: String,
    pub source_after: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MessageKind {
    User,
    Reply,
    Notice,
    LocalNotice,
    Error,
    Cancelled,
}

#[derive(Clone)]
struct Message {
    kind: MessageKind,
    content: String,
    markdown: Option<chat_markdown::Markdown>,
}

impl Message {
    fn new(kind: MessageKind, content: String) -> Self {
        Self {
            kind,
            content,
            markdown: None,
        }
    }

    fn reply(content: String) -> Self {
        // Conversation history still sends the original provider text. The transcript
        // shares this rendered text across drawing, selecting, and copying.
        let markdown = chat_markdown::Markdown::parse(&content);

        Self {
            markdown: Some(markdown),
            ..Self::new(MessageKind::Reply, content)
        }
    }

    fn display_text(&self) -> &str {
        match &self.markdown {
            Some(markdown) => &markdown.text,
            None => &self.content,
        }
    }

    fn conversation_message(&self) -> Option<ConversationMessage> {
        let role = match self.kind {
            MessageKind::User => "user",
            MessageKind::Reply | MessageKind::Notice => "assistant",
            MessageKind::LocalNotice | MessageKind::Error | MessageKind::Cancelled => return None,
        };

        Some(ConversationMessage {
            role,
            content: self.content.clone(),
        })
    }
}

/// Carry only the creation turn into the new resume's chat.
pub struct CreatedReview {
    pub document: DocumentSummary,
    pub source_before: String,
    request: Option<Message>,
    response: Message,
}

pub struct Assistant {
    pub input: TextArea<'static>,
    messages: Vec<Message>,
    transcript: chat_transcript::Transcript,
    job: Option<AssistantJob>,
    permission: Option<FilePermissionPrompt>,
    source_snapshot: String,
    proposed_edit: Option<ProposedEdit>,
    compiled_draft: Option<texo::sandbox::CompiledDraft>,
    scroll_from_bottom: usize,
    login: Option<LoginDialog>,
    permissions_panel: Option<chat_permissions::PermissionsPanel>,
    command_selection: usize,
    profile: Profile,
}

impl Default for Assistant {
    fn default() -> Self {
        Self::new()
    }
}

impl Assistant {
    pub fn new() -> Self {
        Self {
            input: new_input(),
            messages: Vec::new(),
            transcript: chat_transcript::Transcript::default(),
            job: None,
            permission: None,
            source_snapshot: String::new(),
            proposed_edit: None,
            compiled_draft: None,
            scroll_from_bottom: 0,
            login: None,
            permissions_panel: None,
            command_selection: 0,
            profile: Profile::load().unwrap_or_else(|_| Profile::new(Provider::Disconnected)),
        }
    }

    pub fn has_chat(&self) -> bool {
        !self.messages.is_empty()
            || self
                .input
                .lines()
                .iter()
                .any(|line| !line.trim().is_empty())
    }

    pub fn clear_input(&mut self) {
        self.input = new_input();
    }

    pub fn login_open(&self) -> bool {
        self.login.is_some()
    }

    pub fn handle_login_event(&mut self, event: Event, area: Rect) {
        let Some(dialog) = self.login.as_mut() else {
            return;
        };
        match dialog.handle(event, area) {
            LoginResult::Cancelled => self.login = None,
            LoginResult::Connected(profile) => self.connected(profile),
            LoginResult::Pending => {}
        }
    }

    fn connected(&mut self, profile: Profile) {
        let model_changed = self
            .login
            .as_ref()
            .is_some_and(LoginDialog::is_model_selection);
        self.login = None;
        self.profile = profile.clone();
        if model_changed {
            self.notice(
                format!("Model selected: {}", profile.model),
                MessageKind::Notice,
            );
            return;
        }
        self.messages.clear();
        self.transcript.reset();
        let mode = if profile.provider == Provider::Codex {
            "Connected through the existing Codex login.".into()
        } else {
            format!(
                "{} selected · {}. Credentials will be checked on your next message.",
                profile.provider.label(),
                profile.model
            )
        };
        self.notice(mode, MessageKind::Notice);
    }

    fn notice(&mut self, text: String, kind: MessageKind) {
        self.messages.push(Message::new(kind, text));
        self.scroll_from_bottom = 0;
    }

    fn conversation(&self) -> Vec<ConversationMessage> {
        self.messages
            .iter()
            .filter_map(Message::conversation_message)
            .collect()
    }

    pub fn show_context(
        &mut self,
        resume: &str,
        source_kind: Option<&str>,
        source: &str,
        path: &Path,
    ) {
        let bytes = request_context(source, path, &self.conversation()).len();
        let mut lines = vec![format!("Resume: {resume}")];
        if let Some(source_kind) = source_kind {
            lines.push(format!("Source: {source_kind}"));
        }
        lines.push(format!("Context: {bytes} / {MAX_CONTEXT_BYTES} bytes"));

        self.clear_input();
        self.command_selection = 0;
        self.notice(lines.join("\n"), MessageKind::LocalNotice);
    }

    fn run_command(&mut self, command: &str) -> Result<()> {
        self.input = new_input();
        self.command_selection = 0;
        match command {
            "/new" => {
                self.messages.clear();
                self.transcript.reset();
                self.notice("New chat started.".into(), MessageKind::LocalNotice);
            }
            "/login" => self.login = Some(LoginDialog::new()),
            "/model" => {
                let dialog = Profile::load()
                    .and_then(|profile| LoginDialog::for_model(&profile))
                    .map_err(|_| anyhow::anyhow!(MODEL_LOGIN_REQUIRED))?;
                self.login = Some(dialog);
            }
            "/logout" => {
                let profile = Profile::load()?;
                let result = disconnect(&profile, &Keychain, None);
                self.profile = Profile::new(Provider::Disconnected);
                result?;
                self.messages.clear();
                self.transcript.reset();
                self.notice(
                    "Texo disconnected. External Codex sign-in and environment variables are unchanged.".into(),
                    MessageKind::Notice,
                );
            }
            _ => self.notice(
                "Unknown command. Type / to see available commands.".into(),
                MessageKind::Error,
            ),
        }
        Ok(())
    }

    fn command_matches(&self) -> Vec<(&'static str, &'static str)> {
        if self.input.lines().len() != 1 {
            return Vec::new();
        }
        let text = self.input.lines()[0].trim();
        if !text.starts_with('/') || text.contains(char::is_whitespace) {
            return Vec::new();
        }
        CHAT_COMMANDS
            .iter()
            .copied()
            .filter(|(name, _)| name.starts_with(text))
            .collect()
    }

    pub fn complete_command(&mut self, key: KeyEvent) -> bool {
        let choices = self.command_matches();
        if choices.is_empty()
            || key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return false;
        }
        self.command_selection = self.command_selection.min(choices.len() - 1);
        match key.code {
            KeyCode::Up => self.command_selection = self.command_selection.saturating_sub(1),
            KeyCode::Down => {
                self.command_selection = (self.command_selection + 1).min(choices.len() - 1)
            }
            KeyCode::Tab | KeyCode::Enter => {
                self.input = new_input();
                self.input.insert_str(choices[self.command_selection].0);
                // Enter continues to normal submission; Tab only fills the command.
                return key.code == KeyCode::Tab;
            }
            _ => return false,
        }
        true
    }

    pub fn is_running(&self) -> bool {
        self.job.is_some()
    }

    fn can_clear_draft(&self) -> bool {
        !self.is_running() && !self.input.is_empty() && !self.input.is_selecting()
    }

    pub fn clear_draft(&mut self) -> bool {
        if !self.can_clear_draft() {
            return false;
        }

        // Delete as one edit so the composer keeps its undo history and copied text.
        self.input.move_cursor(CursorMove::Jump(0, 0));
        self.input.start_selection();
        self.input.move_cursor(CursorMove::Bottom);
        self.input.move_cursor(CursorMove::End);
        self.input.delete_next_char();
        self.command_selection = 0;

        true
    }

    pub fn submit(
        &mut self,
        source: String,
        path: &Path,
        workspace: Option<Box<dyn DocumentWorkspace>>,
        settings_path: Option<PathBuf>,
    ) -> Result<()> {
        ensure!(
            !self.is_running(),
            "Wait for Texo or cancel the current request"
        );
        let prompt = self.input.lines().join("\n");
        ensure!(!prompt.trim().is_empty(), "Type a message first");

        if prompt.trim_start().starts_with('/') {
            if let Err(error) = self.run_command(prompt.trim()) {
                self.notice(error.to_string(), MessageKind::Error);
            }
            return Ok(());
        }

        let mut conversation = self.conversation();
        conversation.push(ConversationMessage {
            role: "user",
            content: prompt.clone(),
        });

        let job = AssistantJob::start(&source, path, &conversation, workspace, settings_path)?;

        self.messages.push(Message::new(MessageKind::User, prompt));
        self.input = new_input();
        self.source_snapshot = source;
        self.proposed_edit = None;
        self.compiled_draft = None;
        self.scroll_from_bottom = 0;
        self.job = Some(job);
        Ok(())
    }

    #[cfg(test)]
    pub fn pending_request(
        &mut self,
        source: String,
    ) -> std::sync::mpsc::Sender<crate::assistant_job::CompletedTask> {
        let (job, sender) = AssistantJob::pending();
        self.source_snapshot = source;
        self.job = Some(job);

        sender
    }

    #[cfg(test)]
    pub fn pending_file_request(
        &mut self,
        requests: crate::assistant_permission::PermissionRequests,
    ) -> std::sync::mpsc::Sender<crate::assistant_job::CompletedTask> {
        let (job, sender) = AssistantJob::pending_with_permissions(Some(requests));
        self.job = Some(job);

        sender
    }

    pub fn receive_permission(&mut self) {
        if self.permission.is_none() {
            self.permission = self
                .job
                .as_ref()
                .and_then(AssistantJob::poll_permission)
                .map(FilePermissionPrompt::new);
        }
    }

    pub fn permission_pending(&self) -> bool {
        self.permission.is_some()
    }

    pub fn handle_permission_event(&mut self, event: Event, chat: Rect) {
        let area = self.permission_area(chat);
        let decision = self
            .permission
            .as_mut()
            .and_then(|prompt| prompt.handle(event, area));
        if let Some(decision) = decision
            && let Some(prompt) = self.permission.take()
        {
            prompt.respond(decision);
        }
    }

    pub fn end_file_access(&mut self) {
        if let Some(job) = &mut self.job {
            job.end_file_access();
        }

        self.permission = None;
    }

    pub fn poll(&mut self) -> Option<Result<Option<CreatedReview>>> {
        if let Some(profile) = self.login.as_mut().and_then(LoginDialog::poll) {
            self.connected(profile);
        }

        let completed = self.job.as_ref()?.poll()?;
        self.job = None;
        self.permission = None;
        self.scroll_from_bottom = 0;

        let response = match completed.reply {
            Ok(reply) => {
                self.compiled_draft = completed.build;
                self.proposed_edit = reply.proposed_tex.map(|source_after| ProposedEdit {
                    source_before: self.source_snapshot.clone(),
                    source_after,
                });

                Message::reply(reply.reply)
            }
            Err(error) => {
                let message = Message::new(MessageKind::Error, format!("{error:#}"));

                if completed.created_for_review.is_none() {
                    self.messages.push(message);
                    return Some(Err(error));
                }

                message
            }
        };

        let review = completed.created_for_review.map(|document| CreatedReview {
            document,
            source_before: self.source_snapshot.clone(),
            request: self
                .messages
                .iter()
                .rev()
                .find(|message| message.kind == MessageKind::User)
                .cloned(),
            response: response.clone(),
        });

        self.messages.push(response);
        Some(Ok(review))
    }

    pub fn receive_creation_turn(&mut self, review: CreatedReview) {
        self.messages.extend(review.request);
        self.messages.push(review.response);
        self.scroll_from_bottom = 0;
    }

    /// Append the review outcome without rewriting the assistant's earlier summary.
    pub fn report_edit_result(&mut self, outcome: &str) {
        self.notice(outcome.to_owned(), MessageKind::Notice);
    }

    pub fn cancel(&mut self) {
        if self.job.take().is_some() {
            self.permission = None;
            self.messages.push(Message::new(
                MessageKind::Cancelled,
                "Request cancelled. You can send another message.".into(),
            ));
            self.scroll_from_bottom = 0;
        }
    }

    pub fn proposal(&self) -> Option<&ProposedEdit> {
        self.proposed_edit.as_ref()
    }

    pub fn take_compiled_draft(&mut self) -> Option<texo::sandbox::CompiledDraft> {
        self.compiled_draft.take()
    }

    pub fn take_proposal(&mut self) -> Option<ProposedEdit> {
        self.compiled_draft = None;
        self.proposed_edit.take()
    }

    pub fn scroll(&mut self, up: bool) {
        if up {
            self.scroll_from_bottom = self.scroll_from_bottom.saturating_add(SCROLL_LINES);
        } else {
            self.scroll_from_bottom = self.scroll_from_bottom.saturating_sub(SCROLL_LINES);
        }
    }
}

fn new_input() -> TextArea<'static> {
    let mut input = TextArea::default();
    input.set_wrap_mode(WrapMode::WordOrGlyph);
    input.set_style(theme::text().bg(theme::BUTTON));
    input.set_cursor_line_style(Style::default());
    input.set_placeholder_text("Ask Texo...");
    input.set_placeholder_style(theme::muted().bg(theme::BUTTON));
    input
}

#[path = "chat_markdown.rs"]
mod chat_markdown;

#[path = "chat_permissions.rs"]
mod chat_permissions;
#[path = "permission_mode_picker.rs"]
mod permission_mode_picker;

#[path = "chat_transcript.rs"]
mod chat_transcript;
pub(crate) use chat_transcript::TranscriptGesture;

#[path = "chat_view.rs"]
mod chat_view;

#[cfg(test)]
#[path = "assistant_tests.rs"]
mod tests;
