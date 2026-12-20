use std::{io, ops::Range};

use ratatui::{
    Frame,
    buffer::{Buffer, CellWidth},
    crossterm::{
        clipboard::CopyToClipboard,
        event::{MouseButton, MouseEvent, MouseEventKind},
        execute,
    },
    layout::{Position, Rect},
    style::{Modifier, Style},
    text::Span,
};
use reqwest::Url;
use texo::theme;
use unicode_segmentation::UnicodeSegmentation;

use crate::{clipboard::ClipboardAccess, hover::Hover};

#[cfg(not(test))]
use crate::clipboard::SystemClipboard;
#[cfg(test)]
use tests::MemoryClipboard as SystemClipboard;

use super::{
    Message, MessageKind,
    chat_markdown::{Link, Markdown},
};

const CONTINUATION: &str = "   ";
// Every first-row marker uses one terminal cell and a space on either side.
const PREFIX_WIDTH: usize = CONTINUATION.len();
const RIGHT_PADDING: u16 = 1;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct TextPosition {
    message: usize,
    byte: usize,
}

struct Selection {
    anchor: TextPosition,
    end: TextPosition,
}

impl Selection {
    fn range(&self) -> Option<Range<TextPosition>> {
        if self.anchor == self.end {
            return None;
        }

        Some(self.anchor.min(self.end)..self.anchor.max(self.end))
    }
}

pub(super) struct TranscriptRow {
    message: usize,
    bytes: Range<usize>,
    kind: RowKind,
}

#[derive(Clone, Copy)]
enum RowKind {
    Text { first: bool },
    PromptPadding,
    Separator,
}

struct DragStart {
    position: Position,
    point: TextPosition,
    link_click: bool,
}

#[derive(Default)]
pub(super) struct Transcript {
    viewport: Rect,
    visible_rows: Vec<TranscriptRow>,
    selection: Option<Selection>,
    drag_start: Option<DragStart>,
    copy_notice: Option<&'static str>,
    clipboard: SystemClipboard,
}

pub(crate) enum TranscriptGesture {
    Ignored,
    Selection,
    OpenLink(Url),
}

impl Transcript {
    pub(super) fn hide(&mut self) {
        self.viewport = Rect::default();
        self.visible_rows.clear();
    }

    pub(super) fn reset(&mut self) {
        self.hide();
        self.clear_selection();
    }

    pub(super) fn clear_selection(&mut self) {
        self.selection = None;
        self.copy_notice = None;
        self.end_drag();
    }

    pub(super) fn end_drag(&mut self) {
        self.drag_start = None;
    }

    pub(super) fn begin_drag(&mut self, messages: &[Message], position: Position, extend: bool) {
        if !self.viewport.contains(position) {
            self.clear_selection();
            return;
        }

        let Some(point) = self.hit(messages, position) else {
            self.clear_selection();
            return;
        };

        if extend && let Some(selection) = &mut self.selection {
            selection.end = point;
        } else {
            self.selection = Some(Selection {
                anchor: point,
                end: point,
            });
        }
        self.copy_notice = None;
        self.drag_start = Some(DragStart {
            position,
            point,
            link_click: !extend && self.link_at(messages, position).is_some(),
        });
    }

    pub(super) fn handle_drag(
        &mut self,
        messages: &[Message],
        mouse: MouseEvent,
    ) -> TranscriptGesture {
        let Some(start) = &mut self.drag_start else {
            return TranscriptGesture::Ignored;
        };

        if matches!(
            mouse.kind,
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown
        ) {
            start.link_click = false;
            return TranscriptGesture::Ignored;
        }

        let released = mouse.kind == MouseEventKind::Up(MouseButton::Left);
        if !released && mouse.kind != MouseEventKind::Drag(MouseButton::Left) {
            return TranscriptGesture::Ignored;
        }

        let position = Position::new(mouse.column, mouse.row);
        let stationary = position == start.position;
        let pressed_point = start.point;
        let link_click = start.link_click;
        start.link_click = false;

        let point = self.hit(messages, position);
        // A reply can scroll the text under a stationary pointer between press and release.
        if released && stationary && point != Some(pressed_point) {
            self.clear_selection();
            return TranscriptGesture::Selection;
        }

        if let Some(point) = point
            && let Some(selection) = &mut self.selection
        {
            selection.end = point;
        }

        if !released {
            return TranscriptGesture::Selection;
        }

        self.end_drag();
        if link_click
            && stationary
            && let Some((_, _, link)) = self.link_at(messages, position)
        {
            return TranscriptGesture::OpenLink(link.url.clone());
        }

        if let Some(text) = self.selected_text(messages) {
            self.copy(text);
        }

        TranscriptGesture::Selection
    }

