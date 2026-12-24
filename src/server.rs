//! The loop of the server: the messages of LSP over stdio, one after the other.
//!
//! initializationOptions, all optional:
//!
//!   { "schema": "path" }          the schema, SDL or the JSON of an introspection; from the root
//!                                 when it is not absolute.  Without it, schema.graphql,
//!                                 schema.graphqls, schema.gql or schema.json of the root
//!   { "variablesBlock": false }   the variables are the client's, in a file of its own: no
//!                                 block "# @variables" put into the file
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
use crate::workspace::{Workspace, uri_path};
use lsp_server::{Connection, Message, Notification};
use lsp_types::notification::Notification as _;
use lsp_types::{
    PublishDiagnosticsParams, ServerCapabilities, TextDocumentSyncCapability, TextDocumentSyncKind,
};
use serde_json::Value;
use std::path::PathBuf;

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
        ..ServerCapabilities::default()
    }
}

/// The file and the byte offset of the textDocument and position of the params of a request
fn file_offset(ws: &Workspace, params: &Value) -> Option<(PathBuf, String, usize)> {
    let path = params.get("textDocument")?.get("uri")?.as_str().and_then(uri_path)?;
    let position: lsp_types::Position = serde_json::from_value(params.get("position")?.clone()).ok()?;
    let text = ws.text_of(&path)?;
    let offset = crate::text::LineIndex::new(&text).offset(position);
    Some((path, text, offset))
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
    fn publish(&self, path: &PathBuf) {
        let Some(doc) = self.ws.opened().find(|d| d.path == *path) else { return };
        let diagnostics = diagnostics::of_file(&self.ws, path, &doc.text);
        let uri = crate::workspace::path_uri(path);
        let Ok(uri) = uri.parse() else { return };
        self.notify(
            lsp_types::notification::PublishDiagnostics::METHOD,
            PublishDiagnosticsParams { uri, diagnostics, version: None },
        );
    }

    fn publish_all(&self) {
        let paths: Vec<PathBuf> = self.ws.opened().map(|d| d.path.clone()).collect();
        for p in &paths {
            self.publish(p);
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
                // none known yet: it may be this one
                let path = path_of(params);
                if path.is_some() && (path == self.ws.schema_path || self.ws.schema_path.is_none()) {
                    self.reload_schema();
                }
            }
            "workspace/didChangeWatchedFiles" => {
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

    fn run(&mut self) -> Result<(), Box<dyn std::error::Error + Sync + Send>> {
        while let Ok(message) = self.connection.receiver.recv() {
            self.ws.look_again();
            match message {
                Message::Request(req) => {
                    if self.connection.handle_shutdown(&req)? {
                        return Ok(());
                    }
                    let response = match req.method.as_str() {
                        "textDocument/completion" => {
                            let items = file_offset(&self.ws, &req.params)
                                .map(|(path, text, offset)| crate::complete::at(&self.ws, &path, &text, offset))
                                .unwrap_or_default();
                            lsp_server::Response::new_ok(req.id, items)
                        }
                        "textDocument/hover" => {
                            let hover = file_offset(&self.ws, &req.params).and_then(|(path, text, offset)| {
                                crate::navigate::hover(&self.ws, &path, &text, offset)
                            });
                            let hover = hover.map(|(markdown, range)| lsp_types::Hover {
                                contents: lsp_types::HoverContents::Markup(lsp_types::MarkupContent {
                                    kind: lsp_types::MarkupKind::Markdown,
                                    value: markdown,
                                }),
                                range: Some(range),
                            });
                            lsp_server::Response::new_ok(req.id, hover)
                        }
                        "textDocument/definition" => {
                            let location = file_offset(&self.ws, &req.params).and_then(|(path, text, offset)| {
                                crate::navigate::definition(&self.ws, &path, &text, offset)
                            });
                            lsp_server::Response::new_ok(req.id, location)
                        }
                        "textDocument/documentSymbol" => {
                            let uri = req.params.get("textDocument").and_then(|d| d.get("uri"));
                            let path = uri.and_then(Value::as_str).and_then(uri_path);
                            let text = path.and_then(|p| self.ws.text_of(&p)).unwrap_or_default();
                            lsp_server::Response::new_ok(req.id, crate::symbols::of(&text))
                        }
                        "textDocument/references" => {
                            let declaration = req
                                .params
                                .get("context")
                                .and_then(|c| c.get("includeDeclaration"))
                                .and_then(Value::as_bool)
                                .unwrap_or(false);
                            let places = file_offset(&self.ws, &req.params)
                                .map(|(path, text, offset)| {
                                    crate::navigate::references(&self.ws, &path, &text, offset, declaration)
                                })
                                .unwrap_or_default();
                            lsp_server::Response::new_ok(req.id, places)
                        }
                        crate::operation::OPERATION => {
                            let range = req.params.get("range").cloned().and_then(|r| {
                                let r: lsp_types::Range = serde_json::from_value(r).ok()?;
                                let path = req.params.get("textDocument")?.get("uri")?.as_str().and_then(uri_path)?;
                                let text = self.ws.text_of(&path)?;
                                let index = crate::text::LineIndex::new(&text);
                                Some((index.offset(r.start), index.offset(r.end)))
                            });
                            match file_offset(&self.ws, &req.params) {
                                None => lsp_server::Response::new_err(
                                    req.id,
                                    lsp_server::ErrorCode::InvalidParams as i32,
                                    "no such file".to_string(),
                                ),
                                Some((path, text, offset)) => {
                                    match crate::operation::operation(&self.ws, &path, &text, offset, range) {
                                        Ok(op) => lsp_server::Response::new_ok(req.id, op),
                                        Err(message) => lsp_server::Response::new_err(
                                            req.id,
                                            lsp_server::ErrorCode::RequestFailed as i32,
                                            message,
                                        ),
                                    }
                                }
                            }
                        }
                        crate::typeedit::TYPE_EDIT => {
                            let get = |k: &str| req.params.get(k).and_then(Value::as_str).unwrap_or("");
                            let offset = req.params.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize;
                            let result = match self.ws.schema.as_ref() {
                                None => Err("No schema: GraphQL > Update schema...".to_string()),
                                Some(schema) => {
                                    let chosen: Vec<String> = req
                                        .params
                                        .get("fields")
                                        .and_then(Value::as_array)
                                        .map(|f| f.iter().filter_map(Value::as_str).map(String::from).collect())
                                        .unwrap_or_default();
                                    let root_field =
                                        Some((get("root"), get("field"))).filter(|(r, f)| !r.is_empty() && !f.is_empty());
                                    crate::typeedit::type_edit(schema, get("text"), offset, get("type"), get("mode"), &chosen, root_field)
                                }
                            };
                            match result {
                                Ok(edits) => lsp_server::Response::new_ok(req.id, edits),
                                Err(message) => lsp_server::Response::new_err(
                                    req.id,
                                    lsp_server::ErrorCode::RequestFailed as i32,
                                    message,
                                ),
                            }
                        }
                        crate::typeedit::TYPE_AT => {
                            let text = req.params.get("text").and_then(Value::as_str).unwrap_or("");
                            let offset = req.params.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize;
                            let ty = self.ws.schema.as_ref().and_then(|s| crate::typeedit::type_at(s, text, offset));
                            lsp_server::Response::new_ok(req.id, serde_json::json!({ "type": ty }))
                        }
                        crate::values::RESPONSE_VALUES => {
                            let get = |k: &str| req.params.get(k).and_then(Value::as_str).unwrap_or("");
                            let types = match self.ws.schema.as_ref() {
                                Some(schema) => self.ws.values.take(schema, get("query"), get("body")),
                                None => 0,
                            };
                            lsp_server::Response::new_ok(req.id, serde_json::json!({ "types": types }))
                        }
                        crate::operation::VARIABLES_FILL => {
                            let get = |k: &str| req.params.get(k).and_then(Value::as_str).unwrap_or("");
                            let offset = req.params.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize;
                            let json = self.ws.schema.as_ref().and_then(|s| {
                                crate::operation::fill(s, get("text"), offset, get("variables"))
                            });
                            lsp_server::Response::new_ok(req.id, serde_json::json!({ "variables": json }))
                        }
                        crate::operation::VARIABLES => {
                            let json = req.params.get("variables").and_then(Value::as_str).unwrap_or("");
                            let json_offset = req.params.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize;
                            let asked = req.params.get("asked").and_then(Value::as_bool).unwrap_or(false);
                            let items = file_offset(&self.ws, &req.params)
                                .map(|(_, text, offset)| {
                                    crate::operation::variables(&self.ws, &text, offset, json, json_offset, asked)
                                })
                                .unwrap_or_default();
                            lsp_server::Response::new_ok(req.id, items)
                        }
                        _ => lsp_server::Response::new_err(
                            req.id,
                            lsp_server::ErrorCode::MethodNotFound as i32,
                            format!("gqlls has no {}", req.method),
                        ),
                    };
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
        // the client keeps the variables in a file of its own: no block of them in the file
        if opts.get("variablesBlock").and_then(Value::as_bool) == Some(false) {
            crate::newvar::VARIABLES_BLOCK.store(false, std::sync::atomic::Ordering::Relaxed);
        }
    }
    let mut server = Server { connection, ws };
    server.reload_schema();
    server.run()?;
    drop(server);
    io.join()?;
    Ok(())
}
