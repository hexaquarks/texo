use std::{collections::VecDeque, mem};

use ratatui_textarea::TextArea;

type Buffer = TextArea<'static>;

#[derive(Default)]
pub(super) struct GroupedEdits {
    before: VecDeque<UndoGroup>,
    after: Vec<RedoGroup>,
}

struct UndoGroup {
    buffer: Buffer,
    applied_lines: Vec<String>,
}

struct RedoGroup {
    buffer: Buffer,
    native_steps: usize,
}

impl GroupedEdits {
    // TextArea records deletion and insertion separately. Keep its native history on
    // either side of a compound edit so undo never exposes a partially replaced buffer.
    pub(super) fn replace(&mut self, buffer: &mut Buffer, mut next: Buffer) {
        let limit = buffer.max_histories();
        next.set_max_histories(limit);
        copy_buffer_preferences(buffer, &mut next);

        self.discard_redo();
        if self.before.len() == limit {
            self.before.pop_front();
        }
        let previous = mem::replace(buffer, next);
        if limit > 0 {
            self.remember_undo(previous, buffer);
        }
    }

    fn remember_undo(&mut self, previous: Buffer, current: &Buffer) {
        self.before.push_back(UndoGroup {
            buffer: previous,
            applied_lines: current.lines().to_vec(),
        });
    }

    pub(super) fn has_redo(&self) -> bool {
        !self.after.is_empty()
    }

    pub(super) fn discard_redo(&mut self) {
        self.after.clear();
    }

    pub(super) fn undo(&mut self, buffer: &mut Buffer) -> bool {
        if buffer.undo() {
            if let Some(group) = self.after.last_mut() {
                group.native_steps += 1;
            }
            return true;
        }

        // Native history is bounded. If its earliest edits were evicted, undo
        // can stop before the source that the group originally produced.
        if self
            .before
            .back()
            .is_none_or(|group| group.applied_lines != buffer.lines())
        {
            return false;
        }
        let mut group = self.before.pop_back().expect("undo group is present");
        swap_buffers(buffer, &mut group.buffer);
        self.after.push(RedoGroup {
            buffer: group.buffer,
            native_steps: 0,
        });
        true
    }

    pub(super) fn redo(&mut self, buffer: &mut Buffer) -> bool {
        let Some(group) = self.after.last_mut() else {
            return buffer.redo();
        };

        // A new group superseded any native redo that existed when it was applied.
        // Replay only the steps undone since crossing back into this history segment.
        if group.native_steps > 0 {
            group.native_steps -= 1;
            return buffer.redo();
        }

        let mut group = self.after.pop().expect("redo group is present");
        swap_buffers(buffer, &mut group.buffer);
        self.remember_undo(group.buffer, buffer);
        true
    }
}

fn swap_buffers(active: &mut Buffer, restored: &mut Buffer) {
    // Undo changes the source and caret. View preferences and the yank register stay live.
    copy_buffer_preferences(active, restored);
    restored.cancel_selection();
    mem::swap(active, restored);
}

fn copy_buffer_preferences(from: &Buffer, to: &mut Buffer) {
    to.set_wrap_mode(from.wrap_mode());
    to.set_yank_text(from.yank_text());
    let pattern = from.search_pattern().map_or("", |pattern| pattern.as_str());
    let _ = to.set_search_pattern(pattern);
}
