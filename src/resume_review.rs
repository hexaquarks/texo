use std::sync::{Arc, atomic::Ordering};

use texo::{preview::Preview, resume_tools::DocumentWorkspace};

use super::{App, Focus};
use crate::{
    assistant::ProposedEdit,
    proposal::ProposalReview,
    render_job::RenderJob,
    resume_documents::{OpenDocument, WorkspaceDocuments},
};

impl App {
    pub(super) fn send_message(&mut self) {
        let input = self.session.assistant.input.lines().join("\n");
        let command = input.trim();
        if command == "/permissions" {
            self.session
                .assistant
                .open_permissions_panel(&self.settings_path);
            return;
        }

        if command == "/context" {
            self.show_chat_context();
            return;
        }

        if self.session.history.view.is_some() && command != "/new" {
            self.session.status = "Return to Working copy to ask AI for changes.".into();
            return;
        }
        if command == "/settings" {
            self.session.assistant.clear_input();
            self.open_settings();
            return;
        }

        let workspace: Option<Box<dyn DocumentWorkspace>> =
            if command.is_empty() || command.starts_with('/') {
                None
            } else {
                match self.assistant_workspace() {
                    Ok(workspace) => Some(Box::new(workspace)),
                    Err(error) => {
                        self.session.status = error.to_string();
                        return;
                    }
                }
            };

        let source = self.assistant_source();
        match self.session.assistant.submit(
            source,
            &self.session.editor.path,
            workspace,
            Some(self.settings_path.clone()),
        ) {
            Ok(()) => self.session.status.clear(),
            Err(error) => self.session.status = error.to_string(),
        }
    }

    fn show_chat_context(&mut self) {
        let source = self.assistant_source();
        let path = &self.session.editor.path;
        let filename = path.file_name().unwrap_or_default().to_string_lossy();
        let (resume, source_kind) = if self.session.empty_workspace {
            ("None", None)
        } else {
            let name = self
                .projects
                .project_for(path)
                .map(|project| project.manifest.name.as_str())
                .unwrap_or(&filename);
            let source_kind = if self.session.proposal_review.is_some() {
                "Pending proposal"
            } else {
                "Working copy"
            };

            (name, Some(source_kind))
        };

        self.session
            .assistant
            .show_context(resume, source_kind, &source, path);
        self.session.status.clear();
    }

    pub(super) fn assistant_workspace(&self) -> anyhow::Result<WorkspaceDocuments> {
        let editor = &self.session.editor;
        let current = (!self.session.empty_workspace).then(|| OpenDocument {
            path: editor.path.clone(),
            project_id: self
                .projects
                .project_for(&editor.path)
                .map(|project| project.manifest.id),
            source: editor.source(),
            has_pending_proposal: self.session.proposal_review.is_some(),
        });
        WorkspaceDocuments::new(
            self.projects.root(),
            &self.canonical_workspace_root,
            current,
            Arc::clone(&self.assistant_documents_changed),
        )
    }

    pub(super) fn assistant_source(&self) -> String {
        if self.session.empty_workspace {
            return String::new();
        }

        self.session
            .proposal_review
            .as_ref()
            .map(|review| review.edit.source_after.clone())
            .unwrap_or_else(|| self.session.editor.source())
    }

    pub(super) fn receive_assistant(&mut self) {
        if self
            .assistant_documents_changed
            .swap(false, Ordering::Acquire)
        {
            self.refresh_projects();
        }

        self.session.assistant.receive_permission();

        if let Some(result) = self.session.assistant.poll() {
            match result {
                Ok(_) if self.session.assistant.proposal().is_some() => {
                    let mut edit = self.session.assistant.proposal().cloned().unwrap();

                    // Refinements use the pending draft as context, but review against the original.
                    if let Some(review) = &self.session.proposal_review {
                        edit.source_before = review.edit.source_before.clone();
                    }

                    self.stage_proposal(edit);
                }
                Ok(Some(review)) => self.session.pending_created_review = Some(review),
                Ok(None) => {
                    self.session.status = "Assistant replied without changing the document.".into()
                }
                Err(_) => {
                    self.session.status = "Assistant failed. See its message for details.".into()
                }
            }
        }

        if !self.overlay_open()
            && !self.session.assistant.login_open()
            && let Some(review) = self.session.pending_created_review.take()
        {
            self.review_created_resume(review);
        }
    }

