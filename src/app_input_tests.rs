use super::test_support::*;
use super::*;
use crate::assistant::Assistant;
use ratatui::{Terminal, backend::TestBackend, crossterm::event::MouseEvent};
use ratatui_textarea::CursorMove;

fn latex_format_shortcut(app: &mut App, area: Rect) {
    for (code, modifiers) in [
        (KeyCode::Char('x'), KeyModifiers::CONTROL),
        (KeyCode::Char('f'), KeyModifiers::NONE),
    ] {
        app.handle_event(Event::Key(KeyEvent::new(code, modifiers)), area);
    }
}

#[test]
fn latex_save_shortcuts_format_the_buffer_and_disk_as_one_undoable_edit() -> anyhow::Result<()> {
    let area = Rect::new(0, 0, 120, 35);
    let source = "\\begin{itemize}\n\\item Text\n\\end{itemize}\n";
    let formatted = "\\begin{itemize}\n    \\item Text\n\\end{itemize}\n";
    let control_save = [KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL)];
    let prefix_save = [
        KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL),
        KeyEvent::new(KeyCode::Char('w'), KeyModifiers::NONE),
    ];

    for shortcut in [control_save.as_slice(), prefix_save.as_slice()] {
        let (_directory, mut app) = application()?;
        app.session.editor.replace_source(source);
        let path = app.session.editor.path.clone();

        for &key in shortcut {
            app.handle_event(Event::Key(key), area);
        }

        assert_eq!(app.session.editor.source(), formatted);
        assert_eq!(std::fs::read_to_string(&path)?, formatted);
        assert!(!app.session.editor.is_modified());
        let revisions = crate::history::revisions(&path)?;
        assert_eq!(revisions.len(), 2);
        assert_eq!(revisions[1].source, formatted);

        let undo = KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL);
        app.handle_event(Event::Key(undo), area);
        assert_eq!(app.session.editor.source(), source);
        assert_eq!(std::fs::read_to_string(path)?, formatted);
        assert!(app.session.editor.is_modified());
    }
    Ok(())
}

#[test]
fn latex_save_formats_an_already_saved_document_on_explicit_request() -> anyhow::Result<()> {
    let (_directory, mut app) = application()?;
    let area = Rect::new(0, 0, 120, 35);
    let source = "\\begin{itemize}\n\\item Text\n\\end{itemize}\n";
    let formatted = "\\begin{itemize}\n    \\item Text\n\\end{itemize}\n";
    let path = app.session.editor.path.clone();
    std::fs::write(&path, source)?;
    app.session.editor = Editor::open(path.clone())?;
    assert!(!app.session.editor.is_modified());

    let save = KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL);
    app.handle_event(Event::Key(save), area);

    assert_eq!(std::fs::read_to_string(&path)?, formatted);
    assert_eq!(app.session.editor.source(), formatted);
    app.session.editor.text.move_cursor(CursorMove::Jump(1, 3));
    let caret = app.session.editor.text.cursor();
    let revision_count = crate::history::revisions(&path)?.len();

    app.handle_event(Event::Key(save), area);
    assert_eq!(crate::history::revisions(&path)?.len(), revision_count);
    assert_eq!(app.session.editor.text.cursor(), caret);
    Ok(())
}

#[test]
fn latex_save_reports_skipped_formatting_and_preserves_literal_text() -> anyhow::Result<()> {
    let (_directory, mut app) = application()?;
    let area = Rect::new(0, 0, 120, 35);
    let source = "\\begin{verbatim}\n\tliteral text  \n\\end{verbatim}\n";
    app.session.editor.replace_source(source);
    app.session.editor.text.move_cursor(CursorMove::Jump(1, 2));
    let caret = app.session.editor.text.cursor();

    let save = KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL);
    app.handle_event(Event::Key(save), area);

    assert_eq!(std::fs::read_to_string(&app.session.editor.path)?, source);
    assert_eq!(app.session.editor.source(), source);
    assert_eq!(app.session.editor.text.cursor(), caret);
    assert!(app.session.status.contains("Formatting skipped"));
    assert!(app.session.status.contains("literal"));
    Ok(())
}

#[test]
fn latex_save_protects_literal_environments_after_a_skip_directive() -> anyhow::Result<()> {
    let area = Rect::new(0, 0, 120, 35);
    let save = KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL);

    for environment in ["verbatim", "alltt"] {
        let (_directory, mut app) = application()?;
        let source = format!(
            "\\begin{{{environment}}} % tex-fmt: skip\n        literal text  \n\\end{{{environment}}}\n"
        );
        app.session.editor.replace_source(&source);

        app.handle_event(Event::Key(save), area);

        assert_eq!(std::fs::read_to_string(&app.session.editor.path)?, source);
        assert_eq!(app.session.editor.source(), source);
        assert!(app.session.status.contains("Formatting skipped"));
    }
    Ok(())
}

#[test]
fn latex_save_protects_literal_environments_opened_across_lines() -> anyhow::Result<()> {
    let area = Rect::new(0, 0, 120, 35);
    let save = KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL);

    for opener in ["\\begin\n{verbatim}", "\\begin% comment\n{verbatim}"] {
        let (_directory, mut app) = application()?;
        let source = format!("{opener}\n        literal text  \n\\end{{verbatim}}\n");
        app.session.editor.replace_source(&source);

        app.handle_event(Event::Key(save), area);

        assert_eq!(std::fs::read_to_string(&app.session.editor.path)?, source);
        assert_eq!(app.session.editor.source(), source);
        assert!(app.session.status.contains("Formatting skipped"));
    }
    Ok(())
}

#[test]
fn latex_save_protects_a_directive_on_the_literal_closing_line() -> anyhow::Result<()> {
    let (_directory, mut app) = application()?;
    let area = Rect::new(0, 0, 120, 35);
    let source = concat!(
        "\\begin{verbatim}\n",
        "literal body\n",
        "\\end{verbatim} % tex-fmt: off\n",
        "%\tignored text  \n",
        "% tex-fmt: on\n",
    );
    app.session.editor.replace_source(source);

    let save = KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL);
    app.handle_event(Event::Key(save), area);

    assert_eq!(std::fs::read_to_string(&app.session.editor.path)?, source);
    assert!(app.session.status.contains("Formatting skipped"));
    Ok(())
}

#[test]
fn latex_save_preserves_generated_file_contents() -> anyhow::Result<()> {
    let area = Rect::new(0, 0, 120, 35);
    let save = KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL);

    for environment in ["filecontents", "filecontents*"] {
        let (_directory, mut app) = application()?;
        let source = format!(
            "\\begin{{{environment}}}{{example.txt}}\n      generated data\n\\end{{{environment}}}\n"
        );
        app.session.editor.replace_source(&source);

        app.handle_event(Event::Key(save), area);

        assert_eq!(std::fs::read_to_string(&app.session.editor.path)?, source);
        assert!(app.session.status.contains("Formatting skipped"));
    }
    Ok(())
}

#[test]
fn latex_save_preserves_inline_adjacency_while_formatting_other_lines() -> anyhow::Result<()> {
    let (_directory, mut app) = application()?;
    let area = Rect::new(0, 0, 120, 35);
    let source = concat!(
        "\\documentclass{article}\n",
        "\\begin{document}\n",
        "Before\\begin{math}x\\end{math}After\n",
        "\\begin{itemize}\n",
        "\\item Text\n",
        "\\end{itemize}\n",
        "\\end{document}\n",
    );
    let expected = source.replace("\n\\item Text", "\n    \\item Text");
    app.session.editor.replace_source(source);

    let save = KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL);
    app.handle_event(Event::Key(save), area);

    assert_eq!(std::fs::read_to_string(&app.session.editor.path)?, expected);
    assert_eq!(app.session.editor.source(), expected);
    Ok(())
}

#[test]
fn latex_save_conflict_leaves_the_original_draft_and_caret_intact() -> anyhow::Result<()> {
    let (_directory, mut app) = application()?;
    let area = Rect::new(0, 0, 120, 35);
    let source = "\\begin{itemize}\n\\item Text\n\\end{itemize}\n";
    app.session.editor.replace_source(source);
    app.session.editor.text.move_cursor(CursorMove::Jump(1, 2));
    let caret = app.session.editor.text.cursor();
    let path = app.session.editor.path.clone();
    std::fs::write(&path, "External edit")?;

    let save = KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL);
    app.handle_event(Event::Key(save), area);

    assert!(app.save_conflict.is_some());
    assert_eq!(std::fs::read_to_string(path)?, "External edit");
    assert_eq!(app.session.editor.source(), source);
    assert_eq!(app.session.editor.text.cursor(), caret);
    Ok(())
}

#[test]
fn latex_format_shortcut_is_discoverable_and_edits_only_the_focused_working_copy()
-> anyhow::Result<()> {
    let (_directory, mut app) = application()?;
    let area = Rect::new(0, 0, 120, 35);
    let source = "\\begin{itemize}\n\\item 李\n\\end{itemize}\n";
    let formatted = "\\begin{itemize}\n    \\item 李\n\\end{itemize}\n";
    let original = std::fs::read(&app.session.editor.path)?;
    app.session.editor.replace_source(source);
    app.session.assistant.input.insert_str("Unsent draft");

    app.focus = Focus::Assistant;
    latex_format_shortcut(&mut app, area);
    assert_eq!(app.session.editor.source(), source);
    assert_eq!(app.session.assistant.input.lines(), &["Unsent draft"]);

    app.focus = Focus::Editor;
    app.handle_prefix_action(KeyCode::Char('?'), area);
    let mut terminal = Terminal::new(TestBackend::new(area.width, area.height))?;
    terminal.draw(|frame| app.draw(frame))?;
    let screen: String = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect();
    assert!(screen.contains("Format LaTeX"));
    let escape = Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    app.handle_event(escape, area);

    latex_format_shortcut(&mut app, area);
    assert_eq!(app.session.editor.source(), formatted);
    assert_eq!(std::fs::read(&app.session.editor.path)?, original);
    assert!(app.session.editor.is_modified());
    assert!(app.session.job.is_none());

    app.session.editor.text.move_cursor(CursorMove::Jump(1, 10));
    let caret = app.session.editor.text.cursor();
    latex_format_shortcut(&mut app, area);
    assert_eq!(app.session.editor.text.cursor(), caret);

    let control = |character| {
        Event::Key(KeyEvent::new(
            KeyCode::Char(character),
            KeyModifiers::CONTROL,
        ))
    };
    app.handle_event(control('z'), area);
    assert_eq!(app.session.editor.source(), source);
    app.handle_event(control('y'), area);
    assert_eq!(app.session.editor.source(), formatted);
    assert_eq!(std::fs::read(&app.session.editor.path)?, original);
    Ok(())
}

#[test]
fn latex_format_shortcut_preserves_literal_bytes_and_caret_on_failure() -> anyhow::Result<()> {
    let (_directory, mut app) = application()?;
    let area = Rect::new(0, 0, 120, 35);
    let source = concat!(
        "\\begin{verbatim}\n",
        "\tactual tab and trailing spaces  \n",
        "\n\n",
        "  李 literal\n",
        "\\end{verbatim}\n",
        "\\begin{itemize}\n\\item unformatted\n\\end{itemize}\n",
    );
    app.session.editor.replace_source(source);
    app.session.editor.text.move_cursor(CursorMove::Jump(2, 0));
    let caret = app.session.editor.text.cursor();

    latex_format_shortcut(&mut app, area);
    assert_eq!(app.session.editor.source(), source);
    assert_eq!(app.session.editor.text.cursor(), caret);
    assert!(
        app.session.status.contains("literal"),
        "{}",
        app.session.status
    );
    Ok(())
}

#[test]
fn latex_format_shortcut_preserves_macros_comments_and_long_lines() -> anyhow::Result<()> {
    let (_directory, mut app) = application()?;
    let area = Rect::new(0, 0, 120, 35);
    let sentence = "A long entry with words and unicode 李. ".repeat(6) + "End.";
    let source = format!(
        concat!(
            "\\newcommand{{\\entry}}[1]{{% retain {{ and \\endgroup in this comment\n",
            "#1%\\}}\n",
            "}}\n",
            "\\begin{{itemize}}\n",
            "\\item \\entry{{{}}}\n",
            "\\end{{itemize}}\n",
            "\\verb|a  b % {{|\n",
        ),
        sentence,
    );
    let expected = source
        .replace("\n#1", "\n    #1")
        .replace("\n\\item", "\n    \\item");
    app.session.editor.replace_source(&source);

    latex_format_shortcut(&mut app, area);
    assert_eq!(app.session.editor.source(), expected);
    Ok(())
}

#[test]
fn latex_format_shortcut_rejects_inline_literal_and_ignored_whitespace_changes()
-> anyhow::Result<()> {
    let (_directory, mut app) = application()?;
    let area = Rect::new(0, 0, 120, 35);
    let protected_lines = [
        "\\verb|tab\there|\n",
        "text \\\\% tex-fmt: skip  \n",
        "\t\\verb|x % y| % tex-fmt: skip\n",
        "% tex-fmt: off\n\tignored  \n\n\n% tex-fmt: on\n",
    ];

    for line in protected_lines {
        let source = format!("{line}\\begin{{itemize}}\n\\item unformatted\n\\end{{itemize}}\n");
        app.session.editor.replace_source(&source);
        latex_format_shortcut(&mut app, area);
        assert_eq!(app.session.editor.source(), source);
        assert!(
            app.session.status.contains("literal"),
            "{}",
            app.session.status
        );
    }
    Ok(())
}

#[test]
fn latex_format_shortcut_allows_whitespace_normalization_in_ordinary_comments() -> anyhow::Result<()>
{
    let (_directory, mut app) = application()?;
    let area = Rect::new(0, 0, 120, 35);
    let source = "%\tDOCUMENT DEFINITION\n\\begin{itemize}\n\\item Text\n\\end{itemize}\n";
    let expected = "%    DOCUMENT DEFINITION\n\\begin{itemize}\n    \\item Text\n\\end{itemize}\n";
    app.session.editor.replace_source(source);

    latex_format_shortcut(&mut app, area);
    assert_eq!(app.session.editor.source(), expected);
    Ok(())
}

