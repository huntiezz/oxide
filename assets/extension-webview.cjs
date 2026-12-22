// Optional browser previews for a native host with no embedded HTML renderer.
// One IPv4 loopback server and one independent capability per approved panel.
// The browser shell owns the control channel. Extension HTML only runs in a
// separate sandboxed iframe and never receives the shell's session token.
'use strict';
const fs = require('node:fs');
const http = require('node:http');
const path = require('node:path');
const { randomBytes } = require('node:crypto');
const { Uri } = require('./extension-types.cjs');
const secret = () => randomBytes(32).toString('hex');
const jsonInScript = value => JSON.stringify(value ?? null).replace(/</g, '\\u003c');
const sizeLimit = 8 * 1024 * 1024;
const mediaTypes = {
    js: 'text/javascript',
    mjs: 'text/javascript',
    css: 'text/css',
    json: 'application/json',
    wasm: 'application/wasm',
    png: 'image/png',
    jpg: 'image/jpeg',
    jpeg: 'image/jpeg',
    webp: 'image/webp',
    svg: 'image/svg+xml',
    gif: 'image/gif',
    avif: 'image/avif',
    ico: 'image/x-icon',
    mp4: 'video/mp4',
    mp3: 'audio/mpeg',
    ogg: 'audio/ogg',
    woff: 'font/woff',
    woff2: 'font/woff2',
    ttf: 'font/ttf',
    otf: 'font/otf',
    map: 'application/json',
    txt: 'text/plain'
};
const within = (base, file) => {
    const rel = path.relative(base, file);
    return !path.isAbsolute(rel) && rel !== '..' && !rel.startsWith('..' + path.sep);
};
function encode(key, value) {
    if (Buffer.isBuffer(this[key])) return { __oxideUint8: this[key].toString('base64') };
    if (value instanceof Uint8Array) return { __oxideUint8: Buffer.from(value).toString('base64') };
    if (value instanceof ArrayBuffer) return { __oxideBuffer: Buffer.from(value).toString('base64') };
    return value;
}
const decode = (_, value) => {
    if (value && typeof value.__oxideUint8 === 'string')
        return new Uint8Array(Buffer.from(value.__oxideUint8, 'base64'));
    if (value && typeof value.__oxideBuffer === 'string')
        return new Uint8Array(Buffer.from(value.__oxideBuffer, 'base64')).buffer;
    return value;
};

// Serialized into the outer page. The fragment is stripped from history
// before the first request and the token is never included in an HTTP URL.
async function browserShell() {
    const token = location.hash.slice(1);
    history.replaceState(null, '', '/');
    const frame = document.querySelector('iframe');
    const headers = { Authorization: 'Bearer ' + token };
    const transmit = body =>
        fetch('/message', {
            method: 'POST',
            headers,
            body: JSON.stringify(body, (_, value) => {
                if (!(value instanceof Uint8Array) && !(value instanceof ArrayBuffer)) return value;
                const bytes = new Uint8Array(value);
                let text = '';
                for (let i = 0; i < bytes.length; i += 4096)
                    text += String.fromCharCode(...bytes.slice(i, i + 4096));
                return value instanceof ArrayBuffer ? { __oxideBuffer: btoa(text) } : { __oxideUint8: btoa(text) };
            })
        }).catch(() => {});
    // State and message events from one interaction must reach the host
    // in order even when the first body takes longer to upload.
    let pending = Promise.resolve(),
        backlog = 0;
    const send = body => {
        if (backlog >= 256) return;
        backlog++;
        pending = pending
            .then(() => transmit(body))
            .catch(() => {})
            .finally(() => {
                backlog--;
            });
    };
    const decode = (_, value) => {
        if (value && typeof value.__oxideUint8 === 'string')
            return Uint8Array.from(atob(value.__oxideUint8), c => c.charCodeAt(0));
        if (value && typeof value.__oxideBuffer === 'string')
            return Uint8Array.from(atob(value.__oxideBuffer), c => c.charCodeAt(0)).buffer;
        return value;
    };
    addEventListener('pagehide', () =>
        fetch('/close', { headers, method: 'POST', keepalive: true }).catch(() => {})
    );
    addEventListener('message', event => {
        if (event.source !== frame.contentWindow || event.origin !== 'null') return;
        const packet = event.data;
        if (packet && ['message', 'state', 'link'].includes(packet.kind)) send(packet);
    });
    // Clicking the iframe moves focus off the shell window, but the
    // document remains active. Distinguish that from leaving the preview.
    const focus = () =>
        setTimeout(() => send({ kind: 'focus', value: document.hasFocus() && !document.hidden }), 0);
    addEventListener('focus', focus);
    addEventListener('blur', focus);
    document.addEventListener('visibilitychange', focus);
    let loaded = false;
    const queue = [];
    frame.addEventListener('load', () => {
        if (!frame.hasAttribute('src')) return;
        loaded = true;
        while (queue.length) frame.contentWindow.postMessage(queue.shift(), '*');
    });
    function update(event) {
        if (event.op === 'load') {
            document.title = event.title;
            loaded = false;
            frame.setAttribute('sandbox', event.scripts ? 'allow-scripts' : '');
            frame.src = event.src;
        } else if (event.op === 'title') document.title = event.title;
        else if (event.op === 'message') {
            if (loaded) frame.contentWindow.postMessage(event.value, '*');
            else queue.push(event.value);
        }
    }
    try {
        let response;
        for (let i = 0; i < 100; i++) {
            response = await fetch('/events', { headers });
            if (response.status !== 425) break;
            await new Promise(resolve => setTimeout(resolve, 80));
        }
        if (!response.ok) throw new Error();
        const reader = response.body.getReader(),
            decoder = new TextDecoder();
        let data = '';
        for (;;) {
            const { done, value } = await reader.read();
            if (done) break;
            data += decoder.decode(value, { stream: true });
            const lines = data.split('\n');
            data = lines.pop();
            for (const line of lines) if (line) update(JSON.parse(line, decode));
        }
    } finally {
        document.body.textContent = 'This Oxide preview is closed.';
    }
}

