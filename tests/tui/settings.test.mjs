import assert from 'node:assert/strict';
import { mkdir, readFile } from 'node:fs/promises';
import { join } from 'node:path';
import test from 'node:test';
import { ARTIFACTS, RESUME, createResume, documentPath, paste, prefix, replaceField, withTexo } from './helpers.mjs';

test('theme selection previews, cancels, and persists only with Apply changes', async () => {
    await withTexo('settings-theme', async ({ terminal, root, restart }) => {
        const config = join(root, 'config/texo/config.toml');

        await prefix(terminal, 's');
        await terminal.getByText('Texo ▾', { whitespace: 'exact' }).click();
        await terminal.getByText('Dracula').click();
        await terminal.getByText('Dracula ▾', { whitespace: 'exact' }).expect();
        await assert.rejects(readFile(config), { code: 'ENOENT' });
        await terminal.press('Escape');
        await terminal.getByText('APPEARANCE').expect({ not: true });

        await prefix(terminal, 's');
        await terminal.getByText('Texo ▾', { whitespace: 'exact' }).expect();
        await terminal.press('Tab', 'Tab', 'Enter', 'End', 'Enter');
        await terminal.getByText('Vesper ▾', { whitespace: 'exact' }).expect();
        await terminal.getByText('Apply changes').click();
        await terminal.getByText('APPEARANCE').expect({ not: true });
        assert.match(await readFile(config, 'utf8'), /theme = "vesper"/);

        await restart();
        await terminal.getByText('No resumes yet').expect();
        await prefix(terminal, 's');
        await terminal.getByText('Vesper ▾', { whitespace: 'exact' }).expect();
    }, { env: { NO_COLOR: '' } });
});

test('the compact theme picker scrolls to later themes and selects them by mouse', async () => {
    await withTexo('settings-theme-scroll', async ({ terminal }) => {
        await terminal.resize(72, 21);
        await prefix(terminal, 's');
        await terminal.getByText('Texo ▾', { whitespace: 'exact' }).click();

        const visibleTheme = terminal.getByText('Tokyo Night Day');
        await visibleTheme.expect();
        const { start } = await visibleTheme.location();
        // Send the wheel events at the menu's coordinates through SGR mouse reporting.
        const wheelDown = `\x1b[<65;${start.column + 1};${start.row + 1}M`;
        await terminal.write(wheelDown.repeat(19));
        await terminal.getByText('Rosé Pine Dawn').click();

        await terminal.getByText('Rosé Pine Dawn ▾', { whitespace: 'exact' }).expect();
        await terminal.getByText('Theme preview').expect();
    }, { env: { NO_COLOR: '' } });
});

test('grouped preferences stage toggles and protect work across apply and cancel', async () => {
    await withTexo('grouped-settings', async ({ terminal, root, workspace }) => {
        await createResume(terminal, 'Preferences');
        await terminal.press('Ctrl+a');
        await paste(terminal, RESUME);
        await prefix(terminal, 's');
        await terminal.getByText('EDITOR').expect();
        await terminal.getByText('WORKSPACE').expect();
        await terminal.getByText('ADVANCED').expect();
        await terminal.press('l', 'j', 'Space');
        await terminal.getByText('Disabled').expect();
        await terminal.getByText('Preference changes are not applied yet.').expect();
        await terminal.screenshot(join(ARTIFACTS, 'settings-grouped.png'));
        await terminal.getByText('Reload config').click();
        await terminal.getByText('Apply or cancel preference changes').expect();
        await terminal.getByText('Change…').click();
        await terminal.getByText('Apply or cancel preference changes').expect();
        await terminal.press('Escape');
        await terminal.getByText('Terminal workflow resume.').expect();

        await prefix(terminal, 's');
        await terminal.getByText('Enabled').expect();
        await terminal.press('Tab', 'Space');
        await terminal.getByText('Apply changes').click();
        await terminal.getByText('EDITOR').expect({ not: true });
        assert.match(await readFile(join(root, 'config/texo/config.toml'), 'utf8'), /soft_wrap = false/);
        await prefix(terminal, 'w');
        await terminal.getByText(' · Saved').expect();
        assert.equal(await readFile(await documentPath(workspace), 'utf8'), RESUME);
    }, { env: { NO_COLOR: '' } });
});

test('workspace switch defaults to cancel and names only actual session loss', async () => {
    await withTexo('settings-switch-confirmation', async ({ terminal, root, workspace }) => {
        await createResume(terminal, 'Keep work');
        const document = await documentPath(workspace);
        const saved = await readFile(document, 'utf8');
        await terminal.press('Ctrl+a');
        await paste(terminal, RESUME);
        const destination = join(root, 'destination');
        await mkdir(destination);
        await prefix(terminal, 's');
        await terminal.getByText('Change…').click();
        await replaceField(terminal, destination);
        await terminal.press('Enter');
        await terminal.getByText('This discards: unsaved text.').expect();
        await terminal.getByText('Switch & discard').expect();
        await terminal.screenshot(join(ARTIFACTS, 'settings-switch.png'));
        await terminal.press('Enter');
        await terminal.getByText('EDITOR').expect();
        await terminal.press('Escape');
        await terminal.getByText('Terminal workflow resume.').expect();
        assert.equal(await readFile(document, 'utf8'), saved);
    }, { env: { NO_COLOR: '' } });
});
