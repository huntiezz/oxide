// Event-oriented quick input. Only display strings, item indices and icon IDs
// cross the native bridge. Items and actions retain their extension identity.
'use strict';

const text = (value, limit = 4096) => {
    const raw = String(value ?? '').slice(0, limit);
    return raw.toWellFormed ? raw.toWellFormed() : raw.replace(/[\uD800-\uDFFF]/gu, '\uFFFD');
};
const icon = value => {
    const id = value?.id;
    return typeof id === 'string' && /^[a-z0-9~-]{1,70}$/.test(id) ? id : '';
};
const buttons = list =>
    Array.from(list || [])
        .slice(0, 16)
        .map(button => ({
            icon: icon(button?.iconPath),
            tooltip: text(button?.tooltip, 280),
            location: [1, 2, 3].includes(button?.location) ? button.location : 1,
            checked: button?.toggle ? !!button.toggle.checked : null
        }));
function rows(items) {
    if (items.length > 20000) throw new RangeError('Quick pick exceeds 20,000 items');
    let bytes = 0;
    return items.map(item => {
        const row = { label: text(typeof item === 'string' ? item : (item?.label ?? item?.title)) };
        if (item?.kind === -1) row.separator = true;
        if (item?.alwaysShow) row.alwaysShow = true;
        if (item?.description) row.description = text(item.description);
        if (item?.detail) row.detail = text(item.detail);
        if (item?.iconPath) row.icon = icon(item.iconPath);
        if (item?.buttons?.length) row.buttons = buttons(item.buttons);
        bytes += Buffer.byteLength(JSON.stringify(row)) + 1;
        if (bytes > 6 * 1024 * 1024) throw new RangeError('Quick pick exceeds the workbench message limit');
        return row;
    });
}
function validation(value) {
    const message = text(typeof value === 'string' ? value : value?.message);
    if (!message) return null;
    return { message, severity: [1, 2, 3].includes(value?.severity) ? value.severity : 3 };
}
const same = (a, b) => a.length === b.length && a.every((x, i) => x === b[i]);

