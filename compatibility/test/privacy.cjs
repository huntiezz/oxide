// Use the public API from both the VS Code test runner and an ordinary,
// installed extension in a new portable profile. Only hashes leave the host.
'use strict';
const v = require('vscode');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const {createHash} = require('node:crypto');
const path = require('node:path');
const uuid=/^[a-f0-9]{8}-[a-f0-9]{4}-4[a-f0-9]{3}-[89ab][a-f0-9]{3}-[a-f0-9]{12}$/i;
const digest = value=>createHash('sha256').update(value).digest('hex');

function verifyPrivacy(imported=false) {
    assert.equal(v.env.appName,'Oxide Workbench');
    assert.equal(v.env.uriScheme,'oxide-workbench');
    assert.equal(v.env.isTelemetryEnabled,false);
    const config=v.workspace.getConfiguration();
    const settings={
        'telemetry.telemetryLevel':imported?'all':'off',
        'telemetry.enableTelemetry':imported,
        'telemetry.enableCrashReporter':imported,
        'workbench.enableExperiments':false,
        'telemetry.feedback.enabled':false,
        'workbench.welcomePage.experimentalOnboarding':false,
        'chat.disableAIFeatures':true,
        'extensions.autoUpdate':'off',
        'extensions.autoCheckUpdates':false,
        'workbench.experimental.modernUI':true,
        'workbench.list.smoothScrolling':true,
        'editor.smoothScrolling':true,
        'editor.cursorBlinking':'smooth'
    };
    for(const [key,value] of Object.entries(settings)) assert.equal(config.get(key),value,key);
    for(const [key,value] of Object.entries({
        DO_NOT_TRACK:'1',NO_TELEMETRY:'1',OTEL_SDK_DISABLED:'true',
        VSCODE_TELEMETRY_LEVEL:'off',DISABLE_TELEMETRY:'1'
    })) assert.equal(process.env[key],value,key);

    const {machineId,sessionId}=v.env;
    assert.ok(uuid.test(machineId) && uuid.test(sessionId),'expected ephemeral UUIDs');
    assert.ok(machineId===v.env.machineId && sessionId===v.env.sessionId && machineId!==sessionId);
    let sends=0;
    const logger=v.env.createTelemetryLogger({
        sendEventData(){sends++;},
        sendErrorData(){sends++;}
    });
    try {
        assert.equal(logger.isUsageEnabled,false);
        assert.equal(logger.isErrorsEnabled,false);
        logger.logUsage('oxide.test');
        logger.logError(new Error('oxide.test'));
    } finally {logger.dispose();}
    assert.equal(sends,0,'telemetry sender invoked');
    return {machine:digest(machineId),session:digest(sessionId)};
}
exports.verifyPrivacy=verifyPrivacy;

// Never issue the close command unless this is the dedicated, isolated
// workbench launched by test.mjs. No files belonging to the user are opened.
exports.activate=async context=>{
    const dir=process.env.OXIDE_PRIVACY_FIXTURE;
    assert.ok(dir && path.isAbsolute(dir) && /^oxide-privacy-[A-Za-z0-9]+$/.test(path.basename(dir)));
    assert.equal(v.env.uriScheme,'oxide-workbench');
    assert.equal(path.relative(dir,process.env.VSCODE_PORTABLE),'');
    assert.equal(path.relative(path.join(dir,'fixture'),v.workspace.workspaceFolders[0].uri.fsPath),'');
    assert.equal(path.relative(path.join(dir,'extensions','oxide.privacy-probe-1.0.0'),context.extensionPath),'');
    const stage=process.env.OXIDE_PRIVACY_STAGE;
    assert.ok(['initial','imported'].includes(stage));
    const result=path.join(dir,stage+'.json');
    try {
        assert.equal(path.relative(path.join(dir,'user-data','User','globalStorage','oxide.privacy-probe'),context.globalStorageUri.fsPath),'');
        fs.writeFileSync(result,JSON.stringify(verifyPrivacy(stage==='imported')),{flag:'wx'});
    } catch (error) {
        fs.writeFileSync(result,JSON.stringify({error:error.message}),{flag:'wx'});
    }
    await v.commands.executeCommand('workbench.action.quit');
};