// Serialized into the iframe before extension code. A single acquisition
// mirrors the webview API's default one-time access semantics.
function webviewApi(initialState, themeKey, initialTheme) {
    const classes = [
        'vscode-light',
        'vscode-dark',
        'vscode-high-contrast',
        'vscode-high-contrast-light',
        'vscode-reduce-motion'
    ];
    let current = initialTheme;
    function applyTheme(theme) {
        const body = document.body;
        if (!body) return;
        const root = document.documentElement;
        for (const key of Object.keys(current.variables)) {
            if (!(key in theme.variables)) root.style.removeProperty(key);
        }
        for (const [key, value] of Object.entries(theme.variables)) root.style.setProperty(key, value);
        root.style.colorScheme = theme.scheme;
        body.classList.remove(...classes);
        body.classList.add(...theme.classes);
        body.dataset.vscodeThemeKind = theme.classes[0];
        body.dataset.vscodeThemeId = theme.name;
        body.dataset.vscodeThemeName = theme.name;
        current = theme;
    }
    document.addEventListener('DOMContentLoaded', () => applyTheme(current), { once: true });
    addEventListener(
        'message',
        event => {
            if (event.source !== parent || event.data?.__oxideColorTheme !== themeKey) return;
            event.stopImmediatePropagation();
            applyTheme(event.data.theme);
        },
        true
    );
    let acquired = false,
        state = initialState;
    const post = (kind, value) => parent.postMessage({ kind, value }, '*');
    Object.defineProperty(globalThis, 'acquireVsCodeApi', {
        value: () => {
            if (acquired) throw new Error('The VS Code API has already been acquired');
            acquired = true;
            return Object.freeze({
                postMessage: value => post('message', value),
                setState(value) {
                    state = value;
                    post('state', state);
                    return state;
                },
                getState: () => state
            });
        }
    });
    document.addEventListener(
        'click',
        event => {
            const anchor = event.target.closest?.('a[href]');
            if (!anchor || anchor.getAttribute('href').startsWith('#')) return;
            event.preventDefault();
            if (anchor.protocol === 'command:' || (event.isTrusted && anchor.protocol === 'https:'))
                post('link', anchor.href);
        },
        true
    );
}
function shellPage(nonce) {
    return (
        '<!doctype html><meta charset="utf-8"><title>Oxide Preview</title><link rel="icon" href="data:,">' +
        '<style nonce="' +
        nonce +
        '">body{margin:0;color:#ddd;background:#121314;font:13px system-ui}' +
        'iframe{display:block;width:100%;height:100vh;border:0}</style>' +
        '<iframe title="Extension content" sandbox referrerpolicy="no-referrer"></iframe>' +
        '<script nonce="' +
        nonce +
        '">(' +
        browserShell.toString() +
        ')().catch(()=>{});</script>'
    );
}
function themeStyle(input = {}) {
    const kind = [1, 2, 3, 4].includes(input.kind) ? input.kind : 2;
    const dark = kind === 2 || kind === 3;
    const classes = [
        ['', 'vscode-light', 'vscode-dark', 'vscode-high-contrast', 'vscode-high-contrast-light'][kind]
    ];
    if (kind === 4) classes.push('vscode-high-contrast');
    if (input.motion === false) classes.push('vscode-reduce-motion');
    const size = Number.isFinite(input.size) ? Math.round(Math.min(72, Math.max(8, input.size)) * 100) / 100 : 14;
    const variables = {
        '--vscode-editor-background': dark ? '#121314' : '#ffffff',
        '--vscode-foreground': dark ? '#ccc' : '#3b3b3b',
        '--vscode-editor-foreground': dark ? '#ccc' : '#333',
        '--vscode-font-family': '-apple-system,BlinkMacSystemFont,"Segoe UI",system-ui,sans-serif',
        '--vscode-font-size': '13px',
        '--vscode-font-weight': '400',
        '--vscode-button-background': '#176d91',
        '--vscode-button-foreground': '#ffffff',
        '--vscode-focusBorder': '#007acc',
        '--vscode-editor-font-family': 'Consolas,Menlo,"Liberation Mono",monospace',
        '--vscode-editor-font-size': size + 'px',
        '--vscode-editor-font-weight': '400',
        '--vscode-textLink-foreground': dark ? '#4ab5e0' : '#005fb8'
    };
    for (const [key, value] of Object.entries(input.colors || {}).slice(0, 512)) {
        if (
            /^[a-zA-Z][a-zA-Z0-9-]{0,80}$/.test(key) &&
            typeof value === 'string' &&
            /^#[a-fA-F0-9]{6}(?:[a-fA-F0-9]{2})?$/.test(value)
        )
            variables['--vscode-' + key] = value;
    }
    const name = typeof input.name === 'string' ? input.name.replace(/\p{Cc}/gu, '').slice(0, 128) : '';
    return { classes, scheme: dark ? 'dark' : 'light', variables, name };
}
function render(html, options, origin, placeholder, state, theme, themeKey) {
    const script = options.enableScripts
        ? '<script>(' +
          webviewApi.toString() +
          ')(' +
          [state, themeKey, theme].map(jsonInScript).join(',') +
          ');</script>'
        : '';
    const vars = Object.entries(theme.variables)
        .map(([k, v]) => k + ':' + v)
        .join(';');
    const css =
        '<style>:root{color-scheme:' +
        theme.scheme +
        ';' +
        vars +
        '}body{color:var(--vscode-foreground);background:var(--vscode-editor-background);' +
        'font:var(--vscode-font-size) var(--vscode-font-family)}</style>';
    const prefix = '<meta charset="utf-8">' + script + css;
    let result = html.split(placeholder).join(origin);
    if (/<head[\s>]/i.test(result)) result = result.replace(/<head(?:\s[^>]*)?>/i, tag => tag + prefix);
    else result = '<!doctype html>' + prefix + result.replace(/^<!doctype[^>]*>/i, '');
    const name = theme.name
        .replace(/&/g, '&amp;')
        .replace(/"/g, '&quot;')
        .replace(/</g, '&lt;')
        .replace(/>/g, '&gt;');
    return result.replace(/<body\b([^>]*)>/i, (_, attributes) => {
        const classes = theme.classes.join(' ');
        const styled = /\bclass\s*=\s*['"]/i.test(attributes)
            ? attributes.replace(/(\bclass\s*=\s*['"])/i, '$1' + classes + ' ')
            : ' class="' + classes + '"' + attributes;
        return (
            '<body' +
            styled +
            ' data-vscode-theme-kind="' +
            theme.classes[0] +
            '" data-vscode-theme-name="' +
            name +
            '" data-vscode-theme-id="' +
            name +
            '">'
        );
    });
}
function secureHeaders(response) {
    response.setHeader('Cache-Control', 'no-store');
    response.setHeader('Referrer-Policy', 'no-referrer');
    response.setHeader('X-Content-Type-Options', 'nosniff');
    response.setHeader(
        'Permissions-Policy',
        'camera=(), microphone=(), geolocation=(), clipboard-read=(), clipboard-write=()'
    );
    response.setHeader('Cross-Origin-Resource-Policy', 'same-origin');
}
function resources(host, owner, prefix, options, mounts) {
    const extension = host.registry.get(owner);
    const currentRoots = () => [...host.roots, extension?.extensionPath].filter(Boolean).map(p => path.resolve(p));
    const requestedRoots = Array.isArray(options.localResourceRoots)
        ? options.localResourceRoots.filter(uri => uri?.scheme === 'file').map(uri => path.resolve(uri.fsPath))
        : undefined;
    function scope(file) {
        const allowed = currentRoots();
        return (requestedRoots ?? allowed)
            .filter(root => within(root, file) && allowed.some(base => within(base, root)))
            .sort((a, b) => b.length - a.length)[0];
    }
    function asWebviewUri(uri) {
        if (uri?.scheme !== 'file') throw new Error('Only local webview resources are supported');
        const requested = path.resolve(uri.fsPath);
        const root = scope(requested);
        if (!root) throw new Error('Resource is outside localResourceRoots');
        // Keep a stable mount for URLs produced before a provider changes
        // options. Never interpret old URLs relative to a different root.
        let index = mounts.indexOf(root);
        if (index < 0) {
            if (mounts.length >= 1024) throw new Error('Too many webview resource roots');
            index = mounts.push(root) - 1;
        }
        const rel = path.relative(root, requested).split(path.sep).join('/');
        return Uri.from({
            scheme: 'oxide-webview',
            authority: prefix,
            path: '/asset/' + prefix + '/' + index + (rel ? '/' + rel : ''),
            query: uri.query,
            fragment: uri.fragment
        });
    }
    async function read(route) {
        const match = /^\/asset\/([a-f0-9]+)\/(\d+)\/(.*)$/.exec(route);
        if (!match || match[1] !== prefix || !mounts[+match[2]]) return;
        const relative = decodeURIComponent(match[3]).replace(/^\/+/, '');
        if (relative.includes('\0') || /[\\:]/.test(relative) || relative.split('/').includes('..')) return;
        const mount = mounts[+match[2]];
        const requested = path.resolve(mount, relative);
        if (!within(mount, requested)) return;
        const root = scope(requested);
        if (!root) return;
        const [base, file, bases] = await Promise.all([
            fs.promises.realpath(root),
            fs.promises.realpath(requested),
            Promise.all(currentRoots().map(p => fs.promises.realpath(p)))
        ]);
        if (!bases.some(root => within(root, base)) || !within(base, file)) return;
        const info = await fs.promises.stat(file);
        if (!info.isFile() || info.size > 32 * 1024 * 1024 || scope(requested) !== root) return;
        const type = mediaTypes[path.extname(file).slice(1).toLowerCase()];
        return { file, type: type || 'application/octet-stream' };
    }
    return { asWebviewUri, read };
}

// Serialized only for a selected notebook output renderer after per-pane
// approval. The page receives the selected output item, not the whole file.
async function renderCell(entrypoint, descriptor) {
    const api = acquireVsCodeApi();
    const handlers = new Set();
    addEventListener('message', e => {
        for (const handler of handlers) handler(e.data);
    });
    const bytes = Uint8Array.from(atob(descriptor.data), c => c.charCodeAt(0));
    const item = {
        id: descriptor.id,
        mime: descriptor.mime,
        metadata: descriptor.metadata,
        data: () => bytes,
        text: () => new TextDecoder().decode(bytes),
        json: () => JSON.parse(new TextDecoder().decode(bytes)),
        blob: () => new Blob([bytes], { type: descriptor.mime })
    };
    const context = {
        workspace: { isTrusted: true },
        getState: api.getState,
        setState: api.setState,
        postMessage: api.postMessage,
        onDidReceiveMessage(handler) {
            handlers.add(handler);
            return {
                dispose() {
                    handlers.delete(handler);
                }
            };
        },
        settings: { lineLimit: 1000, outputScrolling: true, outputWordWrap: true },
        async getRenderer(id) {
            throw new Error('No dependent notebook renderer for ' + id);
        }
    };
    const target = document.getElementById('output');
    const renderer = await (await import(entrypoint)).activate(context);
    const source = new AbortController();
    addEventListener('pagehide', () => {
        source.abort();
        renderer.disposeOutputItem?.(item.id);
    });
    await renderer.renderOutputItem(item, target, source.signal);
}

module.exports = function createPreviewService(host, window, workspace, builtins, notebooks) {
    const { EventEmitter, CancellationTokenSource, Disposable } = host;
    const updateStyles = new Set();
    let theme = themeStyle();
    function setTheme(input) {
        const next = themeStyle(input);
        if (JSON.stringify(theme) === JSON.stringify(next)) return false;
        theme = next;
        for (const update of updateStyles) update();
        return true;
    }
    const panels = new Set(),
        views = new Map(),
        serializers = new Map(),
        saved = new Map(),
        editors = new Map();
    const renderers = new Map(),
        channels = new Map();
    function createRendererMessaging(id) {
        const renderer = renderers.get(id);
        if (!renderer || renderer.owner !== host.owner()) throw new Error('Unknown notebook renderer: ' + id);
        if (channels.has(id)) return channels.get(id).messaging;
        const incoming = new EventEmitter(),
            opened = new Map();
        const messaging = {
            onDidReceiveMessage: incoming.event,
            async postMessage(value, editor) {
                let accepted = false;
                for (const [panel, view] of opened) {
                    if (editor && editor !== view) continue;
                    if (await panel.webview.postMessage(value)) accepted = true;
                }
                return accepted;
            }
        };
        channels.set(id, { messaging, opened, incoming });
        return messaging;
    }
    async function showRenderer(renderer, editor, item, metadata) {
        if (item.data.length > 4 * 1024 * 1024) throw new Error('Output too large to preview');
        const { id, owner, entry, root, label } = renderer;
        await host.activateFor('onRenderer:' + id);
        const panel = createPanel(
            'oxide.renderer.' + id,
            label,
            1,
            { enableScripts: true, localResourceRoots: [root] },
            owner
        );
        const channel = channels.get(id);
        if (channel) {
            channel.opened.set(panel, editor);
            panel.webview.onDidReceiveMessage(message => channel.incoming.fire({ editor, message }));
            panel.onDidDispose(() => channel.opened.delete(panel));
        }
        const entrypoint = panel.webview.asWebviewUri(entry).toString();
        const output = {
            id: secret(),
            mime: item.mime,
            metadata,
            data: Buffer.from(item.data).toString('base64')
        };
        panel.webview.html =
            '<!doctype html><html><head></head><body><div id="output"></div><script>(' +
            renderCell.toString() +
            ')(' +
            jsonInScript(entrypoint) +
            ',' +
            jsonInScript(output) +
            ').catch(e=>{document.getElementById("output").textContent=String(e.message);});</script></body></html>';
    }
    function cellActions(editor, cell) {
        const result = [];
        for (const renderer of renderers.values())
            for (const output of cell.outputs) {
                const item = output.items.find(i => renderer.mimes.includes(i.mime));
                if (item)
                    result.push({
                        label: 'View Output with ' + renderer.label,
                        description: item.mime,
                        action: () => showRenderer(renderer, editor, item, output.metadata)
                    });
            }
        return result;
    }
    const commands = new Map(),
        custom = new Map(),
        openViews = new Map();
    function createPanel(type, title, column, initialOptions = {}, owner = host.owner(), initialState) {
        const themeKey = secret();
        const channel = secret(),
            prefix = secret(),
            pathToken = secret();
        const cspSource = 'oxide-webview://' + prefix;
        const disposed = new EventEmitter(),
            changed = new EventEmitter(),
            incoming = new EventEmitter();
        let options = { ...initialOptions },
            html = '',
            state = initialState,
            active = false,
            visible = false,
            closed = false;
        let server,
            stream,
            approved = false,
            origin,
            timer,
            launch,
            renderId = 0;
        const queue = [];
        const mounts = [];
        let local = resources(host, owner, prefix, options, mounts);
        function update() {
            changed.fire({ webviewPanel: panel });
        }
        function emit(event) {
            if (closed) return false;
            const data = JSON.stringify(event, encode);
            if (Buffer.byteLength(data) > sizeLimit) return false;
            if (stream && !stream.destroyed) {
                if (stream.writableLength > sizeLimit) return false;
                stream.write(data.replaceAll(cspSource, origin) + '\n');
                return true;
            }
            if (
                event.op === 'message' &&
                queue.length < 100 &&
                queue.reduce((n, s) => n + s.length, 0) + data.length <= sizeLimit
            ) {
                queue.push(data);
                return true;
            }
            return false;
        }
        function load() {
            if (stream)
                emit({
                    op: 'load',
                    title,
                    scripts: !!options.enableScripts,
                    src: '/frame/' + pathToken + '/' + ++renderId
                });
        }
        function refreshTheme() {
            if (!stream) return;
            if (options.enableScripts) emit({ op: 'message', value: { __oxideColorTheme: themeKey, theme } });
            else load();
        }
        function dispose() {
            if (closed) return;
            updateStyles.delete(refreshTheme);
            closed = true;
            if (timer) clearTimeout(timer);
            if (launch) clearImmediate(launch);
            stream?.end();
            server?.close();
            server?.closeAllConnections();
            visible = active = false;
            panels.delete(panel);
            if (approved && serializers.has(type)) {
                saved.set(type, { title, state, options });
                commands.set('oxide.restoreWebview.' + type, 'Restore Preview: ' + title);
                host.changed();
            }
            disposed.fire();
            Disposable.from(disposed, changed, incoming).dispose();
        }
        async function commandLink(value) {
            if (typeof value === 'string' && value.startsWith('https:') && host.supports('external')) {
                return host.runAs(owner, () => host.invoke('vscode.open', Uri.parse(value, true)));
            }
            const allow = options.enableCommandUris;
            if (!allow || typeof value !== 'string' || !value.startsWith('command:')) return;
            const uri = Uri.parse(value, true),
                command = uri.path;
            if (Array.isArray(allow) && !allow.includes(command)) return;
            const args = uri.query ? JSON.parse(uri.query) : [];
            if (Array.isArray(args)) await host.runAs(owner, () => host.invoke(command, ...args));
        }
        async function onRequest(req, res) {
            secureHeaders(res);
            const finish = (status, text = '', type = 'text/plain') => {
                res.writeHead(status, { 'Content-Type': type });
                res.end(text);
            };
            if (
                closed ||
                !origin ||
                req.headers.host !== origin.slice(7) ||
                req.socket.remoteAddress !== '127.0.0.1'
            )
                return finish(403);
            const route = req.url.split('?')[0];
            if (route === '/' && req.method === 'GET') {
                const nonce = secret();
                res.setHeader(
                    'Content-Security-Policy',
                    "default-src 'none'; script-src 'nonce-" +
                        nonce +
                        "'; style-src 'nonce-" +
                        nonce +
                        "'; frame-src 'self'; connect-src 'self'; img-src data:; frame-ancestors 'none'; base-uri 'none'"
                );
                return finish(200, shellPage(nonce), 'text/html; charset=utf-8');
            }
            if (route.startsWith('/asset/') && approved && req.method === 'GET') {
                const policy = local;
                const resource = await policy.read(route);
                if (!resource || policy !== local) return finish(404);
                // Only an opaque-origin, sandboxed preview needs CORS here.
                if (req.headers.origin && req.headers.origin !== 'null' && req.headers.origin !== origin)
                    return finish(403);
                res.setHeader('Access-Control-Allow-Origin', 'null');
                res.setHeader('Cross-Origin-Resource-Policy', 'cross-origin');
                res.setHeader('Content-Security-Policy', "default-src 'none'; sandbox");
                res.writeHead(200, { 'Content-Type': resource.type });
                fs.createReadStream(resource.file)
                    .on('error', () => res.destroy())
                    .pipe(res);
                return;
            }
            if (route === '/frame/' + pathToken + '/' + renderId && approved && req.method === 'GET') {
                const scripts = options.enableScripts ? origin + " 'unsafe-inline' blob:" : "'none'";
                res.setHeader(
                    'Content-Security-Policy',
                    "default-src 'none'; base-uri " +
                        origin +
                        "; frame-ancestors 'self';" +
                        " form-action 'none'; object-src 'none'; frame-src 'none'; script-src " +
                        scripts +
                        '; connect-src ' +
                        origin +
                        '; style-src ' +
                        origin +
                        " 'unsafe-inline'; font-src " +
                        origin +
                        ' data:; img-src ' +
                        origin +
                        ' blob: data:; media-src ' +
                        origin +
                        ' blob: data:; worker-src blob:; sandbox' +
                        (options.enableScripts ? ' allow-scripts' : '')
                );
                return finish(
                    200,
                    render(html, options, origin, cspSource, state, theme, themeKey),
                    'text/html; charset=utf-8'
                );
            }
            if (
                req.headers.authorization !== 'Bearer ' + channel ||
                (req.headers.origin && req.headers.origin !== origin)
            )
                return finish(403);
            if (!approved) return finish(425);
            if (req.method === 'GET' && route === '/events') {
                if (stream) return finish(409);
                clearTimeout(timer);
                stream = res;
                res.writeHead(200, { 'Content-Type': 'application/x-ndjson; charset=utf-8' });
                load();
                while (queue.length) res.write(queue.shift().replaceAll(cspSource, origin) + '\n');
                visible = true;
                active = true;
                update();
                res.once('close', () => {
                    if (closed) return;
                    stream = undefined;
                    visible = active = false;
                    timer = setTimeout(dispose, 3000).unref();
                    update();
                });
                return;
            }
            if (req.method !== 'POST' || req.headers.origin !== origin) return finish(403);
            if (route === '/close') {
                finish(204);
                dispose();
                return;
            }
            if (route !== '/message') return finish(404);
            const chunks = [];
            let size = 0;
            for await (const chunk of req) {
                size += chunk.length;
                if (size > sizeLimit) return finish(413);
                chunks.push(chunk);
            }
            const packet = JSON.parse(Buffer.concat(chunks).toString('utf8'), decode);
            if (packet.kind === 'focus') {
                const value = !!packet.value;
                if (active !== value) {
                    active = value;
                    update();
                }
            } else if (options.enableScripts && packet.kind === 'message') incoming.fire(packet.value);
            else if (options.enableScripts && packet.kind === 'state') state = packet.value;
            else if (options.enableScripts && packet.kind === 'link')
                commandLink(packet.value).catch(() => host.message('error', 'Unable to open webview command'));
            else return finish(400);
            return finish(204);
        }
        async function begin() {
            if (closed || server) return;
            server = http.createServer((req, res) =>
                onRequest(req, res).catch(() => {
                    if (!res.headersSent) {
                        res.writeHead(404);
                        res.end();
                    } else res.destroy();
                })
            );
            server.maxConnections = 16;
            server.headersTimeout = 5000;
            server.requestTimeout = 15000;
            server.keepAliveTimeout = 2000;
            server.on('clientError', (_, socket) => socket.destroy());
            server.on('error', () => {
                host.message('error', 'Could not open the local preview.');
                dispose();
            });
            server.listen(0, '127.0.0.1', async () => {
                if (closed) {
                    server.close();
                    return;
                }
                origin = 'http://127.0.0.1:' + server.address().port;
                try {
                    const ok = await host.request('preview', {
                        extension: owner,
                        title,
                        url: origin + '/#' + channel
                    });
                    if (closed) return;
                    if (ok !== true) return dispose();
                    approved = true;
                    timer = setTimeout(dispose, 60000).unref();
                } catch {
                    dispose();
                }
            });
        }
        function schedule() {
            if (!server && !launch && !closed) launch = setImmediate(begin);
            else load();
        }
        const webview = {
            get options() {
                return options;
            },
            set options(next) {
                options = { ...next };
                local = resources(host, owner, prefix, options, mounts);
                if (html) schedule();
            },
            get html() {
                return html;
            },
            set html(value) {
                if (typeof value !== 'string' || Buffer.byteLength(value) > sizeLimit)
                    throw new Error('Invalid preview HTML');
                if (closed) throw new Error('Webview panel has been disposed');
                html = value;
                schedule();
            },
            get cspSource() {
                return cspSource;
            },
            asWebviewUri: uri => local.asWebviewUri(uri),
            onDidReceiveMessage: incoming.event,
            async postMessage(value) {
                return emit({ op: 'message', value });
            }
        };
        let viewColumn = typeof column === 'number' ? column : column?.viewColumn;
        const panel = {
            viewType: type,
            webview,
            options: initialOptions,
            get title() {
                return title;
            },
            set title(value) {
                title = String(value);
                emit({ op: 'title', title });
            },
            get active() {
                return active;
            },
            get visible() {
                return visible;
            },
            get viewColumn() {
                return viewColumn > 0 ? viewColumn : 1;
            },
            onDidChangeViewState: changed.event,
            onDidDispose: disposed.event,
            dispose,
            reveal(column) {
                if (closed) throw new Error('Webview panel has been disposed');
                if (column !== undefined) viewColumn = column;
                if (!visible) schedule();
                else emit({ op: 'title', title });
            }
        };
        panels.add(panel);
        updateStyles.add(refreshTheme);
        return panel;
    }
    function register(table, id, provider, options) {
        if (table.has(id)) throw new Error('Duplicate preview provider ' + id);
        const record = { owner: host.owner(), provider: host.ownedProvider(provider), options };
        table.set(id, record);
        return new Disposable(() => {
            if (table.get(id) === record) table.delete(id);
        });
    }
    async function showView(id, name) {
        if (openViews.has(id)) return openViews.get(id).show();
        if (!views.has(id)) await host.activateFor('onView:' + id);
        const record = views.get(id);
        if (!record) throw new Error('No enabled webview provider for ' + id);
        const panel = createPanel(id, name, 1, {}, record.owner);
        const source = new CancellationTokenSource(),
            visibility = new EventEmitter();
        const view = {
            viewType: id,
            webview: panel.webview,
            get visible() {
                return panel.visible;
            },
            get title() {
                return panel.title;
            },
            set title(next) {
                panel.title = next;
            },
            onDidDispose: panel.onDidDispose,
            onDidChangeVisibility: visibility.event,
            show: preserveFocus => panel.reveal(undefined, preserveFocus)
        };
        let visible = panel.visible;
        panel.onDidChangeViewState(() => {
            if (visible !== panel.visible) {
                visible = panel.visible;
                visibility.fire();
            }
        });
        panel.onDidDispose(() => {
            openViews.delete(id);
            source.cancel();
            source.dispose();
            visibility.dispose();
        });
        openViews.set(id, view);
        try {
            await record.provider.resolveWebviewView(view, { state: saved.get(id)?.state }, source.token);
        } catch (e) {
            panel.dispose();
            throw e;
        }
    }
    async function openCustom(uri, id, opts) {
        if (!editors.has(id)) await host.activateFor('onCustomEditor:' + id);
        const entry = editors.get(id);
        if (!entry) throw new Error('No custom editor for ' + id);
        const { provider, owner } = entry,
            source = new CancellationTokenSource();
        const panel = createPanel(
            id,
            path.posix.basename(uri.path),
            opts,
            entry.options?.webviewOptions || {},
            owner
        );
        let document, listener;
        panel.onDidDispose(() => {
            source.cancel();
            source.dispose();
            listener?.dispose();
            custom.delete(panel);
            if (typeof provider.resolveCustomTextEditor !== 'function') document?.dispose();
            host.changed();
        });
        try {
            if (provider.resolveCustomTextEditor) {
                document = await workspace.openTextDocument(uri);
                await provider.resolveCustomTextEditor(document, panel, source.token);
            } else {
                document = await provider.openCustomDocument(uri, {}, source.token);
                const record = { provider, document, undo: [], redo: [], dirty: false, token: source.token };
                if (provider.onDidChangeCustomDocument)
                    listener = provider.onDidChangeCustomDocument(change => {
                        if (change.document !== document) return;
                        if (typeof change.undo === 'function') {
                            record.undo.push(change);
                            record.redo = [];
                        }
                        record.dirty = true;
                        host.changed();
                    });
                custom.set(panel, record);
                await provider.resolveCustomEditor(document, panel, source.token);
            }
        } catch (e) {
            panel.dispose();
            throw e;
        }
    }
    function enable() {
        if (!host.supports('webviewPreview')) return;
        notebooks.createRendererMessaging = createRendererMessaging;
        window.createWebviewPanel = (type, title, column, options) => createPanel(type, title, column, options);
        window.registerWebviewViewProvider = (id, p, opts) => register(views, id, p, opts);
        window.registerCustomEditorProvider = (id, p, opts) => register(editors, id, p, opts);
        window.registerWebviewPanelSerializer = (id, p) => {
            const d = register(serializers, id, p);
            builtins.set('oxide.restoreWebview.' + id, async () => {
                const snapshot = saved.get(id),
                    record = serializers.get(id);
                if (!snapshot || !record) throw new Error('This preview has no saved session');
                const panel = createPanel(id, snapshot.title, 1, snapshot.options, record.owner, snapshot.state);
                try {
                    await record.provider.deserializeWebviewPanel(panel, snapshot.state);
                } catch (e) {
                    panel.dispose();
                    throw e;
                }
            });
            return new Disposable(() => {
                d.dispose();
                saved.delete(id);
                commands.delete('oxide.restoreWebview.' + id);
                builtins.delete('oxide.restoreWebview.' + id);
                host.changed();
            });
        };
        const openWith = builtins.get('vscode.openWith');
        builtins.set('vscode.openWith', (uri, id, opts) => {
            if (editors.has(id) || [...host.registry.values()].some(e => e.events.has('onCustomEditor:' + id)))
                return openCustom(uri, id, opts);
            return openWith(uri, id, opts);
        });
        for (const ext of host.registry.values()) {
            const contributes = ext.packageJSON.contributes;
            for (const renderer of [].concat(contributes?.notebookRenderer || [])) {
                if (!renderer.id || typeof renderer.entrypoint !== 'string') continue;
                const entry = Uri.joinPath(ext.extensionUri, renderer.entrypoint);
                if (!within(ext.extensionPath, entry.fsPath)) continue;
                ext.events.add('onRenderer:' + renderer.id);
                renderers.set(renderer.id, {
                    id: renderer.id,
                    label: renderer.displayName || renderer.id,
                    owner: ext.id,
                    mimes: renderer.mimeTypes || [],
                    entry,
                    root: ext.extensionUri
                });
            }
            for (const view of Object.values(contributes?.views || {}).flat()) {
                if (view.type !== 'webview' || !view.id) continue;
                ext.events.add('onView:' + view.id);
                commands.set(view.id + '.focus', 'Open View: ' + view.name);
                builtins.set(view.id + '.focus', () => showView(view.id, view.name));
            }
            for (const spec of contributes?.customEditors || []) {
                ext.events.add('onCustomEditor:' + spec.viewType);
                const command = 'oxide.customEditor.' + spec.viewType;
                commands.set(command, 'Open With: ' + (spec.displayName || spec.viewType));
                builtins.set(command, () => {
                    const editor = window.activeTextEditor;
                    if (!editor) throw new Error('Open a document first');
                    return openCustom(editor.document.uri, spec.viewType);
                });
            }
        }
        for (const action of ['save', 'revert', 'undo', 'redo'])
            builtins.set('oxide.custom.' + action, async () => {
                const rows = [...custom]
                    .filter(([, r]) => r.dirty)
                    .map(([panel, entry]) => ({ label: panel.title, entry }));
                if (!rows.length) return;
                const row = await host.pick(rows, { title: action + ' Custom Editor' });
                if (!row) return;
                const r = row.entry;
                if (action === 'revert' || action === 'save') {
                    const method = action === 'save' ? 'saveCustomDocument' : 'revertCustomDocument';
                    await r.provider[method](r.document, r.token);
                    r.dirty = false;
                } else {
                    const src = r[action],
                        target = action === 'undo' ? r.redo : r.undo;
                    const change = src.at(-1);
                    if (!change) return;
                    await change[action]();
                    target.push(src.pop());
                }
                host.changed();
            });
    }
    function palette() {
        const result = new Map(commands);
        for (const r of custom.values()) {
            if (!r.dirty) continue;
            if (r.provider.saveCustomDocument) result.set('oxide.custom.save', 'Custom Editor: Save');
            if (r.provider.revertCustomDocument) result.set('oxide.custom.revert', 'Custom Editor: Revert');
            if (r.undo.length) result.set('oxide.custom.undo', 'Custom Editor: Undo');
            if (r.redo.length) result.set('oxide.custom.redo', 'Custom Editor: Redo');
        }
        return result;
    }
    function dispose() {
        for (const panel of panels) panel.dispose();
        saved.clear();
    }
    return { enable, palette, dispose, cellActions, setTheme };
};
