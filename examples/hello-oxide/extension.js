'use strict';
const vscode = require('vscode');

function greeting() {
    return new vscode.SnippetString()
        .appendText('Hello, ')
        .appendPlaceholder('world')
        .appendText('!')
        .appendTabstop(0);
}

exports.activate = context => {
    context.subscriptions.push(
        vscode.commands.registerCommand('hello-oxide.greet', async () => {
            const editor = vscode.window.activeTextEditor;
            if (!editor) return vscode.window.showInformationMessage('Open a file to insert a greeting.');
            await editor.insertSnippet(greeting());
        }),
        vscode.languages.registerCompletionItemProvider({ scheme: 'file' }, {
            provideCompletionItems() {
                const item = new vscode.CompletionItem('oxhello', vscode.CompletionItemKind.Snippet);
                item.detail = 'Insert a greeting';
                item.documentation = 'Press Tab to finish editing the name.';
                item.insertText = greeting();
                return [item];
            }
        })
    );
};
