import assert from 'node:assert/strict';
import { mkdir, readFile, realpath, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import test from 'node:test';
import { ARTIFACTS, RESUME, paste, prefix, withTexo } from './helpers.mjs';

async function openPermissions(terminal) {
    await prefix(terminal, 'j');
    await paste(terminal, '/permissions');
    await terminal.press('Enter');
    await terminal.getByText('Resume file permissions').expect();
    await terminal.getByText('Ask for approval').last().expect();
    await terminal.getByText('Saved file approvals').click();
    await terminal.getByText('Remembered file permissions').expect();
}

test('remembered file permissions show their scope and revoke immediately across restarts', async () => {
    await withTexo('remembered-file-permissions', async ({ terminal, root, restart }) => {
        await openPermissions(terminal);
        const chat = await terminal.getByText('texo / chat').location();
        const heading = await terminal.getByText('Remembered file permissions').location();
        assert.equal(heading.start.column, chat.start.column);
        assert.ok(heading.start.row > chat.start.row);
        await terminal.getByText('No resumes yet').expect();
        await terminal.getByText('Sample resume.tex').first().expect();
        await terminal.getByText('List names').expect();
        await terminal.getByText('Workspace', { whitespace: 'exact' }).first().expect();
        await terminal.press('PageDown');
        await terminal.getByText('resumes"').expect();
        await terminal.screenshot(join(ARTIFACTS, 'chat-remembered-permissions.png'));

        await terminal.resize(65, 26);
        await prefix(terminal, 'u');
        await terminal.getByText('List names').expect();
        await terminal.getByText('Workspace', { whitespace: 'exact' }).first().expect();
        await terminal.getByText('Revoke').expect();
        await terminal.screenshot(join(ARTIFACTS, 'chat-remembered-permissions-compact.png'));
        await prefix(terminal, 'u');
        await terminal.resize(120, 35);

        await prefix(terminal, 'k');
        await terminal.press('Escape');
        await terminal.getByText('Remembered file permissions').expect();
        await prefix(terminal, 'j');
        await terminal.press('Down');
        await terminal.press('Delete');
        await terminal.getByText('Permission revoked.').expect();
        await terminal.getByText('Sample resume.tex').expect({ not: true });
        await terminal.getByText('List names').expect();

        await restart();
        await terminal.getByText('No resumes yet').expect();
        await openPermissions(terminal);
        await terminal.getByText('List names').expect();
        await terminal.getByText('Sample resume.tex').expect({ not: true });

        const storePath = join(root, 'config/texo/file-permissions.json');
        const saved = JSON.parse(await readFile(storePath, 'utf8'));
        assert.deepEqual(saved.map(grant => grant.operation), ['list_directory']);
        await terminal.getByText('Revoke').click();
        await terminal.getByText('No remembered file permissions.').expect();

        await terminal.press('Escape');
        await terminal.getByText('Resume file permissions').expect();
        await terminal.press('Escape');
        await terminal.getByText('Ask Texo...').expect();
        await writeFile(storePath, '{broken');
        await openPermissions(terminal);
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

test('the permission picker highlights the current mode and saves only on Enter', async () => {
    await withTexo('permission-mode-picker', async ({ terminal, root, restart }) => {
        const config = join(root, 'config/texo/config.toml');
        const openModePicker = async () => {
            await prefix(terminal, 'j');
            await paste(terminal, '/permissions');
            await terminal.press('Enter');
            await terminal.getByText('Resume file permissions').expect();
        };

        await openModePicker();
        await terminal.getByText('Current: Ask for approval').expect();
        await terminal.getByText('Approve searches').expect();
        await terminal.getByText('Full resume file access').expect();
        await terminal.getByText('Workspace only').expect();
        await terminal.screenshot(join(ARTIFACTS, 'permission-mode-picker.png'));
        await terminal.press('Down');
        await terminal.getByText('Current: Ask for approval').expect();
        await terminal.press('Escape');
        await terminal.getByText('Ask Texo...').expect();
        await openModePicker();
        await terminal.getByText('Current: Ask for approval').expect();

        await terminal.press('Down', 'Enter');
        await terminal.getByText('Ask Texo...').expect();
        const saved = await readFile(config, 'utf8');
        assert.match(saved, /file_permission_mode = "approve_searches"/);
        await restart();
        await terminal.getByText('No resumes yet').expect();
        await openModePicker();
        await terminal.getByText('Current: Approve searches').expect();
    }, { env: { NO_COLOR: '' } });
});
