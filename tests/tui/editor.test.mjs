import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { join } from 'node:path';
import test from 'node:test';
import { ARTIFACTS, createResume, documentPath, paste, prefix, withTexo } from './helpers.mjs';

const FORMATTING_ITEM = '\\item Maintained build tooling.';
const FORMATTING_SOURCE = [
    '\\documentclass{article}',
    '\\begin{document}',
    '\\section*{Jordan Lee}',
    '\\begin{itemize}',
    FORMATTING_ITEM,
    '\\item Published release notes.',
    '\\end{itemize}',
    '\\end{document}',
    '',
].join('\n');
const FORMATTED_SOURCE = FORMATTING_SOURCE.replaceAll('\n\\item', '\n    \\item');

async function savedSource(terminal, workspace) {
    await prefix(terminal, 'w');
    await terminal.getByText(' · Saved').expect();
    await terminal.getByText('unsaved').expect({ not: true });

    return readFile(await documentPath(workspace), 'utf8');
}

async function enableVim(terminal) {
    await prefix(terminal, 's');
    await terminal.getByText('WORKSPACE').expect();
    await terminal.press('Right');
    await terminal.getByText('Apply changes').click();
    await terminal.getByText('NORMAL').expect();
}

test('LaTeX formatting and indentation work through the terminal shortcuts', async () => {
    await withTexo('latex-formatting', async ({ terminal, workspace }) => {
        await createResume(terminal, 'Formatting demo');
        const path = await documentPath(workspace);
        const original = await readFile(path, 'utf8');
        const unindentedItem = terminal.getByText(`5 ${FORMATTING_ITEM}`, { whitespace: 'exact' });
        const indentedItem = terminal.getByText(`5     ${FORMATTING_ITEM}`, { whitespace: 'exact' });

        await terminal.press('Ctrl+a');
        await paste(terminal, FORMATTING_SOURCE);
        await terminal.getByText('unsaved').expect();
        await terminal.getByText('PDF outdated').expect();
        await prefix(terminal, 'b');
        await terminal.getByText('PDF current').expect();
        await terminal.screenshot(join(ARTIFACTS, 'latex-before.png'));

        await prefix(terminal, '?');
        await terminal.press('/');
        await terminal.write('format');
        await terminal.getByText('/ format').expect();
        await terminal.getByText('Format LaTeX').expect();
        await terminal.screenshot(join(ARTIFACTS, 'latex-shortcut.png'));
        await terminal.press('Escape');
        await terminal.getByText('/ Search commands or shortcuts').expect();
        await terminal.press('Escape');
        await terminal.getByText('Prefix: Ctrl-x').expect({ not: true });
        await prefix(terminal, 'f');
        await terminal.getByText('Formatted LaTeX.').expect();
        await terminal.screenshot(join(ARTIFACTS, 'latex-after.png'));
        assert.equal(await readFile(path, 'utf8'), original);

        await terminal.press('Ctrl+z');
        await unindentedItem.expect();
        await terminal.press('Ctrl+y');
        await indentedItem.expect();
        assert.equal(await savedSource(terminal, workspace), FORMATTED_SOURCE);

        await terminal.press('Ctrl+Home', 'Down', 'Down', 'Down', 'Down');
        await terminal.press('Shift+Down', 'Shift+Down', 'Shift+Tab');
        await unindentedItem.expect();
        await terminal.press('Tab');
        await indentedItem.expect();

        await terminal.press('Ctrl+Home', 'Down', 'Down', 'Down', 'Down', 'End', 'Enter');
        await paste(terminal, '% Indentation carried forward.');
        await terminal.getByText('6     % Indentation carried forward.', { whitespace: 'exact' }).expect();
        await terminal.screenshot(join(ARTIFACTS, 'latex-enter.png'));
    }, { env: { NO_COLOR: '' } });
});

