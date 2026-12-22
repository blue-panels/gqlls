// Prints the syntax tree apollo-parser makes of a text: cargo run --example cst -- 'text'
use apollo_parser::cst::CstNode;

fn main() {
    let text = std::env::args().nth(1).unwrap();
    let tree = apollo_parser::Parser::new(&text).parse();
    println!("{:#?}", tree.document().syntax());
}
