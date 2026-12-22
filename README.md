# kuai-lsp

A language server for [Kuai](https://github.com/yslib/kuai). The server
speaks LSP over stdio and works with unsaved `.ku` buffers. You can edit
a single file without a project manifest, Kuai executable or runtime.

## Install

```sh
cargo install --locked --git https://github.com/yslib/kuai-lsp.git kuai-lsp
```

The default build links [`kuaifmt-core`](https://github.com/yslib/kuaifmt/tree/main/crates/kuaifmt-core)
directly. There is no need to install the formatter CLI to format a buffer.
To build a server without formatting, pass `--no-default-features`. This
omits the library and the formatting capability from the server.

| Feature | LSP method | Scope |
| --- | --- | --- |
| Syntax diagnostics | `textDocument/publishDiagnostics` | Lexer and parser errors on open and change. Fixing the error or closing the document clears it. |
| Outline | `textDocument/documentSymbol` | Functions, structs, environments, dimensions and variables. Struct fields and environment bindings appear under their declarations. |
| Folding | `textDocument/foldingRange` | Multiline `where` clauses and matched braces, brackets and parentheses. |
| Expand selection | `textDocument/selectionRange` | One path per cursor, from the token through enclosing nodes to the file. |
| Inspect compiler output | `kuai/viewIr` | A selected CST subtree or a whole-file compiler stage from the current buffer. |
| Format | `textDocument/formatting` | Whole-buffer edits, using the client's tab size for indentation. Available with the default `formatting` feature. |

A clean diagnostic list means that the parser accepted the source. The
server performs semantic lowering only on explicit requests for IR.
Intact declarations and groups can still be queried during error recovery.

## Inspect a compiler stage

`kuai/viewIr` returns the same text as `kuaic --emit` for the open document.
It uses the compiler libraries directly and works without an installed `kuaic`.
The server advertises the stage names in `experimental.viewIr.stages`.

For example, the following parameters select `N % 16 == 0` in
`func tile(x: f32[N]) where N % 16 == 0;`.

```json
{
  "textDocument": { "uri": "file:///example.ku" },
  "stage": "cst",
  "range": {
    "start": { "line": 0, "character": 27 },
    "end": { "line": 0, "character": 38 }
  }
}
```

Omit `range` for the whole file. Only `cst` accepts a UTF-16 range. It returns
the smallest enclosing node after trimming outer whitespace. Offsets in the
printed tree are UTF-8 bytes from the beginning of the file. The recovered
CST remains available on syntax errors. Other stages report compilation
errors on the request and leave the document's syntax diagnostics unchanged.

## Neovim

For Neovim 0.11+ with the `kuai` filetype registered and `kuai-lsp` on
`PATH`, use the following configuration. Skip it if `kuai_ls` is already
configured and enabled.

```lua
vim.lsp.config("kuai_ls", {
  cmd = { "kuai-lsp" },
  filetypes = { "kuai" },
})
vim.lsp.enable("kuai_ls")
```

Use `:lua vim.lsp.buf.document_symbol()` for the outline and
`:lua vim.lsp.buf.format()` or your existing LSP format mapping to format.
For LSP folds in the current window, run
`:setlocal foldmethod=expr foldexpr=v:lua.vim.lsp.foldexpr()`.

## Development

The server originated in
[kuai/kuai-lsp at 13b5c13](https://github.com/yslib/kuai/tree/13b5c130c26daa6c82885c0d8b124eed4261ad06/kuai-lsp).

- [main.rs](src/main.rs) starts stdio and advertises the enabled capabilities.
  [server.rs](src/server.rs) dispatches requests and applies full-document
  changes in version order.
- [document.rs](src/document.rs) owns text and analysis for each open file.
  It converts between UTF-8 byte offsets and UTF-16 client positions.
- [analysis.rs](src/analysis.rs) parses each accepted revision once. The
  CST owns the source text. The compiler driver reuses this parse for IR
  requests, including unsaved edits.
- [handlers.rs](src/handlers.rs) translates results into protocol types.
  A format request independently runs the formatter on the current text.

```sh
cargo fmt --all --check
cargo test --locked
cargo test --locked --no-default-features
cargo clippy --locked --all-targets -- -D warnings
cargo clippy --locked --all-targets --no-default-features -- -D warnings
```

When upgrading Kuai, update the syntax revision in `kuaifmt` first. Pin the
resulting formatter commit and use the same Kuai revision for both `driver`
and `syntax` in [Cargo.toml](Cargo.toml).
Refresh `Cargo.lock` and check `cargo tree --locked -i syntax` for one shared
syntax library. The integration tests exercise both feature sets over stdio.