#[test]
fn latex_format_shortcut_recovers_from_formatter_indentation_overflow() -> anyhow::Result<()> {
    let (_directory, mut app) = application()?;
    let area = Rect::new(0, 0, 120, 35);
    // At four spaces per level, 40 environments exceed the formatter's i8 width.
    let source = format!(
        "{}Nested entry\n{}",
        "\\begin{quote}\n".repeat(40),
        "\\end{quote}\n".repeat(40),
    );
    app.session.editor.replace_source(&source);
    app.session.editor.text.move_cursor(CursorMove::Jump(1, 0));
    let caret = app.session.editor.text.cursor();

    latex_format_shortcut(&mut app, area);
    assert_eq!(app.session.editor.source(), source);
    assert_eq!(app.session.editor.text.cursor(), caret);
    assert!(
        app.session.status.contains("could not"),
        "{}",
        app.session.status
    );

    app.handle_event(
        Event::Key(KeyEvent::new(KeyCode::Char('%'), KeyModifiers::NONE)),
        area,
    );
    assert_eq!(app.session.editor.text.lines()[1], "%\\begin{quote}");
    Ok(())
}

#[test]
fn latex_format_shortcut_preserves_crlf_and_refuses_mixed_endings() -> anyhow::Result<()> {
    let (_directory, mut app) = application()?;
    let area = Rect::new(0, 0, 120, 35);
    let source = "\\begin{itemize}\r\n\\item Text\r\n\\end{itemize}\r\n";
    let formatted = "\\begin{itemize}\r\n    \\item Text\r\n\\end{itemize}\r\n";
    let path = app.session.editor.path.clone();
    std::fs::write(&path, source)?;
    app.session.editor = Editor::open(path.clone())?;

    latex_format_shortcut(&mut app, area);
    assert_eq!(app.session.editor.source(), formatted);

    let mixed = source.replacen("\r\n", "\n", 1);
    std::fs::write(&path, &mixed)?;
    app.session.editor = Editor::open(path)?;
    latex_format_shortcut(&mut app, area);
    assert_eq!(app.session.editor.source(), mixed);
    assert!(app.session.status.contains("mixed line endings"));
    Ok(())
}

#[test]
fn latex_format_shortcut_protects_a_literal_environment_after_inline_verb() -> anyhow::Result<()> {
    let (_directory, mut app) = application()?;
    let area = Rect::new(0, 0, 120, 35);
    let source = "\\verb|x % y| \\begin{alltt}\n    exact leading spaces\n\\end{alltt}\n";
    app.session.editor.replace_source(source);

    latex_format_shortcut(&mut app, area);
    assert_eq!(app.session.editor.source(), source);
    assert!(
        app.session.status.contains("literal"),
        "{}",
        app.session.status
    );
    Ok(())
}

#[test]
fn latex_format_redo_is_cleared_by_same_text_and_empty_bracketed_paste() -> anyhow::Result<()> {
    let area = Rect::new(0, 0, 120, 35);
    let source = "A\\begin{itemize}\n\\item Text\n\\end{itemize}\n";

    for replacement in ["A", ""] {
        let (_directory, mut app) = application()?;
        app.session.editor.replace_source(source);
        latex_format_shortcut(&mut app, area);
        assert_ne!(app.session.editor.source(), source);
        let key = |code, modifiers| Event::Key(KeyEvent::new(code, modifiers));
        app.handle_event(key(KeyCode::Char('z'), KeyModifiers::CONTROL), area);
        app.session.editor.text.move_cursor(CursorMove::Top);
        app.handle_event(key(KeyCode::Right, KeyModifiers::SHIFT), area);
        app.handle_event(Event::Paste(replacement.into()), area);
        let replaced = format!("{replacement}{}", &source[1..]);
        assert_eq!(app.session.editor.source(), replaced);

        app.handle_event(key(KeyCode::Char('y'), KeyModifiers::CONTROL), area);
        assert_eq!(app.session.editor.source(), replaced);
    }
    Ok(())
}

#[test]
fn latex_format_redo_is_cleared_by_a_same_text_internal_clipboard_paste() -> anyhow::Result<()> {
    let (_directory, mut app) = application()?;
    let area = Rect::new(0, 0, 120, 35);
    let source = "A\\begin{itemize}\n\\item Text\n\\end{itemize}\n";
    let key = |code, modifiers| Event::Key(KeyEvent::new(code, modifiers));
    app.session.editor.replace_source(source);
    latex_format_shortcut(&mut app, area);
    assert_ne!(app.session.editor.source(), source);
    app.handle_event(key(KeyCode::Char('z'), KeyModifiers::CONTROL), area);
    app.session.editor.text.move_cursor(CursorMove::Top);
    app.handle_event(key(KeyCode::Right, KeyModifiers::SHIFT), area);
    app.session.editor.text.set_yank_text("A");

    app.handle_event(key(KeyCode::Insert, KeyModifiers::ALT), area);
    assert_eq!(app.session.editor.source(), source);
    app.handle_event(key(KeyCode::Char('y'), KeyModifiers::CONTROL), area);
    assert_eq!(app.session.editor.source(), source);
    Ok(())
}

#[test]
fn latex_format_undo_cannot_cross_a_boundary_with_evicted_native_edits() -> anyhow::Result<()> {
    let (_directory, mut app) = application()?;
    let area = Rect::new(0, 0, 120, 35);
    let source = "\\begin{itemize}\n\\item Text\n\\end{itemize}\n";
    app.session.editor.replace_source(source);
    latex_format_shortcut(&mut app, area);
    let formatted = app.session.editor.source();
    assert_ne!(formatted, source);

    app.session.editor.text.move_cursor(CursorMove::Top);
    let limit = app.session.editor.text.max_histories();
    for _ in 0..=limit {
        let insert = Event::Key(KeyEvent::new(KeyCode::Char('%'), KeyModifiers::NONE));
        app.handle_event(insert, area);
    }
    for _ in 0..=limit {
        let undo = Event::Key(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL));
        app.handle_event(undo, area);
    }

    assert_eq!(app.session.editor.source(), format!("%{formatted}"));
    Ok(())
}

#[test]
fn latex_format_and_undo_are_isolated_to_the_active_resume() -> anyhow::Result<()> {
    let (directory, mut app) = application()?;
    let area = Rect::new(0, 0, 120, 35);
    let first = app.session.editor.path.clone();
    let second = directory.path().join("second.tex");
    let source = "\\begin{itemize}\n\\item First draft\n\\end{itemize}\n";
    app.session.editor.replace_source(source);
    app.open_document(second.clone());
    app.session.editor.replace_source("Second unsaved draft");

    app.open_document(first.clone());
    latex_format_shortcut(&mut app, area);
    assert_ne!(app.session.editor.source(), source);
    app.open_document(second);
    assert_eq!(app.session.editor.source(), "Second unsaved draft");

    app.open_document(first);
    let undo = Event::Key(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL));
    app.handle_event(undo, area);
    assert_eq!(app.session.editor.source(), source);
    Ok(())
}

#[test]
fn latex_format_shortcut_respects_proposal_review() -> anyhow::Result<()> {
    let (_directory, mut app) = application()?;
    let area = Rect::new(0, 0, 120, 35);
    let source = "\\begin{itemize}\n\\item working copy\n\\end{itemize}\n";
    app.session.editor.replace_source(source);
    app.session.proposal_review = Some(ProposalReview::new(&ProposedEdit {
        source_before: source.into(),
        source_after: "Proposal".into(),
    }));

    latex_format_shortcut(&mut app, area);
    app.handle_event(
        Event::Key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)),
        area,
    );
    assert_eq!(app.session.editor.source(), source);
    assert!(
        app.session.status.contains("review"),
        "{}",
        app.session.status
    );
    assert!(app.session.proposal_review.is_some());
    Ok(())
}

#[test]
fn terminal_paste_preserves_line_breaks_in_editor_and_chat() -> anyhow::Result<()> {
    let (_directory, mut app) = application()?;
    let area = Rect::new(0, 0, 160, 45);
    let pasted = "first\rsecond\r\nthird\nfourth\r";
    let normalized = "first\nsecond\nthird\nfourth\n";
    let original = app.session.editor.source();

    app.focus = Focus::Editor;
    app.handle_event(Event::Paste(pasted.into()), area);
    assert_eq!(
        app.session.editor.source(),
        format!("{normalized}{original}")
    );

    app.focus = Focus::Assistant;
    app.handle_event(Event::Paste(pasted.into()), area);
    assert_eq!(app.session.assistant.input.lines().join("\n"), normalized);
    Ok(())
}

#[test]
fn chat_maximizes_and_restores_without_changing_documents_or_prompt() -> anyhow::Result<()> {
    let (_directory, mut app) = application()?;
    let source = app.session.editor.source();
    app.session.assistant.input.insert_str("Keep this draft");
    let toggle = |app: &mut App, area| {
        for (code, modifiers) in [
            (KeyCode::Char('x'), KeyModifiers::CONTROL),
            (KeyCode::Char('u'), KeyModifiers::NONE),
        ] {
            app.handle_event(Event::Key(KeyEvent::new(code, modifiers)), area);
        }
    };

    app.focus = Focus::Preview;
    toggle(&mut app, Rect::new(0, 0, 160, 45));
    assert!(app.session.column_expansion.is_none());
    app.focus = Focus::Assistant;

    for (width, height) in [(160, 45), (80, 30)] {
        let area = Rect::new(0, 0, width, height);
        let original = app.workspace_layout(area);
        toggle(&mut app, area);
        let expanded = app.workspace_layout(area);

        assert!(expanded.editor.is_empty());
        assert_eq!(
            expanded.assistant,
            original.assistant.union(original.editor)
        );
        assert_eq!(expanded.preview, original.preview);
        assert_eq!(expanded.projects, original.projects);

        let mut terminal = Terminal::new(TestBackend::new(width, height))?;
        terminal.draw(|frame| app.draw(frame))?;
        let text: String = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(text.contains(&format!("{} u Restore", app.prefix.label())));
        assert!(!text.contains("Maximized"));
        assert!(!text.contains("Split"));

        for (small_width, small_height) in [(1, 1), (30, 10)] {
            let mut small_terminal = Terminal::new(TestBackend::new(small_width, small_height))?;
            small_terminal.draw(|frame| app.draw(frame))?;
        }

        toggle(&mut app, area);
        let restored = app.workspace_layout(area);
        assert_eq!(restored.editor, original.editor);
        assert_eq!(restored.assistant, original.assistant);
        assert_eq!(app.session.editor.source(), source);
        assert_eq!(app.session.assistant.input.lines()[0], "Keep this draft");
    }
    Ok(())
}

#[test]
fn chat_link_opens_only_on_click_after_the_assistant_reply_is_drawn() -> anyhow::Result<()> {
    use crate::assistant_job::{AssistantReply, CompletedTask};
    use ratatui::style::Modifier;

    let (_directory, mut app) = application()?;
    let area = Rect::new(0, 0, 100, 35);
    let url = "https://example.com/license";
    let source = app.session.editor.source();

    app.focus = Focus::Assistant;
    let sender = app.session.assistant.pending_request(source);
    sender.send(CompletedTask {
        created_for_review: None,
        reply: Ok(AssistantReply {
            reply: format!("Read the [license]({url})."),
            proposed_tex: None,
        }),
        build: None,
    })?;
    app.receive_assistant();

    let mut terminal = Terminal::new(TestBackend::new(area.width, area.height))?;
    terminal.draw(|frame| app.draw(frame))?;
    let buffer = terminal.backend().buffer();
    let chat = app.workspace_layout(area).assistant;
    let link = chat
        .positions()
        .find(|&position| buffer[position].modifier.contains(Modifier::UNDERLINED))
        .expect("the assistant chat should show the link");

    app.session.status.clear();
    pane_mouse(
        &mut app,
        MouseEventKind::Down(MouseButton::Left),
        link.x,
        link.y,
        area,
    );
    assert!(app.session.status.is_empty());

    terminal.draw(|frame| app.draw(frame))?;
    pane_mouse(
        &mut app,
        MouseEventKind::Up(MouseButton::Left),
        link.x,
        link.y,
        area,
    );
    assert_eq!(app.session.status, format!("Opened chat link: {url}"));

    app.session.status.clear();
    app.handle_event(Event::Paste("Unsent draft".into()), area);
    let select_all = KeyEvent::new(KeyCode::Char('a'), KeyModifiers::SUPER);
    app.handle_event(Event::Key(select_all), area);
    assert!(app.session.assistant.input.is_selecting());

    terminal.draw(|frame| app.draw(frame))?;
    pane_mouse(
        &mut app,
        MouseEventKind::Down(MouseButton::Left),
        link.x,
        link.y,
        area,
    );
    let end = link.x + "license".len() as u16;
    pane_mouse(
        &mut app,
        MouseEventKind::Drag(MouseButton::Left),
        end,
        link.y,
        area,
    );
    pane_mouse(
        &mut app,
        MouseEventKind::Up(MouseButton::Left),
        end,
        link.y,
        area,
    );

    assert!(app.session.status.is_empty());
    assert!(!app.session.assistant.input.is_selecting());
    assert_eq!(app.session.assistant.take_copied_text(), "license");

    for copy in chat_copy_keys() {
        app.handle_event(Event::Key(copy), area);
        assert_eq!(app.session.assistant.take_copied_text(), "license");
    }

    app.handle_event(Event::Paste(" stays".into()), area);
    assert_eq!(app.session.assistant.input.lines(), &["Unsent draft stays"]);
    Ok(())
}

#[test]
fn chat_toggle_uses_reloaded_prefix_and_cancels_without_typing_action_keys() -> anyhow::Result<()> {
    let (directory, mut app) = application()?;
    app.settings_path = directory.path().join("config.toml");
    Settings {
        resume_folder: Some(directory.path().to_path_buf()),
        keybindings: crate::config::Keybindings {
            prefix: "ctrl+a".into(),
        },
        ..Settings::default()
    }
    .save(&app.settings_path)?;
    app.reload_settings()?;
    app.focus = Focus::Assistant;
    let area = Rect::new(0, 0, 160, 45);
    let prefix = Event::Key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL));
    let action = Event::Key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::NONE));

    app.handle_event(prefix.clone(), area);
    app.handle_event(
        Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
        area,
    );
    assert!(app.session.column_expansion != Some(Focus::Assistant) && !app.prefix.armed);

    app.handle_event(prefix.clone(), area);
    app.handle_event(action.clone(), area);
    assert!(app.session.column_expansion == Some(Focus::Assistant));
    assert_eq!(app.session.assistant.input.lines()[0], "");

    let mut terminal = Terminal::new(TestBackend::new(area.width, area.height))?;
    terminal.draw(|frame| app.draw(frame))?;
    let text: String = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect();
    assert!(
        text.split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .contains(&format!("{} u Restore", app.prefix.label()))
    );
    assert!(!text.contains("Alt+Z"));

    app.handle_event(prefix, area);
    app.handle_event(action, area);
    assert!(app.session.column_expansion != Some(Focus::Assistant));
    app.handle_key(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::ALT));
    assert!(app.session.column_expansion != Some(Focus::Assistant));
    Ok(())
}

