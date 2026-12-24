# gqlls

A GraphQL language server for query files, `.graphql` and `.gql`, and for the
queries in the code of JavaScript and TypeScript. It is one program written in
Rust and needs no node.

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
- **Formatting**: a selection written on one line stays on it while it fits in
  80 columns; comments and what is between the definitions are not touched.
- **Rename** of fragments, in all files of the project, of variables and of
  operations.
- **Values to variables**: the values written in an operation, or those selected,
  become its variables with the types of their arguments, the values their
  defaults.
- **Queries in code**: the templates `` gql`...` `` and `` graphql`...` `` of
  `.ts`, `.tsx`, `.js` and `.jsx` files, `` graphql(`...`) ``, and those after
  `/* GraphQL */`. All of the above but formatting works in them, and a fragment
  is found from code in a file of queries and the other way.
- **Outline**: operations and fragments with their fields, types of a schema.

## Why gqlls

It knows not only the query but the values that go with it. A client that sends
the queries gets from it what a language server does not usually do:

- **The JSON of the variables is completed too**: the names, the input fields,
  the values of enums. The required variables that are missing are put in.
- **Real values, by their names**: Ctrl-Space inside the quotes of `code: ""`
  offers `EU Europe`, taken from the responses the server has given. When there
  are none yet, it makes the small query that asks for them.
- **A query from a type**: point at a type of the schema and get a query that
  returns it, with its required arguments as variables; or a fragment of it, or
  its fields put into the selection.
- **Values to variables**: a query written with the values in it becomes one
  with variables, their types taken from the schema, their JSON beside it.

These are its own methods over LSP, listed [below](#methods-of-its-own);
bluerig uses all of them. graphql-lsp, graphox, GraphQLSP and skaji's server
have nothing like them. In any editor, with plain LSP, a new variable is defined
in the operation as it is put in, and one item puts in all the plain fields of a
type.

A TypeScript project that wants its types made from the queries as well takes
[graphox][2] or [GraphQLSP][3]: gqlls makes none.

| | gqlls | [graphql-lsp][1] | [graphox][2] | [GraphQLSP][3] | [Relay][4] | [skaji][5] | [Apollo][6] |
|--|--|--|--|--|--|--|--|
| Made for | files of queries | any project | monorepos of TypeScript | TypeScript | projects on Relay | files of schemas | schemas, Federation |
| Written in | Rust | TypeScript | Rust | TypeScript | Rust | Go | Rust |
| Queries in `.graphql` | yes | yes | yes | in a TypeScript project | no | yes | no |
| Queries in JavaScript and TypeScript | yes | yes | yes | yes | yes | no | no |
| To be set up | nothing | graphql-config | `graphox.yaml` | `tsconfig.json` | Relay config | nothing | - |
| Where a fragment is used | yes | no | yes | yes | yes | no | no |
| Rename | fragments, variables, operations | no | yes | fragments | yes | types of a schema | no |
| Outline | yes | yes | yes | in VS Code | no | no | no |
| Formatting of queries | yes | no | as a code action | no | no | no | no |

Beside graphql-lsp 5.0.0, the reference server, both run on the same files:

| | gqlls | graphql-lsp |
|--|--|--|
| Installed | 3.5 MB, one program | 112 MB, and node 22.18 |
| Memory | 5 MB | 177 MB |
| From the start to the first answer | 3 ms | 1.3 s |
| A completion | 2 ms | 4 to 22 ms |
| All the plain fields of a type at once | yes | no |
| A new variable, defined in the operation as it is put in | yes | no |
| Regular expressions for the filters that take them | yes | no |
| "Did you mean" in the problems | yes | yes |
| Several projects, each with its schema | no | yes |
| The schema by the address of the server | no | yes |
| Windows | no | yes |

One Linux machine, the schema of countries.trevorblades.com, two files of
queries; the median of five starts. The other servers were not measured.

[1]: https://github.com/graphql/graphiql/tree/main/packages/graphql-language-service-cli
[2]: https://github.com/soundtrackyourbrand/graphox
[3]: https://github.com/0no-co/GraphQLSP
[4]: https://relay.dev/docs/guides/compiler/
[5]: https://github.com/skaji/graphql-language-server
[6]: https://crates.io/crates/apollo-language-server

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

A schema that uses directives or types it does not define is taken all the same.
The file is read again when it is saved. Without a schema only the syntax is
checked. The server does not go to the network: an introspection is the
client's to make.

## Editors

**Neovim** 0.11 or later, in `init.lua`:

```lua
vim.lsp.config('gqlls', {
  cmd = { 'gqlls' },
  filetypes = { 'graphql', 'typescript', 'typescriptreact', 'javascript', 'javascriptreact' },
  root_markers = { 'schema.graphql', 'schema.json', '.git' },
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
  "initialization_options": {"schema": "${cache_dir}/schema.json"}
}
```

Another editor needs the same three things: the command `gqlls`, the files
`.graphql` and `.gql`, and those of the code when it has queries, and the root of
the project. In code gqlls stands beside the server of the language: outside the
queries it answers nothing.

What the code puts into a definition by `${...}` is not known to gqlls, and the
problems of that definition are not told. A fragment that is in a file of queries
and in code too is that of the file of queries; one in a file a tool writes
(`__generated__`, `*.generated.ts`, `gen/`) is a copy of the others.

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
| `gqlls/rename` | A new name, with the JSON of the variables | `src/rename.rs` |
| `gqlls/extract` | The values of an operation made its variables, with their JSON | `src/extract.rs` |
| `gqlls/format` | The edits that lay out a text the client has | `src/format.rs` |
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
