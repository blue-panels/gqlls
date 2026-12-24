//! A fragment, a variable or an operation under another name.

use gqlls::rename::{Kind, Renamed, rename, target};
use gqlls::workspace::Workspace;
use std::path::PathBuf;

const Q: &str = "query A($a: Int = 1, $ab: Int) {\n  x(a: $a, b: { c: [$a, $ab] }) @if(x: $a) { ...F ...F2 }\n}\n\
                 query B($a: Int) { x(a: $a) { ...F } }\nfragment F2 on T { ...F }\n";

struct Project {
    dir: PathBuf,
    ws: Workspace,
}

impl Project {
    fn new(name: &str, files: &[(&str, &str)]) -> Project {
        let dir = std::env::temp_dir().join(format!("gqlls-rename-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (f, t) in files {
            std::fs::write(dir.join(f), t).unwrap();
        }
        let ws = Workspace::new(None, Some(dir.clone()));
        Project { dir, ws }
    }

    fn rename(&self, text: &str, at: &str, new: &str, json: &str) -> Result<Renamed, String> {
        let r = rename(&self.ws, &self.dir.join("q.graphql"), text, text.find(at).unwrap(), new, Some(json));
        r.map_err(|e| e.replace(&format!("{}/", self.dir.display()), ""))
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// The text of a file of the answer with its edits
fn after(r: &Renamed, file: usize, text: &str) -> String {
    let mut out = text.to_string();
    for e in &r.files[file].edits {
        assert_eq!(&text[e.from..e.to], r.name);
        out.replace_range(e.from..e.to, &e.text);
    }
    out
}

#[test]
fn a_fragment_in_all_the_files() {
    let f = "# F\nfragment F on T { a }\nfragment G on T { ...F ... on F { b } F(F: \"F\") }\n";
    let p = Project::new("fragment", &[("f.gql", f), ("g.gql", "query C { ...G }\n")]);
    // from its definition elsewhere, or from a spread here
    let r = p.rename(Q, "F ...F2", "Fields", "").unwrap();
    assert_eq!((r.kind, r.files.len(), r.files[0].open), (Kind::Fragment, 2, false));
    assert_eq!(after(&r, 0, Q), Q.replace("...F ", "...Fields ").replace("...F}", "...Fields}"));
    assert_eq!(
        after(&r, 1, f),
        "# F\nfragment Fields on T { a }\nfragment G on T { ...Fields ... on F { b } F(F: \"F\") }\n"
    );
    assert_eq!(p.rename(Q, "F ...F2", "G", "").unwrap_err(), "There is a fragment G in f.gql already");
    assert_eq!(p.rename(Q, "F ...F2", "on", "").unwrap_err(), "on is no name: letters, digits and _, no digit first");
    assert!(p.rename(Q, "F ...F2", "a-b", "").unwrap_err().contains("is no name"));
    assert!(p.rename(Q, "F ...F2", "F", "").unwrap().files.is_empty());
}

#[test]
fn a_fragment_where_a_file_does_not_read() {
    // found all the same, or none is renamed
    let mut refused = 0;
    for broken in ["query C { a( ...F }", "query C ...F", "query C { a { ...F", "x ...F", "query C { a(x: ...F) }", "query C(...F) { a }", "{ a: ...F }"] {
        let p = Project::new("broken", &[("f.gql", "fragment F on T { a }\n"), ("g.gql", broken)]);
        match p.rename(Q, "F ...F2", "Fields", "") {
            Ok(r) => assert_eq!(after(&r, 2, broken), broken.replace("...F", "...Fields"), "{broken}"),
            Err(e) => {
                assert_eq!(e, "g.gql does not read where F is: put it right first");
                refused += 1;
            }
        }
    }
    assert!(refused > 0);
    // one that does not have it is no matter
    let p = Project::new("other", &[("f.gql", "fragment F on T { a }\n"), ("g.gql", "query C { a( ...H }\n")]);
    assert_eq!(p.rename(Q, "F ...F2", "Fields", "").unwrap().files.len(), 2);
    let p = Project::new("twice", &[("f.gql", "fragment F on T { a }\n"), ("g.gql", "fragment F on T { b }\n")]);
    assert_eq!(p.rename(Q, "F ...F2", "X", "").unwrap_err(), "fragment `F` is defined more than once: f.gql:1, g.gql:1");
}

#[test]
fn a_variable_of_its_operation() {
    let p = Project::new("variable", &[("f.gql", "fragment F on T { a }\n")]);
    let json = "{\n  \"ab\": 2,\n  \"a\" : { \"a\": \"\\\"a\\\": 1\" }\n}\n";
    // on the $ too, and right after the name
    for at in ["$a: Int = 1", "a: Int = 1", ": Int = 1"] {
        let r = p.rename(Q, at, "$first", json).unwrap();
        assert_eq!((r.kind, r.operation.as_str(), r.files.len()), (Kind::Variable, "A", 1));
        assert_eq!(
            after(&r, 0, Q).lines().take(2).collect::<Vec<_>>(),
            ["query A($first: Int = 1, $ab: Int) {", "  x(a: $first, b: { c: [$first, $ab] }) @if(x: $first) { ...F ...F2 }"]
        );
        assert!(after(&r, 0, Q).contains("query B($a: Int) { x(a: $a)"));
        assert_eq!(r.variables.unwrap(), "{\n  \"ab\": 2,\n  \"first\" : { \"a\": \"\\\"a\\\": 1\" }\n}\n");
    }
    assert_eq!(p.rename(Q, "$a: Int = 1", "ab", "").unwrap_err(), "The operation has a variable ab already");
    assert_eq!(p.rename(Q, "$a: Int = 1", "c", "{\"a\": 1, \"c\": 2}").unwrap_err(), "The variables have a value of c already");
    assert_eq!(p.rename(Q, "$a: Int = 1", "c", "{\"a\": ").unwrap_err(), "The variables are no JSON object");
    assert_eq!(p.rename(Q, "$a: Int = 1", "c", "{\"b\": 1}").unwrap().variables.unwrap(), "{\"b\": 1}");
}

#[test]
fn a_variable_a_fragment_uses() {
    let p = Project::new("shared", &[("f.gql", "fragment F on T { a(x: $a) b(x: $z) }\n")]);
    for (at, new, var) in [("$a: Int = 1", "first", "$a"), ("$ab: Int", "z", "$z")] {
        let e = p.rename(Q, at, new, "").unwrap_err();
        assert_eq!(e, format!("The fragment F of f.gql uses {var}, which is of all its operations"));
    }
    let e = p.rename("fragment X on T { a(x: $a) }", "$a", "b", "").unwrap_err();
    assert!(e.starts_with("The variable is of the operations"), "{e}");
}

#[test]
fn an_operation() {
    let p = Project::new("operation", &[]);
    let r = p.rename(Q, "A($a", "Orders", "{\"a\": 1}").unwrap();
    assert_eq!((r.kind, r.name.as_str(), r.operation.as_str()), (Kind::Operation, "A", "A"));
    assert_eq!(after(&r, 0, Q), Q.replace("query A(", "query Orders("));
    assert_eq!(r.variables.as_deref(), Some("{\"a\": 1}"));
    assert_eq!(p.rename(Q, "A($a", "B", "").unwrap_err(), "The file has an operation B already");
    // elsewhere, and where the operation above does not read
    assert!(target(Q, Q.find("x(a").unwrap()).is_err());
    let text = "query Bad {\n  x\n\nquery Good($v: Int) { x(a: $v) }";
    assert_eq!(after(&p.rename(text, "Good", "Better", "").unwrap(), 0, text), text.replace("Good", "Better"));
    assert_eq!(after(&p.rename(text, "$v: ", "w", "").unwrap(), 0, text), text.replace("$v", "$w"));
}
