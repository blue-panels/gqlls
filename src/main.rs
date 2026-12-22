//! gqlls: a language server of GraphQL, on stdio.

fn main() {
    if std::env::args().nth(1).as_deref() == Some("--version") {
        println!("gqlls {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if let Err(e) = gqlls::server::serve() {
        eprintln!("gqlls: {e}");
        std::process::exit(1);
    }
}
