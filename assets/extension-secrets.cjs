'use strict';

// Each context captures its own extension identity. The workbench validates
// that identity against the enabled host registry and owns the OS keychain.
module.exports = function createSecrets({ EventEmitter, supports, request }) {
    let epoch = 0;
    function context(owner) {
        const events = new EventEmitter();
        let approval,
            approvedEpoch,
            queue = Promise.resolve();
        function execute(action, name, data) {
            const current = epoch;
            const work = async () => {
                if (!supports('secretStorage')) throw new Error('Encrypted extension storage is unavailable');
                if (
                    action !== 'keys' &&
                    (typeof name !== 'string' || Buffer.byteLength(name) > 512 || /[\ud800-\udfff]/u.test(name))
                )
                    throw new TypeError('Invalid secret storage key');
                if (
                    action === 'store' &&
                    (typeof data !== 'string' || Buffer.byteLength(data) > 65536 || /[\ud800-\udfff]/u.test(data))
                )
                    throw new TypeError('Invalid or oversized secret storage value');
                if (current !== epoch) throw new Error('The active workspace changed');
                if (approvedEpoch !== epoch) {
                    approvedEpoch = epoch;
                    // This prompt carries only the extension id. Approval is
                    // required before either a key or a value enters the pipe.
                    approval = request('secretApproval', { extension: owner });
                }
                if ((await approval) !== true || current !== epoch) {
                    if (action === 'keys') return [];
                    if (action === 'get') return undefined;
                    throw new Error('Encrypted extension storage was not approved');
                }
                const reply = await request('secretStorage', { extension: owner, action, name, data });
                if (!reply?.ok || current !== epoch) throw new Error('Encrypted extension storage is unavailable');
                if (action === 'get') return typeof reply.value === 'string' ? reply.value : undefined;
                if (action === 'keys')
                    return Array.isArray(reply.value) ? reply.value.filter(s => typeof s === 'string') : [];
                if (reply.changed === true) events.fire({ key: name });
            };
            const job = queue.then(work);
            queue = job.catch(() => {});
            return job;
        }
        return Object.freeze({
            get: key => execute('get', key),
            keys: () => execute('keys'),
            store: (key, value) => execute('store', key, value),
            delete: key => execute('delete', key),
            onDidChange: events.event
        });
    }
    return {
        context,
        revoke() {
            epoch++;
        }
    };
};
