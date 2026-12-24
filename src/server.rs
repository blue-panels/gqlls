//! The loop of the server: the messages of LSP over stdio, one after the other.
//!
//! initializationOptions, all optional:
//!
//!   { "schema": "path" }          the schema, SDL or the JSON of an introspection; from the root
//!                                 when it is not absolute.  Without it, schema.graphql,
//!                                 schema.graphqls, schema.gql or schema.json of the root
//!
//! Notifications of gqlls, from the client:
//!
//!   gqlls/reloadSchema   { "schema"?: path }: the schema read again, from that file when one is
//!                        given; the problems of the open files told again by it
//!
//! A file of the schema changed, as workspace/didChangeWatchedFiles or a save in the editor tells,
//! is read again too.
//!
//! Requests of gqlls: gqlls/operation, gqlls/variables and gqlls/variablesFill
//! (operation.rs), gqlls/typeEdit
//! and gqlls/typeAt (typeedit.rs).

use crate::diagnostics;
use crate::project::Document;
use crate::workspace::{Workspace, uri_path};
use lsp_server::{Connection, ErrorCode, Message, Notification, Request, Response};
use lsp_types::notification::Notification as _;
use lsp_types::{
    PublishDiagnosticsParams, ServerCapabilities, TextDocumentSyncCapability, TextDocumentSyncKind,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::PathBuf;

const NO_QUERY: &str = "no such file, or no query there";
pub const RELOAD_SCHEMA: &str = "gqlls/reloadSchema";

fn capabilities() -> ServerCapabilities {
    ServerCapabilities {
        text_document_sync: Some(TextDocumentSyncCapability::Options(
            lsp_types::TextDocumentSyncOptions {
                open_close: Some(true),
                change: Some(TextDocumentSyncKind::FULL),
                save: Some(lsp_types::TextDocumentSyncSaveOptions::Supported(true)),
                ..lsp_types::TextDocumentSyncOptions::default()
            },
        )),
        completion_provider: Some(lsp_types::CompletionOptions {
            // a selection, arguments, a value, a variable, a directive, a spread, the next word
            // a quote: a key or a value in the JSON of the variables
            trigger_characters: Some(["{", "(", ":", "$", "@", ".", " ", "\""].map(String::from).to_vec()),
            ..lsp_types::CompletionOptions::default()
        }),
        hover_provider: Some(lsp_types::HoverProviderCapability::Simple(true)),
        definition_provider: Some(lsp_types::OneOf::Left(true)),
        references_provider: Some(lsp_types::OneOf::Left(true)),
        document_symbol_provider: Some(lsp_types::OneOf::Left(true)),
        rename_provider: Some(lsp_types::OneOf::Right(lsp_types::RenameOptions {
            prepare_provider: Some(true),
            work_done_progress_options: lsp_types::WorkDoneProgressOptions::default(),
        })),
        code_action_provider: Some(lsp_types::CodeActionProviderCapability::Options(lsp_types::CodeActionOptions {
            code_action_kinds: Some(vec![lsp_types::CodeActionKind::REFACTOR_EXTRACT]),
            ..lsp_types::CodeActionOptions::default()
        })),
        document_formatting_provider: Some(lsp_types::OneOf::Left(true)),
        document_range_formatting_provider: Some(lsp_types::OneOf::Left(true)),
        ..ServerCapabilities::default()
    }
}

/// A place in a file
#[derive(Deserialize)]
struct At {
    #[serde(flatten)]
    at: lsp_types::TextDocumentPositionParams,
}

impl At {
    /// The path, the text and the byte offset; None when there is no such file, or no query there
    fn read(&self, ws: &Workspace) -> Option<(PathBuf, String, usize)> {
        let path = uri_path(self.at.text_document.uri.as_str())?;
        let doc = ws.document(&path)?;
        let offset = crate::text::LineIndex::new(&doc.text).offset(self.at.position);
        // in code, but in no query of it
        doc.is_query(offset).then(|| (path, doc.text.clone(), offset))
    }
}

#[derive(Deserialize)]
struct OperationParams {
    #[serde(flatten)]
    at: At,
    range: Option<lsp_types::Range>,
}

#[derive(Deserialize)]
struct VariablesParams {
    #[serde(flatten)]
    at: At,
    #[serde(default)]
    variables: String,
    #[serde(default)]
    offset: usize,
    #[serde(default)]
    asked: bool,
}

#[derive(Deserialize)]
struct VariablesFillParams {
    text: String,
    offset: usize,
    #[serde(default)]
    variables: String,
}

#[derive(Deserialize)]
struct TypeEditParams {
    text: String,
    offset: usize,
    #[serde(rename = "type")]
    ty: String,
    mode: String,
    #[serde(default)]
    fields: Vec<String>,
    root: Option<String>,
    field: Option<String>,
}

#[derive(Deserialize)]
struct TypeAtParams {
    text: String,
    offset: usize,
}

#[derive(Deserialize)]
struct Bytes {
    from: usize,
    to: usize,
}

#[derive(Deserialize)]
struct ExtractParams {
    text: String,
    offset: usize,
    range: Option<Bytes>,
    #[serde(default)]
    variables: String,
}

/// What may be done at a range of a file
fn actions(ws: &Workspace, p: &lsp_types::CodeActionParams) -> Vec<lsp_types::CodeActionOrCommand> {
    use lsp_types::CodeActionKind as Kind;
    let wanted = |only: &Vec<Kind>| only.iter().any(|k| Kind::REFACTOR_EXTRACT.as_str().starts_with(k.as_str()));
    if !p.context.only.as_ref().is_none_or(wanted) {
        return vec![];
    }
    let Some(schema) = ws.schema.as_ref() else { return vec![] };
    let uri = &p.text_document.uri;
    let Some(doc) = uri_path(uri.as_str()).and_then(|p| ws.document(&p)) else { return vec![] };
    let text = &doc.text;
    let index = crate::text::LineIndex::new(text);
    let range = index.offset(p.range.start)..index.offset(p.range.end);
    if !doc.is_query(range.start) {
        return vec![];
    }
    let Some(found) = crate::extract::is_there(schema, text, range) else { return vec![] };
    let edits = found.edits.into_iter().map(|e| lsp_types::TextEdit {
        range: lsp_types::Range::new(index.position(e.from), index.position(e.to)),
        new_text: e.text,
    });
    #[allow(clippy::mutable_key_type)]
    let changes = std::collections::HashMap::from([(uri.clone(), edits.collect())]);
    vec![lsp_types::CodeActionOrCommand::CodeAction(lsp_types::CodeAction {
        title: "Values to variables".to_string(),
        kind: Some(Kind::REFACTOR_EXTRACT),
        edit: Some(lsp_types::WorkspaceEdit { changes: Some(changes), ..lsp_types::WorkspaceEdit::default() }),
        ..lsp_types::CodeAction::default()
    })]
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RenameParams {
    uri: String,
    text: String,
    offset: usize,
    new_name: Option<String>,
    #[serde(default)]
    variables: String,
}

/// The edits of a file of code by the bytes of the code, not of the text of its queries
fn in_code(ws: &Workspace, file: &mut crate::rename::File) {
    let Some(doc) = ws.document(&file.path) else { return };
    let Some(code) = &doc.code else { return };
    let (queries, source) = (crate::text::LineIndex::new(&doc.text), crate::text::LineIndex::new(&code.source));
    for e in &mut file.edits {
        e.from = source.offset(queries.position(e.from));
        e.to = source.offset(queries.position(e.to));
    }
}

fn workspace_edit(ws: &Workspace, files: Vec<crate::rename::File>) -> lsp_types::WorkspaceEdit {
    #[allow(clippy::mutable_key_type)]
    let mut changes = std::collections::HashMap::new();
    for f in files {
        let (Some(text), Ok(uri)) = (ws.text_of(&f.path), crate::workspace::path_uri(&f.path).parse()) else { continue };
        let index = crate::text::LineIndex::new(&text);
        let edits: Vec<lsp_types::TextEdit> = f
            .edits
            .into_iter()
            .map(|e| lsp_types::TextEdit {
                range: lsp_types::Range::new(index.position(e.from), index.position(e.to)),
                new_text: e.text,
            })
            .collect();
        changes.insert(uri, edits);
    }
    lsp_types::WorkspaceEdit { changes: Some(changes), ..lsp_types::WorkspaceEdit::default() }
}

#[derive(Deserialize)]
struct FormatParams {
    text: String,
}

/// The edits that lay out a file, or the definitions of a range of it
fn formatting(
    ws: &Workspace,
    file: &lsp_types::TextDocumentIdentifier,
    range: Option<lsp_types::Range>,
    options: &lsp_types::FormattingOptions,
) -> Vec<lsp_types::TextEdit> {
    // the queries in code are laid out as the code is, by its own tools
    let path = uri_path(file.uri.as_str()).filter(|p| !crate::embedded::is_code(p));
    let Some(text) = path.and_then(|p| ws.text_of(&p)) else { return vec![] };
    let index = crate::text::LineIndex::new(&text);
    let range = range.map(|r| index.offset(r.start)..index.offset(r.end)).unwrap_or(0..text.len());
    let unit = if options.insert_spaces { " ".repeat(options.tab_size.clamp(1, 16) as usize) } else { "\t".to_string() };
    crate::format::edits(&text, range, &unit)
        .into_iter()
        .map(|e| lsp_types::TextEdit {
            range: lsp_types::Range::new(index.position(e.from), index.position(e.to)),
            new_text: e.text,
        })
        .collect()
}

#[derive(Deserialize)]
struct ResponseValuesParams {
    query: String,
    body: String,
}

/// The answer to a request: of its parameters read, or that they do not read
fn answer<P: DeserializeOwned, R: Serialize>(req: Request, f: impl FnOnce(P) -> Result<R, String>) -> Response {
    let fail = |id, code: ErrorCode, message| Response::new_err(id, code as i32, message);
    match serde_json::from_value::<P>(req.params) {
        Err(e) => fail(req.id, ErrorCode::InvalidParams, format!("{}: {e}", req.method)),
        Ok(params) => match f(params) {
            Ok(result) => Response::new_ok(req.id, result),
            Err(message) => fail(req.id, ErrorCode::RequestFailed, message),
        },
    }
}

/// The path of the schema of a value: a string, or { "path": ... }
fn schema_path(v: &Value) -> Option<PathBuf> {
    v.as_str()
        .or_else(|| v.get("path").and_then(Value::as_str))
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

fn root_of(init: &Value) -> Option<PathBuf> {
    if let Some(p) = init.get("rootUri").and_then(Value::as_str).and_then(uri_path) {
        return Some(p);
    }
    init.get("workspaceFolders")
        .and_then(Value::as_array)
        .and_then(|f| f.first())
        .and_then(|f| f.get("uri"))
        .and_then(Value::as_str)
        .and_then(uri_path)
}

struct Server {
    connection: Connection,
    ws: Workspace,
}

impl Server {
    fn notify(&self, method: &str, params: impl serde::Serialize) {
        let n = Notification::new(method.to_string(), params);
        let _ = self.connection.sender.send(Message::Notification(n));
    }

    fn log(&self, message: &str) {
        self.notify(
            lsp_types::notification::LogMessage::METHOD,
            lsp_types::LogMessageParams { typ: lsp_types::MessageType::INFO, message: message.to_string() },
        );
    }

    /// The problems of an open file, told to the client
    fn publish(&self, doc: &Document) {
        let diagnostics = diagnostics::of_file(&self.ws, &doc.path, &doc.text);
        let Ok(uri) = crate::workspace::path_uri(&doc.path).parse() else { return };
        self.notify(
            lsp_types::notification::PublishDiagnostics::METHOD,
            PublishDiagnosticsParams { uri, diagnostics, version: None },
        );
    }

    fn publish_all(&self) {
        for doc in self.ws.opened() {
            self.publish(doc);
        }
    }

    fn reload_schema(&mut self) {
        self.ws.load_schema();
        match (&self.ws.schema_error, &self.ws.schema) {
            (Some(e), _) => self.log(&format!("gqlls: {e}")),
            (None, Some(s)) => {
                let note = self.ws.schema_note.as_ref().map(|n| format!(", but is not valid: {n}"));
                self.log(&format!("gqlls: the schema has {} types{}", s.types.len(), note.unwrap_or_default()));
            }
            _ => {}
        }
        self.publish_all();
    }

    fn on_notification(&mut self, n: Notification) {
        let params = &n.params;
        let path_of = |p: &Value| {
            p.get("textDocument").and_then(|d| d.get("uri")).and_then(Value::as_str).and_then(uri_path)
        };
        match n.method.as_str() {
            "textDocument/didOpen" => {
                if let (Some(path), Some(text)) = (
                    path_of(params),
                    params.get("textDocument").and_then(|d| d.get("text")).and_then(Value::as_str),
                ) {
                    self.ws.put(path, text.to_string());
                    // a fragment of it may be of the others
                    self.publish_all();
                }
            }
            "textDocument/didChange" => {
                // the whole text, as the server asks
                let text = params
                    .get("contentChanges")
                    .and_then(Value::as_array)
                    .and_then(|c| c.last())
                    .and_then(|c| c.get("text"))
                    .and_then(Value::as_str);
                if let (Some(path), Some(text)) = (path_of(params), text) {
                    self.ws.put(path, text.to_string());
                    self.publish_all();
                }
            }
            "textDocument/didClose" => {
                if let Some(path) = path_of(params) {
                    self.ws.close(&path);
                    if let Ok(uri) = crate::workspace::path_uri(&path).parse() {
                        self.notify(
                            lsp_types::notification::PublishDiagnostics::METHOD,
                            PublishDiagnosticsParams { uri, diagnostics: vec![], version: None },
                        );
                    }
                    self.publish_all();
                }
            }
            "textDocument/didSave" => {
                self.ws.look_again();
                // none known yet: it may be this one
                let path = path_of(params);
                if path.is_some() && (path == self.ws.schema_path || self.ws.schema_path.is_none()) {
                    self.reload_schema();
                } else {
                    // the disk was looked at again: the others may see another fragment there
                    self.publish_all();
                }
            }
            "workspace/didChangeWatchedFiles" => {
                self.ws.look_again();
                let changed = params.get("changes").and_then(Value::as_array).is_some_and(|c| {
                    c.iter().filter_map(|c| c.get("uri").and_then(Value::as_str)).filter_map(uri_path).any(
                        |p| Some(&p) == self.ws.schema_path.as_ref(),
                    )
                });
                if changed {
                    self.reload_schema();
                } else {
                    self.publish_all();
                }
            }
            crate::values::FORGET_VALUES => self.ws.values.forget(),
            RELOAD_SCHEMA => {
                if let Some(path) = params.get("schema").and_then(schema_path) {
                    self.ws.set_schema_path(path);
                }
                self.reload_schema();
            }
            _ => {}
        }
    }

    fn on_request(&mut self, req: Request) -> Response {
        let ws = &mut self.ws;
        match req.method.as_str() {
            "textDocument/completion" => answer(req, |p: At| {
                let place = p.read(ws);
                Ok(place.map(|(path, text, offset)| crate::complete::at(ws, &path, &text, offset)).unwrap_or_default())
            }),
            "textDocument/hover" => answer(req, |p: At| {
                let hover = p.read(ws).and_then(|(path, text, offset)| crate::navigate::hover(ws, &path, &text, offset));
                Ok(hover.map(|(markdown, range)| lsp_types::Hover {
                    contents: lsp_types::HoverContents::Markup(lsp_types::MarkupContent {
                        kind: lsp_types::MarkupKind::Markdown,
                        value: markdown,
                    }),
                    range: Some(range),
                }))
            }),
            "textDocument/definition" => answer(req, |p: At| {
                Ok(p.read(ws).and_then(|(path, text, offset)| crate::navigate::definition(ws, &path, &text, offset)))
            }),
            "textDocument/references" => answer(req, |p: lsp_types::ReferenceParams| {
                let declaration = p.context.include_declaration;
                let place = At { at: p.text_document_position }.read(ws);
                Ok(place
                    .map(|(path, text, offset)| crate::navigate::references(ws, &path, &text, offset, declaration))
                    .unwrap_or_default())
            }),
            "textDocument/documentSymbol" => answer(req, |p: lsp_types::DocumentSymbolParams| {
                let text = uri_path(p.text_document.uri.as_str()).and_then(|p| ws.text_of(&p));
                Ok(crate::symbols::of(&text.unwrap_or_default()))
            }),
            "textDocument/formatting" => answer(req, |p: lsp_types::DocumentFormattingParams| {
                Ok(formatting(ws, &p.text_document, None, &p.options))
            }),
            "textDocument/rangeFormatting" => answer(req, |p: lsp_types::DocumentRangeFormattingParams| {
                Ok(formatting(ws, &p.text_document, Some(p.range), &p.options))
            }),
            "textDocument/prepareRename" => answer(req, |p: At| {
                let (_, text, offset) = p.read(ws).ok_or(NO_QUERY)?;
                let t = crate::rename::target(&text, offset)?;
                let index = crate::text::LineIndex::new(&text);
                let range = lsp_types::Range::new(index.position(t.range.start), index.position(t.range.end));
                Ok(json!({ "range": range, "placeholder": t.name }))
            }),
            "textDocument/rename" => answer(req, |p: lsp_types::RenameParams| {
                ws.look_again();
                let (path, text, offset) = At { at: p.text_document_position }.read(ws).ok_or(NO_QUERY)?;
                let done = crate::rename::rename(ws, &path, &text, offset, &p.new_name, None)?;
                Ok(workspace_edit(ws, done.files))
            }),
            crate::rename::RENAME => answer(req, |p: RenameParams| {
                ws.look_again();
                let path = uri_path(&p.uri).ok_or(NO_QUERY)?;
                let Some(new) = &p.new_name else {
                    let t = crate::rename::target(&p.text, p.offset)?;
                    return Ok(json!({ "kind": t.kind, "name": t.name }));
                };
                let mut done = crate::rename::rename(ws, &path, &p.text, p.offset, new, Some(&p.variables))?;
                for f in &mut done.files {
                    in_code(ws, f);
                }
                serde_json::to_value(done).map_err(|e| e.to_string())
            }),
            "textDocument/codeAction" => answer(req, |p: lsp_types::CodeActionParams| Ok(actions(ws, &p))),
            crate::extract::EXTRACT => answer(req, |p: ExtractParams| {
                let schema = ws.schema.as_ref().ok_or("No schema: GraphQL > Update schema...")?;
                let range = p.range.map(|r| r.from..r.to);
                crate::extract::extract(schema, &p.text, p.offset, range, crate::extract::To::Json(&p.variables))
            }),
            crate::format::FORMAT => answer(req, |p: FormatParams| {
                let edits = crate::format::edits(&p.text, 0..p.text.len(), "  ");
                Ok(json!({ "edits": edits }))
            }),
            crate::operation::OPERATION => answer(req, |p: OperationParams| {
                // what goes to a server is of the files as they are now
                ws.look_again();
                let (path, text, offset) = p.at.read(ws).ok_or(NO_QUERY)?;
                let index = crate::text::LineIndex::new(&text);
                let range = p.range.map(|r| (index.offset(r.start), index.offset(r.end)));
                crate::operation::operation(ws, &path, &text, offset, range)
            }),
            crate::operation::VARIABLES => answer(req, |p: VariablesParams| {
                let place = p.at.read(ws);
                Ok(place
                    .map(|(_, text, offset)| {
                        crate::operation::variables(ws, &text, offset, &p.variables, p.offset, p.asked)
                    })
                    .unwrap_or_default())
            }),
            crate::operation::VARIABLES_FILL => answer(req, |p: VariablesFillParams| {
                let schema = ws.schema.as_ref();
                let json = schema.and_then(|s| crate::operation::fill(s, &p.text, p.offset, &p.variables));
                Ok(json!({ "variables": json }))
            }),
            crate::typeedit::TYPE_EDIT => answer(req, |p: TypeEditParams| {
                let schema = ws.schema.as_ref().ok_or("No schema: GraphQL > Update schema...")?;
                let root_field = p.root.as_deref().zip(p.field.as_deref()).filter(|(r, f)| !r.is_empty() && !f.is_empty());
                crate::typeedit::type_edit(schema, &p.text, p.offset, &p.ty, &p.mode, &p.fields, root_field)
            }),
            crate::typeedit::TYPE_AT => answer(req, |p: TypeAtParams| {
                let ty = ws.schema.as_ref().and_then(|s| crate::typeedit::type_at(s, &p.text, p.offset));
                Ok(json!({ "type": ty }))
            }),
            crate::values::RESPONSE_VALUES => answer(req, |p: ResponseValuesParams| {
                let types = match ws.schema.as_ref() {
                    Some(schema) => ws.values.take(schema, &p.query, &p.body),
                    None => 0,
                };
                Ok(json!({ "types": types }))
            }),
            _ => {
                let message = format!("gqlls has no {}", req.method);
                Response::new_err(req.id, ErrorCode::MethodNotFound as i32, message)
            }
        }
    }

    fn run(&mut self) -> Result<(), Box<dyn std::error::Error + Sync + Send>> {
        while let Ok(message) = self.connection.receiver.recv() {
            self.ws.tick();
            match message {
                Message::Request(req) => {
                    if self.connection.handle_shutdown(&req)? {
                        return Ok(());
                    }
                    let response = self.on_request(req);
                    self.connection.sender.send(Message::Response(response))?;
                }
                Message::Notification(n) => self.on_notification(n),
                Message::Response(_) => {}
            }
        }
        Ok(())
    }
}

/// The server on stdio, until the client says exit
pub fn serve() -> Result<(), Box<dyn std::error::Error + Sync + Send>> {
    let (connection, io) = Connection::stdio();
    let caps = serde_json::to_value(capabilities())?;
    let init = connection.initialize(caps)?;
    let mut ws = Workspace::new(None, root_of(&init));
    if let Some(opts) = init.get("initializationOptions") {
        if let Some(path) = opts.get("schema").and_then(schema_path) {
            ws.set_schema_path(path);
        }
    }
    let mut server = Server { connection, ws };
    server.reload_schema();
    server.run()?;
    drop(server);
    io.join()?;
    Ok(())
}
