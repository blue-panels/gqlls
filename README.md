# gqlls

A GraphQL language server for query files, `.graphql` and `.gql`. It is one
program written in Rust and needs no node.

It was written for the GraphQL client of
[bluerig](https://github.com/blue-panels/bluerig), and works over stdio with any
editor that speaks LSP. Linux and macOS.

## What it does

- **Problems**: the syntax, and with a schema the validation rules of GraphQL,
  with the names that may have been meant: "Did you mean `capital`?" An
  operation with a brace missing does not hide the problems of the others.
  Fragments of the other files of the project are taken into account.
- **Completion**: fields, arguments, values of enums, input fields, fragments,
  directives, variables. A field with fields of its own brings its braces and
  its required arguments; a new variable is defined in the operation as it is
  put in. One item puts in all the plain fields at once.
- **Hover**: the type, the arguments and the description.
- **Definition and references** of fragments, in all files of the project, and
  of variables.
- **Outline**: operations and fragments with their fields, types of a schema.

## Install

With Rust 1.88 or later:

```
cargo install --git https://github.com/blue-panels/gqlls
```

`gqlls --version` tells whether it is in `PATH`.

## The schema

The schema is read from a file: SDL (`schema.graphql`), or the JSON of an
introspection. gqlls takes `schema.graphql`, `schema.graphqls`, `schema.gql` or
`schema.json` of the root of the project; the client names another in
`initializationOptions`:

| Option | What it is |
|--|--|
| `schema` | The path of the schema, from the root of the project when it is not absolute |
| `variablesBlock` | `false`: the client keeps the variables itself, and completion puts no block `# @variables` into the file |

A schema that uses directives or types it does not define is taken all the same.
The file is read again when it is saved. Without a schema only the syntax is
checked. The server does not go to the network: an introspection is the
client's to make.

## Editors

**Neovim** 0.11 or later, in `init.lua`:

```lua
vim.lsp.config('gqlls', {
  cmd = { 'gqlls' },
  filetypes = { 'graphql' },
  root_markers = { 'schema.graphql', 'schema.json', '.git' },
  init_options = { variablesBlock = false },
})
vim.lsp.enable('gqlls')
```

The schema goes to the root of the project as `schema.graphql` or
`schema.json`.

**bluerig** has this in its `lsp.json`, and writes the JSON by
GraphQL > Update schema...:

```json
{
  "id": "graphql",
  "command": ["gqlls"],
  "extensions": {".graphql": "graphql", ".gql": "graphql"},
  "initialization_options": {"schema": "${cache_dir}/schema.json", "variablesBlock": false}
}
```

Another editor needs the same three things: the command `gqlls`, the files
`.graphql` and `.gql`, and the root of the project.

## Methods of its own

Everything above is plain LSP. These are for a client that sends the queries
too, as bluerig does. The parameters and the answers are in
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
