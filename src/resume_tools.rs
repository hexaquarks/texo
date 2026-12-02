use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

use anyhow::{Context, Result, anyhow, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{
    external_resume::{self, ExternalAccess, MAX_FILTER_BYTES, MAX_PATH_BYTES},
    llm::AssistantReply,
    tools::{ToolDefinition, ToolSet},
};

pub const MAX_DRAFT_BYTES: usize = 128 * 1024;
pub const MAX_RESUME_NAME_CHARS: usize = 80;
pub const CURRENT_DOCUMENT_ID: &str = "current";

#[derive(Debug, Serialize)]
pub struct DocumentSummary {
    pub id: String,
    pub name: String,
    pub current: bool,
}

/// Workspace operations use document IDs from the catalog, never model-supplied paths.
pub trait DocumentWorkspace: Send {
    fn has_current(&self) -> bool;
    fn has_pending_proposal(&self) -> bool;
    fn external_file_root(&self) -> Option<&Path> {
        None
    }
    fn validate_current(&self) -> Result<()>;
    fn list(&self) -> Result<Vec<DocumentSummary>>;
    /// The current document's source lives in the task draft.
    fn read(&self, id: &str) -> Result<(DocumentSummary, Option<String>)>;
    fn create(
        &self,
        name: &str,
        source_id: Option<&str>,
        tex: Option<&str>,
    ) -> Result<DocumentSummary>;
}

/// A task-local draft. Editing tools never mutate the live editor or an existing saved resume.
pub struct ResumeTools {
    document: String,
    draft: String,
    proposed: bool,
    build: Option<crate::sandbox::CompiledDraft>,
    directory: Option<PathBuf>,
    workspace: Option<Box<dyn DocumentWorkspace>>,
    external_access: Option<Box<dyn ExternalAccess>>,
    external_import_id: Option<String>,
    pub created_for_review: Option<DocumentSummary>,
}

impl ResumeTools {
    pub fn new(document: String, source: String) -> Self {
        Self {
            document,
            draft: source,
            proposed: false,
            build: None,
            directory: None,
            workspace: None,
            external_access: None,
            external_import_id: None,
            created_for_review: None,
        }
    }

    fn stage(&mut self, draft: String) -> Result<Value> {
        validate_source(&draft)?;

        self.draft = draft;
        self.proposed = true;
        // Every edit invalidates the PDF, including targeted replacements.
        self.build = None;

        Ok(json!({"staged": true, "saved": false, "bytes": self.draft.len()}))
    }

    pub fn take_build(&mut self) -> Option<crate::sandbox::CompiledDraft> {
        self.build.take()
    }

    pub fn in_directory(mut self, directory: PathBuf) -> Self {
        self.directory = Some(directory);
        self
    }

    pub fn in_workspace(mut self, workspace: Box<dyn DocumentWorkspace>) -> Self {
        self.workspace = Some(workspace);
        self
    }

    pub fn with_external_access(mut self, access: Box<dyn ExternalAccess>) -> Self {
        self.external_access = Some(access);
        self
    }

    fn has_current(&self) -> bool {
        self.workspace
            .as_ref()
            .is_none_or(|workspace| workspace.has_current())
    }

    fn workspace(&self) -> Result<&dyn DocumentWorkspace> {
        self.workspace
            .as_deref()
            .context("No resume workspace is available")
    }

    fn has_proposal(&self) -> bool {
        self.proposed
            || self
                .workspace
                .as_ref()
                .is_some_and(|workspace| workspace.has_pending_proposal())
    }

    fn read_resume(&self, arguments: &Value) -> Result<Value> {
        let request: ReadResume = serde_json::from_value(arguments.clone())
            .map_err(|_| anyhow!("read_resume accepts only a document_id or null"))?;

        if let Some(id) = request.document_id.as_deref()
            && id != CURRENT_DOCUMENT_ID
        {
            self.check_import_source(id)?;
            let (document, source) = self.workspace()?.read(id)?;
            let is_draft = source.is_none();
            return bounded_document_result(json!({
                "document": document.name,
                "document_id": document.id,
                "tex": source.as_deref().unwrap_or(&self.draft),
                "has_proposal": is_draft && self.has_proposal()
            }));
        }

        ensure!(
            self.has_current(),
            "No resume is open. Choose an ID from list_resumes."
        );
        bounded_document_result(json!({
            "document": self.document,
            "document_id": CURRENT_DOCUMENT_ID,
            "tex": self.draft,
            "has_proposal": self.has_proposal()
        }))
    }

    fn check_import_source(&self, id: &str) -> Result<()> {
        if let Some(imported) = &self.external_import_id {
            // The workspace accepts every spelling of a project UUID.
            let same_document = imported == id
                || Uuid::parse_str(imported)
                    .is_ok_and(|imported| Uuid::parse_str(id).is_ok_and(|id| imported == id));
            ensure!(
                !same_document,
                "The imported resume is available to read in the next chat request"
            );
        }

        Ok(())
    }

    fn external_files(&self) -> Option<(&Path, &dyn ExternalAccess)> {
        Some((
            self.workspace.as_ref()?.external_file_root()?,
            self.external_access.as_deref()?,
        ))
    }

    fn search_resume_files(&self, arguments: &Value, cancelled: &AtomicBool) -> Result<Value> {
        let request: SearchResumeFiles = serde_json::from_value(arguments.clone())
            .context("search_resume_files requires only directory and name_contains")?;
        let (root, access) = self
            .external_files()
            .context("File search is unavailable")?;

        external_resume::search(
            root,
            &request.directory,
            &request.name_contains,
            access,
            cancelled,
        )
    }

    fn import_resume_file(&mut self, arguments: &Value, cancelled: &AtomicBool) -> Result<Value> {
        let request: ImportResumeFile = serde_json::from_value(arguments.clone())
            .context("import_resume_file requires only path and name")?;
        ensure!(
            self.created_for_review.is_none(),
            "This turn already created a resume for review"
        );
        let name = validate_resume_name(&request.name)?;
        let (root, access) = self
            .external_files()
            .context("File import is unavailable")?;

        let outside_workspace = !Path::new(&request.path).starts_with(root);
        let tex = external_resume::read_source(root, &request.path, access, cancelled)?;
        validate_source(&tex)?;
        access.check_active(cancelled)?;

        let created = self.workspace()?.create(name, None, Some(&tex))?;
        if outside_workspace {
            self.external_import_id = Some(created.id.clone());
        }

        let result = json!({
            "created": created,
            "saved": true,
            "preview_on_completion": true,
        });
        self.created_for_review = Some(created);

        Ok(result)
    }

    fn create_resume(&mut self, arguments: &Value) -> Result<Value> {
        let request: CreateResume = serde_json::from_value(arguments.clone()).map_err(|_| {
            anyhow!("create_resume requires a name and accepts source_document_id and tex")
        })?;

        if let Some(tex) = &request.tex {
            validate_source(tex)?;
        }

        if let Some(source_id) = &request.source_document_id {
            self.check_import_source(source_id)?;
        }

        let created = self.workspace()?.create(
            &request.name,
            request.source_document_id.as_deref(),
            request.tex.as_deref(),
        )?;

        let preview_on_completion = request.source_document_id.is_none() || !self.has_current();
        let result = json!({
            "created": created,
            "saved": true,
            "preview_on_completion": preview_on_completion,
        });

        if preview_on_completion {
            self.created_for_review = Some(created);
        }

        Ok(result)
    }
}

pub fn validate_resume_name(name: &str) -> Result<&str> {
    let name = name.trim();
    ensure!(
        !name.is_empty() && name.chars().count() <= MAX_RESUME_NAME_CHARS,
        "Use a name between 1 and {MAX_RESUME_NAME_CHARS} characters"
    );
    ensure!(
        !name.chars().any(char::is_control),
        "Names cannot contain control characters"
    );

    Ok(name)
}

fn validate_source(tex: &str) -> Result<()> {
    ensure!(!tex.trim().is_empty(), "Resume TeX cannot be empty");
    ensure!(tex.len() <= MAX_DRAFT_BYTES, "Resume TeX is too large");
    Ok(())
}

fn bounded_document_result(value: Value) -> Result<Value> {
    ensure!(
        serde_json::to_vec(&value)?.len() <= crate::tools::MAX_TOOL_RESULT_BYTES,
        "The requested document data exceeds the tool output limit"
    );
    Ok(value)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NoArguments {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadResume {
    document_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateResume {
    name: String,
    source_document_id: Option<String>,
    tex: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchResumeFiles {
    directory: String,
    name_contains: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ImportResumeFile {
    path: String,
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProposedEdit {
    tex: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TextReplacement {
    old_text: String,
    new_text: String,
}

impl ToolSet for ResumeTools {
    fn definitions(&self) -> Vec<ToolDefinition> {
        let mut definitions = vec![
            ToolDefinition {
                name: "replace_text".into(),
                description: "Stage a targeted edit by replacing one exact, unique old_text with new_text. \
                    Include enough surrounding text to identify a single match. Prefer this for small edits; \
                    unchanged text is preserved. Call compile_resume after editing.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "old_text": {"type": "string", "minLength": 1, "maxLength": MAX_DRAFT_BYTES},
                        "new_text": {"type": "string", "maxLength": MAX_DRAFT_BYTES}
                    },
                    "required": ["old_text", "new_text"],
                    "additionalProperties": false
                }),
            },
            ToolDefinition {
                name: "compile_resume".into(),
                description: "Compile the current draft offline in an OS sandbox. Errors are returned so you can revise \
                    and retry. Must succeed after the last edit before finishing. Does not publish the PDF.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {},
                    "required": [],
                    "additionalProperties": false
                }),
            },
            ToolDefinition {
                name: "propose_edit".into(),
                description: "Stage a COMPLETE revised TeX document in memory. Does not change the editor or save files. \
                    Preserve the user's facts.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "tex": {"type": "string", "maxLength": MAX_DRAFT_BYTES}
                    },
                    "required": ["tex"],
                    "additionalProperties": false
                }),
            },
        ];

        if !self.has_current() {
            definitions.clear();
        }
        definitions.push(ToolDefinition {
            name: "read_resume".into(),
            description: "Read a resume by ID from list_resumes. Use null or current for the open draft, which \
                includes unsaved text and staged edits.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "document_id": {"type": ["string", "null"]}
                },
                "required": ["document_id"],
                "additionalProperties": false
            }),
        });

        if self.workspace.is_some() {
            definitions.extend([
                ToolDefinition {
                    name: "list_resumes".into(),
                    description: "List managed resumes in the workspace with their IDs and the current resume.".into(),
                    parameters: json!({
                        "type": "object",
                        "properties": {},
                        "required": [],
                        "additionalProperties": false
                    }),
                },
                ToolDefinition {
                    name: "create_resume".into(),
                    description: "Save a new resume. Texo opens and builds it for review after this turn. For a copy, pass \
                        an ID from list_resumes or current as source_document_id and null as tex. Managed copies include \
                        supporting files. A copy of the open resume includes its unsaved editor text from the start of the request. \
                        For a new resume, pass null as source_document_id and complete TeX or null for the starter. \
                        Copies preserve the open editor. Use only when the user requests a new resume or copy."
                        .into(),
                    parameters: json!({
                        "type": "object",
                        "properties": {
                            "name": {"type": "string"},
                            "source_document_id": {"type": ["string", "null"]},
                            "tex": {"type": ["string", "null"], "maxLength": MAX_DRAFT_BYTES}
                        },
                        "required": ["name", "source_document_id", "tex"],
                        "additionalProperties": false
                    }),
                },
            ]);
        }

        if self.external_files().is_some() {
            definitions.extend(external_file_definitions());
        }

        definitions
    }

    fn execute(&mut self, name: &str, arguments: &Value, cancelled: &AtomicBool) -> Result<Value> {
        ensure!(!cancelled.load(Ordering::Relaxed), "Assistant cancelled");
        if matches!(name, "replace_text" | "propose_edit" | "compile_resume") {
            ensure!(self.has_current(), "No resume is open for editing");
        }

        match name {
            "replace_text" => {
                let edit: TextReplacement =
                    serde_json::from_value(arguments.clone()).map_err(|_| {
                        anyhow!("replace_text requires only old_text and new_text strings")
                    })?;
                ensure!(!edit.old_text.is_empty(), "old_text cannot be empty");
                ensure!(
                    edit.old_text.len() <= MAX_DRAFT_BYTES
                        && edit.new_text.len() <= MAX_DRAFT_BYTES,
                    "The replacement is too large"
                );

                // Checking both ends also rejects overlapping matches, such as "aa" in "aaa".
                let first_match = self.draft.find(&edit.old_text);
                ensure!(
                    first_match.is_some() && first_match == self.draft.rfind(&edit.old_text),
                    "old_text must match exactly once in the current draft; include more context"
                );

                let draft = self.draft.replacen(&edit.old_text, &edit.new_text, 1);
                self.stage(draft)
            }
            "compile_resume" => {
                serde_json::from_value::<NoArguments>(arguments.clone())
                    .map_err(|_| anyhow!("compile_resume accepts no arguments"))?;

                self.build = None;
                if let Some(workspace) = &self.workspace {
                    workspace.validate_current()?;
                }

                let directory = self
                    .directory
                    .as_ref()
                    .ok_or_else(|| anyhow!("No resume folder selected"))?;

                #[cfg(any(target_os = "macos", target_os = "linux"))]
                if self.external_import_id.is_some()
                    && let Some(root) = self.workspace()?.external_file_root()
                {
                    // A loose resume can compile with the whole workspace as its asset root.
                    let build_root = crate::sandbox::project_root(&directory.canonicalize()?);
                    ensure!(
                        !root.starts_with(build_root),
                        "Compile this resume in the next chat request, after reviewing the imported resume"
                    );
                }

                let build = crate::sandbox::build(&self.draft, directory, cancelled)?;
                let result = json!({"compiled":true, "diagnostics":build.diagnostics});

                self.build = Some(build);

                Ok(result)
            }
            "read_resume" => self.read_resume(arguments),
            "list_resumes" => {
                serde_json::from_value::<NoArguments>(arguments.clone())
                    .map_err(|_| anyhow!("list_resumes accepts no arguments"))?;
                bounded_document_result(json!({"documents": self.workspace()?.list()?}))
            }
            "create_resume" => self.create_resume(arguments),
            "search_resume_files" => self.search_resume_files(arguments, cancelled),
            "import_resume_file" => self.import_resume_file(arguments, cancelled),
            "propose_edit" => {
                let edit: ProposedEdit = serde_json::from_value(arguments.clone())
                    .map_err(|_| anyhow!("propose_edit requires only a tex string"))?;

                self.stage(edit.tex)
            }
            _ => bail!("Unknown resume tool"),
        }
    }

    fn finish(&mut self, mut reply: AssistantReply) -> Result<AssistantReply> {
        if self.proposed {
            ensure!(
                self.build.is_some(),
                "Compile the staged draft successfully before completing the edit"
            );
            ensure!(
                reply
                    .proposed_tex
                    .as_ref()
                    .is_none_or(|tex| tex == &self.draft),
                "Final edit differs from the staged draft"
            );

            reply.proposed_tex = Some(self.draft.clone());
        } else {
            ensure!(
                reply.proposed_tex.is_none(),
                "Use replace_text or propose_edit before completing an edit"
            );
        }

        Ok(reply)
    }
}

