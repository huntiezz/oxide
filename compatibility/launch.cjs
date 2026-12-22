// Optional, explicitly invoked bridge. Never search a workspace, PATH, or
// package settings for a binary. Accept only the configured absolute override
// or a file inside the installation beside a real "workbench" directory.
'use strict';
const fs = require('node:fs');
const path = require('node:path');

function executable(file,platform) {
    if (!file || !path.isAbsolute(file)) return false;
    try {
        if (!fs.statSync(file).isFile()) return false;
        if (platform==='win32') return path.extname(file).toLowerCase()==='.exe';
        fs.accessSync(file,fs.constants.X_OK);
        return true;
    } catch { return false; }
}

function nativeBinary(appRoot,platform,override) {
    if (override) return executable(override,platform) ? override : undefined;
    if (!appRoot || !path.isAbsolute(appRoot)) return undefined;
    const mac=platform==='darwin';
    const workbench=path.resolve(appRoot,mac?'../../../..':'../..');
    if (path.basename(workbench).toLowerCase()!=='workbench') return undefined;
    const root=path.dirname(workbench);
    const names=mac ? ['Oxide.app/Contents/MacOS/oxide','oxide'] :
        [platform==='win32'?'oxide.exe':'oxide'];
    return names.map(n=>path.join(root,n)).find(file=>{
        if (!executable(file,platform)) return false;
        try {
            const rel=path.relative(fs.realpathSync(root),fs.realpathSync(file));
            return !!rel && !path.isAbsolute(rel) && !rel.split(path.sep).includes('..');
        } catch { return false; }
    });
}

function argumentsFor(workspace,editor) {
    const file=workspace.workspaceFile;
    const active=editor?.document.uri;
    const folder=active ? workspace.getWorkspaceFolder(active) : workspace.workspaceFolders?.[0];
    const args=[];
    if (file?.scheme==='file' && path.isAbsolute(file.fsPath) && path.extname(file.fsPath).toLowerCase()==='.code-workspace')
        args.push(file.fsPath);
    else if (folder?.uri.scheme==='file' && path.isAbsolute(folder.uri.fsPath))
        args.push(folder.uri.fsPath);
    if (active?.scheme==='file' && path.isAbsolute(active.fsPath) && active.fsPath!==args[0]) {
        const pos=editor.selection.active;
        // VS Code columns count UTF-16 code units. Oxide addresses scalar columns.
        const col=Array.from(editor.document.lineAt(pos.line).text.slice(0,pos.character)).length+1;
        args.push('--goto',active.fsPath+':'+(pos.line+1)+':'+col);
    }
    return args;
}
module.exports={nativeBinary,argumentsFor};