test('save shortcuts format LaTeX and write the formatted source', async () => {
    await withTexo('latex-format-on-save', async ({ terminal, workspace }) => {
        await createResume(terminal, 'Format on save');
        const path = await documentPath(workspace);
        const unindentedItem = terminal.getByText(`5 ${FORMATTING_ITEM}`, { whitespace: 'exact' });
        const indentedItem = terminal.getByText(`5     ${FORMATTING_ITEM}`, { whitespace: 'exact' });

        await terminal.press('Ctrl+a');
        await paste(terminal, FORMATTING_SOURCE);
        await unindentedItem.expect();
        await terminal.getByText('unsaved').expect();
        await terminal.screenshot(join(ARTIFACTS, 'latex-save-before.png'));

        await terminal.press('Ctrl+s');
        await indentedItem.expect();
        await terminal.getByText('unsaved').expect({ not: true });
        assert.equal(await readFile(path, 'utf8'), FORMATTED_SOURCE);
        await terminal.screenshot(join(ARTIFACTS, 'latex-save-after.png'));

        await terminal.press('Ctrl+z');
        await unindentedItem.expect();
        await terminal.getByText('unsaved').expect();
        assert.equal(await readFile(path, 'utf8'), FORMATTED_SOURCE);

        await enableVim(terminal);
        assert.equal(await savedSource(terminal, workspace), FORMATTED_SOURCE);
        await indentedItem.expect();
    }, { env: { NO_COLOR: '' } });
});

test('standard editing handles undo, redo, literal search, and Unicode wrapping', async () => {
    await withTexo('standard-editor', async ({ terminal, workspace }) => {
        await createResume(terminal, 'Editor');
        const source = 'alpha [literal] beta\nRésumé 李 東京\nthird line\n';
        await terminal.press('Ctrl+a');
        await paste(terminal, source);
        await paste(terminal, '% appended');
        await terminal.getByText('% appended').expect();
        await terminal.press('Ctrl+z');
        await terminal.getByText('% appended').expect({ not: true });
        assert.equal(await savedSource(terminal, workspace), source);
        await terminal.press('Ctrl+y');
        await terminal.getByText('% appended').expect();
        assert.equal(await savedSource(terminal, workspace), source + '% appended');

        await terminal.press('Ctrl+f');
        await terminal.getByText('Find:').expect();
        await paste(terminal, '[literal]');
        await terminal.press('Enter', 'Shift+Enter', 'Escape');
        await terminal.getByText('Find:').expect({ not: true });
        await terminal.resize(35, 15);
        await terminal.resize(120, 35);
        await terminal.getByText('Résumé 李 東京').expect();
        assert.equal(await savedSource(terminal, workspace), source + '% appended');
    });
});

test('mouse selection replaces only the selected editor text', async () => {
    await withTexo('editor-selection', async ({ terminal, workspace }) => {
        await createResume(terminal, 'Selection');
        await terminal.press('Ctrl+a');
        await paste(terminal, 'alpha beta\nRésumé 李\n');
        await terminal.getByText('alpha beta').expect();
        const word = await terminal.getByText('alpha').location();
        await terminal.mouse.drag(word.start.column, word.start.row, word.end.column, word.end.row);
        await paste(terminal, 'FIRST');
        assert.equal(await savedSource(terminal, workspace), 'FIRST beta\nRésumé 李\n');
    });
});

test('Vim change objects, repeat, undo, redo, and visual deletion survive terminal input', async () => {
    await withTexo('vim-editing', async ({ terminal, workspace }) => {
        await createResume(terminal, 'Vim');
        await terminal.press('Ctrl+a');
        await paste(terminal, 'one two three\nsecond line\nthird line\n');
        await enableVim(terminal);
        await terminal.press('g', 'g', 'c', 'i', 'w');
        await terminal.getByText('INSERT').expect();
        await paste(terminal, 'NEW');
        await terminal.press('Escape');
        await terminal.getByText('NORMAL').expect();
        await terminal.press('w', '.');
        await terminal.getByText('NEW NEW three').expect();
        assert.equal(await savedSource(terminal, workspace), 'NEW NEW three\nsecond line\nthird line\n');

        await terminal.press('u', 'u');
        await terminal.getByText('NEW two three').expect();
        assert.equal(await savedSource(terminal, workspace), 'NEW two three\nsecond line\nthird line\n');

        await terminal.press('Ctrl+r', 'Ctrl+r');
        await terminal.getByText('NEW NEW three').expect();
        assert.equal(await savedSource(terminal, workspace), 'NEW NEW three\nsecond line\nthird line\n');

        await terminal.press('g', 'g', 'j', 'V', 'd');
        await terminal.getByText('second line').expect({ not: true });
        assert.equal(await savedSource(terminal, workspace), 'NEW NEW three\nthird line\n');
    });
});

