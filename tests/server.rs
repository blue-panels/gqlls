//! The server as a client sees it: the program run, LSP on its stdin and stdout.

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

pub struct Client {
    child: Child,
    stdin: ChildStdin,
    messages: mpsc::Receiver<Value>,
    next_id: i64,
    /// the notifications read while waiting for something else
    pub seen: Vec<Value>,
}

impl Client {
    /// The server started on root, initialized with these options
    pub fn start(root: &Path, options: Value) -> Client {
        let mut child = Command::new(env!("CARGO_BIN_EXE_gqlls"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("gqlls runs");
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut r = BufReader::new(stdout);
            loop {
                let mut len = 0usize;
                loop {
                    let mut line = String::new();
                    if r.read_line(&mut line).unwrap_or(0) == 0 {
                        return;
                    }
                    let line = line.trim_end();
                    if line.is_empty() {
                        break;
                    }
                    if let Some(n) = line.strip_prefix("Content-Length: ") {
                        len = n.parse().unwrap();
                    }
                }
                let mut body = vec![0; len];
                r.read_exact(&mut body).unwrap();
                if tx.send(serde_json::from_slice(&body).unwrap()).is_err() {
                    return;
                }
            }
        });
        let mut c = Client { child, stdin, messages: rx, next_id: 0, seen: vec![] };
        let root_uri = format!("file://{}", root.display());
        c.request("initialize", json!({"processId": null, "rootUri": root_uri, "capabilities": {},
                                        "initializationOptions": options}));
        c.notify("initialized", json!({}));
        c
    }

    fn send(&mut self, v: Value) {
        let body = v.to_string();
        write!(self.stdin, "Content-Length: {}\r\n\r\n{}", body.len(), body).unwrap();
        self.stdin.flush().unwrap();
    }