#[test]
fn chat_header_click_toggles_and_editor_focus_restores_split() -> anyhow::Result<()> {
    let (_directory, mut app) = application()?;
    let area = Rect::new(0, 0, 160, 45);

    for expected in [true, false, true] {
        let layout = app.workspace_layout(area);
        let button = Assistant::maximize_button(
            pane_content(layout.assistant),
            app.session.column_expansion == Some(Focus::Assistant),
            &app.prefix.label(),
        );
        app.handle_event(
            Event::Mouse(event::MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: button.right() - 1,
                row: button.y,
                modifiers: KeyModifiers::NONE,
            }),
            area,
        );

        assert_eq!(
            app.session.column_expansion == Some(Focus::Assistant),
            expected
        );
        assert!(app.focus == Focus::Assistant);
    }

    app.handle_prefix_action(KeyCode::Char('k'), area);
    assert!(app.focus == Focus::Editor);
    assert!(app.session.column_expansion != Some(Focus::Assistant));
    assert!(!app.workspace_layout(area).editor.is_empty());
    Ok(())
}

#[test]
fn login_captures_typing_paste_and_cancel_without_editing_tex() -> anyhow::Result<()> {
    let (_directory, mut app) = application()?;
    let original = app.session.editor.source();
    let area = Rect::new(0, 0, 160, 50);
    app.focus = Focus::Assistant;
    app.session.assistant.input.insert_str("/logi");
    app.handle_event(
        Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        area,
    );
    assert!(app.session.assistant.login_open());
    app.handle_event(
        Event::Paste("text should not reach the editor".into()),
        area,
    );
    app.handle_event(
        Event::Key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE)),
        area,
    );
    let mut terminal = Terminal::new(TestBackend::new(area.width, area.height))?;
    terminal.draw(|frame| app.draw(frame))?;
    app.handle_event(
        Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
        area,
    );
    assert!(!app.session.assistant.login_open());
    assert_eq!(app.session.editor.source(), original);
    assert!(!app.session.assistant.is_running());
    Ok(())
}

#[test]
fn typing_q_edits_and_ctrl_q_checks_unsaved_work() -> anyhow::Result<()> {
    let (_directory, mut app) = application()?;
    assert!(!app.handle_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE)));
    assert!(app.session.editor.source().starts_with('q'));
    let quit = KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL);
    assert!(app.handle_key(quit));
    app.actions = Some(ActionMenu::for_resume("Example"));
    assert!(!app.handle_event(Event::Key(quit), Rect::new(0, 0, 160, 50)));
    assert!(app.quit_dialog.is_some());
    Ok(())
}

#[test]
fn plain_q_quits_navigation_panes_but_remains_text_in_inputs() -> anyhow::Result<()> {
    let (_directory, mut app) = application()?;
    let area = Rect::new(0, 0, 160, 50);
    let key = KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE);

    for focus in [Focus::Projects, Focus::Preview] {
        app.focus = focus;
        assert!(app.handle_event(Event::Key(key), area));

        let mut release = key;
        release.kind = ratatui::crossterm::event::KeyEventKind::Release;
        assert!(!app.handle_event(Event::Key(release), area));
    }

    app.focus = Focus::Editor;
    assert!(!app.handle_event(Event::Key(key), area));
    assert!(app.session.editor.source().starts_with('q'));

    app.focus = Focus::Assistant;
    assert!(!app.handle_event(Event::Key(key), area));
    assert_eq!(app.session.assistant.input.lines(), &["q"]);

    app.focus = Focus::Projects;
    app.open_project_dialog(Action::NewResume);
    let enter = Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    app.handle_event(enter, area);
    assert!(!app.handle_event(Event::Key(key), area));
    assert_eq!(
        app.project_dialog.as_ref().unwrap().name.lines(),
        &["New resumeq"]
    );
    Ok(())
}

#[test]
fn ctrl_c_quits_only_navigation_panes_without_a_dialog() -> anyhow::Result<()> {
    let (_directory, mut app) = application()?;
    let area = Rect::new(0, 0, 160, 50);
    let key = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);

    for focus in [Focus::Projects, Focus::Preview] {
        app.focus = focus;
        assert!(app.handle_event(Event::Key(key), area));
    }

    app.session.assistant.input.insert_str("Keep this draft");
    app.focus = Focus::Editor;
    assert!(!app.handle_event(Event::Key(key), area));
    assert_eq!(app.session.assistant.input.lines(), &["Keep this draft"]);

    app.focus = Focus::Projects;
    app.open_project_dialog(Action::NewResume);
    for focus in [Focus::Projects, Focus::Assistant] {
        app.focus = focus;
        assert!(!app.handle_event(Event::Key(key), area));
        assert!(app.project_dialog.is_some());
        assert_eq!(app.session.assistant.input.lines(), &["Keep this draft"]);
    }
    Ok(())
}

#[test]
fn ctrl_c_clears_the_multiline_chat_draft_and_keeps_focus() -> anyhow::Result<()> {
    let (_directory, mut app) = application()?;
    let area = Rect::new(0, 0, 160, 50);
    let source = app.session.editor.source();
    app.focus = Focus::Assistant;
    app.handle_event(Event::Paste("First line\nSecond line\n".into()), area);
    app.session.assistant.input.move_cursor(CursorMove::Top);

    let clear = Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
    assert!(!app.handle_event(clear, area));
    assert!(app.session.assistant.input.is_empty());
    assert_eq!(app.session.assistant.input.cursor(), (0, 0));
    assert!(app.focus == Focus::Assistant);
    assert_eq!(app.session.editor.source(), source);

    app.handle_event(
        Event::Key(KeyEvent::new(KeyCode::Char('N'), KeyModifiers::SHIFT)),
        area,
    );
    assert_eq!(app.session.assistant.input.lines(), &["N"]);
    Ok(())
}

fn chat_copy_keys() -> [KeyEvent; 4] {
    [
        KeyEvent::new(KeyCode::Char('c'), KeyModifiers::SUPER),
        KeyEvent::new(
            KeyCode::Char('C'),
            KeyModifiers::CONTROL | KeyModifiers::SHIFT,
        ),
        KeyEvent::new(KeyCode::Insert, KeyModifiers::CONTROL),
        KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
    ]
}

#[test]
fn chat_copy_shortcuts_preserve_multiline_drafts_and_ignore_empty_ranges() -> anyhow::Result<()> {
    let (_directory, mut app) = application()?;
    let area = Rect::new(0, 0, 120, 35);
    let draft = "First line\n李e\u{301}";
    app.focus = Focus::Assistant;
    app.handle_event(Event::Paste(draft.into()), area);

    for copy in chat_copy_keys() {
        let select_all = KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL);
        app.handle_event(Event::Key(select_all), area);
        app.handle_event(Event::Key(copy), area);
        assert_eq!(app.session.assistant.take_copied_text(), draft);
        assert_eq!(app.session.assistant.input.lines().join("\n"), draft);
    }

    let left = KeyEvent::new(KeyCode::Left, KeyModifiers::SHIFT);
    let right = KeyEvent::new(KeyCode::Right, KeyModifiers::SHIFT);
    let command_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::SUPER);
    app.handle_event(Event::Key(left), area);
    app.handle_event(Event::Key(command_c), area);
    assert_eq!(app.session.assistant.take_copied_text(), "e\u{301}");

    app.handle_event(Event::Key(left), area);
    app.handle_event(Event::Key(right), area);
    app.handle_event(Event::Key(command_c), area);
    assert_eq!(app.session.assistant.input.lines().join("\n"), draft);
    assert!(app.session.assistant.take_copied_text().is_empty());
    Ok(())
}

#[test]
fn draft_selection_keeps_accents_and_existing_line_shortcuts() -> anyhow::Result<()> {
    let (_directory, mut app) = application()?;
    let area = Rect::new(0, 0, 120, 35);
    app.focus = Focus::Assistant;
    app.handle_event(Event::Paste("one two e\u{301}".into()), area);

    let left = |modifiers| Event::Key(KeyEvent::new(KeyCode::Left, modifiers));
    let copy = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::SUPER);
    app.handle_event(left(KeyModifiers::NONE), area);
    app.handle_event(left(KeyModifiers::SHIFT), area);
    app.handle_event(Event::Key(copy), area);
    assert_eq!(app.session.assistant.take_copied_text(), "e\u{301}");

    app.handle_event(Event::Paste("three".into()), area);
    let line = KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SHIFT;
    app.handle_event(left(line), area);
    app.handle_event(Event::Key(copy), area);
    assert_eq!(app.session.assistant.take_copied_text(), "one two three");
    Ok(())
}

#[test]
fn shift_left_across_newline_leaves_the_previous_grapheme_intact() -> anyhow::Result<()> {
    let (_directory, mut app) = application()?;
    let area = Rect::new(0, 0, 120, 35);
    app.focus = Focus::Assistant;
    app.handle_event(Event::Paste("e\u{301}\nx".into()), area);

    let home = KeyEvent::new(KeyCode::Home, KeyModifiers::NONE);
    let select_left = KeyEvent::new(KeyCode::Left, KeyModifiers::SHIFT);
    app.handle_event(Event::Key(home), area);
    app.handle_event(Event::Key(select_left), area);
    app.handle_event(Event::Paste("!".into()), area);

    assert_eq!(app.session.assistant.input.lines(), &["e\u{301}!x"]);
    Ok(())
}

#[test]
fn plain_arrows_and_escape_collapse_draft_selection() -> anyhow::Result<()> {
    let area = Rect::new(0, 0, 120, 35);
    for (code, expected) in [
        (KeyCode::Esc, "a!bc"),
        (KeyCode::Left, "a!bc"),
        (KeyCode::Right, "abc!"),
    ] {
        let (_directory, mut app) = application()?;
        app.focus = Focus::Assistant;
        app.handle_event(Event::Paste("abc".into()), area);

        let select_left = KeyEvent::new(KeyCode::Left, KeyModifiers::SHIFT);
        app.handle_event(Event::Key(select_left), area);
        app.handle_event(Event::Key(select_left), area);

        let collapse = KeyEvent::new(code, KeyModifiers::NONE);
        app.handle_event(Event::Key(collapse), area);
        app.handle_event(Event::Paste("!".into()), area);
        assert_eq!(app.session.assistant.input.lines(), &[expected], "{code:?}");
    }
    Ok(())
}

#[test]
fn ctrl_c_copies_the_composer_selection_before_clearing() -> anyhow::Result<()> {
    let (_directory, mut app) = application()?;
    let area = Rect::new(0, 0, 160, 50);
    app.focus = Focus::Assistant;
    app.handle_event(Event::Paste("First line\nSecond line".into()), area);
    app.handle_event(
        Event::Key(KeyEvent::new(KeyCode::Home, KeyModifiers::SHIFT)),
        area,
    );

    let copy = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert!(!app.handle_event(Event::Key(copy), area));
    assert_eq!(
        app.session.assistant.input.lines(),
        &["First line", "Second line"]
    );
    assert_eq!(app.session.assistant.take_copied_text(), "Second line");
    assert_eq!(app.session.assistant.input.yank_text(), "Second line");

    let mut repeat = copy;
    repeat.kind = ratatui::crossterm::event::KeyEventKind::Repeat;
    assert!(!app.handle_event(Event::Key(repeat), area));
    assert_eq!(
        app.session.assistant.input.lines(),
        &["First line", "Second line"]
    );

    assert!(!app.handle_event(Event::Key(copy), area));
    assert!(app.session.assistant.input.is_empty());
    assert_eq!(app.session.assistant.input.yank_text(), "Second line");
    Ok(())
}

#[test]
fn running_chat_request_keeps_its_draft_and_escape_cancels() -> anyhow::Result<()> {
    let (_directory, mut app) = application()?;
    let area = Rect::new(0, 0, 160, 50);
    app.focus = Focus::Assistant;
    let source = app.session.editor.source();
    let _pending = app.session.assistant.pending_request(source);
    app.handle_event(Event::Paste("Next draft\nMore detail".into()), area);

    let control_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert!(!app.handle_event(Event::Key(control_c), area));
    assert!(app.session.assistant.is_running());
    assert_eq!(
        app.session.assistant.input.lines(),
        &["Next draft", "More detail"]
    );

    let escape = Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert!(!app.handle_event(escape, area));
    assert!(!app.session.assistant.is_running());
    assert_eq!(
        app.session.assistant.input.lines(),
        &["Next draft", "More detail"]
    );

    assert!(!app.handle_event(Event::Key(control_c), area));
    assert!(app.session.assistant.input.is_empty());
    Ok(())
}

#[test]
fn configured_prefix_quits_from_each_pane() -> anyhow::Result<()> {
    let (_directory, mut app) = application()?;
    let area = Rect::new(0, 0, 160, 50);
    app.prefix = Prefix::new("ctrl+a")?;

    for focus in [
        Focus::Projects,
        Focus::Editor,
        Focus::Preview,
        Focus::Assistant,
    ] {
        app.focus = focus;
        assert!(!app.handle_event(
            Event::Key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL)),
            area,
        ));
        assert!(app.handle_event(
            Event::Key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE)),
            area,
        ));
    }

    assert_eq!(app.session.editor.source(), "Original document");
    assert_eq!(app.session.assistant.input.lines(), &[""]);
    Ok(())
}

#[test]
fn export_rejects_stale_buffers_and_modal_typing_does_not_edit_source() -> anyhow::Result<()> {
    let (_directory, mut app) = application()?;
    app.session.rendered_source = Some(app.session.editor.source());
    app.session.rendered_pdf = Some(app.session.editor.path.with_extension("pdf"));
    app.open_export();
    assert!(app.export.is_some());
    let original = app.session.editor.source();
    app.handle_event(
        Event::Paste("new destination".into()),
        Rect::new(0, 0, 160, 50),
    );
    assert_eq!(app.session.editor.source(), original);
    app.handle_event(
        Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
        Rect::new(0, 0, 160, 50),
    );
    app.session.editor.text.insert_str("changed");
    app.open_export();
    assert!(app.export.is_none());
    assert!(app.session.status.contains("Build the current"));
    Ok(())
}