    fn hit(&self, messages: &[Message], position: Position) -> Option<TextPosition> {
        // An active drag can leave the pane. Keep its endpoint on a visible row.
        let row_index = usize::from(position.y.saturating_sub(self.viewport.y))
            .min(self.visible_rows.len().saturating_sub(1));
        let row = self.visible_rows.get(row_index)?;
        let content = messages.get(row.message)?.display_text();
        let column = usize::from(position.x.saturating_sub(self.viewport.x));

        Some(TextPosition {
            message: row.message,
            byte: row.hit(content, column).byte,
        })
    }

    fn link_at<'a>(
        &self,
        messages: &'a [Message],
        position: Position,
    ) -> Option<(&TranscriptRow, &'a Markdown, &'a Link)> {
        if !self.viewport.contains(position) {
            return None;
        }

        let row = self
            .visible_rows
            .get(usize::from(position.y - self.viewport.y))?;
        let markdown = messages.get(row.message)?.markdown.as_ref()?;
        let column = usize::from(position.x - self.viewport.x);
        let hit = row.hit(&markdown.text, column);
        let cell_end = hit.cell_end?;
        if cell_end > usize::from(self.viewport.width) {
            return None;
        }

        Some((row, markdown, markdown.link_at(hit.byte)?))
    }

    pub(super) fn paint_hovered_link(
        &self,
        frame: &mut Frame,
        messages: &[Message],
        hover: Hover,
        theme: &theme::Theme,
    ) {
        let Some(position) = hover.position() else {
            return;
        };
        let Some((row, markdown, link)) = self.link_at(messages, position) else {
            return;
        };

        let mut column = self.viewport.x + PREFIX_WIDTH as u16;
        let mut first = None;
        let mut end = column;
        for (byte, grapheme) in markdown.text[row.bytes.clone()].grapheme_indices(true) {
            let next = column + grapheme_width(grapheme) as u16;
            if next > self.viewport.right() {
                break;
            }

            if link.bytes.contains(&(row.bytes.start + byte)) {
                first.get_or_insert(column);
                end = next;
            }
            column = next;
        }

        if let Some(first) = first {
            let area = Rect::new(first, position.y, end - first, 1);
            hover.paint(frame, area, theme);
        }
    }

    pub(super) fn selected_text(&self, messages: &[Message]) -> Option<String> {
        let range = self.selection.as_ref()?.range()?;
        let mut text = String::new();

        for index in range.start.message..=range.end.message {
            let content = messages.get(index)?.display_text();
            let start = if index == range.start.message {
                range.start.byte
            } else {
                0
            };
            let end = if index == range.end.message {
                range.end.byte
            } else {
                content.len()
            };

            if index != range.start.message {
                text.push_str("\n\n");
            }
            text.push_str(content.get(start..end)?);
        }

        Some(text)
    }

    pub(super) fn copy(&mut self, text: String) {
        self.copy_notice = Some(copy_text(&mut self.clipboard, io::stdout(), text));
    }

    #[cfg(test)]
    pub(super) fn take_copied_text(&mut self) -> String {
        std::mem::take(&mut self.clipboard).read().unwrap()
    }

    pub(super) fn copy_notice(&self) -> Option<&'static str> {
        self.copy_notice
    }

    pub(super) fn has_selection(&self) -> bool {
        self.selection.as_ref().and_then(Selection::range).is_some()
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "The transcript shares message, scroll, and viewport state with its caller."
    )]
    pub(super) fn draw(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        rows: Vec<TranscriptRow>,
        covered_rows: u16,
        messages: &[Message],
        scroll_from_bottom: &mut usize,
        theme: &theme::Theme,
    ) {
        let maximum_scroll = rows.len().saturating_sub(usize::from(area.height));
        *scroll_from_bottom = (*scroll_from_bottom).min(maximum_scroll);
        let offset = maximum_scroll - *scroll_from_bottom;
        let selection = self.selection.as_ref().and_then(Selection::range);

        let mut visible_rows: Vec<_> = rows
            .into_iter()
            .skip(offset)
            .take(usize::from(area.height))
            .collect();
        let buffer = frame.buffer_mut();
        buffer.set_style(area, theme.text());

        for (y, row) in (area.top()..area.bottom()).zip(&visible_rows) {
            let row_area = Rect::new(area.x, y, area.width, 1);
            row.render(
                buffer,
                row_area,
                &messages[row.message],
                selection.as_ref(),
                theme,
            );
        }

        visible_rows.truncate(usize::from(area.height.saturating_sub(covered_rows)));
        self.viewport = Rect {
            height: u16::try_from(visible_rows.len()).unwrap_or(u16::MAX),
            ..area
        };
        self.visible_rows = visible_rows;
    }
}

struct RowHit {
    byte: usize,
    cell_end: Option<usize>,
}

