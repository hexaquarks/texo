import assert from 'node:assert/strict';
import { mkdir, readFile, readdir, writeFile } from 'node:fs/promises';
import { dirname, join } from 'node:path';
import test from 'node:test';
import {
    ARTIFACTS, RESUME, createResume, documentPath, paste, prefix, replaceField, withTexo,
} from './helpers.mjs';

test('Tab and Enter traverse successive import menus, including a single child', async () => {
    await withTexo('path-import-traversal', async ({ terminal, root, workspace }) => {
        const archive = join(root, 'Team Alpha', 'Archive');
        await mkdir(archive, { recursive: true });
        await mkdir(join(root, 'Team Beta'));
        await writeFile(join(archive, 'Final resume.tex'), RESUME);
        await writeFile(join(archive, 'Notes.txt'), 'unrelated');

        await prefix(terminal, 'i');
        await paste(terminal, join(root, 'Team'));
        await terminal.press('Enter');
        await terminal.getByText('Choose an existing TeX file, PDF file, or project folder').expect();
        await terminal.press('Tab');
        await terminal.getByText('› Team Alpha/').expect();
        await terminal.press('Enter', 'Tab');
        await terminal.getByText('› Archive/').expect();
        await terminal.press('Enter', 'Tab');
        await terminal.getByText('› Final resume.tex').expect();
        await terminal.getByText('Notes.txt').expect({ not: true });
        await terminal.press('Enter');
        await terminal.getByText('Archive/Final resume.tex').expect();

        await terminal.press('Tab');
        await replaceField(terminal, 'Selected resume');
        await terminal.press('Enter');
        await terminal.getByText('Choose the TeX entrypoint').expect();
        await terminal.press('Enter');
        await terminal.getByText('PDF current').expect();
        const [project] = await readdir(workspace);
        assert.equal(await readFile(join(workspace, project, 'Final resume.tex'), 'utf8'), RESUME);
    });
});

test('export can leave a populated folder after browsing or completing a unique prefix', async () => {
    await withTexo('path-export-focus', async ({ terminal, workspace }) => {
        await createResume(terminal, 'Sample');
        const project = dirname(await documentPath(workspace));
        for (const month of ['January', 'July', 'June', 'September']) {
            await mkdir(join(project, 'Draft A', month), { recursive: true });
        }
        await mkdir(join(project, 'Draft B'));

        await prefix(terminal, 'e');
        await terminal.press('Shift+Tab');
        await replaceField(terminal, './Dra');
        await terminal.press('Enter');
        await terminal.getByText('The destination directory does not exist').expect();
        await terminal.press('Tab', 'Enter', 'Tab');
        await terminal.getByText('› January/').expect();
        await terminal.screenshot(join(ARTIFACTS, 'path-export-traversal.png'));
        await terminal.press('Escape');
        await terminal.getByText('January/').expect({ not: true });
        await terminal.press('Tab');
        await replaceField(terminal, 'chosen.pdf');

        await terminal.press('Shift+Tab');
        await terminal.getByText('January/').expect();
        await replaceField(terminal, './Draft A/Ja');
        await terminal.press('Tab');
        await terminal.getByText('./Draft A/January/').expect();
        const destination = join(project, 'Draft A', 'January', 'chosen.pdf');
        await writeFile(destination, 'previous export');
        await terminal.press('Tab', 'Enter');
        await terminal.getByText('Replace PDF').expect();
        assert.equal(await readFile(destination, 'utf8'), 'previous export');
        await terminal.press('Enter');
        await terminal.getByText('Replace PDF').expect({ not: true });
        const pdf = await readFile(destination);
        assert.equal(pdf.subarray(0, 5).toString(), '%PDF-');
    }, { env: { NO_COLOR: '' } });
});

