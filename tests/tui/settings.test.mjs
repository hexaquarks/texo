import assert from 'node:assert/strict';
import { mkdir, readFile, realpath, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import test from 'node:test';
import { ARTIFACTS, RESUME, createResume, documentPath, paste, prefix, replaceField, withTexo } from './helpers.mjs';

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

test('remembered file permissions show their scope and revoke immediately across restarts', async () => {
    await withTexo('remembered-file-permissions', async ({ terminal, root, restart }) => {
        await prefix(terminal, 's');
        await terminal.getByText('File permissions').expect();
        await terminal.getByText('Review…').click();
        await terminal.getByText('Remembered file permissions').expect();
        await terminal.getByText('Sample resume.tex').first().expect();
        await terminal.getByText('List names').expect();
        await terminal.getByText('Workspace', { whitespace: 'exact' }).first().expect();
        await terminal.screenshot(join(ARTIFACTS, 'remembered-file-permissions.png'));

        await terminal.resize(40, 12);
        await terminal.getByText('List names').expect();
        await terminal.getByText('Workspace', { whitespace: 'exact' }).expect();
        await terminal.getByText('Revoke').expect();
        await terminal.screenshot(join(ARTIFACTS, 'remembered-file-permissions-compact.png'));
        await terminal.resize(120, 35);

        await terminal.press('Down');
        await terminal.press('Delete');
        await terminal.getByText('Permission revoked.').expect();
        await terminal.getByText('Sample resume.tex').expect({ not: true });
        await terminal.getByText('List names').expect();

        await restart();
        await terminal.getByText('No resumes yet').expect();
        await prefix(terminal, 's');
        await terminal.getByText('Review…').click();
        await terminal.getByText('List names').expect();
        await terminal.getByText('Sample resume.tex').expect({ not: true });

        const storePath = join(root, 'config/texo/file-permissions.json');
        const saved = JSON.parse(await readFile(storePath, 'utf8'));
        assert.deepEqual(saved.map(grant => grant.operation), ['list_directory']);
        await terminal.getByText('Revoke').click();
        await terminal.getByText('No remembered file permissions.').expect();

        await terminal.press('Escape');
        await terminal.getByText('File permissions').expect();
        await writeFile(storePath, '{broken');
        await terminal.getByText('Review…').click();
        await terminal.getByText('Saved file permissions are invalid').expect();
        await terminal.getByText('Revoke').expect({ not: true });
    }, {
        env: { NO_COLOR: '' },
        prepare: async (root, workspace) => {
            const external = join(root, 'Resume samples');
            await mkdir(external);
            const resume = join(external, 'Sample resume.tex');
            await writeFile(resume, RESUME);
            const config = join(root, 'config/texo');
            await mkdir(config, { recursive: true });

            const canonicalWorkspace = await realpath(workspace);
            const grants = [
                {
                    workspace: canonicalWorkspace,
                    path: await realpath(external),
                    operation: 'list_directory',
                },
                {
                    workspace: canonicalWorkspace,
                    path: await realpath(resume),
                    operation: 'read_file',
                },
            ];
            await writeFile(join(config, 'file-permissions.json'), JSON.stringify(grants), { mode: 0o600 });
        },
    });
});
