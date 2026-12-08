mod actions;
mod app;
mod assistant;
mod assistant_job;
mod assistant_permission;
#[cfg(test)]
mod assistant_permission_tests;
mod build_diagnostics;
mod clipboard;
mod config;
mod dialog_ui;
mod editor;
mod file_permission_prompt;
mod history;
mod hover;
mod keybindings;
mod label_dialog;
mod login;
mod path_completion;
mod pdf_import_job;
mod project_dialog;
mod projects;
mod proposal;
mod render_job;
mod resume_documents;
mod resume_label;
mod resume_project;
mod resume_templates;
mod settings;
mod template_gallery;
mod terminal;
mod workspace;

use clap::Parser;
use std::path::PathBuf;

#[derive(Parser)]
#[command(version, about = "A terminal workspace for LaTeX resumes")]
struct Arguments {
    /// Workspace directory or TeX document. Defaults to the configured folder or ~/resumes.
    path: Option<PathBuf>,
}

fn main() -> anyhow::Result<()> {
    let mut worker_arguments = std::env::args_os().skip(1);
    if worker_arguments.next().as_deref() == Some(texo::pdf_import::WORKER_ARGUMENT.as_ref()) {
        let path = worker_arguments.next().map(PathBuf::from);
        anyhow::ensure!(
            worker_arguments.next().is_none(),
            "Expected at most one PDF path"
        );

        let output = std::io::stdout().lock();
        return match path {
            Some(path) => texo::pdf_import::write_latex_from_path(&path, output),
            None => texo::pdf_import::write_latex(std::io::stdin().lock(), output),
        };
    }

    let arguments = Arguments::parse();
    let workspace = workspace::Workspace::resolve(arguments.path.as_deref())?;
    let editor = if workspace.empty {
        editor::Editor::placeholder(workspace.document.clone())?
    } else {
        editor::Editor::open(workspace.document.clone())?
    };

    // Query before the alternate-screen transition can make tmux defer a redraw.
    // Save the shell's input mode first so ratatui also restores it after a query timeout.
    ratatui::crossterm::terminal::enable_raw_mode()?;
    let preview = texo::preview::Preview::detect();

    ratatui::run(|terminal| {
        let _input_mode = terminal::InputMode::enable()?;
        app::run(terminal, editor, preview, workspace.root, workspace.empty)
    })
}