    fn review_created_resume(&mut self, review: crate::assistant::CreatedReview) {
        let created = &review.document;
        let editor_changed = !self.session.empty_workspace
            && (self.session.editor.is_modified()
                || self.session.editor.source() != review.source_before);

        if editor_changed
            || self.session.proposal_review.is_some()
            || self.session.history.view.is_some()
        {
            self.session.status = format!("Saved {}. Kept your current view open.", created.name);
            return;
        }

        let entrypoint = self
            .assistant_workspace()
            .and_then(|workspace| workspace.review_entrypoint(&created.id));

        let path = match entrypoint {
            Ok(relative) => self.projects.root().join(relative),
            Err(error) => {
                self.session.status =
                    format!("Saved {}. Could not open preview: {error}", created.name);
                return;
            }
        };

        self.open_document(path.clone());
        if self.session.editor.path == path {
            self.session.assistant.receive_creation_turn(review);
            self.session.review_created_build = self.session.job.is_some();
        }
    }

    pub(super) fn stage_proposal(&mut self, edit: ProposedEdit) {
        if edit.source_before != self.session.editor.source() {
            self.session.status = "Proposal is stale: your newer text is preserved.".into();
            self.session.assistant.take_proposal();
            return;
        }

        if edit.source_before == edit.source_after {
            self.discard_proposal();
            self.session.status = "No changes proposed.".into();
            return;
        }

        if self.session.proposal_review.is_none()
            && self.session.rendered_source.as_deref() != Some(edit.source_before.as_str())
        {
            self.session.job = None;
            self.start_render();
        }

        self.restore_workspace_panes();
        self.session.editor.cancel_pending_commands();
        self.session.proposal_review = Some(ProposalReview::new(&edit));
        let build = self.session.assistant.take_compiled_draft();
        self.session.assistant.take_proposal();
        self.session.status.clear();
        self.render_proposal(build);
    }

    pub(super) fn start_proposed_render(&mut self) {
        self.render_proposal(None);
    }

    pub(super) fn render_proposal(&mut self, build: Option<texo::sandbox::CompiledDraft>) {
        self.session.proposed_job = None;
        self.session.proposed_build = None;
        self.session.proposed_preview.clear();
        self.session.proposed_render_failed = false;
        self.clear_diagnostics();
        self.session.show_proposed = true;

        let Some(review) = &self.session.proposal_review else {
            return;
        };

        let source = review.edit.source_after.clone();
        let job = match build {
            Some(build) => RenderJob::compiled(source, build),
            None => RenderJob::draft(source, self.session.editor.path.clone()),
        };

        match job {
            Ok(job) => {
                self.session.proposed_preview.begin_loading();
                self.session.proposed_job = Some(job);
            }
            Err(error) => self.report_build_error(error, true),
        }
    }

    pub(super) fn receive_proposed_render(&mut self) {
        let Some(result) = self.session.proposed_job.as_ref().and_then(RenderJob::poll) else {
            return;
        };

        self.session.proposed_job = None;

        match result {
            Ok(document) => {
                if let Err(error) = self.session.proposed_preview.set_pages(document.pages) {
                    self.report_build_error(error, true);
                    return;
                }

                self.session.proposed_build = document.build;
                self.session.show_proposed = true;
            }
            Err(error) => self.report_build_error(error, true),
        }
    }

    pub(super) fn apply_proposal(&mut self) {
        if self.session.history.view.is_some() {
            self.session.status = "Return to Working copy to review AI changes.".into();
            return;
        }
        self.restore_workspace_panes();

        let Some(review) = &self.session.proposal_review else {
            return;
        };

        if self.session.assistant.is_running() || self.session.proposed_job.is_some() {
            self.session.status = "Wait for the proposed version to finish.".into();
            return;
        }

        if review.edit.source_before != self.session.editor.source() {
            self.session.status =
                "Proposal is stale: discard it to preserve your newer text.".into();
            return;
        }

        let Some(build) = &self.session.proposed_build else {
            self.session.status = format!(
                "The proposal must build successfully before accepting. {} b retries.",
                self.prefix.label()
            );
            return;
        };

        // The project can move while the user reviews the rendered draft.
        if let Err(error) = self.assistant_workspace() {
            self.report_error(error);
            return;
        }

        let edit = review.edit.clone();

        // Stop an older current build before publishing the accepted PDF.
        self.session.job = None;
        let pdf_path = match texo::compiler::publish_pdf(&build.pdf_path, &self.session.editor.path)
        {
            Ok(path) => path,
            Err(error) => {
                self.report_error(error);
                return;
            }
        };

        self.apply_edit(&edit);
        std::mem::swap(
            &mut self.session.preview,
            &mut self.session.proposed_preview,
        );
        self.session.rendered_source = Some(edit.source_after);
        self.session.rendered_pdf = Some(pdf_path);
        self.session.render_failed = false;
        self.clear_proposal();
        self.session.status = format!(
            "Accepted · PDF updated · {} w to save TeX",
            self.prefix.label()
        );
        self.session
            .assistant
            .report_edit_result("Changes accepted. PDF updated.");
    }

