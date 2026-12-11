import { join } from 'node:path';
import test from 'node:test';
import { ARTIFACTS, createResume, prefix, withTexo } from './helpers.mjs';

test('prefix shows its footer indicator and opens a scrollable shortcut list', async () => {
    await withTexo('shortcut-help', async ({ terminal }) => {
        await createResume(terminal, 'Shortcuts');
        await terminal.getByText('Ctrl-x ?').expect();
        await terminal.press('Ctrl+x');
        await terminal.getByText('PREFIX', { whitespace: 'exact' }).expect();
        await terminal.getByText('Hide tree').expect();
        await terminal.getByText('Ctrl-x ?').expect();

        await terminal.press('?');
        await terminal.getByText('PREFIX', { whitespace: 'exact' }).expect({ not: true });
        await terminal.getByText('Prefix: Ctrl-x').expect();
        await terminal.getByText('Zoom pane').expect();
        await terminal.screenshot(join(ARTIFACTS, 'shortcut-help.png'));
        await terminal.press('w');
        await terminal.getByText('Prefix: Ctrl-x').expect();

        await terminal.press('/', 'z', 'o', 'o', 'm');
        await terminal.getByText('Zoom pane').expect();
        await terminal.getByText('Build PDF', { whitespace: 'exact' }).expect({ not: true });
        await terminal.screenshot(join(ARTIFACTS, 'shortcut-search.png'));
        await terminal.press('Escape');
        await terminal.getByText('Search commands or shortcuts').expect();
        await terminal.getByText('Build PDF', { whitespace: 'exact' }).expect();

        await terminal.resize(50, 12);
        await terminal.press('End');
        await terminal.getByText('Export PDF').expect();
        await terminal.press('Escape');
        await terminal.getByText('Prefix: Ctrl-x').expect({ not: true });
        await terminal.resize(120, 35);
        await prefix(terminal, 's');
        await terminal.getByText('WORKSPACE').expect();
        await terminal.press('Escape');
    }, { env: { NO_COLOR: '' } });
});

test('clicking the Keybindings search row focuses search', async () => {
    await withTexo('shortcut-search-click', async ({ terminal }) => {
        await prefix(terminal, '?');
        await terminal.getByText('Search commands or shortcuts').click();
        await terminal.press('z', 'o', 'o', 'm');
        await terminal.getByText('/ zoom').expect({ timeout: 2_000 });
        await terminal.getByText('Zoom pane').expect();
        await terminal.getByText('Build PDF', { whitespace: 'exact' }).expect({ not: true });
        await terminal.press('Enter');

        await terminal.getByText('/ zoom').click();
        await terminal.press('Backspace', 'm');
        await terminal.getByText('Enter Apply').expect();
        await terminal.press('Escape');
        await terminal.getByText('Search commands or shortcuts').expect();

        await terminal.resize(50, 12);
        await terminal.getByText('Search commands or shortcuts').click();
        await terminal.press('z', 'o', 'o', 'm');
        await terminal.getByText('/ zoom').expect();
        await terminal.press('Escape');

        const firstGroup = terminal.getByText('General', { whitespace: 'exact' });
        await firstGroup.expect();
        await terminal.mouse.scroll('down', { amount: 6 });
        await firstGroup.expect({ not: true });
        await terminal.getByText('Build PDF', { whitespace: 'exact' }).expect();
        await terminal.mouse.scroll('up', { amount: 6 });
        await firstGroup.expect();
        await terminal.getByText('Search commands or shortcuts').expect();
    });
});
