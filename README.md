# gqlls

A language server of GraphQL for the queries of `.graphql` and `.gql` files,
written for bluerig: one program, no node.

The schema is the JSON of the introspection of the server, as a client keeps
it; gqlls reads it with apollo-compiler.

Work in progress.  Done:

- the schema of the JSON of an introspection (`src/introspection.rs`),
  checked against graphql-js on the same JSON (`cargo test`)

The fixtures of the tests are made with graphql-js, the reference
implementation: `node tests/tool/fixtures.cjs <the module graphql> tests/fixtures`.