fn external_file_definitions() -> [ToolDefinition; 2] {
    [
        ToolDefinition {
            name: "search_resume_files".into(),
            description: concat!(
                "Find regular .tex and .pdf files directly in one directory the user names. ",
                "Use an absolute directory path or a home-relative path such as ~/Downloads. ",
                "Returns a bounded list of names and sizes, without reading files or searching subfolders. ",
                "Use an empty name_contains to omit the filename filter. ",
                "Texo asks for permission to list the exact folder outside the workspace. If denied, do not retry.",
            )
            .into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "directory": {"type": "string", "maxLength": MAX_PATH_BYTES},
                    "name_contains": {"type": "string", "maxLength": MAX_FILTER_BYTES}
                },
                "required": ["directory", "name_contains"],
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "import_resume_file".into(),
            description: concat!(
                "Import one standalone .tex or text-based .pdf file selected by the user into a new managed resume. ",
                "When given a folder and filename fragment, use search_resume_files to obtain the absolute path. ",
                "Use the exact absolute path. If multiple files match, ask the user which to import. ",
                "Texo asks for permission to read a file outside the workspace. If denied, do not retry. ",
                "Texo converts the selected PDF locally to editable LaTeX. Import returns project metadata only. ",
                "Texo opens and builds the copy for review. A copy imported from outside the workspace can be read ",
                "on a later user request if the user asks you to work with its text.",
            )
            .into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string", "maxLength": MAX_PATH_BYTES},
                    "name": {"type": "string", "maxLength": MAX_RESUME_NAME_CHARS}
                },
                "required": ["path", "name"],
                "additionalProperties": false
            }),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(target_os = "macos")]
    use crate::{
        agent::{self, AgentTurn},
        tools::ToolCall,
    };

    #[test]
    #[ignore = "requires macOS, cached Tectonic, and Poppler"]
    fn batched_edit_reuses_validated_pdf_and_invalidates_it_on_revision() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let asset = directory.path().join("bullet.tex");
        std::fs::write(&asset, "Example bullet")?;
        let source = r"\documentclass{article}\begin{document}\input{bullet}\end{document}";
        let mut tools = ResumeTools::new("resume.tex".into(), "Original".into())
            .in_directory(directory.path().to_owned());
        let calls = vec![
            crate::tools::ToolCall {
                id: "edit".into(),
                name: "propose_edit".into(),
                arguments: json!({"tex": source}),
            },
            crate::tools::ToolCall {
                id: "compile".into(),
                name: "compile_resume".into(),
                arguments: json!({}),
            },
        ];
        let cancelled = AtomicBool::new(false);
        let definitions = tools.definitions();
        let results = crate::tools::execute_calls(&mut tools, &definitions, &calls, &cancelled)?;
        assert!(results.iter().all(|result| !result.is_error));

        assert!(
            tools
                .finish(AssistantReply {
                    reply: "Done".into(),
                    proposed_tex: Some("Different from the compiled source".into()),
                })
                .is_err()
        );

        let reply = tools.finish(AssistantReply {
            reply: "Changed bullet".into(),
            proposed_tex: None,
        })?;
        let build = tools
            .take_build()
            .expect("Successful compilation must retain its PDF");
        let pdf_path = build.pdf_path.clone();
        let bytes = std::fs::read(&pdf_path)?;
        std::fs::remove_file(&asset)?;

        // Recompiling now would fail: the preview must consume the validated artifact.
        let preview =
            crate::compiler::render_compiled(reply.proposed_tex.unwrap(), build, &cancelled)?;
        assert_eq!(preview.pages.page_count(), 1);
        assert_eq!(std::fs::read(&preview.pdf_path)?, bytes);
        drop(preview);
        assert!(!pdf_path.exists());

        std::fs::write(&asset, "Restored bullet")?;
        tools.execute("compile_resume", &json!({}), &cancelled)?;
        let previous_pdf = tools.build.as_ref().unwrap().pdf_path.clone();
        tools.execute(
            "propose_edit",
            &json!({"tex": "Invalid revision"}),
            &cancelled,
        )?;
        assert!(tools.take_build().is_none());
        assert!(!previous_pdf.exists());
        assert!(
            tools
                .finish(AssistantReply {
                    reply: "Done".into(),
                    proposed_tex: None
                })
                .is_err()
        );
        Ok(())
    }

    #[cfg(target_os = "macos")]
    fn call(id: &str, name: &str, arguments: Value) -> AgentTurn {
        AgentTurn::Tools {
            calls: vec![ToolCall {
                id: id.into(),
                name: name.into(),
                arguments,
            }],
            continuation: Value::Null,
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "requires installed Tectonic and cached LaTeX packages"]
    fn agent_repairs_a_compile_error_without_changing_saved_source() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("resume.tex");
        std::fs::write(&path, "saved source").unwrap();
        let mut tools = ResumeTools::new("resume.tex".into(), "unsaved source".into())
            .in_directory(directory.path().to_owned());

        let valid = r"\documentclass{article}\begin{document}Revised\end{document}";
        let broken = concat!(
            r"\documentclass{article}\begin{document}",
            r"\undefinedcommand\end{document}",
        );

        let result = agent::run(
            "Edit resume",
            &mut tools,
            &AtomicBool::new(false),
            |_, _, history, _| {
                Ok(match history.len() {
                    0 => call("read", "read_resume", json!({})),
                    1 => {
                        assert_eq!(history[0].results[0].output["tex"], "unsaved source");
                        call("bad", "propose_edit", json!({"tex":broken}))
                    }
                    2 => call("fail", "compile_resume", json!({})),
                    3 => {
                        assert!(history[2].results[0].is_error);
                        call("repair", "propose_edit", json!({"tex":valid}))
                    }
                    4 => call("success", "compile_resume", json!({})),
                    _ => {
                        assert!(!history[4].results[0].is_error, "{:?}", history[4]);
                        AgentTurn::Complete(AssistantReply {
                            reply: "Updated draft".into(),
                            proposed_tex: None,
                        })
                    }
                })
            },
        )
        .unwrap();

        assert_eq!(result.proposed_tex.as_deref(), Some(valid));
        assert_eq!(std::fs::read_to_string(path).unwrap(), "saved source");

        tools
            .execute(
                "propose_edit",
                &json!({"tex":"another draft"}),
                &AtomicBool::new(false),
            )
            .unwrap();
        assert!(
            tools
                .finish(AssistantReply {
                    reply: "Done".into(),
                    proposed_tex: None
                })
                .is_err()
        );
    }

    #[test]
    fn tools_reject_file_selectors_unknown_fields_empty_and_oversized_edits() {
        let mut tools = ResumeTools::new("resume.tex".into(), "original".into());
        let cancelled = AtomicBool::new(false);

        for arguments in [json!({"path":"../../private"}), json!(null)] {
            assert!(
                tools
                    .execute("read_resume", &arguments, &cancelled)
                    .is_err()
            );
        }

        for arguments in [
            json!({"tex":""}),
            json!({"tex":"new", "path":"/tmp/other"}),
            json!({"tex":"x".repeat(MAX_DRAFT_BYTES+1)}),
        ] {
            assert!(
                tools
                    .execute("propose_edit", &arguments, &cancelled)
                    .is_err()
            );
        }

        assert_eq!(tools.draft, "original");
        assert!(tools.execute("shell", &json!({}), &cancelled).is_err());
        assert!(
            tools
                .execute(
                    "propose_edit",
                    &json!({"tex":"new"}),
                    &AtomicBool::new(true)
                )
                .is_err()
        );

        assert_eq!(tools.draft, "original");
    }

    #[test]
    fn targeted_edits_preserve_other_text_and_require_compilation() {
        let original = "Résumé: original bullet. Other content.";
        let mut tools = ResumeTools::new("resume.tex".into(), original.into());
        let cancelled = AtomicBool::new(false);

        tools
            .execute(
                "replace_text",
                &json!({"old_text": "original bullet", "new_text": "improved bullet"}),
                &cancelled,
            )
            .unwrap();

        assert_eq!(tools.draft, "Résumé: improved bullet. Other content.");
        assert!(tools.proposed);
        assert!(
            tools
                .finish(AssistantReply {
                    reply: "Done".into(),
                    proposed_tex: None,
                })
                .is_err()
        );

        tools
            .execute(
                "replace_text",
                &json!({"old_text": " Other content.", "new_text": ""}),
                &cancelled,
            )
            .unwrap();
        assert_eq!(tools.draft, "Résumé: improved bullet.");
    }

    #[test]
    fn rejected_replacements_leave_the_draft_unchanged() {
        let original = "aaa repeated repeated";
        let mut tools = ResumeTools::new("resume.tex".into(), original.into());
        let cancelled = AtomicBool::new(false);

        for arguments in [
            json!({"old_text": "", "new_text": "new"}),
            json!({"old_text": "missing", "new_text": "new"}),
            json!({"old_text": "repeated", "new_text": "new"}),
            json!({"old_text": "aa", "new_text": "new"}),
            json!({"old_text": original, "new_text": " "}),
            json!({"old_text": "aaa", "new_text": "x".repeat(MAX_DRAFT_BYTES)}),
            json!({"old_text": "aaa", "new_text": "new", "path": "/other"}),
            json!({"old_text": "aaa"}),
        ] {
            assert!(
                tools
                    .execute("replace_text", &arguments, &cancelled)
                    .is_err()
            );
            assert_eq!(tools.draft, original);
            assert!(!tools.proposed);
        }

        assert!(
            tools
                .execute(
                    "replace_text",
                    &json!({"old_text": "aaa", "new_text": "new"}),
                    &AtomicBool::new(true),
                )
                .is_err()
        );
        assert_eq!(tools.draft, original);
    }

    #[test]
    #[ignore = "requires macOS and cached Tectonic"]
    fn targeted_edit_invalidates_the_compiled_pdf() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let source = r"\documentclass{article}\begin{document}Original\end{document}";
        let mut tools = ResumeTools::new("resume.tex".into(), source.into())
            .in_directory(directory.path().to_owned());
        let cancelled = AtomicBool::new(false);
        tools.execute("compile_resume", &json!({}), &cancelled)?;
        let previous_pdf = tools.build.as_ref().unwrap().pdf_path.clone();

        assert!(
            tools
                .execute(
                    "replace_text",
                    &json!({"old_text": "Missing", "new_text": "Revised"}),
                    &cancelled,
                )
                .is_err()
        );
        assert!(tools.build.is_some());
        assert!(previous_pdf.exists());

        tools.execute(
            "replace_text",
            &json!({"old_text": "Original", "new_text": "Revised"}),
            &cancelled,
        )?;

        assert!(tools.build.is_none());
        assert!(!previous_pdf.exists());
        assert!(
            tools
                .finish(AssistantReply {
                    reply: "Done".into(),
                    proposed_tex: None,
                })
                .is_err()
        );

        tools.execute("compile_resume", &json!({}), &cancelled)?;
        let reply = tools.finish(AssistantReply {
            reply: "Revised".into(),
            proposed_tex: None,
        })?;
        assert_eq!(
            reply.proposed_tex,
            Some(source.replace("Original", "Revised"))
        );
        Ok(())
    }

    #[test]
    fn completion_cannot_bypass_the_staged_proposal() {
        let mut tools = ResumeTools::new("resume.tex".into(), "original".into());
        assert!(
            tools
                .finish(AssistantReply {
                    reply: "Done".into(),
                    proposed_tex: Some("unstaged".into())
                })
                .is_err()
        );

        tools
            .execute(
                "propose_edit",
                &json!({"tex":"staged"}),
                &AtomicBool::new(false),
            )
            .unwrap();

        assert!(
            tools
                .finish(AssistantReply {
                    reply: "Done".into(),
                    proposed_tex: Some("different".into())
                })
                .is_err()
        );
    }
}
