use std::{panic, path::Path, sync::LazyLock};

use anyhow::{Result, anyhow, ensure};
use regex::Regex;
use tex_fmt::{args::Args, format::format_file};

// The formatter recognizes a subset of these environments. Whitespace also matters in
// the starred forms and in the variants provided by fancyvrb and alltt.
static LITERAL_ENVIRONMENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"\\begin[ \t]*\{(",
        r"verbatim\*?|Verbatim|BVerbatim|LVerbatim|SaveVerbatim|VerbatimOut|",
        r"lstlisting|minted|comment|alltt",
        r")\}",
    ))
    .expect("literal environment pattern")
});
const INLINE_LITERALS: [&str; 4] = ["\\verb", "\\Verb", "\\lstinline", "\\mintinline"];
const FORMAT_DIRECTIVE: &str = "% tex-fmt: ";

pub(super) fn format(source: &str, path: &Path, tabsize: u8) -> Result<String> {
    if source.is_empty() {
        return Ok(String::new());
    }

    let crlf = source.contains("\r\n");
    if crlf {
        ensure!(
            !source
                .split_inclusive('\n')
                .any(|line| line.ends_with('\n') && !line.ends_with("\r\n")),
            "Formatting would change mixed line endings."
        );
    }
    let normalized;
    let source = if crlf {
        normalized = source.replace("\r\n", "\n");
        normalized.as_str()
    } else {
        source
    };

    let args = Args {
        wrap: false,
        tabsize,
        format_tables: false,
        ..Args::default()
    };
    let mut formatted =
        panic::catch_unwind(|| format_file(source, path, &args, &mut Vec::new()))
            .map_err(|_| anyhow!("The formatter could not process this LaTeX source."))?;

    if cfg!(windows) {
        formatted = formatted.replace("\r\n", "\n");
    }
    if !source.ends_with('\n') && formatted.ends_with('\n') {
        formatted.pop();
    }

    // tex-fmt cleans whitespace globally before it notices literal and ignored lines.
    ensure!(
        protected_text(source) == protected_text(&formatted),
        "Formatting would change literal or ignored LaTeX text."
    );
    if crlf {
        formatted = formatted.replace('\n', "\r\n");
    }
    Ok(formatted)
}

fn protected_text(source: &str) -> Vec<&str> {
    let mut protected = Vec::new();
    let mut literal_end = None;
    let mut ignored = false;

    for line in source.split_inclusive('\n') {
        if let Some(end) = &literal_end {
            protected.push(line);
            if line.contains(end) {
                literal_end = None;
            }
            continue;
        }

        let inline_literal = INLINE_LITERALS
            .iter()
            .filter_map(|command| line.find(command))
            .min();
        // A percent after an inline literal starts could be its delimiter or contents.
        // Scan the rest of the line for literal environments in that case.
        let comment = comment_start(line);
        let definite_comment =
            comment.filter(|&index| inline_literal.is_none_or(|start| index < start));
        // tex-fmt recognizes directives at the end of the line, including after an inline literal.
        let directive = line
            .trim_end()
            .rsplit_once(FORMAT_DIRECTIVE)
            .map(|(_, directive)| directive);
        match directive {
            Some("off") => ignored = true,
            Some("on") => {
                protected.push(line);
                ignored = false;
                continue;
            }
            _ => {}
        }
        if ignored || directive == Some("skip") {
            protected.push(line);
            continue;
        }

        let code = &line[..definite_comment.unwrap_or(line.len())];
        if let Some(environment) = LITERAL_ENVIRONMENT.captures(code) {
            protected.push(line);
            let end = format!("\\end{{{}}}", &environment[1]);
            let begin = environment.get(0).expect("complete environment match");
            if !line[begin.end()..].contains(&end) {
                literal_end = Some(end);
            }
        } else if definite_comment.is_none()
            && let Some(first_protected) = inline_literal
        {
            protected.push(&line[first_protected..]);
        }
    }

    protected
}

fn comment_start(line: &str) -> Option<usize> {
    let mut escaped = false;
    for (index, character) in line.char_indices() {
        if character == '%' && !escaped {
            return Some(index);
        }
        escaped = character == '\\' && !escaped;
    }
    None
}

#[cfg(test)]
mod tests {
    use std::{fs, sync::atomic::AtomicBool};

    use anyhow::{Context, Result};
    use texo::compiler;

    use super::super::Editor;

    #[test]
    #[ignore = "requires Tectonic, Poppler, and cached template packages"]
    fn latex_format_preserves_rendered_pixels_in_shipped_templates() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let templates =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/resume-templates");
        let cancelled = AtomicBool::new(false);

        for entry in fs::read_dir(templates)? {
            let path = entry?.path();
            if !path.extension().is_some_and(|extension| extension == "tex") {
                continue;
            }

            let name = path.file_name().context("Missing template filename")?;
            let document = directory.path().join(name);
            fs::copy(&path, &document)?;
            let mut editor = Editor::open(document.clone())?;
            let original = editor.source();
            let before = compiler::render_draft(original.clone(), &document, &cancelled)
                .with_context(|| format!("Original template {}", path.display()))?;

            editor
                .format_latex()
                .with_context(|| format!("Formatting {}", path.display()))?;
            let after = compiler::render_draft(editor.source(), &document, &cancelled)
                .with_context(|| format!("Formatted template {}", path.display()))?;
            let pages = before.pages.page_count();
            assert_eq!(pages, after.pages.page_count(), "{}", path.display());
            for index in 0..pages {
                let before_page = before.pages.load_page(index)?;
                let after_page = after.pages.load_page(index)?;
                assert!(
                    before_page == after_page,
                    "{} page {}",
                    path.display(),
                    index + 1
                );
            }
            assert_eq!(fs::read_to_string(&document)?, original);
        }
        Ok(())
    }
}
