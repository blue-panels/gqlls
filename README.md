# gqlls

A GraphQL language server for query files, `.graphql` and `.gql`. It is one
program written in Rust and needs no node.

It was written for the GraphQL client of
[bluerig](https://github.com/blue-panels/bluerig), and works over stdio with any
editor that speaks LSP. Linux and macOS.

## What it does

- **Problems**: the syntax, and with a schema the validation rules of GraphQL.
  Fragments of the other files of the project are taken into account.
- **Completion**: fields, arguments, values of enums, input fields, fragments,
  directives, variables. A field with fields of its own brings its braces and
  its required arguments; a new variable is defined in the operation as it is
  put in. One item puts in all the plain fields at once.
- **Hover**: the type, the arguments and the description.
- **Definition and references** of fragments, in all files of the project, and
  of variables.

## Install

With Rust 1.88 or later:

```
cargo install --git https://github.com/blue-panels/gqlls
```

`gqlls --version` tells whether it is in `PATH`.

## The schema

The schema is the JSON of an introspection of the server, in a file. The client
gives its path in `initializationOptions`:

| Option | What it is |
|--|--|
| `schema` | The absolute path of the JSON |
| `variablesBlock` | `false`: the client keeps the variables itself, and completion puts no block `# @variables` into the file |

Without a schema only the syntax is checked. The server does not go to the
network: the client makes the introspection.

bluerig has this in its `lsp.json`, and writes the JSON by
GraphQL > Update schema...:

```json
{
  "id": "graphql",
  "command": ["gqlls"],
  "extensions": {".graphql": "graphql", ".gql": "graphql"},
  "initialization_options": {"schema": "${cache_dir}/schema.json", "variablesBlock": false}
}
```

## Methods of its own

For a client that sends the queries too. The parameters and the answers are in
the comment at the top of the file named.

| Method | What it does | File |
|--|--|--|
| `gqlls/reloadSchema` | Reads the schema again, from another file when one is given | `src/server.rs` |
| `gqlls/operation` | The operation under the cursor with the fragments it needs, ready to send | `src/operation.rs` |
| `gqlls/variables` | Completion in the JSON of the variables | `src/operation.rs` |
| `gqlls/variablesFill` | The JSON with the required variables that are missing | `src/operation.rs` |
| `gqlls/typeEdit` | Fields of a type, a fragment or a query of it, as edits of a file | `src/typeedit.rs` |
| `gqlls/typeAt` | The type of the selection at an offset | `src/typeedit.rs` |
| `gqlls/responseValues` | Takes the values of a response, to offer them in filters | `src/values.rs` |
| `gqlls/forgetValues` | Forgets them | `src/values.rs` |

The values of responses are kept in memory only.

## Development

```
cargo test
```

The fixtures of the tests are made with graphql-js, the reference
implementation, from its module `graphql`:

```
node tests/tool/fixtures.cjs <the module graphql> tests/fixtures
```

## License

GPL-3.0-or-later, see `COPYING`.
