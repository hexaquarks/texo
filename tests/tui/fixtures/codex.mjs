#!/usr/bin/env node
// Script only the provider boundary; Texo still runs its real tools and compiler.
import assert from 'node:assert/strict';
import { access, realpath, writeFile } from 'node:fs/promises';
import { dirname, join } from 'node:path';
import { setTimeout } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';

const WAIT_TIMEOUT_MS = 20_000;
const POLL_INTERVAL_MS = 20;
const SEARCH_FILES = /^Find fixture resumes \((deny|once|remember|repeat|revoked)\)$/;
const IMPORT_FILE = 'Import the selected fixture resume';
const IMPORT_PDF = /^Import Avery Morgan PDF from Downloads \((deny|allow)\)$/;
const MARKDOWN_PROMPT = '**markdown**';
const SCENARIOS = new Set([
    'create then disconnect', 'create and ask', 'Alder City', IMPORT_FILE,
    'first', 'refine', 'repair', 'advice', 'hold', 'fail', 'copy', 'bootstrap', 'broken-create', MARKDOWN_PROMPT,
]);
const FIRST_RESUME = '\\documentclass{article}\n\\begin{document}\nMy first shared resume.\n\\end{document}\n';
const MARKDOWN_REPLY = [
    '## License check',
    '',
    '**MIT** is a *permissive* license.',
    '',
    '- Read the [Open Source Initiative license text](https://opensource.org/license/mit).',
    '- Keep a copy of `LICENSE`.',
    '',
    '```text',
    '  Copyright 2026 Example Authors',
    '  SPDX-License-Identifier: MIT',
    '```',
].join('\n');
const controls = dirname(fileURLToPath(import.meta.url));

async function readRequest() {
    process.stdin.setEncoding('utf8');
    let input = '';
    for await (const chunk of process.stdin) {
        input += chunk;
    }

    const objects = input
        .split('\n')
        .filter(line => line.startsWith('{'))
        .map(line => JSON.parse(line));
    const context = objects.find(object => 'current_tex' in object);
    const protocol = objects.find(object => 'tool_history' in object);
    assert.ok(context && protocol, 'Expected Texo context and tool history');

    const prompt = context.conversation.findLast(message => message.role === 'user')?.content;
    assert.ok(SCENARIOS.has(prompt) || SEARCH_FILES.test(prompt) || IMPORT_PDF.test(prompt), `Unknown scripted scenario: ${prompt}`);
    await writeFile(join(controls, 'context.json'), JSON.stringify(context));
    return { prompt, history: protocol.tool_history, tools: protocol.tools };
}

async function holdReply() {
    await writeFile(join(controls, 'started'), '');
    const deadline = Date.now() + WAIT_TIMEOUT_MS;

    while (Date.now() < deadline) {
        try {
            await access(join(controls, 'release'));
            return;
        } catch (error) {
            if (error.code !== 'ENOENT') {
                throw error;
            }
        }
        await setTimeout(POLL_INTERVAL_MS);
    }
    throw new Error('Test did not release the held reply');
}

function editAndCompile(content, identifier) {
    const source = `\\documentclass{article}\n\\begin{document}\n${content}\n\\end{document}\n`;
    return [
        {
            id: `${identifier}-edit`,
            name: 'propose_edit',
            arguments_json: JSON.stringify({ tex: source }),
        },
        {
            id: `${identifier}-build`,
            name: 'compile_resume',
            arguments_json: '{}',
        },
    ];
}

function copyAndEdit(history) {
    if (history.length === 0) {
        return [
            {
                id: 'save-copy',
                name: 'create_resume',
                arguments_json: JSON.stringify({
                    name: 'Assistant copy',
                    source_document_id: 'current',
                    tex: null,
                }),
            },
        ];
    }

    const [copy] = history[0].results;
    assert.equal(copy.is_error, false, JSON.stringify(copy.output));
    assert.equal(copy.output.saved, true);

    if (history.length === 1) {
        return editAndCompile('Draft after copying', 'after-copy');
    }

    return [];
}

function createFirstResume(history, tools) {
    assert.ok(tools.some(tool => tool.name === 'create_resume'));
    assert.ok(!tools.some(tool => tool.name === 'propose_edit'));

    if (history.length === 0) {
        return [
            {
                id: 'list-workspace',
                name: 'list_resumes',
                arguments_json: '{}',
            },
        ];
    }

    if (history.length === 1) {
        const [list] = history[0].results;
        assert.equal(list.is_error, false);
        assert.deepEqual(list.output.documents, []);
        return [
            {
                id: 'create-first',
                name: 'create_resume',
                arguments_json: JSON.stringify({
                    name: 'First shared resume',
                    source_document_id: null,
                    tex: FIRST_RESUME,
                }),
            },
        ];
    }

    if (history.length === 2) {
        const [creation] = history[1].results;
        assert.equal(creation.is_error, false);
        assert.equal(creation.output.saved, true);
        return [
            {
                id: 'read-created',
                name: 'read_resume',
                arguments_json: JSON.stringify({ document_id: creation.output.created.id }),
            },
        ];
    }

    const [read] = history[2].results;
    assert.equal(read.is_error, false);
    assert.equal(read.output.tex, FIRST_RESUME);
    return [];
}

