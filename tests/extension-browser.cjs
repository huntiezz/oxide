'use strict';
/* global getComputedStyle */
// Optional real Chromium integration. Launch an isolated, temporary browser
// profile restricted to the fixture's approved loopback origin.
const assert = require('node:assert/strict');
const { test } = require('node:test');
const fs = require('node:fs');
const path = require('node:path');
const { chromium, firefox } = require(path.resolve(process.env.OXIDE_WEBVIEW_PLAYWRIGHT));

async function openPreview(t, fixture, request, engine = chromium) {
    const target = new URL(request.url);
    assert.equal(target.hostname, '127.0.0.1');
    assert.equal(target.protocol, 'http:');
    assert.ok(target.port && /^#[a-f0-9]{64}$/.test(target.hash));
    const browser = await engine.launch(
        engine === chromium
            ? { headless: true, chromiumSandbox: true, args: ['--disable-background-networking'] }
            : { headless: true }
    );
    t.after(async () => browser.close());
    const context = await browser.newContext({ viewport: { width: 960, height: 720 } });
    const blocked = [];
    await context.route('**/*', async route => {
        const url = new URL(route.request().url());
        if (url.origin === target.origin) return route.continue();
        blocked.push(url.protocol);
        return route.abort();
    });
    const page = await context.newPage();
    page.setDefaultTimeout(7500);
    const errors = [];
    page.on('pageerror', error => errors.push(error.message.slice(0, 240)));
    page.on('console', message => {
        if (message.type() === 'error') errors.push(message.text().slice(0, 240));
    });
    fixture.reply(request, true);
    try {
        await page.goto(target.href, { waitUntil: 'domcontentloaded' });
    } catch {
        throw new Error('The local preview did not open');
    }
    const frame = page.frameLocator('iframe');
    const check = async operation => {
        try {
            await operation();
            assert.ok(!new URL(page.url()).hash);
            assert.deepEqual(blocked, []);
            assert.deepEqual(errors, []);
        } catch (error) {
            const message = await frame
                .locator('body')
                .innerText({ timeout: 300 })
                .catch(() => '<no document>');
            const details = [error.message, message.slice(0, 200), JSON.stringify({ blocked }), ...errors]
                .join('\n')
                .replace(/[a-f0-9]{64}/g, '[redacted]');
            throw new Error(details);
        }
    };
    return { frame, page, check };
}

module.exports = createFixture => {
    test('browser webview executes local modules, retains state and routes real pointer and binary events', async t => {
        const f = createFixture(t);
        const dir = path.join(f.root, 'view');
        fs.mkdirSync(dir);
        fs.writeFileSync(path.join(dir, 'main.css'), '#run { color: rgb(41, 118, 170) }');
        fs.writeFileSync(
            path.join(dir, 'client.mjs'),
            [
                'const api=acquireVsCodeApi();',
                'let single=false;try{acquireVsCodeApi();}catch{single=true;}',
                'const button=document.querySelector("#run");',
                'button.textContent=api.getState()?.label||"Run";',
                'button.onclick=()=>{',
                '  api.setState({label:"Restored"});',
                '  api.postMessage({kind:"run",single,bytes:Uint8Array.of(1,2),buffer:Uint8Array.of(4,5).buffer});',
                '};',
                'addEventListener("message",e=>{',
                ' if (e.data.value instanceof Uint8Array) document.querySelector("#reply").textContent=Array.from(e.data.value).join(",");',
                '});',
                'api.postMessage({kind:"ready"});'
            ].join('\n')
        );
        f.extension(async (v, assert) => {
            assert.equal(v.window.activeColorTheme.kind, v.ColorThemeKind.Light);
            v.window.onDidChangeActiveColorTheme(changed => {
                assert.equal(changed.kind, v.ColorThemeKind.HighContrastLight);
                assert.equal(changed, v.window.activeColorTheme);
                v.window.showInformationMessage('Theme changed');
            });
            const root = v.Uri.joinPath(v.workspace.workspaceFolders[0].uri, 'view');
            const panel = v.window.createWebviewPanel('sample', 'Test client', 1, {
                enableScripts: true,
                enableCommandUris: ['sample.reload'],
                localResourceRoots: [root]
            });
            const w = panel.webview;
            const uri = w.asWebviewUri(root).toString();
            const render = title =>
                "<html><head><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; script-src 'nonce-sample'; style-src " +
                w.cspSource +
                '">' +
                '<link rel="stylesheet" href="' +
                uri +
                '/main.css"></head><body class="fixture">' +
                '<h1>' +
                title +
                '</h1><button id="run"></button><span id="reply"></span>' +
                '<a href="command:sample.reload">Reload</a><a href="https://example.invalid/docs">Guide</a><script type="module" nonce="sample" src="' +
                uri +
                '/client.mjs"></script></body></html>';
            v.commands.registerCommand('sample.reload', () => {
                panel.title = 'Updated';
                w.html = render('Replaced');
            });
            w.onDidReceiveMessage(async event => {
                if (event.kind === 'ready') return;
                assert.equal(event.single, true);
                assert.deepEqual(event.bytes, Uint8Array.of(1, 2));
                assert.deepEqual(new Uint8Array(event.buffer), Uint8Array.of(4, 5));
                await w.postMessage({ value: Uint8Array.of(9, 8, 7) });
            });
            panel.onDidDispose(() => v.window.showInformationMessage('Closed fixture'));
            w.html = render('First');
        });
        f.start(f.doc, ['webviewPreview', 'external', 'colorTheme'], {
            theme: { kind: 1, name: 'Light 2026', size: 15, colors: { 'editor-background': '#fafafa' } }
        });
        await f.take('ready');
        const { page, frame, check } = await openPreview(t, f, await f.take('preview'));
        await check(async () => {
            await frame.locator('body.fixture.vscode-light').waitFor();
            assert.equal(await frame.locator('body').getAttribute('data-vscode-theme-name'), 'Light 2026');
            await frame.getByRole('button', { name: 'Run' }).click();
            await frame.getByText('9,8,7').waitFor();
            assert.equal(
                await frame.locator('#run').evaluate(el => getComputedStyle(el).color),
                'rgb(41, 118, 170)'
            );
            const theme = {
                kind: 4,
                name: 'White " & Paper',
                size: 17,
                motion: false,
                colors: { 'editor-background': '#edf1e9' }
            };
            f.send({ op: 'colorTheme', theme });
            await f.take('message', e => e.text === 'Theme changed');
            await frame
                .locator('body.fixture.vscode-high-contrast-light.vscode-high-contrast.vscode-reduce-motion')
                .waitFor();
            assert.equal(await frame.locator('body').getAttribute('data-vscode-theme-id'), theme.name);
            assert.equal(
                await frame.locator('body').evaluate(el => getComputedStyle(el).backgroundColor),
                'rgb(237, 241, 233)'
            );
            assert.equal(
                await frame
                    .locator('body')
                    .evaluate(el => getComputedStyle(el).getPropertyValue('--vscode-editor-font-size')),
                '17px'
            );
            // No reload and no synthetic message delivered to extension listeners.
            assert.equal(await frame.locator('#reply').textContent(), '9,8,7');
            await frame.getByRole('link', { name: 'Guide' }).click();
            const link = await f.take('external');
            assert.equal(link.url, 'https://example.invalid/docs');
            assert.equal(link.extension, 'fixture.check');
            f.reply(link, false);
            await frame.getByRole('link', { name: 'Reload' }).click();
            await frame.getByText('Replaced').waitFor();
            await frame.getByRole('button', { name: 'Restored' }).waitFor();
            assert.equal(await page.title(), 'Updated');
        });
        await page.close();
        await f.take('message', e => e.text === 'Closed fixture');
    });
};

function samplePdf(font) {
    const payload = font.toString('hex') + '>';
    const stream = 'BT /F1 18 Tf 48 200 Td (Oxide browser preview) Tj ET\n';
    const objects = [
        '<< /Type /Catalog /Pages 2 0 R >>',
        '<< /Type /Pages /Kids [3 0 R] /Count 1 >>',
        '<< /Type /Page /Parent 2 0 R /MediaBox [0 0 360 260] /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>',
        '<< /Length ' + stream.length + ' >>\nstream\n' + stream + 'endstream',
        '<< /Type /Font /Subtype /TrueType /BaseFont /LiberationSans /Encoding /WinAnsiEncoding /FirstChar 32 /LastChar 126 /Widths [' +
            Array(95).fill(540).join(' ') +
            '] /FontDescriptor 6 0 R >>',
        '<< /Type /FontDescriptor /FontName /LiberationSans /Flags 32 /FontBBox [-540 -303 1301 980] /ItalicAngle 0 /Ascent 905 /Descent -212 /CapHeight 688 /StemV 80 /FontFile2 7 0 R >>',
        '<< /Length ' +
            payload.length +
            ' /Length1 ' +
            font.length +
            ' /Filter /ASCIIHexDecode >>\nstream\n' +
            payload +
            '\nendstream'
    ];
    let data = '%PDF-1.6\n';
    let index = 'xref\n0 ' + (objects.length + 1) + '\n0000000000 65535 f \n';
    for (const [i, item] of objects.entries()) {
        index += String(data.length).padStart(10, '0') + ' 00000 n \n';
        data += i + 1 + ' 0 obj\n' + item + '\nendobj\n';
    }
    return (
        data +
        index +
        'trailer\n<< /Size ' +
        (objects.length + 1) +
        ' /Root 1 0 R >>\nstartxref\n' +
        data.length +
        '\n%%EOF\n'
    );
}

module.exports.pdf = (createFixture, install, features) => {
    test('browser webview renders a real PDF using upstream PDF Preview and interactive zoom', async t => {
        const f = createFixture(t);
        const extension = install(f, 'pdf-preview');
        const src = path.join(process.env.OXIDE_OSS_SOURCE, 'extensions', 'pdf-preview');
        const dest = path.join(extension, 'preview-out');
        const esbuild = require(path.resolve(process.env.OXIDE_WEBVIEW_ESBUILD));
        esbuild.buildSync({
            entryPoints: [path.join(src, 'preview-src', 'index.ts')],
            outfile: path.join(dest, 'index.js'),
            bundle: true,
            format: 'esm',
            target: 'es2024',
            external: ['*.gif', '*.svg', '*.png']
        });
        const pdfjs = path.dirname(require.resolve('pdfjs-dist/package.json', { paths: [src] }));
        fs.mkdirSync(path.join(dest, 'pdfjs'));
        fs.copyFileSync(
            path.join(pdfjs, 'build', 'pdf.worker.min.mjs'),
            path.join(dest, 'pdfjs', 'pdf.worker.min.mjs')
        );
        fs.mkdirSync(path.join(dest, 'images'));
        fs.copyFileSync(
            path.join(pdfjs, 'web', 'images', 'loading-icon.gif'),
            path.join(dest, 'images', 'loading-icon.gif')
        );
        const data = samplePdf(fs.readFileSync(path.join(pdfjs, 'standard_fonts', 'LiberationSans-Regular.ttf'))),
            file = path.join(f.root, 'example.pdf');
        fs.writeFileSync(file, data);
        f.start({ ...f.doc, path: file, language: 'plaintext', text: data }, [...features, 'webviewPreview']);
        await f.take('ready');
        f.send({ op: 'command', id: 'oxide.customEditor.vscode.pdfPreview' });
        const request = await f.take('preview');
        assert.equal(request.extension, 'vscode.pdf-preview');
        // See web-platform-tests/wpt#64316. Use a browser that supports blob-backed
        // module workers in sandboxed frames without granting same-origin access.
        const { frame, check } = await openPreview(t, f, request, firefox);
        await check(async () => {
            await frame.locator('.page[data-page-number="1"] canvas').first().waitFor();
            await frame.getByText('Oxide browser preview').first().waitFor();
            const zoom = frame.locator('#zoomSelect option').first();
            const before = await zoom.textContent();
            await frame.locator('#zoomIn').click();

            assert.notEqual(await zoom.textContent(), before);
        });
    });
};

module.exports.markdown = (createFixture, features) => {
    test('browser webview activates Code OSS Markdown Language Features and renders an edited document', async t => {
        const f = createFixture(t);
        const src = path.join(process.env.OXIDE_OSS_SOURCE, 'extensions', 'markdown-language-features');
        const dir = path.join(f.root, 'upstream', 'markdown-language-features');
        fs.mkdirSync(dir, { recursive: true });
        const manifest = JSON.parse(fs.readFileSync(path.join(src, 'package.json'), 'utf8'));
        assert.equal(manifest.publisher, 'vscode');
        // Use the extension's built-in null reporter. No account or SDK key is
        // present in the throwaway package or copied into the workbench.
        delete manifest.aiKey;
        manifest.main = './dist/extension';
        fs.writeFileSync(path.join(dir, 'package.json'), JSON.stringify(manifest));
        fs.copyFileSync(path.join(src, 'package.nls.json'), path.join(dir, 'package.nls.json'));
        const esbuild = require(path.resolve(process.env.OXIDE_WEBVIEW_ESBUILD));
        esbuild.buildSync({
            entryPoints: [path.join(src, 'src', 'extension.ts')],
            outfile: path.join(dir, 'dist', 'extension.js'),
            bundle: true,
            external: ['vscode', 'vscode-markdown-languageserver'],
            platform: 'node',
            target: 'node22',
            logLevel: 'silent'
        });
        const server = require.resolve('vscode-markdown-languageserver/dist/node/workerMain', { paths: [src] });
        fs.copyFileSync(server, path.join(dir, 'dist', 'serverWorkerMain.js'));
        fs.cpSync(path.join(src, 'media'), path.join(dir, 'media'), { recursive: true });
        esbuild.buildSync({
            entryPoints: ['index', 'pre'].map(name => path.join(src, 'preview-src', name + '.ts')),
            outdir: path.join(dir, 'media'),
            bundle: true,
            format: 'iife',
            target: 'es2023',
            logLevel: 'silent'
        });
        f.addPackage(dir, 'vscode.markdown-language-features');
        const text = '# Oxide Markdown\n\nA sentence with **strong emphasis**.\n';
        const file = path.join(f.root, 'guide.md');
        fs.writeFileSync(file, text);
        const doc = { ...f.doc, path: file, language: 'markdown', anchor: 0, head: 0, text };
        f.start(doc, [...features, 'webviewPreview', 'windowState', 'output', 'colorTheme', 'quickInput']);
        await f.take('ready');
        f.send({ op: 'command', id: 'markdown.showPreviewToSide' });
        const request = await f.take('preview');
        assert.equal(request.extension, 'vscode.markdown-language-features');
        const { frame, check } = await openPreview(t, f, request);
        await check(async () => {
            await frame.getByRole('heading', { name: 'Oxide Markdown' }).waitFor();
            assert.equal(await frame.locator('strong').first().textContent(), 'strong emphasis');
            f.send({
                op: 'sync',
                document: {
                    ...doc,
                    version: doc.version + 1,
                    text: text.replace('Oxide Markdown', 'Edited heading')
                }
            });
            await frame.getByRole('heading', { name: 'Edited heading' }).waitFor();
        });
    });
};