test('workspace choices support clicks, scrolling, hidden names and explicit confirmation', async () => {
    await withTexo('path-settings-browse', async ({ terminal, root }) => {
        const team = join(root, 'Team resumes');
        await mkdir(join(root, 'Teamwork'));
        for (const name of ['Design', 'Education', 'Finance', 'Health', 'Research', '.private']) {
            await mkdir(join(team, name), { recursive: true });
        }
        await writeFile(join(team, 'Notes.tex'), RESUME);

        await prefix(terminal, 's');
        await terminal.getByText('Change…').click();
        await replaceField(terminal, join(root, 'Team '));
        await terminal.getByText('Team resumes/').expect();
        await terminal.getByText('Teamwork/').expect({ not: true });
        await terminal.press('Enter');
        await terminal.getByText('Choose an existing folder').expect();
        await terminal.getByText('Team resumes/').click();
        await terminal.getByText('Health/').expect();
        await terminal.getByText('Research/').expect({ not: true });
        await terminal.getByText('.private/').expect({ not: true });
        await terminal.getByText('Notes.tex').expect({ not: true });
        await terminal.press('Tab');
        await terminal.getByText('› Design/').expect();
        await terminal.press('Up');
        await terminal.getByText('› Research/').expect();
        await terminal.getByText('Design/').expect({ not: true });
        await terminal.getByText('› Research/').click();
        await terminal.getByText('Team resumes/Research/').expect();

        await replaceField(terminal, team + '/.');
        await terminal.getByText('.private/').click();
        await terminal.getByText('Team resumes/.private/').expect();
        await terminal.press('Enter');
        await terminal.getByText('Switch workspace').expect();
        const config = join(root, 'config/texo/config.toml');
        await terminal.press('Tab', 'Enter');
        await terminal.getByText('Switch resume folder').expect({ not: true });
        assert.ok((await readFile(config, 'utf8')).includes(join(team, '.private')));
    });
});

test('clicking the focused path and resizing preserve available choices', async () => {
    await withTexo('path-menu-visibility', async ({ terminal, root }) => {
        for (const name of ['First', 'Second']) {
            await mkdir(join(root, 'Menus', name), { recursive: true });
        }
        await writeFile(join(root, 'Menus', 'root.tex'), RESUME);
        await prefix(terminal, 'i');
        await paste(terminal, join(root, 'Menus') + '/');
        await terminal.getByText('First/').expect();
        await terminal.getByText('Menus/').click();
        await terminal.getByText('Second/').expect();
        await terminal.press('Down');
        await terminal.getByText('› First/').expect();

        await terminal.resize(40, 8);
        await terminal.getByText('First/').expect({ not: true });
        await terminal.resize(78, 24);
        await terminal.getByText('First/').expect();
        await terminal.getByText('› First/').expect({ not: true });
        await terminal.press('Down');
        await terminal.getByText('› First/').expect();
        await terminal.resize(40, 8);
        await terminal.press('Enter');
        await terminal.resize(78, 24);
        await terminal.getByText('Choose the TeX entrypoint').expect();
        await terminal.getByText('root.tex').expect();
    });
});

test('edits and refocusing recover from a missing prefix and preserve home-relative paths', async () => {
    await withTexo('path-home-and-edits', async ({ terminal, root }) => {
        const sources = join(root, 'Projects');
        await mkdir(sources);
        await writeFile(join(sources, '.private draft.tex'), RESUME);
        await writeFile(join(sources, 'Public.tex'), RESUME);

        await prefix(terminal, 'i');
        await paste(terminal, '~/Proj');
        await terminal.getByText('Projects/').expect();
        await terminal.press('Tab');
        await terminal.getByText('~/Projects/').expect();
        await terminal.getByText('Public.tex').expect();
        await terminal.getByText('.private draft.tex').expect({ not: true });

        await terminal.write('missing');
        await terminal.getByText('Public.tex').expect({ not: true });
        await terminal.press('Tab');
        await replaceField(terminal, 'Private resume');
        await terminal.press('Shift+Tab');
        await replaceField(terminal, '~/Projects/../Projects/');
        await terminal.getByText('Public.tex').expect();
        await writeFile(join(sources, 'Updated.tex'), RESUME);
        await terminal.press('Backspace');
        await terminal.write('/');
        await terminal.getByText('Updated.tex').expect();
        await terminal.press('Down');
        await terminal.write('.');
        await terminal.getByText('.private draft.tex').expect();
        await terminal.getByText('Public.tex').expect({ not: true });

        await terminal.press('Home', 'Tab');
        await terminal.getByText('~/Projects/../Projects/.private draft.tex').expect();
        await terminal.press('Enter');
        await terminal.getByText('Choose the TeX entrypoint').expect();
        await terminal.getByText('› .private draft.tex').expect();
        await terminal.press('Escape');
        await terminal.getByText('Private resume').expect();
    }, { prepare: root => ({ HOME: root }) });
});
