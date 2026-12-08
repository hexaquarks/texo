import test from 'node:test';
import { createResume, prefix, withTexo } from './helpers.mjs';

test('clicking footer Settings opens the existing preferences', async () => {
    await withTexo('footer-settings', async ({ terminal }) => {
        await terminal.getByText('Settings', { whitespace: 'exact' }).click();
        await terminal.getByText('WORKSPACE').expect({ timeout: 2_000 });
        await terminal.getByText('Hide tree').click();
        await terminal.getByText('WORKSPACE').expect();
        await terminal.press('Escape');
        await terminal.getByText('Hide tree').expect();

        await prefix(terminal, 's');
        await terminal.getByText('WORKSPACE').expect();
    });
});

test('clicking the tree footer control hides and restores the tree', async () => {
    await withTexo('footer-tree', async ({ terminal }) => {
        await terminal.getByText('Hide tree').click();
        await terminal.getByText('Show tree').expect({ timeout: 2_000 });
        await terminal.getByText('No resumes yet').expect({ not: true });

        await terminal.getByText('Show tree').click();
        await terminal.getByText('Hide tree').expect();
        await terminal.getByText('No resumes yet').expect();
    });
});

test('footer opens Keybindings and consumes clicks that dismiss it', async () => {
    await withTexo('footer-shortcuts', async ({ terminal }) => {
        await terminal.getByText('Shortcuts', { whitespace: 'exact' }).click();
        await terminal.getByText('Prefix: Ctrl-x').expect({ timeout: 2_000 });

        await terminal.getByText('Hide tree').click();
        await terminal.getByText('Prefix: Ctrl-x').expect({ not: true });
        await terminal.getByText('Hide tree').expect();
        await terminal.getByText('No resumes yet').expect();

        await terminal.getByText('Shortcuts', { whitespace: 'exact' }).click();
        await terminal.getByText('Ctrl-x s').click();
        await terminal.getByText('Prefix: Ctrl-x').expect({ not: true });
        await terminal.getByText('WORKSPACE').expect({ not: true });
    });
});

test('compact footer keeps PDF, tree, Help, and Settings clickable when they fit', async () => {
    await withTexo('footer-compact', async ({ terminal }) => {
        await createResume(terminal, 'Footer demo');
        await terminal.resize(80, 26);
        await terminal.getByText('Hide tree').expect();
        await terminal.getByText('Help', { whitespace: 'exact' }).expect();

        await terminal.getByText('Settings', { whitespace: 'exact' }).click({ timeout: 2_000 });
        await terminal.getByText('WORKSPACE').expect();
        await terminal.press('Escape');

        await terminal.getByText('Help', { whitespace: 'exact' }).click();
        await terminal.getByText('Prefix: Ctrl-x').expect();
        await terminal.press('Escape');

        await terminal.getByText('Hide tree').click();
        await terminal.getByText('Show tree').click();
        await terminal.getByText('Hide tree').expect();

        await terminal.resize(50, 20);
        await terminal.getByText('Settings', { whitespace: 'exact' }).expect({ not: true });
        await terminal.getByText('Ctrl-x p').click();
        await terminal.getByText('PDF current').expect();
    }, { env: { NO_COLOR: '' } });
});

test('footer spacing, informational Prefix, and clipped controls are inactive', async () => {
    await withTexo('footer-inactive-cells', async ({ terminal }) => {
        const tree = await terminal.getByText('Hide tree').location();
        await terminal.mouse.click(tree.end.column + 1, tree.end.row);
        await terminal.getByText('Hide tree').expect();

        await terminal.getByText('Prefix', { whitespace: 'exact' }).click();
        await terminal.press('t');
        await terminal.getByText('Hide tree').expect();
        await terminal.getByText('No resumes yet').expect();

        await terminal.resize(10, 16);
        await terminal.getByText('Ctrl-x ?').click();
        await terminal.resize(120, 35);
        await terminal.getByText('Prefix: Ctrl-x').expect({ not: true });
    });
});

test('hover follows actionable workspace and dialog controls without activating them', async () => {
    await withTexo('footer-modal-hover', async ({ terminal }) => {
        const settingsHover = terminal.getByStyle({ foreground: '#cdd6f4', background: '#181825' });
        const keycapHover = terminal.getByStyle({ foreground: '#cdd6f4', background: '#333640' });
        const optionHover = terminal.getByStyle({ background: '#363d53' });
        const settings = terminal.getByText('Settings', { whitespace: 'exact' });
        const settingsKeycap = terminal.getByText('Ctrl-x s', { whitespace: 'exact' });
        const prefixLabel = terminal.getByText('Prefix', { whitespace: 'exact' });

        async function moveTo(locator) {
            const { start } = await locator.location();
            await terminal.mouse.move(start.column, start.row);
        }

        await moveTo(settings);
        await settings.and(settingsHover).expect();
        await settingsKeycap.and(keycapHover).expect();
        await terminal.getByText('WORKSPACE').expect({ not: true });

        await moveTo(prefixLabel);
        await settings.and(settingsHover).expect({ not: true });
        await settingsKeycap.and(keycapHover).expect({ not: true });
        await prefixLabel.and(settingsHover).expect({ not: true });

        await terminal.press('Ctrl+x');
        await moveTo(settings);
        await terminal.press('s');
        await terminal.getByText('WORKSPACE').expect();
        await settings.and(settingsHover).expect({ not: true });

        const vim = terminal.getByText('Vim', { whitespace: 'exact' });
        await moveTo(vim);
        await vim.and(optionHover).expect();
        await terminal.getByText('Preference changes are not applied yet.').expect({ not: true });

        await moveTo(terminal.getByText('WORKSPACE'));
        await vim.and(optionHover).expect({ not: true });
        await terminal.press('Escape');
        await terminal.getByText('WORKSPACE').expect({ not: true });
    }, { env: { NO_COLOR: '' } });
});