#[test]
fn application_actions_bypass_editor_shortcuts_and_use_the_configured_prefix() -> anyhow::Result<()>
{
    let (_directory, mut app) = application()?;
    let area = Rect::new(0, 0, 160, 45);
    let source = app.session.editor.source();
    app.handle_control_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::CONTROL));
    assert!(app.focus == Focus::Assistant);
    app.handle_prefix_action(KeyCode::Char('k'), area);
    assert!(app.focus == Focus::Editor);
    app.session.rendered_source = Some(source.clone());
    app.session.rendered_pdf = Some(app.session.editor.path.with_extension("pdf"));
    app.open_export();
    assert!(app.export.is_some());
    app.export = None;
    app.session.editor.text.insert_str("Saved through prefix ");
    app.prefix = Prefix::new("ctrl+s")?;
    for (code, modifiers) in [
        (KeyCode::Char('s'), KeyModifiers::CONTROL),
        (KeyCode::Char('w'), KeyModifiers::NONE),
    ] {
        app.handle_event(Event::Key(KeyEvent::new(code, modifiers)), area);
    }
    assert!(!app.session.editor.is_modified());
    assert_eq!(
        std::fs::read_to_string(&app.session.editor.path)?,
        app.session.editor.source()
    );
    assert!(app.session.editor.source().ends_with(&source));
    Ok(())
}

#[test]
fn assistant_focus_keeps_chat_input_out_of_the_document() -> anyhow::Result<()> {
    let (_directory, mut app) = application()?;
    let original = app.session.editor.source();
    app.handle_prefix_action(KeyCode::Char('c'), Rect::new(0, 0, 160, 50));
    app.handle_event(
        Event::Paste("Shorten these bullets".into()),
        Rect::new(0, 0, 160, 50),
    );
    assert_eq!(app.session.editor.source(), original);
    assert_eq!(
        app.session.assistant.input.lines(),
        &["Shorten these bullets"]
    );
    app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT));
    assert_eq!(app.session.assistant.input.lines().len(), 2);
    app.handle_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::CONTROL));
    assert_eq!(app.session.assistant.input.lines().len(), 3);
    assert!(app.focus == Focus::Assistant);
    Ok(())
}

#[test]
fn control_j_splits_chat_input_without_sending_or_changing_focus() -> anyhow::Result<()> {
    let (_directory, mut app) = application()?;
    let area = Rect::new(0, 0, 160, 50);
    let original = app.session.editor.source();
    app.handle_prefix_action(KeyCode::Char('j'), area);
    app.handle_event(Event::Paste("First second".into()), area);
    app.session
        .assistant
        .input
        .move_cursor(CursorMove::Jump(0, 6));

    app.handle_event(
        Event::Key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::CONTROL)),
        area,
    );
    app.handle_event(Event::Paste("Next ".into()), area);

    assert_eq!(
        app.session.assistant.input.lines(),
        &["First ", "Next second"]
    );
    assert!(app.focus == Focus::Assistant);
    assert!(!app.session.assistant.is_running());
    assert_eq!(app.session.editor.source(), original);
    Ok(())
}

#[test]
fn export_rechecks_snapshot_before_writing() -> anyhow::Result<()> {
    let (_directory, mut app) = application()?;
    app.session.rendered_source = Some(app.session.editor.source());
    app.session.rendered_pdf = Some(app.session.editor.path.with_extension("pdf"));
    app.open_export();
    app.session.rendered_source = Some("A different completed build".into());
    app.finish_export();
    assert!(app.export.is_none());
    assert!(app.session.status.contains("PDF changed"));

    Ok(())
}

#[test]
fn narrow_workspace_keeps_chat_below_the_upper_pane() -> anyhow::Result<()> {
    let (_directory, mut app) = application()?;
    for (width, height) in [(80, 24), (90, 42)] {
        let area = Rect::new(0, 0, width, height);
        for focus in [
            Focus::Editor,
            Focus::Assistant,
            Focus::Preview,
            Focus::Projects,
        ] {
            app.focus = focus;
            let layout = WorkspaceLayout::new(area, true, focus);
            let upper = match focus {
                Focus::Preview => layout.preview,
                Focus::Projects => layout.projects.union(layout.files),
                _ => layout.editor,
            };
            assert_eq!(upper.bottom(), layout.assistant.y);
            assert_eq!(layout.assistant.bottom(), layout.status.y);
            assert_eq!(layout.assistant.width, area.width);
            let mut terminal = Terminal::new(TestBackend::new(width, height))?;
            terminal.draw(|frame| app.draw(frame))?;
            let text: String = terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(|cell| cell.symbol())
                .collect();
            assert!(text.contains("texo / chat"));
            assert!(text.contains("Ask Texo"));
            if matches!(focus, Focus::Editor | Focus::Assistant) {
                assert!(text.contains("Original document"));
            }
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires Poppler"]
fn pdf_zoom_mouse_and_keyboard_events_leave_editor_and_other_preview_untouched()
-> anyhow::Result<()> {
    let (_directory, mut app) = application()?;
    let pdf = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/two-pages.pdf");
    let pages = texo::pdf::PdfPages::render(&pdf, &std::sync::atomic::AtomicBool::new(false))?;
    app.session.preview.set_pages(pages)?;
    let area = Rect::new(0, 0, 160, 50);
    let preview = app.workspace_layout(area).preview;
    let source = app.session.editor.source();
    let mut terminal = Terminal::new(TestBackend::new(area.width, area.height))?;
    terminal.draw(|frame| app.draw(frame))?;
    let preparing: String = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect();
    assert!(preparing.contains("Loading PDF…"));
    assert!(!preparing.contains("Preparing PDF"));
    assert!(!preparing.contains("Updating…"));

    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while app.session.preview.is_preparing() {
        anyhow::ensure!(
            std::time::Instant::now() < deadline,
            "Preview preparation stalled"
        );
        std::thread::sleep(Duration::from_millis(5));
        terminal.draw(|frame| app.draw(frame))?;
    }
    let prepared: String = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect();
    assert!(!prepared.contains("Updating…"));

    let wheel = |kind, modifiers, column| {
        Event::Mouse(event::MouseEvent {
            kind,
            column,
            row: preview.y + 5,
            modifiers,
        })
    };

    app.handle_event(
        wheel(
            MouseEventKind::ScrollUp,
            KeyModifiers::CONTROL,
            preview.x + 5,
        ),
        area,
    );
    assert_eq!(app.session.preview.zoom_percent(), 120);
    assert_eq!(app.session.proposed_preview.zoom_percent(), 100);
    app.handle_event(
        wheel(
            MouseEventKind::ScrollDown,
            KeyModifiers::NONE,
            preview.x + 5,
        ),
        area,
    );
    assert_eq!(app.session.preview.zoom_percent(), 120);
    app.handle_event(
        wheel(MouseEventKind::ScrollUp, KeyModifiers::CONTROL, 0),
        area,
    );
    assert_eq!(app.session.preview.zoom_percent(), 120);

    app.focus = Focus::Preview;
    for (key, expected) in [('+', 140), ('-', 120), ('0', 100)] {
        app.handle_event(
            Event::Key(KeyEvent::new(KeyCode::Char(key), KeyModifiers::NONE)),
            area,
        );
        assert_eq!(app.session.preview.zoom_percent(), expected);
    }
    assert_eq!(app.session.editor.source(), source);

    app.focus = Focus::Assistant;
    app.handle_event(
        Event::Key(KeyEvent::new(KeyCode::Char('+'), KeyModifiers::NONE)),
        area,
    );
    assert_eq!(app.session.assistant.input.lines().join(""), "+");
    assert_eq!(app.session.preview.zoom_percent(), 100);
    Ok(())
}

#[test]
fn clicking_the_composer_right_edge_keeps_typing_and_enter_still_submits_commands()
-> anyhow::Result<()> {
    let (_directory, mut app) = application()?;
    let area = Rect::new(0, 0, 160, 45);
    app.session.assistant.input.insert_str("/settings");
    let source = app.session.editor.source();
    let mut terminal = Terminal::new(TestBackend::new(area.width, area.height))?;
    terminal.draw(|frame| app.draw(frame))?;
    let layout = app.workspace_layout(area);
    let chat = pane_content(layout.assistant);
    let input = app.session.assistant.input_area(chat);

    app.handle_event(
        Event::Mouse(event::MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: input.right() - 2,
            row: input.y + 1,
            modifiers: KeyModifiers::NONE,
        }),
        area,
    );

    assert!(app.settings.is_none());
    assert_eq!(app.session.assistant.input.lines(), &["/settings"]);
    app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(app.settings.is_some());
    assert_eq!(app.session.editor.source(), source);
    Ok(())
}

#[test]
#[ignore = "requires Poppler"]
fn pdf_drag_captures_motion_until_release_and_excludes_header_and_dialogs() -> anyhow::Result<()> {
    use ratatui::layout::Position;

    for expanded in [false, true] {
        let (_directory, mut app) = application()?;
        app.session.preview.set_pages(texo::pdf::PdfPages::render(
            std::path::Path::new("tests/fixtures/two-pages.pdf"),
            &std::sync::atomic::AtomicBool::new(false),
        )?)?;
        let area = Rect::new(0, 0, 160, 50);
        app.focus = Focus::Preview;
        if expanded {
            pane_prefix(&mut app, 'z', KeyModifiers::NONE, area);
        }
        let body = app.preview_body_area(app.preview_area(area));
        let pointer = Position::new(body.x + 8, body.y + 6);
        let mut terminal = Terminal::new(TestBackend::new(area.width, area.height))?;
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while app.session.preview.is_preparing() {
            terminal.draw(|frame| app.draw(frame))?;
            anyhow::ensure!(
                std::time::Instant::now() < deadline,
                "Preview did not become ready"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        let mouse = |kind, point: Position| {
            Event::Mouse(event::MouseEvent {
                kind,
                column: point.x,
                row: point.y,
                modifiers: KeyModifiers::NONE,
            })
        };

        app.handle_event(
            mouse(MouseEventKind::Down(MouseButton::Left), pointer),
            area,
        );
        assert!(app.focus == Focus::Preview);
        assert!(app.session.preview.drag_to(pointer));
        let source = app.session.editor.source();
        app.handle_event(
            mouse(
                MouseEventKind::Drag(MouseButton::Left),
                Position::new(30, 10),
            ),
            area,
        );
        assert_eq!(app.session.editor.source(), source);
        assert!(app.focus == Focus::Preview);
        app.handle_event(
            mouse(MouseEventKind::Up(MouseButton::Left), Position::new(30, 10)),
            area,
        );
        assert!(!app.session.preview.drag_to(pointer));

        let header = Position::new(body.x + 5, body.y - 1);
        app.handle_event(mouse(MouseEventKind::Down(MouseButton::Left), header), area);
        assert!(!app.session.preview.drag_to(pointer));

        app.handle_event(
            mouse(MouseEventKind::Down(MouseButton::Left), pointer),
            area,
        );
        app.handle_event(Event::Resize(120, 40), area);
        assert!(!app.session.preview.drag_to(pointer));

        app.handle_event(
            mouse(MouseEventKind::Down(MouseButton::Left), pointer),
            area,
        );
        let initial_zoom = app.session.preview.zoom_percent();
        app.handle_event(
            Event::Key(KeyEvent::new(KeyCode::Char('+'), KeyModifiers::NONE)),
            area,
        );
        let keyboard_zoom = app.session.preview.zoom_percent();
        assert!(keyboard_zoom > initial_zoom);
        app.handle_event(
            Event::Mouse(event::MouseEvent {
                kind: MouseEventKind::ScrollUp,
                column: pointer.x,
                row: pointer.y,
                modifiers: KeyModifiers::CONTROL,
            }),
            area,
        );
        assert!(app.session.preview.zoom_percent() > keyboard_zoom);
        app.handle_event(
            Event::Key(KeyEvent::new(KeyCode::Char('0'), KeyModifiers::NONE)),
            area,
        );
        assert!(app.session.preview.zoom_percent() < keyboard_zoom);

        app.handle_event(
            Event::Key(KeyEvent::new(KeyCode::Char('?'), KeyModifiers::NONE)),
            area,
        );
        assert!(app.settings.is_some());
        assert!(!app.session.preview.drag_to(pointer));
    }
    Ok(())
}

#[test]
fn only_the_visible_chat_maximize_control_handles_clicks() -> anyhow::Result<()> {
    let (_directory, mut app) = application()?;
    let area = Rect::new(0, 0, 160, 45);

    for prefix in ["ctrl+x", "alt+a"] {
        app.prefix = crate::keybindings::Prefix::new(prefix)?;

        for maximized in [false, true] {
            app.focus = Focus::Assistant;
            app.session.column_expansion = maximized.then_some(Focus::Assistant);
            let layout = app.workspace_layout(area);
            let body = pane_content(layout.assistant);
            let button = Assistant::maximize_button(body, maximized, &app.prefix.label());

            // The title, the gap before the shortcut, and pane padding must not toggle.
            for column in [body.x, button.x - 1, button.right(), body.right() - 1] {
                app.handle_event(
                    Event::Mouse(event::MouseEvent {
                        kind: MouseEventKind::Down(MouseButton::Left),
                        column,
                        row: button.y,
                        modifiers: KeyModifiers::NONE,
                    }),
                    area,
                );
                assert_eq!(
                    app.session.column_expansion == Some(Focus::Assistant),
                    maximized
                );
            }

            // Both the shortcut keycap and the trailing action text are clickable.
            for column in [button.x, button.right() - 1] {
                app.session.column_expansion = maximized.then_some(Focus::Assistant);
                app.handle_event(
                    Event::Mouse(event::MouseEvent {
                        kind: MouseEventKind::Down(MouseButton::Left),
                        column,
                        row: button.y,
                        modifiers: KeyModifiers::NONE,
                    }),
                    area,
                );
                assert_eq!(
                    app.session.column_expansion == Some(Focus::Assistant),
                    !maximized
                );
            }
        }
    }
    Ok(())
}

fn pane_prefix(app: &mut App, character: char, modifiers: KeyModifiers, area: Rect) {
    app.handle_event(
        Event::Key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL)),
        area,
    );
    app.handle_event(
        Event::Key(KeyEvent::new(KeyCode::Char(character), modifiers)),
        area,
    );
}

#[test]
fn directional_prefix_selects_neighbors_without_editing_chat() -> anyhow::Result<()> {
    let (_directory, mut app) = application()?;
    let area = Rect::new(0, 0, 160, 45);
    app.focus = Focus::Assistant;
    app.session.assistant.input.insert_str("Keep this prompt");
    let source = app.session.editor.source();

    for (character, expected) in [
        ('k', Focus::Editor),
        ('j', Focus::Assistant),
        ('l', Focus::Preview),
        ('l', Focus::Preview),
        ('h', Focus::Editor),
        ('h', Focus::Projects),
        ('h', Focus::Projects),
        ('l', Focus::Editor),
        ('j', Focus::Assistant),
    ] {
        pane_prefix(&mut app, character, KeyModifiers::NONE, area);
        assert!(app.focus == expected, "prefix {character}");
    }

    assert_eq!(app.session.assistant.input.lines(), &["Keep this prompt"]);
    assert_eq!(app.session.editor.source(), source);

    app.session.column_expansion = Some(Focus::Assistant);
    pane_prefix(&mut app, 'k', KeyModifiers::NONE, area);
    assert!(app.focus == Focus::Editor);
    assert!(app.session.column_expansion != Some(Focus::Assistant));
    Ok(())
}

#[test]
fn moving_right_from_tree_prefers_editor_across_layouts_and_expansions() -> anyhow::Result<()> {
    for area in [
        Rect::new(0, 0, 160, 45),
        Rect::new(0, 0, 70, 30),
        Rect::new(0, 0, 40, 10),
    ] {
        for expansion in [None, Some(Focus::Assistant), Some(Focus::Editor)] {
            for history_focused in [false, true] {
                let (_directory, mut app) = application()?;
                app.focus = Focus::Projects;
                app.projects.history_focused = history_focused;
                app.session.column_expansion = expansion;
                app.pane_sizes.editor = Some(workspace_view::MIN_EDITOR_HEIGHT);
                app.session.assistant.input.insert_str("Keep this prompt");
                let source = app.session.editor.source();

                pane_prefix(&mut app, 'l', KeyModifiers::NONE, area);

                assert!(app.focus == Focus::Editor);
                assert!(!app.workspace_layout(area).editor.is_empty());
                assert!(app.session.column_expansion != Some(Focus::Assistant));
                assert_eq!(app.session.editor.source(), source);
                assert_eq!(app.session.assistant.input.lines(), &["Keep this prompt"]);
            }
        }
    }
    Ok(())
}

#[test]
fn resize_moves_dividers_like_tmux_from_either_side() -> anyhow::Result<()> {
    let (_directory, mut app) = application()?;
    let area = Rect::new(0, 0, 160, 80);
    let step = super::pane_navigation::PANE_RESIZE_CELLS;
    app.session.assistant.input.insert_str("Keep this prompt");

    for modifiers in [KeyModifiers::NONE, KeyModifiers::SHIFT] {
        for focus in [Focus::Editor, Focus::Assistant, Focus::Preview] {
            app.focus = focus;
            app.pane_sizes = PaneSizes::default();
            let before = app.workspace_layout(area);

            pane_prefix(&mut app, 'L', modifiers, area);
            let after = app.workspace_layout(area);
            assert_eq!(after.preview.x, before.preview.x + step);
            assert_eq!(after.preview.width, before.preview.width - step);
            assert_eq!(after.projects, before.projects);

            pane_prefix(&mut app, 'H', modifiers, area);
            assert_eq!(app.workspace_layout(area).preview, before.preview);
            assert!(app.focus == focus);
        }

        for focus in [Focus::Editor, Focus::Assistant] {
            app.focus = focus;
            app.pane_sizes = PaneSizes::default();
            let before = app.workspace_layout(area);

            pane_prefix(&mut app, 'J', modifiers, area);
            let after = app.workspace_layout(area);
            assert_eq!(after.editor.height, before.editor.height + step);
            assert_eq!(after.assistant.height, before.assistant.height - step);

            pane_prefix(&mut app, 'K', modifiers, area);
            assert_eq!(app.workspace_layout(area).assistant, before.assistant);
            assert!(app.focus == focus);
        }

        app.focus = Focus::Projects;
        app.pane_sizes = PaneSizes::default();
        let before = app.workspace_layout(area);
        pane_prefix(&mut app, 'H', modifiers, area);
        assert_eq!(
            app.workspace_layout(area).projects.width,
            before.projects.width - step
        );
        pane_prefix(&mut app, 'L', modifiers, area);
        assert_eq!(app.workspace_layout(area).projects, before.projects);
    }

    assert_eq!(app.session.assistant.input.lines(), &["Keep this prompt"]);
    Ok(())
}

#[test]
fn resize_can_repeat_without_prefix_and_typing_ends_the_repeat_sequence() -> anyhow::Result<()> {
    let (_directory, mut app) = application()?;
    let area = Rect::new(0, 0, 160, 45);
    app.focus = Focus::Assistant;
    let before = app.workspace_layout(area);
    pane_prefix(&mut app, 'L', KeyModifiers::SHIFT, area);
    app.handle_event(
        Event::Key(KeyEvent::new(KeyCode::Char('L'), KeyModifiers::SHIFT)),
        area,
    );
    assert_eq!(
        app.workspace_layout(area).preview.width,
        before.preview.width - 2 * super::pane_navigation::PANE_RESIZE_CELLS
    );
    assert_eq!(app.session.assistant.input.lines(), &[""]);

    for character in ['a', 'L'] {
        app.handle_event(
            Event::Key(KeyEvent::new(KeyCode::Char(character), KeyModifiers::NONE)),
            area,
        );
    }
    assert_eq!(app.session.assistant.input.lines(), &["aL"]);
    Ok(())
}

#[test]
fn pane_bindings_respect_hidden_panes_and_small_terminal_limits() -> anyhow::Result<()> {
    let (_directory, mut app) = application()?;
    let area = Rect::new(0, 0, 160, 45);
    app.projects_visible = false;
    app.focus = Focus::Editor;
    pane_prefix(&mut app, 'h', KeyModifiers::NONE, area);
    assert!(app.focus == Focus::Editor);

    app.focus = Focus::Assistant;
    for _ in 0..100 {
        pane_prefix(&mut app, 'L', KeyModifiers::SHIFT, area);
        pane_prefix(&mut app, 'K', KeyModifiers::SHIFT, area);
    }
    let layout = app.workspace_layout(area);
    assert_eq!(layout.preview.width, workspace_view::MIN_PANE_WIDTH);
    assert_eq!(layout.editor.height, workspace_view::MIN_EDITOR_HEIGHT);

    for (width, height) in [(80, 30), (100, 21), (1, 1), (160, 45)] {
        let area = Rect::new(0, 0, width, height);
        for character in ['h', 'j', 'k', 'l', 'H', 'J', 'K', 'L'] {
            pane_prefix(&mut app, character, KeyModifiers::NONE, area);
            let mut terminal = Terminal::new(TestBackend::new(width, height))?;
            terminal.draw(|frame| app.draw(frame))?;
        }
    }
    Ok(())
}

#[test]
fn custom_prefix_controls_panes_from_chat_in_a_narrow_layout() -> anyhow::Result<()> {
    let (_directory, mut app) = application()?;
    let area = Rect::new(0, 0, 80, 30);
    app.prefix = crate::keybindings::Prefix::new("alt+a")?;
    app.focus = Focus::Assistant;
    app.session.assistant.input.insert_str("Keep this prompt");
    let before = app.workspace_layout(area);

    for character in ['K', 'k', 'j'] {
        app.handle_event(
            Event::Key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::ALT)),
            area,
        );
        let modifiers = if character.is_ascii_uppercase() {
            KeyModifiers::SHIFT
        } else {
            KeyModifiers::NONE
        };
        app.handle_event(
            Event::Key(KeyEvent::new(KeyCode::Char(character), modifiers)),
            area,
        );
        if character == 'k' {
            assert!(app.focus == Focus::Editor);
        } else {
            assert!(app.focus == Focus::Assistant);
        }
    }

    assert!(app.workspace_layout(area).assistant.height > before.assistant.height);
    assert_eq!(app.session.assistant.input.lines(), &["Keep this prompt"]);
    Ok(())
}