    pub(super) fn modify_proposal(&mut self) {
        if self.session.history.view.is_some() {
            self.session.status = "Return to Working copy to review AI changes.".into();
            return;
        }
        self.restore_workspace_panes();

        if self.session.proposal_review.is_some() {
            self.focus = Focus::Assistant;
            self.session.status =
                "Describe your revisions in chat; the pending draft will be used.".into();
            self.session.assistant.report_edit_result(
                "Ready to revise. Tell me what to change in the proposed draft.",
            );
        }
    }

    pub(super) fn discard_proposal(&mut self) {
        self.restore_workspace_panes();

        self.session.assistant.cancel();
        self.session.assistant.take_proposal();
        self.clear_proposal();
        self.session.status = "Proposal discarded. Original text and preview preserved.".into();
        self.session
            .assistant
            .report_edit_result("Proposal discarded; no changes accepted.");
    }

    pub(super) fn clear_proposal(&mut self) {
        self.session.proposed_job = None;
        self.session.proposed_build = None;
        self.session.proposed_preview.clear();
        self.session.proposal_review = None;
        self.clear_diagnostics();
        self.session.show_proposed = false;
    }

    pub(super) fn active_preview(&mut self) -> &mut Preview {
        if let Some(view) = &mut self.session.history.view {
            return &mut view.preview;
        }
        if self.session.show_proposed && self.session.proposal_review.is_some() {
            &mut self.session.proposed_preview
        } else {
            &mut self.session.preview
        }
    }

    pub(super) fn apply_edit(&mut self, proposal: &ProposedEdit) -> bool {
        if proposal.source_before != self.session.editor.source() {
            self.session.status =
                "Edit not applied: the document changed during the request. Ask Texo again.".into();
            self.session.assistant.report_edit_result(
                "Not applied: you changed the editor while I was responding. Your newer text is preserved.",
            );
            return false;
        }

        if self.session.editor.replace_source(&proposal.source_after) {
            self.session.status = format!(
                "Edit applied. Undo twice to revert; {} w to save; {} b to build.",
                self.prefix.label(),
                self.prefix.label()
            );
        } else {
            self.session.status = "The returned resume is unchanged.".into();
            self.session
                .assistant
                .report_edit_result("No changes applied: the returned text matches the editor.");
        }
        true
    }

    pub(super) fn start_render(&mut self) {
        self.workspace_expansion = None;

        if self.session.empty_workspace {
            return;
        }
        if self
            .projects
            .project_for(&self.session.editor.path)
            .is_some()
            && !self.session.editor.path.is_file()
        {
            self.session.status = "Source missing · Save to restore source".into();
            return;
        }
        if self.session.proposal_review.is_some() {
            self.start_proposed_render();
            return;
        }

        if self.session.job.is_some() {
            return;
        }

        self.session.building_source = self.session.editor.source();
        match RenderJob::draft(
            self.session.editor.source(),
            self.session.editor.path.clone(),
        ) {
            Ok(job) => {
                self.session.preview.begin_loading();
                self.session.job = Some(job);
                self.session.render_failed = false;
                self.clear_diagnostics();
                self.session.status = "Building…".into();
            }
            Err(error) => self.report_build_error(error, false),
        }
    }

    pub(super) fn receive_render(&mut self) {
        if let Some(result) = self.session.receive_render() {
            match result {
                Ok(()) => self.refresh_projects(),
                Err(error) => self.report_build_error(error, false),
            }
        }
    }

    pub(super) fn receive_background_builds(&mut self) {
        for session in self.sessions.values_mut() {
            if let Some(Err(error)) = session.receive_render() {
                session.report_build_error(error, false);
            }
        }
    }

    pub(super) fn report_build_error(&mut self, error: anyhow::Error, proposed: bool) {
        self.workspace_expansion = None;
        self.session.report_build_error(error, proposed);
    }

    pub(super) fn report_error(&mut self, error: anyhow::Error) {
        self.clear_diagnostics();
        self.session.status = format!("Operation failed. {} E opens details.", self.prefix.label());
        self.session.diagnostics = Some(format!("{error:#}"));
        self.session.diagnostic_scroll = 0;
    }
}