impl TranscriptRow {
    fn hit(&self, content: &str, column: usize) -> RowHit {
        let mut byte = self.bytes.start;
        let RowKind::Text { .. } = self.kind else {
            return RowHit {
                byte,
                cell_end: None,
            };
        };

        let mut cell = PREFIX_WIDTH;
        if column < cell {
            return RowHit {
                byte,
                cell_end: None,
            };
        }

        for grapheme in content[self.bytes.clone()].graphemes(true) {
            let width = grapheme_width(grapheme);
            if column < cell + width {
                return RowHit {
                    byte,
                    cell_end: Some(cell + width),
                };
            }

            byte += grapheme.len();
            cell += width;
        }

        RowHit {
            byte,
            cell_end: None,
        }
    }

    fn render(
        &self,
        buffer: &mut Buffer,
        area: Rect,
        message: &Message,
        selection: Option<&Range<TextPosition>>,
        theme: &theme::Theme,
    ) {
        if matches!(self.kind, RowKind::Separator) {
            return;
        }

        let style = match message.kind {
            MessageKind::User => theme
                .text()
                .fg(theme.ink(theme.primary, theme.elevated))
                .bg(theme.elevated),
            MessageKind::Error => theme.text().fg(theme.ink(theme.error, theme.background)),
            _ => theme.text(),
        };
        buffer.set_style(area, style);

        let RowKind::Text { first } = self.kind else {
            return;
        };

        let (marker, marker_style) = if first {
            message_marker(message.kind, theme)
        } else {
            (CONTINUATION, Style::new())
        };

        let mut x = area.x;
        let mut write = |text, style| {
            let width = usize::from(area.right().saturating_sub(x));
            (x, _) = buffer.set_stringn(x, area.y, text, width, style);
        };
        write(marker, style.patch(marker_style));

        self.render_text(
            message,
            style,
            self.selected_bytes(selection).as_ref(),
            write,
            theme,
        );
    }

    fn render_text<'a>(
        &self,
        message: &'a Message,
        style: Style,
        selection: Option<&Range<usize>>,
        mut write: impl FnMut(&'a str, Style),
        theme: &theme::Theme,
    ) {
        if self.bytes.is_empty() {
            return;
        }

        if let Some(markdown) = &message.markdown {
            let first = markdown
                .styles
                .partition_point(|span| span.bytes.end <= self.bytes.start);
            for span in &markdown.styles[first..] {
                if span.bytes.start >= self.bytes.end {
                    break;
                }

                let start = self.bytes.start.max(span.bytes.start);
                let end = self.bytes.end.min(span.bytes.end);
                write_span(
                    &mut write,
                    &markdown.text,
                    start..end,
                    style.patch(span.style.resolve(theme, theme.background)),
                    selection,
                );
            }
        } else {
            write_span(
                &mut write,
                &message.content,
                self.bytes.clone(),
                style,
                selection,
            );
        }
    }

    fn selected_bytes(&self, selection: Option<&Range<TextPosition>>) -> Option<Range<usize>> {
        let range = selection?;
        if self.message < range.start.message || self.message > range.end.message {
            return None;
        }

        let mut bytes = self.bytes.clone();
        if self.message == range.start.message {
            bytes.start = bytes.start.max(range.start.byte);
        }
        if self.message == range.end.message {
            bytes.end = bytes.end.min(range.end.byte);
        }

        (!bytes.is_empty()).then_some(bytes)
    }
}

fn write_span<'a>(
    write: &mut impl FnMut(&'a str, Style),
    content: &'a str,
    bytes: Range<usize>,
    style: Style,
    selection: Option<&Range<usize>>,
) {
    if let Some(selection) = selection {
        let start = bytes.start.max(selection.start);
        let end = bytes.end.min(selection.end);

        if start < end {
            write(&content[bytes.start..start], style);
            write(&content[start..end], style.add_modifier(Modifier::REVERSED));
            write(&content[end..bytes.end], style);
            return;
        }
    }

    write(&content[bytes], style);
}

fn message_marker(kind: MessageKind, theme: &theme::Theme) -> (&'static str, Style) {
    match kind {
        MessageKind::User => (" › ", Style::new()),
        MessageKind::Reply => (
            " • ",
            Style::new().fg(theme.ink(theme.success, theme.background)),
        ),
        MessageKind::Notice | MessageKind::LocalNotice => (" · ", theme.muted()),
        MessageKind::Error => (" ! ", Style::new()),
        MessageKind::Cancelled => (" – ", theme.muted()),
    }
}

pub(super) fn pending_marker(theme: &theme::Theme) -> Span<'static> {
    Span::styled(" ◦ ", theme.muted())
}