test('pending Vim operators cancel on dialogs and focus changes without consuming the next command', async () => {
    await withTexo('vim-focus', async ({ terminal, workspace }) => {
        await createResume(terminal, 'Vim focus');
        const source = 'one two three\nsecond line\n';
        await terminal.press('Ctrl+a');
        await paste(terminal, source);
        await enableVim(terminal);
        await terminal.press('g', 'g', 'd');
        await prefix(terminal, 's');
        await terminal.getByText('WORKSPACE').expect();
        await terminal.press('Escape');
        await terminal.getByText('WORKSPACE').expect({ not: true });
        await terminal.press('w');
        assert.equal(await savedSource(terminal, workspace), source);

        await terminal.press('d');
        await terminal.getByText('Ask Texo...').click();
        await paste(terminal, 'Unsent draft');
        await terminal.getByText('Unsent draft').expect();
        await terminal.getByText('one two three').click();
        await terminal.press('w');
        assert.equal(await savedSource(terminal, workspace), source);
        await terminal.press('/');
        await paste(terminal, 'second');
        await terminal.press('Enter', 'n', 'N');
        assert.equal(await savedSource(terminal, workspace), source);
    });
});

test('footer actions cancel pending Vim operators without changing editor focus', async () => {
    await withTexo('vim-footer', async ({ terminal, workspace }) => {
        await createResume(terminal, 'Vim footer');
        const source = 'one two three\nsecond line\n';
        await terminal.press('Ctrl+a');
        await paste(terminal, source);
        await enableVim(terminal);

        await terminal.press('g', 'g', 'd');
        const pendingOperator = terminal.getByText('NORMAL d');
        await pendingOperator.expect();
        await terminal.getByText('Hide tree').click();
        await terminal.getByText('Show tree').expect();
        await pendingOperator.expect({ not: true, timeout: 2_000 });
        await terminal.press('w');
        assert.equal(await savedSource(terminal, workspace), source);

        await terminal.press('g', 'g', 'd');
        await terminal.getByText('Prefix', { whitespace: 'exact' }).click();
        const tree = await terminal.getByText('Show tree').location();
        await terminal.mouse.click(tree.end.column + 1, tree.end.row);
        await pendingOperator.expect();
    });
});

test('OS clipboard copy, cut, and paste preserve Unicode text', {
    skip: process.env.TEXO_CLIPBOARD_GUARDED !== '1' ? 'Run test:clipboard to preserve the OS pasteboard' : false,
}, async () => {
    await withTexo('clipboard', async ({ terminal, workspace }) => {
        await createResume(terminal, 'Clipboard');
        const source = 'Clipboard Résumé 李\nsecond line\n';
        await terminal.press('Ctrl+a');
        await paste(terminal, source);
        await terminal.press('Ctrl+a', 'Ctrl+Insert');
        await terminal.getByText('Copied to').expect();
        await terminal.press('Ctrl+a', 'Shift+Delete');
        assert.equal(await savedSource(terminal, workspace), '');
        await terminal.press('Shift+Insert');
        await terminal.getByText('Clipboard Résumé 李').expect();
        assert.equal(await savedSource(terminal, workspace), source);
    });
});

test('Find appends to the current query when reopened or refocused', async () => {
    await withTexo('find-caret-on-focus', async ({ terminal }) => {
        await createResume(terminal, 'Search');
        await terminal.press('Ctrl+f');
        await terminal.write('doc');
        await terminal.press('Home', 'Escape');
        await terminal.press('Ctrl+f');
        await terminal.write('u');
        await terminal.getByText('Find: docu').expect();

        await terminal.press('Home');
        await prefix(terminal, 'j');
        await prefix(terminal, 'k');
        await terminal.write('ment');
        await terminal.getByText('Find: document').expect();
    });
});
