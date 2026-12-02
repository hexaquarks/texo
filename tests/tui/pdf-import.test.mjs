import assert from 'node:assert/strict';
import { mkdir, readFile, readdir, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import test from 'node:test';
import { ARTIFACTS, createResume, paste, prefix, replaceField, withTexo } from './helpers.mjs';

const fixture = name => readFile(new URL(`../fixtures/import-${name}.pdf`, import.meta.url));

for (const [name, extension, expectedText] of [
    ['single-column', 'pdf', 'Montréal'],
    ['two-column', 'PDF', 'Atlas Portal'],
]) {
    test(`completes and imports a ${name} .${extension} resume`, async () => {
        await withTexo(`pdf-import-${name}`, async ({ terminal, root, workspace }) => {
            const filename = `Avery Morgan.${extension}`;
            const source = join(root, filename);
            const original = await fixture(name);
            await writeFile(source, original);

            const existingPath = join(workspace, 'imported-resume', 'main.tex');
            let existingSource;
            if (name === 'single-column') {
                await createResume(terminal, 'Imported resume');
                existingSource = await readFile(existingPath);
            }
            const beforeImport = await readdir(workspace);

            await prefix(terminal, 'i');
            await paste(terminal, join(root, 'Avery'));
            await terminal.getByText(filename).expect();
            if (name === 'two-column') {
                await terminal.screenshot(join(ARTIFACTS, 'pdf-import-completion.png'));
            }

            await terminal.press('Tab');
            await terminal.press('Enter');
            await terminal.getByText('Choose the TeX entrypoint').expect();
            await terminal.getByText('main.tex').expect();
            assert.deepEqual(await readdir(workspace), beforeImport);

            if (name === 'two-column') {
                await terminal.screenshot(join(ARTIFACTS, 'pdf-import-review.png'));
            }

            await terminal.press('Enter');
            await terminal.getByText('Avery Morgan').expect();
            await terminal.getByText('PDF current').expect();
            await terminal.waitIdle();

            const projects = await readdir(workspace);
            const [project] = projects.filter(entry => !beforeImport.includes(entry));
            assert.equal(projects.length, beforeImport.length + 1);
            const result = join(workspace, project);
            const tex = await readFile(join(result, 'main.tex'), 'utf8');
            const manifest = await readFile(join(result, 'texo.toml'), 'utf8');
            const compiled = await readFile(join(result, 'main.pdf'));

            assert.match(tex, /\\documentclass/);
            assert.match(tex, /\\end\{document\}/);
            assert.ok(tex.includes(expectedText), tex);
            assert.ok(manifest.includes('main.tex'));
            assert.equal(compiled.subarray(0, 5).toString(), '%PDF-');
            assert.deepEqual(await readFile(source), original);
            assert.ok(!(await readdir(result)).includes(filename));

            if (name === 'single-column') {
                assert.deepEqual(await readFile(existingPath), existingSource);
                assert.ok(tex.includes(String.raw`25\%`), tex);
                assert.ok(tex.includes(String.raw`research \& reporting`), tex);
                assert.ok(tex.includes(String.raw`\$\textbackslash{}input\{private\}\$`), tex);
            }

            await terminal.screenshot(join(ARTIFACTS, `pdf-import-${name}.png`));
        }, { env: { NO_COLOR: '' } });
    });
}

test('PDF import reports invalid and image-only files without publishing a project', async () => {
    await withTexo('pdf-import-invalid', async ({ terminal, root, workspace }) => {
        const corrupt = join(root, 'corrupt.pdf');
        const imageOnly = join(root, 'scan.PDF');
        await writeFile(corrupt, '%PDF-1.7\ninvalid data');
        await writeFile(imageOnly, await fixture('image-only'));

        await prefix(terminal, 'i');
        await paste(terminal, corrupt);
        await terminal.press('Enter');
        await terminal.getByText('Could not read PDF').expect();

        await replaceField(terminal, imageOnly);
        await terminal.press('Enter');
        await terminal.getByText('Could not extract usable PDF text').expect();

        assert.equal(await readFile(corrupt, 'utf8'), '%PDF-1.7\ninvalid data');
        assert.deepEqual(await readFile(imageOnly), await fixture('image-only'));
        assert.deepEqual(await readdir(workspace), []);
    });
});

test('PDF import opens editable source even with an empty TeX cache', async () => {
    await withTexo('pdf-import-empty-cache', async ({ terminal, root, workspace }) => {
        const source = join(root, 'Avery Morgan.pdf');
        await writeFile(source, await fixture('single-column'));

        await prefix(terminal, 'i');
        await paste(terminal, source);
        await terminal.press('Enter');
        await terminal.getByText('Choose the TeX entrypoint').expect();
        assert.deepEqual(await readdir(workspace), []);

        await terminal.press('Escape');
        await terminal.getByText('Resume name').expect();
        assert.deepEqual(await readdir(workspace), []);

        await terminal.press('Enter');
        await terminal.getByText('Choose the TeX entrypoint').expect();
        await terminal.press('Enter');
        await terminal.getByText('PDF failed').expect();
        const latex = await readFile(join(workspace, 'imported-resume', 'main.tex'), 'utf8');
        assert.ok(latex.includes('Montréal'));
    }, {
        prepare: async root => {
            const cache = join(root, 'empty-tex-cache');
            await mkdir(cache);
            return { TECTONIC_CACHE_DIR: cache };
        },
    });
});