#[test]
fn pane_sizes_restore_in_a_new_instance_without_changing_config() -> anyhow::Result<()> {
    let (directory, mut app) = application()?;
    let path = directory.path().join("state/layout.json");
    let config = directory.path().join("config.toml");
    Settings::default().save(&config)?;
    let original_config = std::fs::read(&config)?;
    app.settings_path = config.clone();
    app.restore_layout(path.clone());
    assert!(!path.exists());
    let area = Rect::new(0, 0, 160, 80);

    app.focus = Focus::Projects;
    pane_prefix(&mut app, 'L', KeyModifiers::SHIFT, area);
    app.focus = Focus::Assistant;
    pane_prefix(&mut app, 'L', KeyModifiers::SHIFT, area);
    pane_prefix(&mut app, 'J', KeyModifiers::SHIFT, area);
    let expected = app.workspace_layout(area);
    drop(app);

    let (_other_directory, mut restored) = application()?;
    restored.restore_layout(path);
    let actual = restored.workspace_layout(area);
    assert_eq!(actual.projects, expected.projects);
    assert_eq!(actual.editor, expected.editor);
    assert_eq!(actual.assistant, expected.assistant);
    assert_eq!(actual.preview, expected.preview);
    assert_eq!(std::fs::read(config)?, original_config);
    Ok(())
}

#[test]
fn restored_sizes_fit_smaller_terminals_without_overwriting_saved_dimensions() -> anyhow::Result<()>
{
    let (directory, mut app) = application()?;
    let path = directory.path().join("layout.json");
    let sizes = PaneSizes {
        sidebar: Some(u16::MAX),
        preview: Some(u16::MAX),
        editor: Some(u16::MAX),
    };
    sizes.save(&path)?;
    app.restore_layout(path.clone());

    for (width, height) in [(160, 45), (100, 21), (80, 30), (1, 1)] {
        let area = Rect::new(0, 0, width, height);
        let layout = app.workspace_layout(area);
        for pane in [
            layout.projects,
            layout.files,
            layout.editor,
            layout.assistant,
            layout.preview,
        ] {
            assert!(pane.right() <= area.right());
            assert!(pane.bottom() <= area.bottom());
        }

        if width >= 100 {
            assert!(layout.editor.width >= workspace_view::MIN_PANE_WIDTH);
            assert!(layout.preview.width >= workspace_view::MIN_PANE_WIDTH);
            assert!(layout.editor.height >= workspace_view::MIN_EDITOR_HEIGHT);
            assert!(layout.assistant.height >= workspace_view::MIN_CHAT_HEIGHT);
        }

        let mut terminal = Terminal::new(TestBackend::new(width, height))?;
        terminal.draw(|frame| app.draw(frame))?;
    }

    assert!(PaneSizes::load(&path) == sizes);
    Ok(())
}

#[test]
fn focused_editor_owns_typing_selection_navigation_and_history() -> anyhow::Result<()> {
    let (_directory, mut app) = application()?;
    let area = Rect::new(0, 0, 160, 45);
    app.session.diagnostics = Some("Build log".into());
    app.session.summary_hidden = true;
    let key = |app: &mut App, code, modifiers| {
        app.handle_event(Event::Key(KeyEvent::new(code, modifiers)), area);
    };

    key(&mut app, KeyCode::Char('?'), KeyModifiers::NONE);
    assert!(app.settings.is_none());
    assert!(app.session.editor.source().starts_with('?'));
    key(&mut app, KeyCode::End, KeyModifiers::NONE);
    key(
        &mut app,
        KeyCode::Left,
        KeyModifiers::CONTROL | KeyModifiers::SHIFT,
    );
    assert!(app.session.editor.text.is_selecting());
    assert!(app.focus == Focus::Editor);

    key(&mut app, KeyCode::Char('a'), KeyModifiers::CONTROL);
    key(&mut app, KeyCode::Char('X'), KeyModifiers::SHIFT);
    assert_eq!(app.session.editor.source(), "X");
    key(&mut app, KeyCode::Char('z'), KeyModifiers::CONTROL);
    key(&mut app, KeyCode::Char('z'), KeyModifiers::CONTROL);
    assert!(app.session.editor.source().starts_with('?'));
    key(
        &mut app,
        KeyCode::Char('z'),
        KeyModifiers::CONTROL | KeyModifiers::SHIFT,
    );
    key(&mut app, KeyCode::Char('y'), KeyModifiers::CONTROL);
    assert_eq!(app.session.editor.source(), "X");

    app.prefix = Prefix::new("ctrl+a")?;
    key(
        &mut app,
        KeyCode::Char('A'),
        KeyModifiers::CONTROL | KeyModifiers::SHIFT,
    );
    assert!(app.session.editor.text.is_selecting());
    key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    assert!(!app.session.editor.text.is_selecting());
    assert!(app.session.diagnostics.is_some());

    app.session.editor.replace_source(&"line\n".repeat(100));
    let mut terminal = Terminal::new(TestBackend::new(area.width, area.height))?;
    terminal.draw(|frame| app.draw(frame))?;
    key(&mut app, KeyCode::Home, KeyModifiers::CONTROL);
    key(&mut app, KeyCode::PageDown, KeyModifiers::NONE);
    assert!(app.session.editor.text.cursor().0 > 0);
    assert_eq!(app.session.diagnostic_scroll, 0);
    key(
        &mut app,
        KeyCode::End,
        KeyModifiers::CONTROL | KeyModifiers::SHIFT,
    );
    assert_eq!(app.session.editor.text.cursor().0, 100);

    let source = app.session.editor.source();
    app.focus = Focus::Assistant;
    key(&mut app, KeyCode::Char('z'), KeyModifiers::CONTROL);
    assert_eq!(app.session.editor.source(), source);
    Ok(())
}

#[test]
fn proposal_review_blocks_editor_commands_and_paste() -> anyhow::Result<()> {
    let (_directory, mut app) = application()?;
    let source = app.session.editor.source();
    app.session.proposal_review = Some(ProposalReview::new(&ProposedEdit {
        source_before: source.clone(),
        source_after: "Proposed".into(),
    }));
    let area = Rect::new(0, 0, 160, 45);

    for event in [
        Event::Key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL)),
        Event::Key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE)),
        Event::Key(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL)),
        Event::Paste("Do not insert".into()),
    ] {
        app.handle_event(event, area);
    }

    assert_eq!(app.session.editor.source(), source);
    assert!(!app.session.editor.text.is_selecting());
    app.handle_prefix_action(KeyCode::Char('d'), area);
    assert!(app.session.proposal_review.is_none());
    assert_eq!(app.session.editor.source(), source);
    Ok(())
}

