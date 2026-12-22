'use strict';
const {test}=require('node:test');
const assert=require('node:assert/strict');
const fs=require('node:fs');
const path=require('node:path');
const {nativeBinary,argumentsFor}=require('../launch.cjs');

const root=path.resolve('Oxide Test');
const file=fsPath=>({scheme:'file',fsPath});
const folder={uri:file(path.join(root,'Space & Code'))};

test('The bridge resolves binaries only inside the installation or by explicit override', t=>{
    const candidates=new Set();
    t.mock.method(fs,'statSync',f=>({isFile:()=>candidates.has(f)}));
    t.mock.method(fs,'accessSync',f=>assert.ok(candidates.has(f)));
    t.mock.method(fs,'realpathSync',f=>f);
    for(const [platform,resources,binary] of [
        ['win32','resources/app','oxide.exe'],
        ['linux','resources/app','oxide'],
        ['darwin','Oxide Workbench.app/Contents/Resources/app','Oxide.app/Contents/MacOS/oxide']
    ]) {
        const app=path.join(root,'workbench',resources);
        const exe=path.join(root,binary);
        assert.equal(nativeBinary(app,platform),undefined);
        candidates.add(exe);
        assert.equal(nativeBinary(app,platform),exe);
        assert.equal(nativeBinary(app,platform,'relative/oxide'),undefined);
        assert.equal(nativeBinary(path.join(root,'other',resources),platform),undefined);
        assert.equal(nativeBinary(undefined,platform,exe),exe);
        candidates.clear();
    }
    const win=path.join(root,'workbench','resources','app');
    const binary=path.join(root,'oxide.exe');
    candidates.add(binary);
    t.mock.method(fs,'realpathSync',f=>f===binary?path.resolve('outside','oxide.exe'):f);
    assert.equal(nativeBinary(win,'win32'),undefined);
});

test('Folder, named multi-root workspace, Unicode scalar columns and unsaved URI handling',()=>{
    const workspace={getWorkspaceFolder:()=>folder,workspaceFolders:[folder]};
    const active=path.join(folder.uri.fsPath,'odd #name.ts');
    const editor={
        document:{uri:file(active),lineAt:()=>({text:'a\u{1F98A}b'})},
        selection:{active:{line:3,character:3}}
    };
    assert.deepEqual(argumentsFor(workspace),[folder.uri.fsPath]);
    assert.deepEqual(argumentsFor(workspace,editor),[folder.uri.fsPath,'--goto',active+':4:3']);
    const named=path.join(root,'current.code-workspace');
    workspace.workspaceFile=file(named);
    assert.deepEqual(argumentsFor(workspace,editor),[named,'--goto',active+':4:3']);
    editor.document.uri={scheme:'untitled'};
    assert.deepEqual(argumentsFor(workspace,editor),[named]);
    assert.deepEqual(argumentsFor({workspaceFolders:[]}),[]);
});
