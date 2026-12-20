import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import test from 'node:test';
import { paste, prefix, withTexo } from './helpers.mjs';

test('Ctrl+J and raw LF add chat lines without submitting', async () => {
    await withTexo('chat-newline', async ({ terminal }) => {
        await prefix(terminal, 'j');
        await paste(terminal, 'First draft line');
        await terminal.press('Ctrl+j');
        await paste(terminal, 'Second draft line');

        // Traditional terminals encode Ctrl+J as LF; Enter sends CR in raw mode.
        await terminal.write('\n');
        await paste(terminal, 'Third draft line');
        await terminal.getByText('Third draft line').expect();

        const first = await terminal.getByText('First draft line').location();
        const second = await terminal.getByText('Second draft line').location();
        const third = await terminal.getByText('Third draft line').location();
        assert.equal(second.start.row, first.start.row + 1);
        assert.equal(third.start.row, second.start.row + 1);
    });
});

test('Ctrl+C clears the multiline chat draft and keeps the transcript', async () => {
    await withTexo('chat-clear-draft', async ({ terminal }) => {
        await prefix(terminal, 'j');
        await paste(terminal, '/unknown');
        await terminal.press('Enter');
        await terminal.getByText('Unknown command.').expect();

        await paste(terminal, 'First draft line\nSecond draft line');
        await terminal.getByText('Second draft line').expect();
        await terminal.getByText('Clear draft').expect({ timeout: 1_000 });
        assert.doesNotMatch(await terminal.text(), /Drag to select|Ctrl\+C to copy/i);

        await terminal.press('Ctrl+c');
        await terminal.getByText('Ask Texo...').expect();
        await terminal.getByText('First draft line').expect({ not: true });
        await terminal.getByText('Second draft line').expect({ not: true });
        await terminal.getByText('Clear draft').expect({ not: true });
        await terminal.getByText('Unknown command.').expect();

        await terminal.write('Ready for another draft');
        await terminal.getByText('Ready for another draft').expect();
    });
});

test('chat OS clipboard copy preserves the composer draft', {
    skip: process.env.TEXO_CLIPBOARD_GUARDED !== '1' ? 'Run test:clipboard to preserve the OS pasteboard' : false,
}, async () => {
    await withTexo('chat-clipboard', async ({ terminal }) => {
        await prefix(terminal, 'j');
        await paste(terminal, '/unknown');
        await terminal.press('Enter');
        await terminal.getByText('Unknown command.').expect();
        await paste(terminal, 'Draft text');
        await terminal.press('End');
        await prefix(terminal, 'z');
        await terminal.getByText('Restore').expect();

        execFileSync('pbcopy', { input: 'Clipboard seed' });
        const reply = await terminal.getByText('Unknown command.').location();
        await terminal.mouse.drag(reply.start.column, reply.start.row, reply.end.column, reply.end.row);
        await terminal.getByText('Clear draft').expect({ not: true });
        await terminal.press('Ctrl+c');
        await terminal.getByText('Copied chat selection').expect();
        assert.equal(execFileSync('pbpaste', { encoding: 'utf8' }), 'Unknown command.');

        const word = await terminal.getByText('Unknown').location();
        await terminal.mouse.drag(word.start.column, word.start.row, word.end.column, word.end.row);
        await terminal.getByText('Unknown').and(terminal.getByStyle({ inverse: true })).expect();
        await terminal.press('Ctrl+Insert');
        await terminal.getByText('Copied chat selection').expect();
        assert.equal(execFileSync('pbpaste', { encoding: 'utf8' }), 'Unknown');

        await paste(terminal, ' stays here');
        await terminal.getByText('Draft text stays here').expect();
    });
});

test('keyboard focus returns to the end of a multiline chat draft', async () => {
    await withTexo('chat-caret-on-focus', async ({ terminal }) => {
        await prefix(terminal, 'j');
        await paste(terminal, 'First line\nDraft Ω');
        await terminal.press('Home', 'Up');
        await prefix(terminal, 'k');
        await prefix(terminal, 'j');
        await terminal.write('!');
        await terminal.getByText('Draft Ω!').expect();
    });
});

test('chat selection copies to the OS clipboard on release and stays editable', {
    skip: process.env.TEXO_CLIPBOARD_GUARDED !== '1' ? 'Run with the OS pasteboard guard' : false,
}, async () => {
    await withTexo('chat-selection', async ({ terminal }) => {
        await prefix(terminal, 'j');
        await paste(terminal, '/unknown');
        await terminal.press('Enter');
        await terminal.getByText('Unknown command.').expect();
        await paste(terminal, 'Keep this draft');
        await terminal.getByText('Keep this draft').expect();

        const selected = terminal.getByStyle({ inverse: true });
        const word = terminal.getByText('this');
        const reply = terminal.getByText('Unknown');
        const draft = await word.location();
        const history = await reply.location();

        await terminal.mouse.drag(draft.start.column, draft.start.row, draft.end.column, draft.end.row);
        await word.and(selected).expect();
        await terminal.getByText('Copied chat selection').expect();
        assert.equal(execFileSync('pbpaste', { encoding: 'utf8' }), 'this');
        await terminal.getByText('Clear draft').expect({ not: true });

        await terminal.mouse.drag(history.start.column, history.start.row, history.end.column, history.end.row);
        await reply.and(selected).expect();
        await word.and(selected).expect({ not: true });
        await terminal.getByText('Copied chat selection').expect();
        assert.equal(execFileSync('pbpaste', { encoding: 'utf8' }), 'Unknown');

        await terminal.mouse.drag(draft.end.column, draft.end.row, draft.start.column, draft.start.row);
        await word.and(selected).expect();
        await reply.and(selected).expect({ not: true });
        await paste(terminal, 'my');
        await terminal.getByText('Keep my draft').expect();

        await terminal.press('Shift+Home');
        await terminal.getByText('Keep my').and(selected).expect();
        await terminal.write('New');
        await terminal.getByText('New draft').expect();
        await terminal.getByText('Unknown command.').expect();
    });
});