pub(super) fn transcript_rows(
    messages: &[Message],
    width: u16,
    compact: bool,
) -> Vec<TranscriptRow> {
    let mut rows = Vec::new();
    let content_width = usize::from(width)
        .saturating_sub(PREFIX_WIDTH + usize::from(RIGHT_PADDING))
        .max(1);
    let wrap_options = textwrap::Options::new(content_width).break_words(false);

    for (index, message) in messages.iter().enumerate() {
        let padded = message.kind == MessageKind::User && !compact;
        if padded {
            rows.push(spacer(index, 0, RowKind::PromptPadding));
        }

        let mut first = true;
        let content = message.display_text();
        let code_blocks = message
            .markdown
            .as_ref()
            .map_or(&[][..], |markdown| &markdown.code_blocks);
        let mut code = code_blocks.iter().peekable();
        let mut line_start = 0;

        for physical_line in content.split_inclusive('\n') {
            let paragraph = physical_line.lines().next().unwrap_or_default();
            while code.next_if(|block| block.end <= line_start).is_some() {}

            let is_code = code.peek().is_some_and(|block| block.contains(&line_start));
            let ranges = if is_code {
                code_rows(paragraph, content_width)
            } else {
                paragraph_rows(paragraph, &wrap_options)
            };

            for bytes in ranges {
                rows.push(TranscriptRow {
                    message: index,
                    bytes: line_start + bytes.start..line_start + bytes.end,
                    kind: RowKind::Text { first },
                });
                first = false;
            }

            line_start += physical_line.len();
        }

        if padded {
            rows.push(spacer(index, content.len(), RowKind::PromptPadding));
        }
        // Keep a blank line between turns without wasting the last visible transcript row.
        rows.push(spacer(index, content.len(), RowKind::Separator));
    }

    rows.pop();
    rows
}

fn spacer(message: usize, byte: usize, kind: RowKind) -> TranscriptRow {
    TranscriptRow {
        message,
        bytes: byte..byte,
        kind,
    }
}

fn paragraph_rows(paragraph: &str, options: &textwrap::Options<'_>) -> Vec<Range<usize>> {
    let mut rows = Vec::new();
    let mut source_graphemes = paragraph.grapheme_indices(true).peekable();
    let mut next_byte = 0;

    for wrapped in textwrap::wrap(paragraph, options) {
        // Without inserted hyphens or indentation, wrapped lines are source slices.
        let skipped = paragraph[next_byte..]
            .find(wrapped.as_ref())
            .expect("wrapped transcript text is a source slice");
        let start = next_byte + skipped;
        let end = start + wrapped.len();
        next_byte = end;

        // The word wrapper can trim part of a grapheme at a word break. Skip
        // only whole clusters, and consume each cluster once in source order.
        while source_graphemes
            .next_if(|(offset, grapheme)| offset + grapheme.len() <= start)
            .is_some()
        {}
        let graphemes =
            std::iter::from_fn(|| source_graphemes.next_if(|(offset, _)| *offset < end));
        append_grapheme_rows(&mut rows, graphemes, options.width);
    }

    if rows.is_empty() {
        rows.push(0..0);
    }
    rows
}

fn code_rows(code: &str, width: usize) -> Vec<Range<usize>> {
    let mut rows = Vec::new();
    // Keep indentation and spaces at wrap boundaries inside a code block.
    append_grapheme_rows(&mut rows, code.grapheme_indices(true), width);

    if rows.is_empty() {
        rows.push(0..0);
    }

    rows
}

fn append_grapheme_rows<'a>(
    rows: &mut Vec<Range<usize>>,
    graphemes: impl Iterator<Item = (usize, &'a str)>,
    width: usize,
) {
    let mut graphemes = graphemes.peekable();
    let Some(&(start, _)) = graphemes.peek() else {
        return;
    };

    let mut current = start..start;
    let mut columns = 0;

    for (offset, grapheme) in graphemes {
        let grapheme_width = grapheme_width(grapheme);
        if columns > 0 && columns + grapheme_width > width {
            rows.push(current);
            current = offset..offset;
            columns = 0;
        }

        current.end = offset + grapheme.len();
        columns += grapheme_width;
    }

    rows.push(current);
}

pub(super) fn grapheme_width(grapheme: &str) -> usize {
    // Match Buffer::set_stringn, which skips control characters.
    if grapheme.contains(char::is_control) {
        return 0;
    }

    usize::from(grapheme.cell_width())
}

fn copy_text(
    clipboard: &mut impl ClipboardAccess,
    mut terminal: impl io::Write,
    text: String,
) -> &'static str {
    if clipboard.write(text.clone()).is_ok() {
        return "Copied chat selection";
    }

    if execute!(terminal, CopyToClipboard::to_clipboard_from(text)).is_ok() {
        // OSC 52 has no acknowledgement from the terminal.
        "Sent to terminal clipboard"
    } else {
        "Could not copy chat selection"
    }
}

#[cfg(test)]
#[path = "chat_transcript_tests.rs"]
mod tests;
