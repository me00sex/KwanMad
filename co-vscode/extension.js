// Co lang VS Code extension — zero-dependency LSP client.
//
// Spawns `co lsp` over stdio and wires the editor to the language server:
// diagnostics, completion, hover, definition, document symbols.
//
// The extension runs without any npm build step: `co` must be installed and
// on PATH (or configured via coLang.serverPath).

const vscode = require('vscode');
const { spawn } = require('child_process');
const path = require('path');

let serverProcess = null;
let nextRequestId = 1;
const pendingRequests = new Map(); // id -> { resolve }
const diagnosticCollection =
    vscode.languages.createDiagnosticCollection('co-lang');

function serverCommand() {
    const cfg = vscode.workspace.getConfiguration('coLang');
    const configured = cfg.get('serverPath', 'co');
    if (configured && configured !== 'co') {
        return { cmd: configured, base: [] };
    }
    return { cmd: configured, base: [] };
}

function startServer(context) {
    const { cmd, base } = serverCommand();
    const profile = vscode.workspace.getConfiguration('coLang').get('profile', '');
    const args = base.slice();
    if (profile) {
        args.push('-p', profile);
    }
    args.push('lsp');

    serverProcess = spawn(cmd, args, {
        cwd: vscode.workspace.workspaceFolders
            ? vscode.workspace.workspaceFolders[0].uri.fsPath
            : undefined,
    });
    serverProcess.on('error', (err) => {
        vscode.window.showErrorMessage(
            `Co lang language server failed to start ('${cmd} lsp'): ${err.message}`
        );
    });

    // ---- framing helpers ----
    let buffer = Buffer.alloc(0);
    serverProcess.stdout.on('data', (chunk) => {
        buffer = Buffer.concat([buffer, chunk]);
        while (true) {
            const headerEnd = buffer.indexOf('\r\n\r\n');
            if (headerEnd < 0) return;
            const header = buffer.slice(0, headerEnd).toString('utf8');
            const match = /Content-Length:\s*(\d+)/i.exec(header);
            if (!match) {
                buffer = buffer.slice(headerEnd + 4);
                continue;
            }
            const length = parseInt(match[1], 10);
            if (buffer.length < headerEnd + 4 + length) return;
            const body = buffer
                .slice(headerEnd + 4, headerEnd + 4 + length)
                .toString('utf8');
            buffer = buffer.slice(headerEnd + 4 + length);
            try {
                handleMessage(JSON.parse(body));
            } catch (e) {
                console.error('[co-lsp] bad message', e);
            }
        }
    });

    function sendMessage(message) {
        const body = JSON.stringify(message);
        const frame = `Content-Length: ${Buffer.byteLength(body)}\r\n\r\n${body}`;
        serverProcess.stdin.write(frame);
    }

    function sendRequest(method, params) {
        const id = nextRequestId++;
        return new Promise((resolve) => {
            pendingRequests.set(id, { resolve });
            sendMessage({ jsonrpc: '2.0', id, method, params });
        });
    }

    function sendNotification(method, params) {
        sendMessage({ jsonrpc: '2.0', method, params });
    }

    function handleMessage(msg) {
        if (msg.id !== undefined && pendingRequests.has(msg.id)) {
            const { resolve } = pendingRequests.get(msg.id);
            pendingRequests.delete(msg.id);
            resolve(msg.result);
            return;
        }
        if (msg.method === 'textDocument/publishDiagnostics') {
            const uri = vscode.Uri.parse(msg.params.uri);
            const diagnostics = (msg.params.diagnostics || []).map((d) => {
                const range = new vscode.Range(
                    d.range.start.line,
                    d.range.start.character,
                    d.range.end.line,
                    d.range.end.character
                );
                const severity =
                    d.severity === 1 ? vscode.DiagnosticSeverity.Error
                        : d.severity === 2 ? vscode.DiagnosticSeverity.Warning
                            : vscode.DiagnosticSeverity.Information;
                const diag = new vscode.Diagnostic(range, d.message, severity);
                diag.source = d.source || 'co-lsp';
                return diag;
            });
            diagnosticCollection.set(uri, diagnostics);
        }
    }

    function docParams(doc) {
        return {
            textDocument: { uri: doc.uri.toString(), languageId: 'co', version: doc.version, text: doc.getText() },
        };
    }

    // ---- editor wiring ----
    const sync = (doc) => {
        if (doc.languageId === 'co') {
            sendNotification('textDocument/didOpen', { textDocument: docParams(doc) });
        }
    };

    context.subscriptions.push(
        diagnosticCollection,
        vscode.workspace.onDidOpenTextDocument(sync),
        vscode.workspace.onDidChangeTextDocument((event) => {
            if (event.contentChanges.length > 0) {
                sendNotification('textDocument/didChange', {
                    textDocument: { uri: event.document.uri.toString(), version: event.document.version },
                    contentChanges: [{ text: event.document.getText() }],
                });
            }
        }),
        vscode.workspace.onDidCloseTextDocument((doc) => {
            sendNotification('textDocument/didClose', {
                textDocument: { uri: doc.uri.toString() },
            });
            diagnosticCollection.delete(doc.uri);
        }),
        vscode.languages.registerCompletionItemProvider(
            'co',
            {
                provideCompletionItems: (doc, position) =>
                    sendRequest('textDocument/completion', {
                        textDocument: { uri: doc.uri.toString() },
                        position: { line: position.line, character: position.character },
                    }).then((items) => {
                        if (!Array.isArray(items)) return null;
                        return items.map(
                            (it) =>
                                new vscode.CompletionItem(
                                    it.label,
                                    [vscode.CompletionItemKind.Text, vscode.CompletionItemKind.Method,
                                     vscode.CompletionItemKind.Function, vscode.CompletionItemKind.Keyword,
                                     vscode.CompletionItemKind.Variable, vscode.CompletionItemKind.Class][
                                        (it.kind || 1) - 1
                                    ] || vscode.CompletionItemKind.Text
                                )
                        );
                    }),
            },
            '.'
        ),
        vscode.languages.registerHoverProvider('co', {
            provideHover: (doc, position) =>
                sendRequest('textDocument/hover', {
                    textDocument: { uri: doc.uri.toString() },
                    position: { line: position.line, character: position.character },
                }).then((hover) => {
                    if (!hover) return null;
                    return new vscode.Hover(hover.contents.value);
                }),
        }),
        vscode.languages.registerDefinitionProvider('co', {
            provideDefinition: (doc, position) =>
                sendRequest('textDocument/definition', {
                    textDocument: { uri: doc.uri.toString() },
                    position: { line: position.line, character: position.character },
                }).then((locations) => {
                    if (!locations || locations.length === 0) return null;
                    return locations.map((loc) => {
                        const target = vscode.Uri.parse(loc.uri);
                        const range = new vscode.Range(
                            loc.range.start.line,
                            loc.range.start.character,
                            loc.range.end.line,
                            loc.range.end.character
                        );
                        return new vscode.Location(target, range);
                    });
                }),
        }),
        vscode.languages.registerDocumentSymbolProvider('co', {
            provideDocumentSymbols: (doc) =>
                sendRequest('textDocument/documentSymbol', {
                    textDocument: { uri: doc.uri.toString() },
                }).then((symbols) => {
                    if (!Array.isArray(symbols)) return [];
                    return symbols.map(
                        (s) =>
                            new vscode.DocumentSymbol(
                                s.name,
                                '',
                                vscode.SymbolKind.Function,
                                new vscode.Range(
                                    s.range.start.line, s.range.start.character,
                                    s.range.end.line, s.range.end.character
                                ),
                                new vscode.Range(
                                    s.range.start.line, s.range.start.character,
                                    s.range.end.line, s.range.end.character
                                )
                            )
                    );
                }),
        }),
        vscode.commands.registerCommand('coLang.restartServer', () => {
            if (serverProcess) {
                serverProcess.kill();
                serverProcess = null;
            }
            startServer(context);
        })
    );

    // Attach to already-open documents.
    vscode.workspace.textDocuments.forEach(sync);

    return { sendRequest, sendNotification };
}

let active = null;

function activate(context) {
    active = startServer(context);
}

function deactivate() {
    if (serverProcess) {
        serverProcess.kill();
        serverProcess = null;
    }
}

module.exports = { activate, deactivate };
