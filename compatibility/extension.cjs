// No startup action. Launch only on an explicit Oxide command.
'use strict';
const vscode = require('vscode');
const path = require('node:path');
const { spawn } = require('node:child_process');
const { nativeBinary, argumentsFor } = require('./launch.cjs');

exports.activate = context => {
    context.subscriptions.push(vscode.commands.registerCommand('oxide.openNative', async () => {
        const exe = nativeBinary(vscode.env.appRoot,process.platform,process.env.OXIDE_NATIVE_BINARY);
        if (!exe) {
            const response = await vscode.window.showInformationMessage(
                'Put the workbench folder beside the native Oxide executable, or set OXIDE_NATIVE_BINARY to its full path.', 'Download Oxide');
            if (response) await vscode.env.openExternal(vscode.Uri.parse('https://oxide-editor.vercel.app/'));
            return;
        }
        const editor = vscode.window.activeTextEditor;
        if (editor?.document.uri.scheme==='file' && editor.document.isDirty) {
            const answer = await vscode.window.showWarningMessage('Save your changes before opening the file in Oxide?', 'Save and Open', 'Open Saved Version');
            if (!answer || (answer === 'Save and Open' && !await editor.document.save())) return;
        }
        const args=argumentsFor(vscode.workspace,editor);
        const env={...process.env};
        for (const key of ['ELECTRON_RUN_AS_NODE','NODE_OPTIONS','NODE_PATH','VSCODE_IPC_HOOK_CLI','VSCODE_ESM_ENTRYPOINT','VSCODE_PORTABLE'])
            delete env[key];
        await new Promise((resolve,reject) => {
            const child=spawn(exe,args,{cwd:path.dirname(exe),shell:false,stdio:'ignore',detached:true,env});
            child.once('error',reject);
            child.once('spawn',()=>{child.unref();resolve();});
        }).catch(e=>vscode.window.showErrorMessage('Could not launch Oxide. '+e.message));
    }));
};
