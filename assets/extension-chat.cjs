// Optional providers are supplied by enabled local extensions. There is no
// built-in network client, model, MCP process launcher or model credential.
// Requests to a provider require explicit, per-activity user approval.
'use strict';
const { randomUUID } = require('node:crypto');
const {
    MarkdownString,
    LanguageModelChatMessageRole,
    LanguageModelChatToolMode,
    CancellationError
} = require('./extension-types.cjs');
class LanguageModelTextPart {
    constructor(value) {
        this.value = value;
    }
}
class LanguageModelPromptTsxPart {
    constructor(value) {
        this.value = value;
    }
}
class LanguageModelToolCallPart {
    constructor(callId, name, input) {
        Object.assign(this, { callId, name, input });
    }
}
class LanguageModelToolResultPart {
    constructor(callId, content) {
        Object.assign(this, { callId, content });
    }
}
class LanguageModelToolResult {
    constructor(content) {
        this.content = content;
    }
}
class LanguageModelDataPart {
    constructor(data, mimeType) {
        if (!(data instanceof Uint8Array)) throw new TypeError('Expected encoded data');
        Object.assign(this, { data, mimeType });
    }
    static image(data, mime) {
        return new LanguageModelDataPart(data, mime);
    }
    static json(value, mime = 'text/x-json') {
        return this.text(JSON.stringify(value, null, '\t'), mime);
    }
    static text(value, mime = 'text/plain') {
        return new LanguageModelDataPart(new TextEncoder().encode(value), mime);
    }
}
class LanguageModelChatMessage {
    constructor(role, content, name) {
        this.role = role;
        this.name = name;
        this.content = typeof content === 'string' ? [new LanguageModelTextPart(content)] : content;
    }
    static User(content, name) {
        return new LanguageModelChatMessage(LanguageModelChatMessageRole.User, content, name);
    }
    static Assistant(content, name) {
        return new LanguageModelChatMessage(LanguageModelChatMessageRole.Assistant, content, name);
    }
}
class LanguageModelError extends Error {
    constructor(message, code) {
        super(message);
        this.name = 'LanguageModelError';
        this.code = code;
    }
    static NoPermissions(message) {
        return new LanguageModelError(message, 'NoPermissions');
    }
    static NotFound(message) {
        return new LanguageModelError(message, 'NotFound');
    }
    static Blocked(message) {
        return new LanguageModelError(message, 'Blocked');
    }
}
class McpStdioServerDefinition {
    constructor(label, command, args = [], env = {}, version) {
        Object.assign(this, { label, command, args, env, version });
    }
}
class McpHttpServerDefinition {
    constructor(label, uri, headers = {}, version) {
        Object.assign(this, { label, uri, headers, version });
    }
}
class ChatRequestTurn {
    constructor(prompt, command, references, participant, toolReferences) {
        Object.assign(this, { prompt, command, references, participant, toolReferences });
    }
}
class ChatResponseTurn {
    constructor(response, result, participant, command) {
        Object.assign(this, { response, result, participant, command });
    }
}
class ChatResponseMarkdownPart {
    constructor(value) {
        this.value = typeof value === 'string' ? new MarkdownString(value) : value;
    }
}
class ChatResponseFileTreePart {
    constructor(value, baseUri) {
        Object.assign(this, { value, baseUri });
    }
}
class ChatResponseAnchorPart {
    constructor(value, title) {
        Object.assign(this, { value, title });
    }
}
class ChatResponseProgressPart {
    constructor(value) {
        this.value = value;
    }
}
class ChatResponseReferencePart {
    constructor(value, iconPath) {
        Object.assign(this, { value, iconPath });
    }
}
class ChatResponseCommandButtonPart {
    constructor(value) {
        this.value = value;
    }
}
const types = {
    LanguageModelTextPart,
    LanguageModelPromptTsxPart,
    LanguageModelToolCallPart,
    LanguageModelToolResultPart,
    LanguageModelToolResult,
    LanguageModelDataPart,
    LanguageModelChatMessage,
    LanguageModelError,
    McpStdioServerDefinition,
    McpHttpServerDefinition,
    ChatRequestTurn,
    ChatResponseTurn,
    ChatResponseMarkdownPart,
    ChatResponseFileTreePart,
    ChatResponseAnchorPart,
    ChatResponseProgressPart,
    ChatResponseReferencePart,
    ChatResponseCommandButtonPart
};
const asText = value => (typeof value === 'string' ? value : (value?.value ?? ''));