module.exports = ({ send, failure, EventEmitter, owner, runAs }, nextKey, running) => {
    let current;
    function create(kind) {
        const extension = owner();
        const events = {};
        const control = {};
        const state = {
            title: undefined,
            step: undefined,
            totalSteps: undefined,
            enabled: true,
            busy: false,
            ignoreFocusOut: false,
            value: '',
            placeholder: undefined,
            buttons: [],
            prompt: undefined,
            ...(kind === 'pick'
                ? {
                      items: [],
                      canSelectMany: false,
                      matchOnDescription: false,
                      matchOnDetail: false,
                      keepScrollPosition: false,
                      activeItems: [],
                      selectedItems: []
                  }
                : { validationMessage: undefined, valueSelection: undefined, password: false })
        };
        let session,
            pending,
            disposed = false,
            revision = 0;
        const names = ['Accept', 'Hide', 'ChangeValue', 'TriggerButton'];
        if (kind === 'pick') names.push('ChangeActive', 'ChangeSelection', 'TriggerItemButton');
        for (const name of names) {
            events[name] = new EventEmitter();
            control['onDid' + name] = events[name].event;
        }
        const selectable = item => item != null && item.kind !== -1;
        const display = fields => {
            const out = { key: session.key, revision };
            // A changed programmatic value is the only reason to replace text
            // in the native widget. Other updates must leave caret and IME alone.
            let handles;
            for (const key of fields) {
                const value = state[key];
                switch (key) {
                    case 'value':
                        if (!state.password) out.value = text(value, 65536);
                        break;
                    case 'valueSelection':
                        out[key] = Array.isArray(value) ? value.slice(0, 2).map(n => Math.max(0, n | 0)) : null;
                        break;
                    case 'validationMessage':
                        out[key] = validation(value);
                        break;
                    case 'items':
                        out[key] = rows(value);
                        break;
                    case 'activeItems':
                    case 'selectedItems':
                        handles ??= new Map(state.items.map((item, index) => [item, index]));
                        out[key] = value.map(item => handles.get(item)).filter(Number.isInteger);
                        break;
                    case 'buttons':
                        out[key] = buttons(value);
                        break;
                    case 'step':
                    case 'totalSteps':
                        out[key] = Number.isSafeInteger(value) && value > 0 ? value : null;
                        break;
                    case 'title':
                    case 'prompt':
                    case 'placeholder':
                        out[key] = text(value);
                        break;
                    default:
                        out[key] = !!value;
                }
            }
            return out;
        };
        const mark = key => {
            if (!session) return;
            if (!pending) {
                const active = session;
                pending = new Set();
                queueMicrotask(() => {
                    if (session !== active) return;
                    const fields = pending;
                    pending = undefined;
                    try {
                        send('promptUpdate', display(fields));
                    } catch (error) {
                        control.hide();
                        failure(error, 'Quick input');
                    }
                });
            }
            pending.add(key);
        };
        for (const key of Object.keys(state)) {
            Object.defineProperty(control, key, {
                enumerable: true,
                get: () => state[key],
                set(value) {
                    if (key === 'items' || key === 'buttons') {
                        revision++;
                        value = Array.from(value || []);
                    }
                    if (key === 'items') {
                        const items = new Set(value);
                        for (const prop of ['activeItems', 'selectedItems']) {
                            state[prop] = state[prop].filter(item => items.has(item));
                            mark(prop);
                        }
                    } else if (key === 'activeItems' || key === 'selectedItems') {
                        const items = new Set(state.items);
                        value = Array.from(value || []).filter(item => selectable(item) && items.has(item));
                    } else if (key === 'value') value = String(value ?? '');
                    if (value === state[key]) return;
                    state[key] = value;
                    mark(key);
                    if (key === 'matchOnDescription' || key === 'matchOnDetail') mark('items');
                }
            });
        }
        function changeValue(value) {
            if (typeof value !== 'string' || value === state.value) return;
            state.value = value;
            events.ChangeValue.fire(value);
        }
        function select(indices, active) {
            if (!Array.isArray(indices) || (active && indices.length > 1)) return false;
            const selected = [];
            for (const index of new Set(indices)) {
                if (!Number.isInteger(index) || !selectable(state.items[index])) return false;
                selected.push(state.items[index]);
            }
            const field = active ? 'activeItems' : 'selectedItems';
            if (!same(state[field], selected)) {
                state[field] = selected;
                events[active ? 'ChangeActive' : 'ChangeSelection'].fire(selected);
            }
            return true;
        }
        function receive(req) {
            const active = session;
            if (!active || active.key !== req.key) return;
            if (req.event === 'cancel') return control.hide();
            if (!state.enabled) return;
            if (req.event === 'change') {
                if (!state.password) changeValue(req.value);
                return;
            }
            if (req.revision !== revision) return;
            if (req.event === 'button') {
                const item = Number.isInteger(req.item) && state.items?.[req.item];
                if (req.item != null && !item) return;
                const list = item ? item.buttons : state.buttons;
                const button = Number.isInteger(req.button) && list?.[req.button];
                if (!button) return;
                if (button.toggle && typeof req.checked === 'boolean') {
                    button.toggle.checked = req.checked;
                    mark(item ? 'items' : 'buttons');
                }
                if (item) events.TriggerItemButton.fire({ item, button });
                else events.TriggerButton.fire(button);
                return;
            }
            if (kind === 'pick') {
                if (req.event === 'active') return select(req.value, true);
                if (req.event === 'selection' && state.canSelectMany) return select(req.value, false);
            }
            if (req.event !== 'accept') return;
            if (kind === 'pick') {
                if (state.canSelectMany) {
                    if (!select(req.value, false)) return;
                } else {
                    if (!select([req.value], true) || session !== active || revision !== req.revision) return;
                    if (!select([req.value], false)) return;
                }
            } else {
                if (typeof req.value !== 'string') return;
                changeValue(req.value);
                if (validation(state.validationMessage)?.severity === 3 && !active.validate) return;
            }
            if (session === active && state.enabled && revision === req.revision) events.Accept.fire();
        }
        Object.assign(control, {
            show() {
                if (disposed || session || !running()) return;
                const previous = current;
                const own = {
                    key: nextKey(),
                    receive: req => runAs(extension, () => receive(req)),
                    control,
                    get revision() {
                        return revision;
                    }
                };
                session = current = own;
                previous?.control.hide();
                if (session !== own) return;
                try {
                    send('prompt', { kind, extension, ...display(Object.keys(state)) });
                } catch (error) {
                    control.hide();
                    throw error;
                }
            },
            hide() {
                if (!session) return;
                if (current === session) current = undefined;
                const { key } = session;
                session = pending = undefined;
                send('cancelPrompt', { key });
                events.Hide.fire();
            },
            dispose() {
                disposed = true;
                control.hide();
                for (const emitter of Object.values(events)) emitter.dispose();
                if (state.password) state.value = '';
            }
        });
        return control;
    }

    function prompt(kind, options = {}, items = [], token) {
        if (!running() || token?.isCancellationRequested) return Promise.resolve(undefined);
        return new Promise((resolve, reject) => {
            const input = create(kind);
            let finished = false,
                cancellation,
                timer,
                epoch = 0;
            function done(value, error) {
                if (finished) return;
                finished = true;
                clearTimeout(timer);
                cancellation?.dispose();
                input.dispose();
                if (error) reject(error);
                else resolve(value);
            }
            async function validate(accept) {
                const attempt = ++epoch;
                clearTimeout(timer);
                const value = input.value;
                try {
                    const result = await options.validateInput(value);
                    if (finished || attempt !== epoch || input.value !== value) return;
                    const issue = validation(result);
                    input.validationMessage = issue;
                    if (accept && issue?.severity !== 3) done(value);
                } catch (error) {
                    if (!finished && attempt === epoch) done(undefined, error);
                }
            }
            function load(list) {
                if (finished) return;
                input.items = list;
                if (input.canSelectMany) input.selectedItems = input.items.filter(item => item?.picked);
                input.busy = false;
            }
            try {
                input.title = options.title;
                input.prompt = options.prompt;
                input.placeholder = options.placeHolder;
                input.ignoreFocusOut = options.ignoreFocusOut;
                input.onDidHide(() => done());
                if (kind === 'pick') {
                    input.canSelectMany = !!options.canPickMany;
                    input.matchOnDescription = !!options.matchOnDescription;
                    input.matchOnDetail = !!options.matchOnDetail;
                    if (typeof options.onDidSelectItem === 'function')
                        input.onDidChangeActive(rows => {
                            if (rows.length) return options.onDidSelectItem(rows[0]);
                        });
                    input.onDidAccept(() => {
                        if (input.busy) return;
                        done(input.canSelectMany ? input.selectedItems : input.selectedItems[0]);
                    });
                    if (typeof items?.then === 'function') {
                        input.busy = true;
                        Promise.resolve(items)
                            .then(load)
                            .catch(error => done(undefined, error));
                    } else load(items);
                } else {
                    input.password = !!options.password;
                    input.value = input.password ? '' : options.value || '';
                    input.valueSelection = options.valueSelection;
                    if (typeof options.validateInput === 'function') {
                        input.onDidChangeValue(() => {
                            // Passwords remain in the native widget until explicit submission.
                            if (input.password) return;
                            epoch++;
                            clearTimeout(timer);
                            timer = setTimeout(() => validate(false), 160);
                        });
                        input.onDidAccept(() => validate(true));
                    } else input.onDidAccept(() => done(input.value));
                }
                cancellation = token?.onCancellationRequested?.(() => done());
                if (finished || token?.isCancellationRequested) return done();
                input.show();
                if (!finished && current?.control === input && kind === 'input' && options.validateInput) {
                    current.validate = true;
                    if (!input.password) validate(false);
                }
            } catch (error) {
                done(undefined, error);
            }
        });
    }
    return {
        create,
        prompt,
        get visible() {
            return !!current;
        },
        receive(req) {
            if (!current || req.key !== current.key) return false;
            if (req.op === 'reply') {
                if (req.value == null) current.control.hide();
                else {
                    const value =
                        current.control.canSelectMany && !Array.isArray(req.value) ? [req.value] : req.value;
                    current.receive({
                        ...req,
                        value,
                        revision: req.revision ?? current.revision,
                        event: 'accept'
                    });
                }
            } else current.receive(req);
            return true;
        },
        dispose() {
            current?.control.hide();
        }
    };
};