#[test]
fn editor_mouse_drag_requires_an_editor_press_and_releases_outside_the_pane() -> anyhow::Result<()>
{
    let (_directory, mut app) = application()?;
    app.session
        .editor
        .replace_source(&"Résumé 李\ttext\n".repeat(30));
    app.session
        .editor
        .text
        .move_cursor(ratatui_textarea::CursorMove::Top);
    let area = Rect::new(0, 0, 160, 45);
    let mut terminal = Terminal::new(TestBackend::new(area.width, area.height))?;
    terminal.draw(|frame| app.draw(frame))?;
    let editor = pane_content(app.workspace_layout(area).editor);
    let mouse = |kind, column, row| {
        Event::Mouse(event::MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        })
    };
    let column = editor.x + theme::PANEL_PADDING + app.session.editor.text.line_number_width();
    let row = editor.y + 1;
    app.focus = Focus::Assistant;
    let cursor = app.session.editor.text.cursor();
    app.handle_event(mouse(MouseEventKind::ScrollDown, column, row), area);
    app.handle_event(
        mouse(MouseEventKind::Drag(MouseButton::Left), column + 6, row),
        area,
    );
    assert_eq!(app.session.editor.text.cursor(), cursor);
    assert!(!app.session.editor.text.is_selecting());

    app.handle_event(
        mouse(MouseEventKind::Down(MouseButton::Left), column, row),
        area,
    );
    app.handle_event(
        mouse(MouseEventKind::Drag(MouseButton::Left), column + 6, row),
        area,
    );
    assert!(app.session.editor.is_dragging());
    app.handle_event(mouse(MouseEventKind::Up(MouseButton::Left), 0, 0), area);
    assert!(!app.session.editor.is_dragging());
    app.session.editor.text.copy();
    assert_eq!(app.session.editor.text.yank_text(), "Résumé");
    Ok(())
}

#[test]
fn vim_pending_navigation_clears_on_focus_prefix_document_and_review_changes() -> anyhow::Result<()>
{
    use crate::config::{EditingMode, EditorPreferences};
    use ratatui_textarea::CursorMove;

    let (directory, mut app) = application()?;
    app.apply_editor_preferences(EditorPreferences {
        mode: EditingMode::Vim,
        ..EditorPreferences::default()
    });
    app.session.editor.replace_source("First\nSecond\nThird\n");
    let area = Rect::new(0, 0, 160, 45);
    let key = |app: &mut App, code| {
        app.handle_event(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)), area);
    };
    let first = app.session.editor.path.clone();
    app.session.editor.text.move_cursor(CursorMove::Jump(2, 0));
    key(&mut app, KeyCode::Char('g'));
    app.handle_event(Event::FocusLost, area);
    key(&mut app, KeyCode::Char('g'));
    assert_eq!(app.session.editor.text.cursor().0, 2);
    key(&mut app, KeyCode::Esc);

    key(&mut app, KeyCode::Char('g'));
    pane_prefix(&mut app, 'c', KeyModifiers::NONE, area);
    assert!(app.focus == Focus::Assistant);
    key(&mut app, KeyCode::Char('i'));
    assert_eq!(app.session.assistant.input.lines(), &["i"]);
    app.focus = Focus::Editor;
    key(&mut app, KeyCode::Char('g'));
    assert_eq!(app.session.editor.text.cursor().0, 2);

    app.open_document(directory.path().join("second.tex"));
    app.open_document(first);
    key(&mut app, KeyCode::Char('g'));
    assert_eq!(app.session.editor.text.cursor().0, 2);
    key(&mut app, KeyCode::Char('g'));
    assert_eq!(app.session.editor.text.cursor().0, 0);

    key(&mut app, KeyCode::Char('g'));
    let before = app.session.editor.source();
    app.apply_edit(&ProposedEdit {
        source_before: before.clone(),
        source_after: format!("{before}Accepted\n"),
    });
    app.session.editor.text.move_cursor(CursorMove::Jump(2, 0));
    key(&mut app, KeyCode::Char('g'));
    assert_eq!(app.session.editor.text.cursor().0, 2);
    Ok(())
}

#[test]
fn vim_operators_clear_across_resume_switches_and_pending_ai_reviews() -> anyhow::Result<()> {
    use crate::config::{EditingMode, EditorPreferences};
    use ratatui_textarea::CursorMove;

    let (directory, mut app) = application()?;
    app.apply_editor_preferences(EditorPreferences {
        mode: EditingMode::Vim,
        ..EditorPreferences::default()
    });
    let first = app.session.editor.path.clone();
    let original = app.session.editor.source();
    let area = Rect::new(0, 0, 160, 45);
    let key = |app: &mut App, character| {
        app.handle_event(
            Event::Key(KeyEvent::new(KeyCode::Char(character), KeyModifiers::NONE)),
            area,
        );
    };
    key(&mut app, 'd');
    app.open_document(directory.path().join("second.tex"));
    app.open_document(first);
    key(&mut app, 'w');
    assert_eq!(app.session.editor.source(), original);
    assert!(!app.session.editor.text.is_selecting());

    app.session.editor.text.move_cursor(CursorMove::Jump(0, 0));
    key(&mut app, 'c');
    assert!(app.apply_edit(&ProposedEdit {
        source_before: original.clone(),
        source_after: "Accepted résumé\n".into(),
    }));
    key(&mut app, 'w');
    assert_eq!(app.session.editor.source(), "Accepted résumé\n");
    app.session.proposal_review = Some(ProposalReview::new(&ProposedEdit {
        source_before: app.session.editor.source(),
        source_after: "Pending revision\n".into(),
    }));
    for character in ['d', 'd', 'u', 'p', 'i'] {
        key(&mut app, character);
    }
    assert_eq!(app.session.editor.source(), "Accepted résumé\n");
    pane_prefix(&mut app, 'd', KeyModifiers::NONE, area);
    assert!(app.session.proposal_review.is_none());
    key(&mut app, 'u');
    key(&mut app, 'u');
    assert_eq!(app.session.editor.source(), original);
    Ok(())
}

#[test]
fn editor_terminal_cursor_yields_to_dialogs_and_other_panes() -> anyhow::Result<()> {
    use crate::config::{EditingMode, EditorPreferences};
    use ratatui::crossterm::cursor::SetCursorStyle;

    let (_directory, mut app) = application()?;
    app.apply_editor_preferences(EditorPreferences {
        mode: EditingMode::Vim,
        ..EditorPreferences::default()
    });
    let mut terminal = Terminal::new(TestBackend::new(160, 45))?;
    terminal.draw(|frame| app.draw(frame))?;
    assert!(terminal.backend().cursor_visible());
    assert_eq!(app.terminal_cursor_style(), SetCursorStyle::SteadyBlock);

    app.open_settings();
    terminal.draw(|frame| app.draw(frame))?;
    assert!(!terminal.backend().cursor_visible());
    assert_eq!(
        app.terminal_cursor_style(),
        SetCursorStyle::DefaultUserShape
    );
    app.settings = None;
    app.focus = Focus::Assistant;
    terminal.draw(|frame| app.draw(frame))?;
    assert!(!terminal.backend().cursor_visible());
    assert_eq!(
        app.terminal_cursor_style(),
        SetCursorStyle::DefaultUserShape
    );

    app.focus = Focus::Editor;
    app.session.proposal_review = Some(ProposalReview::new(&ProposedEdit {
        source_before: app.session.editor.source(),
        source_after: "Pending proposal".into(),
    }));
    terminal.draw(|frame| app.draw(frame))?;
    assert!(!terminal.backend().cursor_visible());
    assert_eq!(
        app.terminal_cursor_style(),
        SetCursorStyle::DefaultUserShape
    );
    Ok(())
}

#[test]
fn vim_objects_and_jumps_respect_focus_resume_sessions_prefixes_and_ai_review() -> anyhow::Result<()>
{
    use crate::config::{EditingMode, EditorPreferences};
    use ratatui_textarea::CursorMove;

    let (directory, mut app) = application()?;
    app.apply_editor_preferences(EditorPreferences {
        mode: EditingMode::Vim,
        ..EditorPreferences::default()
    });
    let source = "first\nsecond\nthird\nfourth\n";
    app.session.editor.replace_source(source);
    app.session.editor.text.move_cursor(CursorMove::Jump(2, 1));
    let first = app.session.editor.path.clone();
    let area = Rect::new(0, 0, 160, 45);
    let character = |app: &mut App, character, modifiers| {
        app.handle_event(
            Event::Key(KeyEvent::new(KeyCode::Char(character), modifiers)),
            area,
        );
    };
    for key in ['G', 'g', 'g'] {
        character(&mut app, key, KeyModifiers::NONE);
    }
    assert_eq!(app.session.editor.text.cursor(), (0, 0));

    app.open_document(directory.path().join("second.tex"));
    character(&mut app, 'o', KeyModifiers::CONTROL);
    app.open_document(first);
    app.session.proposal_review = Some(ProposalReview::new(&ProposedEdit {
        source_before: source.into(),
        source_after: "Pending proposal".into(),
    }));
    for key in ['c', 'i', 'w'] {
        character(&mut app, key, KeyModifiers::NONE);
    }
    character(&mut app, 'o', KeyModifiers::CONTROL);
    assert_eq!(app.session.editor.source(), source);
    assert_eq!(app.session.editor.text.cursor(), (0, 0));
    pane_prefix(&mut app, 'd', KeyModifiers::NONE, area);
    character(&mut app, 'o', KeyModifiers::CONTROL);
    assert_eq!(app.session.editor.text.cursor(), (3, 0));
    character(&mut app, 'o', KeyModifiers::CONTROL);
    assert_eq!(app.session.editor.text.cursor(), (2, 1));

    character(&mut app, 'c', KeyModifiers::NONE);
    character(&mut app, 'i', KeyModifiers::NONE);
    app.handle_event(Event::FocusLost, area);
    character(&mut app, 'w', KeyModifiers::NONE);
    assert_eq!(app.session.editor.source(), source);
    app.focus = Focus::Assistant;
    for key in ['c', 'i', 'w'] {
        character(&mut app, key, KeyModifiers::NONE);
    }
    assert_eq!(app.session.assistant.input.lines(), &["ciw"]);
    assert_eq!(app.session.editor.source(), source);

    app.focus = Focus::Editor;
    app.prefix = Prefix::new("ctrl+i")?;
    let cursor = app.session.editor.text.cursor();
    app.handle_event(
        Event::Key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)),
        area,
    );
    assert!(app.prefix.armed);
    assert_eq!(app.session.editor.text.cursor(), cursor);
    character(&mut app, 'c', KeyModifiers::NONE);
    assert!(app.focus == Focus::Assistant);
    Ok(())
}

#[test]
fn vim_line_selection_and_pending_commands_remain_scoped_to_the_resume() -> anyhow::Result<()> {
    use crate::config::{EditingMode, EditorPreferences};
    use ratatui_textarea::CursorMove;

    let (directory, mut app) = application()?;
    app.apply_editor_preferences(EditorPreferences {
        mode: EditingMode::Vim,
        ..EditorPreferences::default()
    });
    let source = "first\nsecond\nthird\nfourth\n";
    app.session.editor.replace_source(source);
    app.session.editor.text.move_cursor(CursorMove::Jump(1, 3));
    let first = app.session.editor.path.clone();
    let area = Rect::new(0, 0, 100, 30);
    let key = |app: &mut App, character| {
        app.handle_event(
            Event::Key(KeyEvent::new(KeyCode::Char(character), KeyModifiers::NONE)),
            area,
        );
    };
    key(&mut app, 'V');
    key(&mut app, 'k');
    let selection = app.session.editor.text.selection_range();

    app.open_document(directory.path().join("second.tex"));
    app.open_document(first);
    assert_eq!(app.session.editor.text.selection_range(), selection);
    key(&mut app, 'd');
    assert_eq!(app.session.editor.source(), "third\nfourth\n");
    key(&mut app, 'u');
    assert_eq!(app.session.editor.source(), source);

    for character in ['2', 'd', 'f'] {
        key(&mut app, character);
    }
    app.handle_event(Event::FocusLost, area);
    key(&mut app, 'l');
    assert_eq!(app.session.editor.source(), source);
    assert!(!app.session.editor.text.is_selecting());

    app.session.proposal_review = Some(ProposalReview::new(&ProposedEdit {
        source_before: source.into(),
        source_after: "Pending AI proposal".into(),
    }));
    for character in ['.', 'V', 'k', 'd'] {
        key(&mut app, character);
    }
    assert_eq!(app.session.editor.source(), source);
    assert!(app.session.proposal_review.is_some());

    app.focus = Focus::Assistant;
    key(&mut app, '.');
    assert_eq!(app.session.assistant.input.lines(), &["."]);
    assert_eq!(app.session.editor.source(), source);
    Ok(())
}

#[test]
fn vim_menu_navigation_leaves_editable_fields_and_document_untouched() -> anyhow::Result<()> {
    let (_directory, mut app) = application()?;
    let source = app.session.editor.source();
    let area = Rect::new(0, 0, 100, 30);
    let press = |app: &mut App, code| {
        app.handle_event(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)), area);
    };

    app.actions = Some(ActionMenu::for_resume("Example"));
    press(&mut app, KeyCode::Char('j'));
    assert!(matches!(
        app.actions.as_ref().unwrap().selected(),
        Action::LabelResume
    ));
    press(&mut app, KeyCode::Char('k'));
    assert!(matches!(
        app.actions.as_ref().unwrap().selected(),
        Action::RenameResume
    ));
    press(&mut app, KeyCode::Esc);

    app.open_project_dialog(Action::NewResume);
    assert!(app.project_dialog.is_some());
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Char('j'));
    press(&mut app, KeyCode::Char('k'));
    assert_eq!(
        app.project_dialog.as_ref().unwrap().name.lines(),
        &["New resumejk"]
    );
    press(&mut app, KeyCode::Esc);
    press(&mut app, KeyCode::Esc);

    app.open_settings();
    app.begin_folder_change()?;
    let folder = app.settings.as_ref().unwrap().value();
    press(&mut app, KeyCode::Char('j'));
    press(&mut app, KeyCode::Char('k'));
    assert_eq!(
        app.settings.as_ref().unwrap().value(),
        format!("{folder}jk")
    );
    press(&mut app, KeyCode::Esc);
    press(&mut app, KeyCode::Esc);

    app.focus = Focus::Assistant;
    app.session.assistant.input.insert_str("/");
    press(&mut app, KeyCode::Char('j'));
    press(&mut app, KeyCode::Char('k'));
    assert_eq!(app.session.assistant.input.lines(), &["/jk"]);
    assert_eq!(app.session.editor.source(), source);
    Ok(())
}