function streamingResponse(produce, token, cleanup) {
    // Separate consumers may read text and the full stream concurrently.
    const parts = [],
        waiting = new Set();
    let finished = false,
        error,
        size = 0;
    function wake() {
        for (const fn of waiting) fn();
        waiting.clear();
    }
    function finish(reason) {
        if (finished) return;
        error = reason;
        finished = true;
        wake();
        listener?.dispose();
        cleanup();
    }
    const listener = token.onCancellationRequested(() => finish(new CancellationError()));
    function report(part) {
        if (finished) return;
        size += part?.data?.byteLength ?? Buffer.byteLength(JSON.stringify(part) ?? '');
        if (size > 8 * 1024 * 1024 || parts.length >= 32768) {
            finish(LanguageModelError.Blocked('Model response exceeds the local stream limit'));
            return;
        }
        parts.push(part);
        wake();
    }
    Promise.resolve()
        .then(() => produce({ report }))
        .then(() => finish(), finish);
    async function* read(textOnly) {
        let i = 0;
        for (;;) {
            if (i < parts.length) {
                const part = parts[i++];
                if (!textOnly) yield part;
                else if (part instanceof LanguageModelTextPart) yield part.value;
            } else if (finished) {
                if (error) throw error;
                return;
            } else await new Promise(resolve => waiting.add(resolve));
        }
    }
    return {
        get stream() {
            return read(false);
        },
        get text() {
            return read(true);
        }
    };
}
module.exports = function createChat(host, window, builtins, documents) {
    const edits = require('./extension-chat-edits.cjs')(host, window, documents, builtins);
    const { ChatResponseTextEditPart } = edits;
    types.ChatResponseTextEditPart = ChatResponseTextEditPart;
    const { EventEmitter, CancellationTokenSource, Disposable } = host;
    const providers = new Map(),
        servers = new Map(),
        tools = new Map(),
        participants = new Map(),
        history = new Map();
    const modelEvents = new EventEmitter(),
        accessEvents = new EventEmitter(),
        active = new Set(),
        pending = new Set();
    const toolSpecs = new Map(),
        participantSpecs = new Map(),
        vendors = new Set(),
        serverIds = new Set();
    let last;
    function contribute(extension) {
        const c = extension.packageJSON.contributes || {},
            events = extension.events;
        for (const spec of [].concat(c.languageModelChatProviders || []))
            if (spec.vendor) {
                vendors.add(spec.vendor);
                events.add('onLanguageModelChat:' + spec.vendor);
            }
        for (const spec of [].concat(c.languageModelTools || []))
            if (spec.name) {
                toolSpecs.set(spec.name, spec);
                events.add('onLanguageModelTool:' + spec.name);
            }
        for (const spec of [].concat(c.chatParticipants || []))
            if (spec.id) {
                participantSpecs.set(spec.id, spec);
                events.add('onChatParticipant:' + spec.id);
            }
        for (const spec of [].concat(c.mcpServerDefinitionProviders || []))
            if (spec.id) {
                serverIds.add(spec.id);
                events.add('onMcpCollection:' + spec.id);
            }
    }
    function register(table, id, provider, listener) {
        if (!id || table.has(id)) throw new Error('Already registered: ' + id);
        const record = { owner: host.owner(), provider: host.ownedProvider(provider) };
        table.set(id, record);
        if (table === providers) modelEvents.fire();
        host.changed();
        return new Disposable(() => {
            if (table.get(id) === record) table.delete(id);
            if (table === providers) modelEvents.fire();
            listener?.dispose();
            host.changed();
        });
    }
    async function approve(owner, title, details, token) {
        if (token?.isCancellationRequested) throw new CancellationError();
        const choices = [{ label: 'Cancel' }, { label: 'Allow once', description: owner, detail: details }];
        const selected = await host.pick(choices, { title }, token);
        if (token?.isCancellationRequested) throw new CancellationError();
        if (selected !== choices[1]) throw LanguageModelError.NoPermissions('The request was not approved');
    }
    function withCancellation(parent) {
        const source = new CancellationTokenSource();
        if (parent?.isCancellationRequested) source.cancel();
        const listener = parent?.onCancellationRequested?.(() => source.cancel());
        pending.add(source);
        return {
            token: source.token,
            dispose() {
                pending.delete(source);
                listener?.dispose();
                source.dispose();
            }
        };
    }
    function modelFor(vendor, info, record) {
        const { owner, provider } = record;
        return {
            id: info.id,
            name: info.name,
            family: info.family,
            version: info.version,
            maxInputTokens: info.maxInputTokens,
            vendor,
            async countTokens(text, token) {
                if (providers.get(vendor) !== record)
                    throw LanguageModelError.NotFound('Model provider was removed');
                await approve(
                    owner,
                    'Allow ' + info.name + ' to count tokens?',
                    host.owner() + ' will send text to this provider.',
                    token
                );
                const source = withCancellation(token);
                try {
                    return await provider.provideTokenCount(info, text, source.token);
                } finally {
                    source.dispose();
                }
            },
            async sendRequest(messages, options = {}, token) {
                if (providers.get(vendor) !== record)
                    throw LanguageModelError.NotFound('Model provider was removed');
                if (!Array.isArray(messages)) throw new TypeError('Expected model messages');
                const sender = host.owner();
                await approve(
                    owner,
                    'Send ' + messages.length + ' message(s) to ' + info.name + '?',
                    sender +
                        ' is requesting this model. ' +
                        (options.justification || 'The provider may use a remote service.'),
                    token
                );
                const source = withCancellation(token);
                const opts = {
                    modelOptions: options.modelOptions,
                    tools: options.tools,
                    toolMode: options.toolMode ?? LanguageModelChatToolMode.Auto
                };
                const request = { sender, vendor, id: info.id };
                active.add(request);
                accessEvents.fire();
                return streamingResponse(
                    progress =>
                        provider.provideLanguageModelChatResponse(info, messages, opts, progress, source.token),
                    source.token,
                    () => {
                        source.dispose();
                        active.delete(request);
                        accessEvents.fire();
                    }
                );
            }
        };
    }
    async function selectChatModels(selector = {}) {
        for (const vendor of vendors)
            if (!selector.vendor || selector.vendor === vendor)
                await host.activateFor('onLanguageModelChat:' + vendor);
        const source = new CancellationTokenSource(),
            models = [];
        try {
            for (const [vendor, record] of providers) {
                if (selector.vendor && vendor !== selector.vendor) continue;
                const list = await record.provider.provideLanguageModelChatInformation(
                    { silent: true },
                    source.token
                );
                for (const info of list || []) {
                    if (['id', 'version', 'family'].some(k => selector[k] && selector[k] !== info[k])) continue;
                    models.push(modelFor(vendor, info, record));
                }
            }
        } finally {
            source.dispose();
        }
        return models;
    }
    function toolInformation() {
        return [...new Set([...tools.keys(), ...toolSpecs.keys()])].map(name => {
            const spec = toolSpecs.get(name);
            return {
                name,
                description: spec?.modelDescription || spec?.description || name,
                inputSchema: spec?.inputSchema,
                tags: spec?.tags ?? []
            };
        });
    }
    async function invokeTool(name, options, token) {
        if (!tools.has(name)) await host.activateFor('onLanguageModelTool:' + name);
        const entry = tools.get(name);
        if (!entry) throw LanguageModelError.NotFound('Unknown model tool: ' + name);
        // No tool call is executed automatically from a model stream.
        await approve(
            entry.owner,
            'Use extension tool ' + name + '?',
            host.owner() + ' requests this action.',
            token
        );
        const source = withCancellation(token);
        try {
            const prep = await entry.provider.prepareInvocation?.({ input: options.input }, source.token);
            const confirmation = prep?.confirmationMessages;
            if (confirmation)
                await approve(entry.owner, confirmation.title, asText(confirmation.message), source.token);
            const result = await entry.provider.invoke(options, source.token);
            return result ?? new LanguageModelToolResult([]);
        } finally {
            source.dispose();
        }
    }
    const lm = {
        selectChatModels,
        onDidChangeChatModels: modelEvents.event,
        registerLanguageModelChatProvider: (vendor, p) =>
            register(
                providers,
                vendor,
                p,
                p.onDidChangeLanguageModelChatInformation?.(() => modelEvents.fire())
            ),
        registerTool: (name, tool) => register(tools, name, tool),
        get tools() {
            return toolInformation();
        },
        invokeTool,
        registerMcpServerDefinitionProvider: (id, p) => register(servers, id, p)
    };
    function createChatParticipant(id, handler) {
        if (!id || participants.has(id)) throw new Error('Chat participant is already registered: ' + id);
        const feedback = new EventEmitter(),
            owner = host.owner();
        const participant = {
            id,
            requestHandler: handler,
            onDidReceiveFeedback: feedback.event,
            dispose() {
                if (participants.get(id)?.participant === participant) participants.delete(id);
                feedback.dispose();
                history.delete(id);
                host.changed();
            }
        };
        participants.set(id, { participant, owner, feedback });
        host.changed();
        return participant;
    }
    function streamFor(turn, owner) {
        const proposals = edits.collect(owner);
        const parts = [],
            buttons = [];
        let text = '',
            timer,
            done = false;
        function send(finished) {
            clearTimeout(timer);
            timer = undefined;
            if (host.supports('chat'))
                host.send('chatResult', { turn, extension: owner, role: 'assistant', text, done: finished });
            else if (finished && text) host.message('info', text);
        }
        function push(part) {
            if (done) return;
            if (part instanceof ChatResponseProgressPart) {
                window.setStatusBarMessage(part.value, 1500);
                return;
            }
            if (part instanceof ChatResponseTextEditPart) proposals.add(part);
            parts.push(part);
            if (part instanceof ChatResponseCommandButtonPart) buttons.push(part.value);
            if (part instanceof ChatResponseMarkdownPart) text += part.value.value;
            if (part instanceof ChatResponseFileTreePart) {
                const list = (items, depth = 0) =>
                    items
                        .map(
                            item =>
                                '  '.repeat(depth) +
                                item.name +
                                (item.children?.length && depth < 12 ? '\n' + list(item.children, depth + 1) : '')
                        )
                        .join('\n');
                text += '\n' + list(part.value);
            }
            if (part instanceof ChatResponseAnchorPart || part instanceof ChatResponseReferencePart)
                text += '\n' + (part.title || (part.value.uri || part.value).toString());
            text = text.slice(0, 128 * 1024);
            if (!timer) timer = setTimeout(() => send(false), 35).unref();
        }
        return {
            parts,
            buttons,
            finishEdits() {
                const summary = proposals.finish();
                if (summary) text = text.slice(0, 125 * 1024) + (text ? '\n\n' : '') + summary;
            },
            finish() {
                done = true;
                send(true);
            },
            stream: {
                push,
                textEdit: (uri, changes) => push(new ChatResponseTextEditPart(uri, changes)),
                markdown: value => push(new ChatResponseMarkdownPart(value)),
                filetree: (value, base) => push(new ChatResponseFileTreePart(value, base)),
                progress: value => push(new ChatResponseProgressPart(value)),
                anchor: (value, title) => push(new ChatResponseAnchorPart(value, title)),
                button: value => push(new ChatResponseCommandButtonPart(value)),
                reference: (value, icon) => push(new ChatResponseReferencePart(value, icon))
            }
        };
    }

    let current;
    async function chooseModel() {
        const models = await selectChatModels();
        if (models.length < 2) return models[0];
        const rows = models.map(model => ({ label: model.name, description: model.vendor, model }));
        return (await host.pick(rows, { title: 'Select an Extension Model' }))?.model;
    }
    async function ask(input, participant, command) {
        if (current) throw new Error('Cancel the active chat request first.');
        let id = participant;
        if (!id) {
            const ids = [...new Set([...participantSpecs.keys(), ...participants.keys()])];
            const rows = ids.map(id => ({
                id,
                label: participantSpecs.get(id)?.fullName || participantSpecs.get(id)?.name || id
            }));
            if (providers.size || vendors.size) rows.push({ id: '', label: 'Ask an Extension Model' });
            if (!rows.length)
                return host.message('info', 'No enabled chat participant or language model is available.');
            const picked = rows.length === 1 ? rows[0] : await host.pick(rows, { title: 'Select Extension Chat' });
            if (!picked) return;
            id = picked.id;
        }
        if (id && !participants.has(id)) await host.activateFor('onChatParticipant:' + id);
        const entry = participants.get(id);
        if (id && !entry) throw new Error('Chat participant unavailable: ' + id);
        const model = await chooseModel();
        if (!model && !entry) return;
        const owner = entry?.owner ?? providers.get(model.vendor).owner;
        const prompt = input ?? (await host.input({ title: 'Ask ' + (id || model.name) }));
        if (!prompt || typeof prompt !== 'string') return;
        if (entry) await approve(owner, 'Send this request to ' + id + '?', prompt.slice(0, 512));
        const turn = randomUUID(),
            key = id || model.vendor + ':' + model.id;
        const context = history.get(key) || [];
        if (host.supports('chat'))
            host.send('chatResult', { turn, extension: owner, role: 'user', text: prompt, done: true });
        const source = (current = new CancellationTokenSource());
        host.changed();
        const response = streamFor(turn, owner);
        const outgoing = new ChatRequestTurn(prompt, command, [], id, []);
        // The command completes immediately so a later command can cancel an
        // in-flight provider. The response stream owns its own cancellation.
        setImmediate(async () => {
            try {
                let result = {};
                if (entry) {
                    const request = {
                        prompt,
                        command,
                        references: [],
                        toolReferences: [],
                        toolInvocationToken: Object.freeze({}),
                        get model() {
                            if (!model) throw LanguageModelError.NotFound('No extension model is available');
                            return model;
                        }
                    };
                    result =
                        (await host.runAs(owner, () =>
                            entry.participant.requestHandler(
                                request,
                                { history: context.slice() },
                                response.stream,
                                source.token
                            )
                        )) || {};
                } else {
                    const messages = context.map(item =>
                        item instanceof ChatRequestTurn
                            ? LanguageModelChatMessage.User(item.prompt)
                            : LanguageModelChatMessage.Assistant(
                                  item.response.map(part => asText(part.value)).join('')
                              )
                    );
                    messages.push(LanguageModelChatMessage.User(prompt));
                    const reply = await model.sendRequest(messages, {}, source.token);
                    for await (const chunk of reply.text) response.stream.markdown(chunk);
                }
                if (!source.token.isCancellationRequested) {
                    response.finishEdits();
                    const turnResult = new ChatResponseTurn(response.parts, result, id, command);
                    history.set(key, [...context, outgoing, turnResult].slice(-20));
                    last = { entry, result, buttons: response.buttons, context: history.get(key) };
                }
            } catch (e) {
                if (!source.token.isCancellationRequested) {
                    if (e instanceof LanguageModelError && e.code === 'NoPermissions')
                        response.stream.markdown('Request declined.');
                    else host.failure(e, 'Extension Chat');
                }
            } finally {
                response.finish();
                if (current === source) current = undefined;
                source.dispose();
                host.changed();
            }
        });
    }
    async function chatActions() {
        if (!last) return;
        const item = last,
            rows = item.buttons.map(command => ({ label: command.title, command }));
        for (const [command, label] of edits.commands()) rows.push({ label, command: { command } });
        const source = new CancellationTokenSource();
        try {
            const followups = item.entry?.participant.followupProvider;
            if (followups) {
                const suggestions = await host.runAs(item.entry.owner, () =>
                    followups.provideFollowups(item.result, { history: item.context }, source.token)
                );
                for (const f of suggestions || []) rows.push({ label: f.label || f.prompt, followup: f });
            }
            if (item.entry) rows.push({ label: 'Helpful', feedback: 1 }, { label: 'Unhelpful', feedback: 0 });
            if (!rows.length) return;
            const selected = await host.pick(rows, { title: 'Extension Chat Actions' });
            if (!selected) return;
            if (selected.feedback !== undefined)
                item.entry.feedback.fire({ result: item.result, kind: selected.feedback });
            else if (selected.command)
                await host.invoke(selected.command.command, ...(selected.command.arguments || []));
            else {
                const f = selected.followup;
                await ask(f.prompt, f.participant ?? item.entry?.participant.id, f.command);
            }
        } finally {
            source.dispose();
        }
    }
    async function listServers() {
        const rows = [];
        for (const id of serverIds) if (!servers.has(id)) await host.activateFor('onMcpCollection:' + id);
        const source = new CancellationTokenSource();
        try {
            for (const entry of servers.values()) {
                const definitions = await entry.provider.provideMcpServerDefinitions(source.token);
                for (const item of definitions || []) {
                    rows.push({
                        label: item.label,
                        description: item instanceof McpStdioServerDefinition ? 'stdio' : 'HTTP',
                        detail: entry.owner
                    });
                }
            }
            if (rows.length) await host.pick(rows, { title: 'Contributed MCP Server Definitions' });
            else host.message('info', 'No server definitions available.');
        } finally {
            source.dispose();
        }
    }
    // Match the disabled edit-telemetry service. No authorship metrics exist.
    builtins.set('_aiEdits.hasAiContributions', () => false);
    builtins.set('_aiEdits.clearAiContributions', () => {});
    builtins.set('_aiEdits.clearAllAiContributions', () => {});
    builtins.set('oxide.chat.ask', ask);
    builtins.set('oxide.chat.cancel', () => current?.cancel());
    builtins.set('oxide.chat.actions', chatActions);
    builtins.set('oxide.chat.clear', () => {
        edits.clear();
        history.clear();
        last = undefined;
        host.changed();
    });
    builtins.set('oxide.mcp.catalog', listServers);
    function commands() {
        const rows = edits.commands();
        if (participants.size || participantSpecs.size || providers.size || vendors.size)
            rows.push(['oxide.chat.ask', 'Chat: Ask an Enabled Extension']);
        if (current) rows.push(['oxide.chat.cancel', 'Chat: Cancel Extension Response']);
        if (last) {
            if (last.entry || last.buttons.length)
                rows.push(['oxide.chat.actions', 'Chat: Extension Follow-ups and Feedback']);
            rows.push(['oxide.chat.clear', 'Chat: Clear Extension Context']);
        }
        if (servers.size || serverIds.size)
            rows.push(['oxide.mcp.catalog', 'MCP: Show Extension Server Definitions']);
        return rows;
    }
    function dispose() {
        edits.dispose();
        current?.cancel();
        for (const source of pending) source.cancel();
        modelEvents.dispose();
        accessEvents.dispose();
        history.clear();
    }
    function accessFor(owner) {
        return {
            onDidChange: accessEvents.event,
            canSendRequest: model =>
                [...active].some(e => e.sender === owner && e.vendor === model.vendor && e.id === model.id)
                    ? true
                    : undefined
        };
    }
    return { lm, chat: { createChatParticipant }, types, commands, contribute, dispose, accessFor };
};