async function externalFileTurn(prompt, history, tools) {
    const search = SEARCH_FILES.exec(prompt);
    const tool = search ? 'search_resume_files' : 'import_resume_file';
    assert.ok(tools.some(definition => definition.name === tool));

    if (history.length === 0) {
        const directory = await realpath(join(controls, '..', 'external-resumes'));
        const args = search
            ? { directory, name_contains: '' }
            : { path: join(directory, 'selected.tex'), name: 'Imported fixture' };
        return {
            reply: '',
            calls: [{ id: 'external-file', name: tool, arguments_json: JSON.stringify(args) }],
        };
    }

    const [result] = history[0].results;
    if (result.is_error) {
        assert.match(result.output, /denied/);
        return { reply: `Fixture file permission denied (${search?.[1] ?? 'import'}).`, calls: [] };
    }

    if (search) {
        assert.deepEqual(result.output.matches.map(file => file.name), ['selected.tex']);
        assert.ok(result.output.matches[0].size_bytes > 0);
        return { reply: `Fixture found one TeX file (${search[1]}).`, calls: [] };
    }

    assert.equal(result.output.saved, true);
    assert.equal(result.output.preview_on_completion, true);
    assert.equal(result.output.tex, undefined);
    return { reply: 'Fixture imported one TeX file.', calls: [] };
}

function pdfImportTurn(prompt, history, tools) {
    const call = (name, args) => ({
        reply: '',
        calls: [{ id: name, name, arguments_json: JSON.stringify(args) }],
    });

    if (history.length === 0) {
        for (const name of ['search_resume_files', 'import_resume_file']) {
            assert.match(tools.find(tool => tool.name === name).description, /\.pdf/);
        }
        return call('search_resume_files', { directory: '~/Downloads', name_contains: 'Avery Morgan' });
    }

    const [search] = history[0].results;
    assert.equal(search.is_error, false, JSON.stringify(search.output));
    assert.deepEqual(search.output.matches.map(file => file.name), ['Avery Morgan.PDF']);

    if (history.length === 1) {
        const path = join(search.output.directory, search.output.matches[0].name);
        return call('import_resume_file', { path, name: 'Avery Morgan' });
    }

    const [imported] = history[1].results;
    if (IMPORT_PDF.exec(prompt)[1] === 'deny') {
        assert.equal(imported.is_error, true);
        assert.match(imported.output, /denied/);
        return { reply: 'Fixture PDF import denied.', calls: [] };
    }

    assert.equal(imported.is_error, false);
    assert.equal(imported.output.saved, true);
    assert.equal(imported.output.preview_on_completion, true);
    assert.equal(imported.output.tex, undefined);

    if (history.length === 2) {
        return call('read_resume', { document_id: imported.output.created.id });
    }

    const [read] = history[2].results;
    assert.equal(read.is_error, true);
    assert.match(read.output, /next chat request/);
    return { reply: 'Fixture imported Avery Morgan PDF.', calls: [] };
}

async function respond() {
    const args = process.argv.slice(2);
    if (args.length === 2 && args[0] === 'login' && args[1] === 'status') {
        return;
    }

    const { prompt, history, tools } = await readRequest();
    if (prompt === 'fail') {
        process.exitCode = 1;
        return;
    }
    if (prompt === 'hold' && history.length === 0) {
        await holdReply();
    }

    let calls = [];
    let reply = prompt === MARKDOWN_PROMPT ? MARKDOWN_REPLY : `Fixture completed ${prompt}`;
    const isAdvice = ['advice', MARKDOWN_PROMPT, 'Alder City'].includes(prompt);
    if (IMPORT_PDF.test(prompt)) {
        ({ reply, calls } = pdfImportTurn(prompt, history, tools));
    } else if (SEARCH_FILES.test(prompt) || prompt === IMPORT_FILE) {
        ({ reply, calls } = await externalFileTurn(prompt, history, tools));
    } else if (prompt === 'copy') {
        calls = copyAndEdit(history);
    } else if (prompt === 'broken-create' && history.length === 0) {
        calls = [{
            id: 'broken-resume',
            name: 'create_resume',
            arguments_json: JSON.stringify({
                name: 'Broken resume',
                tex: FIRST_RESUME.replace('My first shared resume.', '\\unknownResumeCommand'),
                source_document_id: null,
            }),
        }];
    } else if (['bootstrap', 'create then disconnect', 'create and ask'].includes(prompt)) {
        calls = createFirstResume(history, tools);

        if (calls.length === 0 && prompt === 'create then disconnect') {
            process.exitCode = 1;
            return;
        }

        if (calls.length === 0 && prompt === 'create and ask') {
            calls.push({
                id: 'ask-location',
                name: 'ask_user',
                arguments_json: JSON.stringify({ question: 'Which city should appear on the resume?' }),
            });
        }
    } else if (!isAdvice && history.length === 0) {
        let content = 'First draft';
        if (prompt === 'refine') {
            content = 'Refined draft';
        } else if (prompt === 'repair') {
            content = '\\undefinedTestCommand';
        }
        calls = editAndCompile(content, 'initial');
    } else if (prompt === 'repair' && history.length === 1) {
        calls = editAndCompile('Repaired draft', 'repair');
    }

    const outputFlag = args.indexOf('-o');
    assert.ok(outputFlag >= 0 && args[outputFlag + 1], 'Expected a Codex output file');
    const response = { reply, proposed_tex: null, tool_calls: calls };
    await writeFile(args[outputFlag + 1], JSON.stringify(response));
}

await respond();