#[test]
fn vim_escape_finishes_repeatable_edits_and_cancels_pending_operators() -> anyhow::Result<()> {
    use crate::config::{EditingMode, EditorPreferences};

    let (_directory, mut app) = application()?;
    app.apply_editor_preferences(EditorPreferences {
        mode: EditingMode::Vim,
        ..EditorPreferences::default()
    });
    app.session.editor.replace_source("one two three");
    let area = Rect::new(0, 0, 100, 30);
    let press = |app: &mut App, code| {
        app.handle_event(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)), area);
    };

    for character in ['g', 'g', 'c', 'i', 'w'] {
        press(&mut app, KeyCode::Char(character));
    }
    app.handle_event(Event::Paste("NEW".into()), area);
    press(&mut app, KeyCode::Esc);
    press(&mut app, KeyCode::Char('w'));
    press(&mut app, KeyCode::Char('.'));
    assert_eq!(app.session.editor.source(), "NEW NEW three");

    press(&mut app, KeyCode::Char('d'));
    press(&mut app, KeyCode::Esc);
    press(&mut app, KeyCode::Char('w'));
    assert_eq!(app.session.editor.source(), "NEW NEW three");
    Ok(())
}

#[test]
#[ignore = "requires Poppler; external URL opening is replaced in unit tests"]
fn pdf_link_click_opens_only_on_release_and_never_after_dragging() -> anyhow::Result<()> {
    use ratatui::layout::Position;

    let (_directory, mut app) = application()?;
    app.session.preview.set_pages(texo::pdf::PdfPages::render(
        std::path::Path::new("tests/fixtures/links.pdf"),
        &std::sync::atomic::AtomicBool::new(false),
    )?)?;
    let area = Rect::new(0, 0, 160, 50);
    let body = app.preview_body_area(app.preview_area(area));
    let mut terminal = Terminal::new(TestBackend::new(area.width, area.height))?;
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        terminal.draw(|frame| app.draw(frame))?;
        if !app.session.preview.is_preparing() {
            break;
        }
        anyhow::ensure!(
            std::time::Instant::now() < deadline,
            "Preview did not become ready"
        );
        std::thread::sleep(Duration::from_millis(5));
    }

    let mut pointer = None;
    for row in body.y..body.bottom() {
        for column in body.x..body.right() {
            let point = Position::new(column, row);
            app.session.preview.begin_drag(body, point);
            if app.session.preview.release_link(body, point).as_deref()
                == Some("https://example.com/icon")
            {
                pointer = Some(point);
                break;
            }
        }
        if pointer.is_some() {
            break;
        }
    }
    let pointer = pointer.expect("the vector icon must be clickable");
    let mouse = |kind, point: Position| {
        Event::Mouse(event::MouseEvent {
            kind,
            column: point.x,
            row: point.y,
            modifiers: KeyModifiers::NONE,
        })
    };

    // Compare stable placements after the initial native image upload frame.
    terminal.draw(|frame| app.draw(frame))?;
    let original_frame = terminal.backend().buffer().clone();
    let original_focus = app.focus;
    let original_cursor_style = app.terminal_cursor_style();
    for position in [pointer, Position::new(0, 0), pointer] {
        app.handle_event(mouse(MouseEventKind::Moved, position), area);
        terminal.draw(|frame| app.draw(frame))?;
        assert!(!app.session.preview.is_preparing());
        assert!(app.focus == original_focus);
        assert_eq!(app.terminal_cursor_style(), original_cursor_style);

        let frame = terminal.backend().buffer();
        if position == pointer {
            let heading_y = body.y - 1;
            let heading: String = (body.x..body.right())
                .map(|x| frame[(x, heading_y)].symbol())
                .collect();
            assert_eq!(heading.trim(), "https://example.com/icon");
            for cell in area.positions().filter(|cell| cell.y != heading_y) {
                assert_eq!(frame[cell], original_frame[cell]);
            }
        } else {
            assert_eq!(frame, &original_frame);
        }
    }

    app.session.status.clear();
    app.handle_event(
        mouse(MouseEventKind::Down(MouseButton::Left), pointer),
        area,
    );
    assert!(app.session.status.is_empty());
    terminal.draw(|frame| app.draw(frame))?;
    app.handle_event(mouse(MouseEventKind::Up(MouseButton::Left), pointer), area);
    assert_eq!(
        app.session.status,
        "Opened PDF link: https://example.com/icon"
    );

    app.session.status.clear();
    app.handle_event(
        mouse(MouseEventKind::Down(MouseButton::Left), pointer),
        area,
    );
    app.handle_event(mouse(MouseEventKind::Moved, pointer), area);
    app.handle_event(mouse(MouseEventKind::Up(MouseButton::Left), pointer), area);
    assert!(app.session.status.is_empty());

    app.handle_event(
        mouse(MouseEventKind::Down(MouseButton::Left), pointer),
        area,
    );
    app.handle_event(
        mouse(MouseEventKind::Drag(MouseButton::Left), pointer),
        area,
    );
    app.handle_event(mouse(MouseEventKind::Up(MouseButton::Left), pointer), area);
    assert!(app.session.status.is_empty());

    app.handle_event(
        mouse(MouseEventKind::Down(MouseButton::Left), pointer),
        area,
    );
    app.handle_event(Event::FocusLost, area);
    app.handle_event(mouse(MouseEventKind::Up(MouseButton::Left), pointer), area);
    assert!(app.session.status.is_empty());
    Ok(())
}

#[test]
fn editor_expansion_preserves_other_panes_and_restores_for_chat() -> anyhow::Result<()> {
    let (_directory, mut app) = application()?;
    let source = app.session.editor.source();
    let sizes = app.pane_sizes;

    for area in [Rect::new(0, 0, 160, 45), Rect::new(0, 0, 80, 30)] {
        app.focus = Focus::Editor;
        let original = app.workspace_layout(area);
        pane_prefix(&mut app, 'u', KeyModifiers::NONE, area);
        let expanded = app.workspace_layout(area);

        assert_eq!(expanded.editor, original.editor.union(original.assistant));
        assert!(expanded.assistant.is_empty());
        assert_eq!(expanded.preview, original.preview);
        assert_eq!(expanded.projects, original.projects);
        assert!(app.pane_sizes == sizes);

        let button = app.editor_maximize_button(app.editor_text_area(&expanded));
        let mut terminal = Terminal::new(TestBackend::new(area.width, area.height))?;
        terminal.draw(|frame| app.draw(frame))?;
        let label: String = (button.x..button.right())
            .map(|x| terminal.backend().buffer()[(x, button.y)].symbol())
            .collect();
        assert!(label.contains("Restore"));

        app.handle_event(
            Event::Mouse(event::MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: button.right() - 1,
                row: button.y,
                modifiers: KeyModifiers::NONE,
            }),
            area,
        );
        assert!(app.session.column_expansion.is_none());
        assert_eq!(app.workspace_layout(area).assistant, original.assistant);

        pane_prefix(&mut app, 'u', KeyModifiers::NONE, area);
        pane_prefix(&mut app, 'j', KeyModifiers::NONE, area);
        assert!(app.focus == Focus::Assistant);
        assert!(app.session.column_expansion.is_none());
        assert_eq!(app.session.editor.source(), source);
    }
    Ok(())
}

#[test]
fn compact_editor_control_preserves_status_text_and_click_target() -> anyhow::Result<()> {
    let (_directory, mut app) = application()?;
    let area = Rect::new(0, 0, 40, 10);
    app.session.status = "main.tex · Saved".into();

    let mut terminal = Terminal::new(TestBackend::new(area.width, area.height))?;
    terminal
        .draw(|frame| app.draw_editor(frame, area, &Ok(crate::editor::DiskState::Unchanged)))?;
    let header: String = (0..area.width)
        .map(|x| terminal.backend().buffer()[(x, 0)].symbol())
        .collect();
    assert!(header.contains("main.tex · Saved"));
    assert!(header.contains("Ctrl-x u"));

    let button = app.editor_maximize_button(area);
    let control: String = (button.x..button.right())
        .map(|x| terminal.backend().buffer()[(x, button.y)].symbol())
        .collect();
    assert!(control.contains("Ctrl-x u"));
    assert!(!control.contains("Saved"));
    Ok(())
}

#[test]
fn narrow_editor_prioritizes_status_over_the_expansion_control() -> anyhow::Result<()> {
    let (_directory, mut app) = application()?;
    let area = Rect::new(0, 0, 26, 10);
    app.session.status = "Proposal is stale".into();
    let mut terminal = Terminal::new(TestBackend::new(area.width, area.height))?;
    terminal
        .draw(|frame| app.draw_editor(frame, area, &Ok(crate::editor::DiskState::Unchanged)))?;
    let header: String = (0..area.width)
        .map(|x| terminal.backend().buffer()[(x, 0)].symbol())
        .collect();
    assert!(header.contains("Proposal is stale"));
    assert!(app.editor_maximize_button(area).is_empty());
    Ok(())
}

#[test]
fn removed_actions_shortcuts_do_not_open_an_overlay() -> anyhow::Result<()> {
    let (_directory, mut app) = application()?;
    let area = Rect::new(0, 0, 120, 35);
    let source = app.session.editor.source();

    pane_prefix(&mut app, 'p', KeyModifiers::NONE, area);
    assert!(!app.overlay_open());
    assert_eq!(app.session.editor.source(), source);

    app.focus = Focus::Preview;
    app.handle_event(
        Event::Key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL)),
        area,
    );
    assert!(!app.overlay_open());
    Ok(())
}

#[test]
fn treeview_toggle_reclaims_space_and_keeps_navigation_in_visible_panes() -> anyhow::Result<()> {
    let (_directory, mut app) = application()?;
    let area = Rect::new(0, 0, 160, 45);
    app.pane_sizes.sidebar = Some(30);
    app.pane_sizes.preview = Some(50);
    let original = app.workspace_layout(area);
    let source = app.session.editor.source();

    pane_prefix(&mut app, 't', KeyModifiers::NONE, area);
    let hidden = app.workspace_layout(area);
    assert!(!app.projects_visible);
    assert!(hidden.projects.is_empty());
    assert!(hidden.files.is_empty());
    assert_eq!(hidden.editor.x, area.x);
    assert!(hidden.editor.width > original.editor.width);
    assert!(hidden.preview.width > original.preview.width);
    assert_eq!(hidden.assistant.width, hidden.editor.width);
    assert_eq!(hidden.editor.width + hidden.preview.width, area.width);
    // The PDF keeps its 50/130 share of the content width, rounded to a cell.
    assert_eq!(hidden.preview.width, 62);

    pane_prefix(&mut app, 'h', KeyModifiers::NONE, area);
    assert!(app.focus == Focus::Editor);
    app.focus = Focus::Preview;
    pane_prefix(&mut app, 'c', KeyModifiers::NONE, area);
    assert!(app.focus == Focus::Editor);

    pane_prefix(&mut app, 't', KeyModifiers::NONE, area);
    assert!(app.projects_visible);
    assert!(app.focus == Focus::Projects);
    let restored = app.workspace_layout(area);
    assert_eq!(restored.projects, original.projects);
    assert_eq!(restored.editor, original.editor);
    assert_eq!(restored.preview, original.preview);

    pane_prefix(&mut app, 't', KeyModifiers::NONE, area);
    assert!(app.focus == Focus::Editor);
    assert_eq!(app.session.editor.source(), source);
    Ok(())
}

#[test]
fn treeview_starts_visible_after_loading_saved_pane_sizes() -> anyhow::Result<()> {
    let (directory, mut app) = application()?;
    let area = Rect::new(0, 0, 160, 45);
    let path = directory.path().join("layout.json");
    app.restore_layout(path.clone());
    pane_prefix(&mut app, 't', KeyModifiers::NONE, area);
    pane_prefix(&mut app, 'L', KeyModifiers::SHIFT, area);
    assert!(!app.projects_visible);
    assert!(path.exists());

    let editor = Editor::open(app.session.editor.path.clone())?;
    let mut reopened = App::new(editor, Preview::default())?;
    reopened.restore_layout(path);
    assert!(reopened.projects_visible);
    assert!(!reopened.workspace_layout(area).projects.is_empty());
    Ok(())
}

#[test]
fn custom_prefix_toggles_treeview_in_narrow_terminals_without_editing_chat() -> anyhow::Result<()> {
    for area in [Rect::new(0, 0, 70, 30), Rect::new(0, 0, 40, 10)] {
        let (_directory, mut app) = application()?;
        app.prefix = crate::keybindings::Prefix::new("alt+a")?;
        app.focus = Focus::Assistant;
        app.session.assistant.input.insert_str("Keep this prompt");

        for visible in [false, true, false] {
            app.handle_event(
                Event::Key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::ALT)),
                area,
            );
            app.handle_event(
                Event::Key(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::NONE)),
                area,
            );
            assert_eq!(app.projects_visible, visible);
            assert_eq!(app.workspace_layout(area).projects.is_empty(), !visible);
        }

        assert!(app.focus == Focus::Editor);
        assert_eq!(app.session.assistant.input.lines(), &["Keep this prompt"]);
    }
    Ok(())
}

fn pane_mouse(app: &mut App, kind: MouseEventKind, column: u16, row: u16, area: Rect) {
    app.handle_event(
        Event::Mouse(MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        }),
        area,
    );
}

#[test]
fn mouse_resizes_content_columns_with_bounds_and_saves_on_release() -> anyhow::Result<()> {
    let (directory, mut app) = application()?;
    let area = Rect::new(0, 0, 160, 45);
    let path = directory.path().join("layout.json");
    app.restore_layout(path.clone());
    let original = app.workspace_layout(area);
    let source = app.session.editor.source();
    let x = original.preview.x;
    let y = original.preview.y + 5;

    pane_mouse(
        &mut app,
        MouseEventKind::Down(MouseButton::Left),
        x,
        y,
        area,
    );
    pane_mouse(
        &mut app,
        MouseEventKind::Drag(MouseButton::Left),
        x + 10,
        y,
        area,
    );
    let resized = app.workspace_layout(area);
    assert_eq!(resized.preview.x, x + 10);
    assert_eq!(resized.editor.width, original.editor.width + 10);
    assert_eq!(resized.assistant.width, resized.editor.width);
    assert_eq!(resized.projects, original.projects);
    assert!(!path.exists());
    assert!(app.focus == Focus::Editor);

    pane_mouse(
        &mut app,
        MouseEventKind::Drag(MouseButton::Left),
        u16::MAX,
        y,
        area,
    );
    assert_eq!(
        app.workspace_layout(area).preview.width,
        workspace_view::MIN_PANE_WIDTH
    );
    pane_mouse(
        &mut app,
        MouseEventKind::Drag(MouseButton::Left),
        0,
        y,
        area,
    );
    assert_eq!(
        app.workspace_layout(area).editor.width,
        workspace_view::MIN_PANE_WIDTH
    );
    pane_mouse(
        &mut app,
        MouseEventKind::Up(MouseButton::Left),
        x + 10,
        y,
        area,
    );
    assert!(PaneSizes::load(&path) == app.pane_sizes);
    assert!(app.pane_drag.is_none());
    assert_eq!(app.session.editor.source(), source);

    let sizes = app.pane_sizes;
    pane_mouse(
        &mut app,
        MouseEventKind::Drag(MouseButton::Left),
        0,
        y,
        area,
    );
    assert!(app.pane_sizes == sizes);
    Ok(())
}