    pub fn notify(&mut self, method: &str, params: Value) {
        self.send(json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }

    fn recv(&mut self) -> Value {
        self.messages.recv_timeout(Duration::from_secs(10)).expect("an answer of gqlls in 10 s")
    }

    /// The result of a request, or its error as {"error": ...}
    pub fn request(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        loop {
            let m = self.recv();
            if m.get("id") == Some(&json!(id)) && m.get("method").is_none() {
                return m.get("result").cloned().unwrap_or_else(|| json!({"error": m["error"]}));
            }
            self.seen.push(m);
        }
    }

    /// The next diagnostics published for uri
    pub fn diagnostics(&mut self, uri: &str) -> Vec<Value> {
        if let Some(i) = self.seen.iter().position(|m| {
            m["method"] == "textDocument/publishDiagnostics" && m["params"]["uri"] == uri
        }) {
            let m = self.seen.remove(i);
            return m["params"]["diagnostics"].as_array().unwrap().clone();
        }
        loop {
            let m = self.recv();
            if m["method"] == "textDocument/publishDiagnostics" && m["params"]["uri"] == uri {
                return m["params"]["diagnostics"].as_array().unwrap().clone();
            }
            self.seen.push(m);
        }
    }

    /// Forget the notifications seen so far
    pub fn drain(&mut self) {
        while let Ok(m) = self.messages.recv_timeout(Duration::from_millis(300)) {
            self.seen.push(m);
        }
        self.seen.clear();
    }

    pub fn open(&mut self, uri: &str, text: &str) {
        self.notify("textDocument/didOpen", json!({"textDocument": {"uri": uri, "languageId": "graphql",
                                                                      "version": 1, "text": text}}));
    }

    pub fn change(&mut self, uri: &str, version: i64, text: &str) {
        self.notify("textDocument/didChange", json!({"textDocument": {"uri": uri, "version": version},
                                                       "contentChanges": [{"text": text}]}));
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.request("shutdown", Value::Null);
        self.notify("exit", Value::Null);
        let _ = self.child.wait();
    }
}

pub fn fixture(name: &str) -> PathBuf {
    PathBuf::from(format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR")))
}

/// A directory of its own for a test, with files
pub fn project(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gqlls-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (f, text) in files {
        let p = dir.join(f);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    dir
}

fn messages(d: &[Value]) -> Vec<String> {
    d.iter().map(|d| d["message"].as_str().unwrap().to_string()).collect()
}

#[test]
fn problems_by_the_schema_and_the_fragments_beside() {
    let dir = project("problems", &[("sub/frags.gql", "fragment Names on Country { name native }\n")]);
    let mut c = Client::start(&dir, json!({"schema": fixture("countries.json")}));
    let uri = format!("file://{}/shop.graphql", dir.display());
    // the line of the client is a comment; the emoji before the error counts two units of UTF-16
    let text = "# @endpoint https://countries.trevorblades.com/graphql\n\
                query One { country(code: \"\u{1F600}\") { ...Names capitall } }\n";
    c.open(&uri, text);
    let d = c.diagnostics(&uri);
    assert_eq!(d.len(), 1, "{d:?}");
    assert!(d[0]["message"].as_str().unwrap().contains("capitall"), "{d:?}");
    let col = "query One { country(code: \"\u{1F600}\") { ...Names ".encode_utf16().count();
    assert_eq!(d[0]["range"]["start"], json!({"line": 1, "character": col}));
    assert_eq!(d[0]["range"]["end"], json!({"line": 1, "character": col + "capitall".len()}));

    // corrected: none
    c.change(&uri, 2, "query One { country(code: \"CZ\") { ...Names capital } }\n");
    assert_eq!(c.diagnostics(&uri), Vec::<Value>::new());

    // a fragment that is nowhere, an unknown argument
    c.change(&uri, 3, "query One { country(id: \"CZ\") { ...Nope } }\n");
    let m = messages(&c.diagnostics(&uri));
    assert!(m.iter().any(|m| m.contains("Nope")), "{m:?}");
    assert!(m.iter().any(|m| m.contains("id")), "{m:?}");
}

#[test]
fn syntax_alone_while_the_text_does_not_read() {
    let dir = project("syntax", &[]);
    let mut c = Client::start(&dir, json!({"schema": fixture("countries.json")}));
    let uri = format!("file://{}/a.graphql", dir.display());
    c.open(&uri, "query One { country(code: \"CZ\") { name ");
    let d = c.diagnostics(&uri);
    assert!(!d.is_empty());
    assert!(messages(&d).iter().all(|m| m.contains("syntax") || m.contains("expected")), "{d:?}");
}

#[test]
fn no_schema_then_one() {
    let dir = project("reload", &[]);
    let mut c = Client::start(&dir, json!({}));
    let uri = format!("file://{}/a.graphql", dir.display());
    // without a schema only what GraphQL itself forbids
    c.open(&uri, "query One { orders { id } }\n");
    assert_eq!(c.diagnostics(&uri), Vec::<Value>::new());
    // the schema of countries has no orders
    c.notify("gqlls/reloadSchema", json!({"schema": fixture("countries.json")}));
    let m = messages(&c.diagnostics(&uri));
    assert!(m.iter().any(|m| m.contains("orders")), "{m:?}");
    // that of roots has them under the root Root
    c.notify("gqlls/reloadSchema", json!({"schema": fixture("roots.json")}));
    assert_eq!(c.diagnostics(&uri), Vec::<Value>::new());
}

#[test]
fn a_schema_that_does_not_read_keeps_the_one_before() {
    let dir = project("bad", &[("bad.json", "{\"errors\": [{\"message\": \"introspection is off\"}]}")]);
    let mut c = Client::start(&dir, json!({"schema": fixture("countries.json")}));
    let uri = format!("file://{}/a.graphql", dir.display());
    c.open(&uri, "query One { orders { id } }\n");
    assert_eq!(c.diagnostics(&uri).len(), 1);
    c.drain();
    c.notify("gqlls/reloadSchema", json!({"schema": dir.join("bad.json")}));
    // still the schema of countries
    assert_eq!(c.diagnostics(&uri).len(), 1);
    assert!(
        c.seen.iter().any(|m| m["method"] == "window/logMessage"
            && m["params"]["message"].as_str().unwrap().contains("introspection is off")),
        "{:?}",
        c.seen
    );
}

#[test]
fn completion_over_lsp() {
    let dir = project("completion", &[]);
    let mut c = Client::start(&dir, json!({"schema": fixture("countries.json")}));
    let uri = format!("file://{}/a.graphql", dir.display());
    // the emoji before the cursor counts two units of UTF-16
    let text = "{ country(code: \"\u{1F600}\") { ca } }\n";
    c.open(&uri, text);
    let character = "{ country(code: \"\u{1F600}\") { ca".encode_utf16().count();
    let r = c.request("textDocument/completion",
                      json!({"textDocument": {"uri": uri}, "position": {"line": 0, "character": character}}));
    let labels: Vec<&str> = r.as_array().unwrap().iter().map(|i| i["label"].as_str().unwrap()).collect();
    assert!(labels.contains(&"capital"), "{labels:?}");
    let capital = r.as_array().unwrap().iter().find(|i| i["label"] == "capital").unwrap();
    assert_eq!(capital["detail"], "String");
}

/// The client keeps the variables in a file of its own: no block of them in the file
#[test]
fn variables_kept_by_the_client() {
    let dir = project("noblock", &[]);
    let mut c = Client::start(&dir, json!({"schema": fixture("countries.json")}));
    let uri = format!("file://{}/a.graphql", dir.display());
    let text = "query Q {\n  country(code: ) { name }\n}\n";
    c.open(&uri, text);
    let character = "  country(code: ".encode_utf16().count();
    let r = c.request("textDocument/completion",
                      json!({"textDocument": {"uri": uri}, "position": {"line": 1, "character": character}}));
    let code = r.as_array().unwrap().iter().find(|i| i["label"] == "$code").expect("a new variable");
    let edits = code["additionalTextEdits"].as_array().unwrap();
    // its definition alone
    assert_eq!(edits.len(), 1, "{edits:?}");
    assert_eq!(edits[0]["newText"], "($code: ID!)");
    // a query of a type: its variables apart
    let r = c.request("gqlls/typeEdit", json!({"text": "", "offset": 0, "type": "Country", "mode": "query"}));
    assert_eq!(r["variables"], json!({"operation": "Country", "text": "{ \"code\": \"\" }"}));
}

const SDL: &str = "type Query { orders(first: Int): [Order!]! }\ntype Order { id: ID! customer: String }\n";

#[test]
fn the_sdl_of_the_root_with_no_option() {
    let dir = project("sdl-root", &[("schema.graphql", SDL)]);
    let mut c = Client::start(&dir, json!({}));
    let uri = format!("file://{}/q.graphql", dir.display());
    c.open(&uri, "{ orders { id custmer } }\n");
    let m = messages(&c.diagnostics(&uri));
    assert_eq!(m, ["type `Order` does not have a field `custmer`. Did you mean `customer`?"]);

    // the schema in the editor is no queries; saved, it is read again
    let schema = format!("file://{}/schema.graphql", dir.display());
    c.open(&schema, SDL);
    assert_eq!(c.diagnostics(&schema), Vec::<Value>::new());
    std::fs::write(dir.join("schema.graphql"), SDL.replace("customer", "custmer")).unwrap();
    c.drain();
    c.notify("textDocument/didSave", json!({"textDocument": {"uri": schema}}));
    assert_eq!(c.diagnostics(&uri), Vec::<Value>::new());
}

#[test]
fn an_sdl_with_what_it_does_not_define() {
    let text = format!("{SDL}extend type Order @key(fields: \"id\") {{ due: DateTime @auth }}\n");
    let dir = project("sdl-loose", &[("api/shop.graphqls", &text)]);
    let mut c = Client::start(&dir, json!({"schema": "api/shop.graphqls"}));
    let uri = format!("file://{}/q.graphql", dir.display());
    c.open(&uri, "{ orders { id due zzzzzz } }\n");
    let m = messages(&c.diagnostics(&uri));
    assert_eq!(m, ["type `Order` does not have a field `zzzzzz`"]);
    // one that does not read keeps it
    std::fs::write(dir.join("api/shop.graphqls"), "type Query {").unwrap();
    c.drain();
    c.notify("gqlls/reloadSchema", json!({"schema": "api/shop.graphqls"}));
    assert_eq!(messages(&c.diagnostics(&uri)).len(), 1);
}

#[test]
fn a_broken_definition_hides_none_of_the_others() {
    let dir = project("broken", &[("schema.graphql", SDL)]);
    let mut c = Client::start(&dir, json!({}));
    let uri = format!("file://{}/q.graphql", dir.display());
    // no brace at the end of the first; its fragment is used by it alone, the next has an error of
    // its own, the last uses a fragment that does not read
    let text = "query A {\n  orders { ...F\n\nquery B { orders { custmer } }\n\
                fragment F on Order { id }\nquery C { orders { ...G } }\nfragment G on Order { id(\n";
    c.open(&uri, text);
    let d = c.diagnostics(&uri);
    let lines: Vec<u64> = d.iter().map(|d| d["range"]["start"]["line"].as_u64().unwrap()).collect();
    let m = messages(&d);
    assert!(m.contains(&"type `Order` does not have a field `custmer`. Did you mean `customer`?".to_string()), "{m:?}");
    assert_eq!(m.iter().filter(|m| !m.starts_with("syntax error")).count(), 1, "{m:?}");
    assert!(lines.iter().all(|l| [0, 1, 3, 6].contains(l)), "{lines:?} {m:?}");

    let s = c.request("textDocument/documentSymbol", json!({"textDocument": {"uri": uri}}));
    let names: Vec<&str> = s.as_array().unwrap().iter().map(|s| s["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["A", "B", "F", "C", "G"]);
}

/// The messages of the files of a project, all of them open
fn told(c: &mut Client, dir: &Path, files: &[(&str, &str)]) -> Vec<(String, Vec<String>)> {
    for (name, text) in files {
        c.open(&format!("file://{}/{name}", dir.display()), text);
    }
    c.request("textDocument/documentSymbol", json!({"textDocument": {"uri": "file:///none"}}));
    files
        .iter()
        .map(|(name, _)| {
            let uri = format!("file://{}/{name}", dir.display());
            let last = c.seen.iter().rev().find(|m| {
                m["method"] == "textDocument/publishDiagnostics" && m["params"]["uri"] == json!(uri)
            });
            (name.to_string(), messages(last.unwrap()["params"]["diagnostics"].as_array().unwrap()))
        })
        .collect()
}

#[test]
fn fragments_over_the_files() {
    let files = [
        ("q.gql", "query A { orders { ...F } }\n"),
        ("f.gql", "fragment F on Order { ...G }\n"),
        ("g.gql", "fragment G on Order { id }\nfragment Idle on Order { id }\n"),
    ];
    for schema in [Some(SDL), None] {
        let mut all = files.to_vec();
        all.extend(schema.map(|s| ("schema.graphql", s)));
        let dir = project(&format!("over-{}", schema.is_some()), &all);
        let mut c = Client::start(&dir, json!({}));
        let t = told(&mut c, &dir, &files);
        assert_eq!(t[0].1, Vec::<String>::new());
        assert_eq!(t[1].1, Vec::<String>::new());
        assert_eq!(t[2].1, ["fragment `Idle` must be used in an operation"]);
    }
}

#[test]
fn a_fragment_in_two_files() {
    let files = [
        ("a.gql", "query A { orders { ...F } }\nquery B { orders { ...H } }\nquery C { orders { ...G } }\n"),
        ("f.gql", "fragment F on Order { ...G }\nfragment H on Order { id }\n"),
        ("g.gql", "\nfragment G on Order { id }\n"),
        ("h.gql", "fragment G on Order { customer }\n"),
        ("schema.graphql", SDL),
    ];
    let dir = project("twice", &files);
    let mut c = Client::start(&dir, json!({}));
    let t = told(&mut c, &dir, &files[..4]);
    assert_eq!(
        t[0].1,
        [
            "fragment `G`, which `F` uses, is defined more than once: g.gql:2, h.gql:1",
            "fragment `G` is defined more than once: g.gql:2, h.gql:1"
        ]
    );
    // gqlls/operation says the same of the same: A and C are refused, B goes
    let uri = format!("file://{}/a.gql", dir.display());
    let mut at = |line: u32| {
        c.request("gqlls/operation", json!({"textDocument": {"uri": uri}, "position": {"line": line, "character": 3}}))
    };
    assert!(at(0)["error"]["message"].as_str().unwrap().starts_with("The fragment G is twice"));
    assert_eq!(at(1)["operationName"], "B");
    assert!(at(2)["error"]["message"].as_str().unwrap().starts_with("The fragment G is twice"));
}

#[test]
fn an_unused_fragment_beside_a_broken_definition() {
    let files = [("schema.graphql", SDL)];
    let dir = project("unused", &files);
    let mut c = Client::start(&dir, json!({}));
    let text = "query A {\n  orders { ...F\n\nfragment F on Order { id }\nfragment Idle on Order { id }\n";
    let t = told(&mut c, &dir, &[("q.gql", text)]);
    let rest: Vec<&String> = t[0].1.iter().filter(|m| !m.starts_with("syntax error")).collect();
    assert_eq!(rest, ["fragment `Idle` must be used in an operation"]);
}

#[test]
fn a_file_of_the_disk_that_changes() {
    let dir = project("disk", &[("schema.graphql", SDL), ("f.gql", "fragment F on Order { id }\n")]);
    let mut c = Client::start(&dir, json!({}));
    let uri = format!("file://{}/q.gql", dir.display());
    c.open(&uri, "query A { orders { ...F } }\n");
    assert_eq!(c.diagnostics(&uri), Vec::<Value>::new());
    // of another size; then away
    std::fs::write(dir.join("f.gql"), "fragment Other on Order { id }\n").unwrap();
    c.drain();
    let changed = format!("file://{}/f.gql", dir.display());
    c.notify("workspace/didChangeWatchedFiles", json!({"changes": [{"uri": changed, "type": 2}]}));
    assert!(messages(&c.diagnostics(&uri))[0].starts_with("cannot find fragment `F`"));
    std::fs::write(dir.join("f.gql"), "fragment F on Order { id }\n").unwrap();
    c.drain();
    // nothing told: an operation is of the files as they are, and a second later all is
    let place = json!({"textDocument": {"uri": uri}, "position": {"line": 0, "character": 3}});
    assert_eq!(c.request("gqlls/operation", place)["operationName"], "A");
    std::fs::write(dir.join("f.gql"), "fragment Again on Order { id }\n").unwrap();
    std::thread::sleep(Duration::from_millis(1100));
    c.change(&uri, 2, "query A { orders { ...F } } \n");
    assert!(messages(&c.diagnostics(&uri))[0].starts_with("cannot find fragment `F`"));
    std::fs::write(dir.join("f.gql"), "fragment F on Order { id }\n").unwrap();
    std::thread::sleep(Duration::from_millis(1100));
    c.drain();
    c.change(&uri, 3, "query A { orders { ...F } }\n");
    assert_eq!(c.diagnostics(&uri), Vec::<Value>::new());
}

#[test]
fn parameters_that_do_not_read_are_told() {
    let dir = project("params", &[("schema.graphql", SDL)]);
    let mut c = Client::start(&dir, json!({}));
    for (method, params, word) in [
        ("gqlls/typeAt", json!({"text": "{ orders { id } }"}), "offset"),
        ("gqlls/typeEdit", json!({"text": "", "offset": -1, "type": "Order", "mode": "fragment"}), "-1"),
        ("textDocument/hover", json!({"textDocument": {"uri": "file:///a"}}), "position"),
    ] {
        let r = c.request(method, params);
        assert_eq!(r["error"]["code"], -32602, "{method}: {r}");
        let message = r["error"]["message"].as_str().unwrap();
        assert!(message.starts_with(method) && message.contains(word), "{message}");
    }
    // and the server goes on
    assert_eq!(c.request("gqlls/typeAt", json!({"text": "{ orders { id } }", "offset": 12}))["type"], "Order");
}

#[test]
fn what_is_wrong_in_the_fragments_of_another_file() {
    let q = ("q.gql", "query A { orders { ...F } }\n");
    for (n, text, want) in [
        ("w1", "fragment F on Order { id(", "fragment `F` does not read: f.gql:1"),
        ("w2", "fragment F on Order { ...Missing }", "fragment `Missing`, which `F` uses, is not defined"),
        ("w3", "fragment F on Order { ...G }\nfragment G on Order { ...F }", "the fragments go round: F -> G -> F"),
        ("w4", "fragment F on Order { id }\nfragment F on Order { id }", "fragment `F` is defined more than once: f.gql:1, f.gql:2"),
    ] {
        let dir = project(n, &[("schema.graphql", SDL), ("f.gql", text)]);
        let mut c = Client::start(&dir, json!({}));
        let t = told(&mut c, &dir, &[q]);
        assert_eq!(t[0].1, [want], "{text}");
    }
    // in the same file the compiler tells it, once and at its place
    let dir = project("w5", &[("schema.graphql", SDL)]);
    let mut c = Client::start(&dir, json!({}));
    let text = "query A { orders { ...F } }\nfragment F on Order { ...Missing }\n";
    let t = told(&mut c, &dir, &[("q.gql", text)]);
    assert_eq!(t[0].1.len(), 1, "{t:?}");
    assert!(t[0].1[0].starts_with("cannot find fragment `Missing`"), "{t:?}");
}

#[test]
fn completion_and_hover_after_a_broken_definition() {
    let dir = project("after", &[("schema.graphql", SDL)]);
    let mut c = Client::start(&dir, json!({}));
    let uri = format!("file://{}/q.gql", dir.display());
    c.open(&uri, "query Broken {\n  orders {\n\nquery Good {\n  orders { cus }\n}\n");
    let at = |ch: u32| json!({"textDocument": {"uri": uri}, "position": {"line": 4, "character": ch}});
    let r = c.request("textDocument/completion", at(14));
    assert!(r.as_array().unwrap().iter().any(|i| i["label"] == "customer"), "{r}");
    let r = c.request("textDocument/hover", at(4));
    assert!(r["contents"]["value"].as_str().unwrap_or("").contains("Query.orders"), "{r}");
}

#[test]
fn a_file_put_in_the_place_of_another() {
    let dir = project("replaced", &[("schema.graphql", SDL), ("f.gql", "fragment F on Order { id }\n")]);
    let mut c = Client::start(&dir, json!({}));
    let uri = |n: &str| format!("file://{}/{n}", dir.display());
    c.open(&uri("q.gql"), "query A { orders { ...F } }\n");
    let place = json!({"textDocument": {"uri": uri("q.gql")}, "position": {"line": 0, "character": 23}});
    assert!(c.request("gqlls/operation", place.clone())["query"].as_str().unwrap().contains("{ id }"));
    // as long, and as old
    let time = std::fs::metadata(dir.join("f.gql")).unwrap().modified().unwrap();
    std::fs::write(dir.join("new"), "fragment F on Order { no }\n").unwrap();
    std::fs::File::options().write(true).open(dir.join("new")).unwrap().set_modified(time).unwrap();
    std::fs::rename(dir.join("new"), dir.join("f.gql")).unwrap();
    assert!(c.request("gqlls/operation", place.clone())["query"].as_str().unwrap().contains("{ no }"));

    // closed in the editor, away from the disk: at once
    c.open(&uri("f.gql"), "fragment F on Order { id }\n");
    std::fs::rename(dir.join("f.gql"), dir.join("moved.gql")).unwrap();
    c.drain();
    c.notify("textDocument/didClose", json!({"textDocument": {"uri": uri("f.gql")}}));
    let r = c.request("textDocument/definition", place.clone());
    assert!(r["uri"].as_str().unwrap().ends_with("/moved.gql"), "{r}");
    c.open(&uri("moved.gql"), "fragment F on Order { id }\n");
    std::fs::remove_file(dir.join("moved.gql")).unwrap();
    c.drain();
    c.notify("textDocument/didClose", json!({"textDocument": {"uri": uri("moved.gql")}}));
    assert!(messages(&c.diagnostics(&uri("q.gql")))[0].starts_with("cannot find fragment `F`"));
    assert_eq!(c.request("textDocument/definition", place), Value::Null);
}

#[test]
fn formatting() {
    let dir = project("format", &[]);
    let mut c = Client::start(&dir, json!({}));
    let uri = format!("file://{}/q.gql", dir.display());
    c.open(&uri, "# \u{1F600}\nquery A{a{\nb}}\nquery  B {b}\n");
    let options = json!({"tabSize": 4, "insertSpaces": true});
    let r = c.request("textDocument/formatting", json!({"textDocument": {"uri": uri}, "options": options}));
    assert_eq!(r, json!([
        {"range": {"start": {"line": 3, "character": 0}, "end": {"line": 3, "character": 12}}, "newText": "query B { b }"},
        {"range": {"start": {"line": 1, "character": 0}, "end": {"line": 2, "character": 3}},
         "newText": "query A {\n    a {\n        b\n    }\n}"},
    ]));
    let range = json!({"start": {"line": 3, "character": 0}, "end": {"line": 3, "character": 1}});
    let r = c.request("textDocument/rangeFormatting", json!({"textDocument": {"uri": uri}, "range": range, "options": options}));
    assert_eq!(r.as_array().unwrap().len(), 1);
    let r = c.request("gqlls/format", json!({"text": "{a\n}"}));
    assert_eq!(r, json!({"edits": [{"from": 0, "to": 4, "text": "{\n  a\n}"}]}));
}

#[test]
fn values_to_variables_as_an_action() {
    let dir = project("action", &[("schema.graphql", SDL)]);
    let ask = |options: Value, only: &str| {
        let mut c = Client::start(&dir, options);
        let uri = format!("file://{}/q.gql", dir.display());
        c.open(&uri, "{ orders(first: 5) { id } }\n");
        let at = json!({"line": 0, "character": 3});
        c.request("textDocument/codeAction", json!({"textDocument": {"uri": uri}, "range": {"start": at, "end": at},
                                                    "context": {"diagnostics": [], "only": [only]}}))
    };
    let r = ask(json!({}), "refactor");
    assert_eq!(r[0]["title"], "Values to variables");
    let uri = format!("file://{}/q.gql", dir.display());
    assert_eq!(r[0]["edit"]["changes"][&uri].as_array().unwrap().len(), 2, "{r}");
    assert_eq!(ask(json!({}), "quickfix"), json!([]));
}

#[test]
fn rename_over_lsp() {
    let f = "fragment F on Order { id }\n";
    let dir = project("rename", &[("schema.graphql", SDL), ("f.gql", f)]);
    let mut c = Client::start(&dir, json!({}));
    let uri = |n: &str| format!("file://{}/{n}", dir.display());
    c.open(&uri("q.gql"), "# \u{1F600}\nquery A { orders { ...F } }\n");
    let at = |ch: u32| json!({"textDocument": {"uri": uri("q.gql")}, "position": {"line": 1, "character": ch}});
    let r = c.request("textDocument/prepareRename", at(22));
    assert_eq!(r["placeholder"], "F");
    assert_eq!(r["range"]["start"], json!({"line": 1, "character": 22}));
    assert!(c.request("textDocument/prepareRename", at(12))["error"]["message"].as_str().unwrap().starts_with("Put the cursor"));
    let mut params = at(22);
    params["newName"] = json!("Fields");
    let r = c.request("textDocument/rename", params);
    assert_eq!(r["changes"][uri("q.gql")][0]["newText"], "Fields");
    assert_eq!(r["changes"][uri("f.gql")][0]["range"]["start"], json!({"line": 0, "character": 9}));

    let ask = json!({"uri": uri("q.gql"), "text": "query A { orders { ...F } }", "offset": 6});
    assert_eq!(c.request("gqlls/rename", ask.clone()), json!({"kind": "operation", "name": "A"}));
    let mut ask = ask;
    ask["offset"] = json!(22);
    ask["newName"] = json!("Fields");
    c.open(&uri("f.gql"), f);
    let r = c.request("gqlls/rename", ask);
    assert_eq!(r["files"][0]["edits"], json!([{"from": 22, "to": 23, "text": "Fields"}]));
    assert_eq!((&r["files"][1]["open"], &r["files"][1]["path"]), (&json!(true), &json!(dir.join("f.gql"))));
}

#[test]
fn problems_of_the_queries_in_code() {
    let dir = project("code", &[("frags.graphql", "fragment Names on Country { name native }\n")]);
    let mut c = Client::start(&dir, json!({"schema": fixture("countries.json")}));
    let uri = format!("file://{}/app.tsx", dir.display());
    // each template by itself: two queries of no name, one that does not read, the code around
    let text = "import gql from 'gql';\nconst \u{1F600} = gql`{ country(code: \"CZ\") { ...Names capitall } }`;\n\
                const a = gql`{ countries { code } }`, b = gql`{ countries { `;\n\
                const F = gql`fragment F on Country { code nope }`;\n\
                const q = gql`query Q { countries { ...F } } ${F}`;\n\
                const e = <p>country {capitall}</p>;\n";
    c.open(&uri, text);
    let d = c.diagnostics(&uri);
    let all: Vec<(u64, String)> =
        d.iter().map(|d| (d["range"]["start"]["line"].as_u64().unwrap(), d["message"].as_str().unwrap().to_string())).collect();
    assert_eq!(all.iter().map(|a| a.0).collect::<Vec<_>>(), [1, 2, 2, 3], "{all:?}");
    assert!(all[0].1.contains("capitall") && all[3].1.contains("nope"), "{all:?}");
    let col = "const \u{1F600} = gql`{ country(code: \"CZ\") { ...Names ".encode_utf16().count();
    assert_eq!(d[0]["range"]["start"], json!({"line": 1, "character": col}));

    // what the code puts into a definition: nothing is told of it, but of the one after it
    c.change(&uri, 2, "gql`query A($c: ID!) { country(code: ${c}) { ${more} nope } } query B { countries { nope } }`; gql`{ no }`");
    let m = messages(&c.diagnostics(&uri));
    assert_eq!(m.len(), 2, "{m:?}");
    assert!(m[1].contains("no"), "{m:?}");

    // no query any more
    c.change(&uri, 3, "const x = `{ country { capitall } }`;\n");
    assert_eq!(c.diagnostics(&uri), Vec::<Value>::new());
}

#[test]
fn completion_and_definition_in_code() {
    let dir = project("code-complete", &[("frags.graphql", "\nfragment Names on Country { name }\n")]);
    let mut c = Client::start(&dir, json!({"schema": fixture("countries.json")}));
    let uri = format!("file://{}/app.ts", dir.display());
    c.open(&uri, "const \u{e9} = '\u{1F600}', q = gql`{ countries { cap } }`;\nconst w = gql`{ countries { ...Names } }`;\n");
    let mut at = |method: &str, line: u32, before: &str| {
        c.request(method, json!({"textDocument": {"uri": uri}, "position": {"line": line, "character": before.encode_utf16().count()}}))
    };
    let items = at("textDocument/completion", 0, "const \u{e9} = '\u{1F600}', q = gql`{ countries { cap");
    assert!(items.as_array().unwrap().iter().any(|i| i["label"] == "capital"), "{items}");
    // in the code there is nothing of ours
    assert_eq!(at("textDocument/completion", 0, "const "), json!([]));
    assert_eq!(at("textDocument/hover", 1, "con"), Value::Null);
    let d = at("textDocument/definition", 1, "const w = gql`{ countries { ...Na");
    assert!(d.to_string().contains("frags.graphql") && d.to_string().contains("\"line\":1"), "{d}");
    let h = at("textDocument/hover", 1, "const w = gql`{ coun");
    assert!(h.to_string().contains("Query.countries"), "{h}");
    let f = c.request("textDocument/formatting", json!({"textDocument": {"uri": uri}, "options": {"tabSize": 2, "insertSpaces": true}}));
    assert_eq!(f, json!([]));
}

#[test]
fn a_fragment_of_queries_and_of_code() {
    let code = "const \u{e9} = '\u{1F600}'; export const A = gql`query A { orders { ...F } }`;\n";
    let f = "fragment F on Order { id }\n";
    let copy = format!("export const F = gql`{f}`;\n");
    let dir = project(
        "code-fragments",
        &[("schema.graphql", SDL), ("f.gql", f), ("a.ts", code), ("src/gen/graphql.ts", &copy), ("node_modules/x/i.js", &copy)],
    );
    let mut c = Client::start(&dir, json!({}));
    let uri = |n: &str| format!("file://{}/{n}", dir.display());
    // that of the tool is a copy, and the code uses it
    c.open(&uri("f.gql"), f);
    assert_eq!(c.diagnostics(&uri("f.gql")), Vec::<Value>::new());
    c.open(&uri("a.ts"), code);
    assert_eq!(c.diagnostics(&uri("a.ts")), Vec::<Value>::new());

    // its places are those of the code, by the lines and by the bytes
    let mut params = json!({"textDocument": {"uri": uri("f.gql")}, "position": {"line": 0, "character": 9}});
    params["newName"] = json!("Fields");
    let r = c.request("textDocument/rename", params);
    let col = code.lines().next().unwrap().split("F }").next().unwrap().encode_utf16().count();
    assert_eq!(r["changes"][uri("a.ts")][0]["range"]["start"], json!({"line": 0, "character": col}), "{r}");
    let r = c.request("gqlls/rename", json!({"uri": uri("f.gql"), "text": f, "offset": 9, "newName": "Fields"}));
    let files = r["files"].as_array().unwrap();
    let e = &files.iter().find(|f| f["path"] == json!(dir.join("a.ts"))).unwrap()["edits"][0];
    assert_eq!(&code[e["from"].as_u64().unwrap() as usize..e["to"].as_u64().unwrap() as usize], "F");
    // two of the code itself are two
    std::fs::remove_file(dir.join("f.gql")).unwrap();
    std::fs::write(dir.join("b.ts"), &copy).unwrap();
    std::fs::write(dir.join("c.ts"), &copy).unwrap();
    c.notify("textDocument/didClose", json!({"textDocument": {"uri": uri("f.gql")}}));
    c.drain();
    c.change(&uri("a.ts"), 2, code);
    let m = messages(&c.diagnostics(&uri("a.ts")));
    assert!(m.len() == 1 && m[0].contains("more than once") && !m[0].contains("gen/"), "{m:?}");
}
