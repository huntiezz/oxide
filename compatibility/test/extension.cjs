'use strict';
const vscode = require('vscode');
exports.activate = context => {
    context.subscriptions.push(vscode.commands.registerCommand('oxideProbe.persist',async value=>{
        await context.workspaceState.update('workspace',value);
        await context.globalState.update('global',value);
        return {
            workspace:context.workspaceState.get('workspace'),
            global:context.globalState.get('global'),
            mode:context.extensionMode,
            storage:context.storageUri?.fsPath,
            globalStorage:context.globalStorageUri.fsPath
        };
    }));
    return { activated:true };
};