#[test]
fn mouse_resizes_stacked_content_panes_and_preserves_chat_minimum() -> anyhow::Result<()> {
    for (width, focus) in [
        (160, Focus::Editor),
        (70, Focus::Editor),
        (70, Focus::Preview),
    ] {
        let (_directory, mut app) = application()?;
        app.focus = focus;
        let area = Rect::new(0, 0, width, 45);
        let original = app.workspace_layout(area);
        let x = original.assistant.x + 2;
        let y = original.assistant.y;
        app.session.assistant.input.insert_str("Keep this prompt");

        pane_mouse(
            &mut app,
            MouseEventKind::Down(MouseButton::Left),
            x,
            y - 1,
            area,
        );
        pane_mouse(
            &mut app,
            MouseEventKind::Drag(MouseButton::Left),
            x,
            y + 4,
            area,
        );
        assert_eq!(app.workspace_layout(area).assistant.y, y + 5);
        pane_mouse(
            &mut app,
            MouseEventKind::Drag(MouseButton::Left),
            x,
            u16::MAX,
            area,
        );
        assert_eq!(
            app.workspace_layout(area).assistant.height,
            workspace_view::MIN_CHAT_HEIGHT
        );
        pane_mouse(&mut app, MouseEventKind::Up(MouseButton::Left), x, 0, area);
        assert_eq!(
            app.workspace_layout(area).assistant.y,
            workspace_view::MIN_EDITOR_HEIGHT
        );
        assert_eq!(app.workspace_layout(area).projects, original.projects);
        assert_eq!(app.session.assistant.input.lines(), &["Keep this prompt"]);
        assert!(app.focus == focus);
    }
    Ok(())
}

#[test]
fn pane_drag_handles_hidden_tree_and_expanded_columns_without_moving_tree() -> anyhow::Result<()> {
    for show_tree in [false, true] {
        for expansion in [None, Some(Focus::Editor), Some(Focus::Assistant)] {
            let (_directory, mut app) = application()?;
            app.projects_visible = show_tree;
            app.session.column_expansion = expansion;
            app.focus = expansion.unwrap_or(Focus::Editor);
            let area = Rect::new(0, 0, 160, 45);
            let original = app.workspace_layout(area);
            let x = original.preview.x;
            let y = original.preview.y + 5;

            pane_mouse(
                &mut app,
                MouseEventKind::Down(MouseButton::Left),
                x - 1,
                y,
                area,
            );
            pane_mouse(
                &mut app,
                MouseEventKind::Up(MouseButton::Left),
                x + 9,
                y,
                area,
            );
            assert!(app.workspace_layout(area).preview.x.abs_diff(x + 10) <= 1);
            assert_eq!(app.workspace_layout(area).projects, original.projects);
            assert!(app.pane_sizes.sidebar.is_none());
        }
    }
    Ok(())
}

#[test]
fn pane_drag_ignores_tree_and_overlays_and_ends_when_terminal_resizes() -> anyhow::Result<()> {
    let (_directory, mut app) = application()?;
    let area = Rect::new(0, 0, 160, 45);
    let layout = app.workspace_layout(area);
    let y = layout.editor.y + 5;

    for x in [layout.editor.x - 1, layout.editor.x] {
        pane_mouse(
            &mut app,
            MouseEventKind::Down(MouseButton::Left),
            x,
            y,
            area,
        );
        assert!(app.pane_drag.is_none());
    }

    app.open_settings();
    pane_mouse(
        &mut app,
        MouseEventKind::Down(MouseButton::Left),
        layout.preview.x,
        y,
        area,
    );
    assert!(app.pane_drag.is_none());
    app.settings = None;

    pane_mouse(
        &mut app,
        MouseEventKind::Down(MouseButton::Left),
        layout.preview.x,
        y,
        area,
    );
    assert!(app.pane_drag.is_some());
    app.handle_event(Event::Resize(80, 30), Rect::new(0, 0, 80, 30));
    assert!(app.pane_drag.is_none());
    assert!(app.pane_sizes == PaneSizes::default());

    app.focus = Focus::Editor;
    app.workspace_expansion = Some(Focus::Editor);
    pane_mouse(
        &mut app,
        MouseEventKind::Down(MouseButton::Left),
        layout.preview.x,
        y,
        area,
    );
    assert!(app.pane_drag.is_none());
    Ok(())
}

#[test]
fn pane_dividers_do_not_highlight_on_hover() -> anyhow::Result<()> {
    use ratatui::layout::Position;

    let (_directory, mut app) = application()?;
    let area = Rect::new(0, 0, 160, 45);
    let layout = app.workspace_layout(area);
    let between_editor_and_chat = Position::new(layout.editor.x + 2, layout.assistant.y - 1);
    let beside_preview = Position::new(layout.preview.x, layout.preview.y + 5);
    let mut terminal = Terminal::new(TestBackend::new(area.width, area.height))?;

    terminal.draw(|frame| app.draw(frame))?;
    let baseline = terminal.backend().buffer().clone();

    for divider in [between_editor_and_chat, beside_preview] {
        pane_mouse(&mut app, MouseEventKind::Moved, divider.x, divider.y, area);
        terminal.draw(|frame| app.draw(frame))?;

        assert_eq!(terminal.backend().buffer()[divider], baseline[divider]);
    }

    Ok(())
}

#[test]
fn maximize_hover_preserves_the_label_background() -> anyhow::Result<()> {
    use ratatui::layout::Position;
    use texo::theme;

    let (_directory, mut app) = application()?;
    let area = Rect::new(0, 0, 160, 45);
    let mut terminal = Terminal::new(TestBackend::new(area.width, area.height))?;
    let layout = app.workspace_layout(area);
    let button = app.editor_maximize_button(app.editor_text_area(&layout));
    let keycap = Position::new(button.x + 1, button.y);
    let keycap_width = theme::TEXO
        .keycap(&format!("{} u", app.prefix.label()))
        .width() as u16;
    let label = Position::new(button.x + keycap_width + 1, button.y);

    terminal.draw(|frame| app.draw(frame))?;
    let baseline = terminal.backend().buffer();
    assert_eq!(baseline[label].symbol(), "M");
    let keycap_before = baseline[keycap].clone();
    let label_before = baseline[label].clone();

    for position in [keycap, label] {
        pane_mouse(
            &mut app,
            MouseEventKind::Moved,
            position.x,
            position.y,
            area,
        );
        terminal.draw(|frame| app.draw(frame))?;

        let hovered = terminal.backend().buffer();
        assert_ne!(hovered[keycap].bg, keycap_before.bg);
        assert_eq!(hovered[keycap].fg, keycap_before.fg);
        assert_eq!(hovered[label].bg, label_before.bg);
        assert_eq!(hovered[label].fg, theme::TEXO.foreground);
    }

    Ok(())
}

#[test]
fn armed_prefix_is_highlighted_at_the_left_of_the_wide_and_compact_footer() -> anyhow::Result<()> {
    let (_directory, mut app) = application()?;
    app.prefix = Prefix::new("alt+a")?;

    for (width, height) in [(120, 35), (80, 26)] {
        let area = Rect::new(0, 0, width, height);
        let row = app.workspace_layout(area).status.y;
        let mut terminal = Terminal::new(TestBackend::new(width, height))?;

        terminal.draw(|frame| app.draw(frame))?;
        let idle = terminal.backend().buffer().clone();

        let arm = Event::Key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::ALT));
        let escape = Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        app.handle_event(arm.clone(), area);
        terminal.draw(|frame| app.draw(frame))?;

        let armed = terminal.backend().buffer();
        let footer: String = (0..width).map(|x| armed[(x, row)].symbol()).collect();
        assert!(footer.starts_with(" PREFIX "), "{footer}");
        assert_eq!(armed[(1, row)].bg, texo::theme::TEXO.primary);
        assert!(footer.contains("Alt-a t  Hide tree"), "{footer}");

        app.handle_event(escape, area);
        terminal.draw(|frame| app.draw(frame))?;
        assert_eq!(terminal.backend().buffer(), &idle);

        app.handle_event(arm.clone(), area);
        pane_mouse(
            &mut app,
            MouseEventKind::Down(MouseButton::Left),
            1,
            row,
            area,
        );
        assert!(app.projects_visible);
        assert!(!app.prefix.armed);

        app.handle_event(arm, area);
        let tree_end = footer.find("Hide tree").unwrap() + "Hide tree".len() - 1;
        pane_mouse(
            &mut app,
            MouseEventKind::Down(MouseButton::Left),
            tree_end as u16,
            row,
            area,
        );
        assert!(!app.projects_visible);
        assert!(!app.prefix.armed);
        app.projects_visible = true;
    }

    Ok(())
}

#[test]
fn theme_menu_navigation_recolors_workspace_without_staging_or_saving() -> anyhow::Result<()> {
    let (directory, mut app) = application()?;
    app.settings_path = directory.path().join("config.toml");
    let area = Rect::new(0, 0, 120, 35);
    let editor = app.workspace_layout(area).editor;
    let mut terminal = Terminal::new(TestBackend::new(area.width, area.height))?;
    let press = |app: &mut App, code| {
        app.handle_event(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)), area);
    };
    let mut assert_backdrop = |app: &mut App, name: ThemeName| -> anyhow::Result<()> {
        let color = theme::modal_backdrop_color(name.palette().primary);

        // A second draw must keep the same preview and dim the workspace only once.
        for _ in 0..2 {
            terminal.draw(|frame| app.draw(frame))?;
            assert_eq!(terminal.backend().buffer()[(editor.x, editor.y)].fg, color);
        }

        Ok(())
    };

    app.open_settings();
    for code in [KeyCode::Tab, KeyCode::Tab, KeyCode::Enter] {
        press(&mut app, code);
    }

    for (code, expected) in [
        (KeyCode::Char('j'), ThemeName::CatppuccinMocha),
        (KeyCode::Down, ThemeName::CatppuccinLatte),
        (KeyCode::Up, ThemeName::CatppuccinMocha),
        (KeyCode::Char('k'), ThemeName::Texo),
        (KeyCode::End, ThemeName::Vesper),
        (KeyCode::Home, ThemeName::Texo),
    ] {
        press(&mut app, code);
        assert_backdrop(&mut app, expected)?;
        assert!(!app.settings.as_ref().unwrap().has_staged_preferences());
    }
    assert!(!app.settings_path.exists());

    for code in [KeyCode::Down, KeyCode::Enter, KeyCode::Enter, KeyCode::Down] {
        press(&mut app, code);
    }
    assert_backdrop(&mut app, ThemeName::CatppuccinLatte)?;
    press(&mut app, KeyCode::Esc);
    assert_backdrop(&mut app, ThemeName::CatppuccinMocha)?;
    assert_eq!(
        app.settings.as_ref().unwrap().theme,
        ThemeName::CatppuccinMocha
    );
    assert!(!app.settings_path.exists());

    for code in [
        KeyCode::Down,
        KeyCode::Down,
        KeyCode::Down,
        KeyCode::Right,
        KeyCode::Enter,
    ] {
        press(&mut app, code);
    }
    assert!(app.settings.is_none());
    assert_eq!(app.saved_theme, ThemeName::CatppuccinMocha);
    assert_eq!(Settings::load(&app.settings_path)?.theme, app.saved_theme);

    app.open_settings();
    for code in [KeyCode::Tab, KeyCode::Tab, KeyCode::Enter, KeyCode::End] {
        press(&mut app, code);
    }
    press(&mut app, KeyCode::Char(' '));
    assert_backdrop(&mut app, ThemeName::Vesper)?;
    press(&mut app, KeyCode::Esc);
    assert!(app.settings.is_none());
    assert_eq!(
        app.theme().primary,
        ThemeName::CatppuccinMocha.palette().primary
    );
    assert_eq!(Settings::load(&app.settings_path)?.theme, app.saved_theme);
    Ok(())
}

#[test]
fn pointer_motion_highlights_footer_without_acting_and_modal_owns_hover() -> anyhow::Result<()> {
    use ratatui::layout::Position;

    let (_directory, mut app) = application()?;
    let area = Rect::new(0, 0, 120, 35);
    let layout = app.workspace_layout(area);
    let settings = (0..area.width)
        .map(|x| Position::new(x, layout.status.y))
        .find(|&point| app.footer_action(&layout, point, app.prefix.armed) == Some('s'))
        .expect("visible Settings action");
    let mut terminal = Terminal::new(TestBackend::new(area.width, area.height))?;

    terminal.draw(|frame| app.draw(frame))?;
    let original = terminal.backend().buffer()[settings].clone();
    let keycap_width = theme::TEXO
        .keycap(&format!("{} s", app.prefix.label()))
        .width() as u16;
    let label = Position::new(settings.x + keycap_width + 1, settings.y);
    let original_label = terminal.backend().buffer()[label].clone();
    pane_mouse(
        &mut app,
        MouseEventKind::Moved,
        settings.x,
        settings.y,
        area,
    );
    terminal.draw(|frame| app.draw(frame))?;

    let buffer = terminal.backend().buffer();
    assert_ne!(buffer[settings].bg, original.bg);
    assert_eq!(buffer[settings].fg, original.fg);
    assert_eq!(buffer[label].bg, original_label.bg);
    assert_eq!(buffer[label].fg, theme::TEXO.foreground);
    assert!(app.settings.is_none());
    assert!(app.focus == Focus::Editor);

    pane_mouse(
        &mut app,
        MouseEventKind::Down(MouseButton::Left),
        settings.x,
        settings.y,
        area,
    );
    terminal.draw(|frame| app.draw(frame))?;
    assert!(app.settings.is_some());
    let mut backdrop_keycap = original.clone();
    backdrop_keycap.fg = theme::modal_backdrop_color(original.fg);
    backdrop_keycap.bg = theme::modal_backdrop_color(original.bg);
    assert_eq!(terminal.backend().buffer()[settings], backdrop_keycap);

    app.handle_event(Event::FocusLost, area);
    app.handle_event(
        Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
        area,
    );
    terminal.draw(|frame| app.draw(frame))?;
    assert_eq!(terminal.backend().buffer()[settings], original);
    Ok(())
}
