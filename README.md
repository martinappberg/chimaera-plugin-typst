# chimaera-plugin-typst

Typst for [Chimaera](https://github.com/martinappberg/chimaera): `.typ` files open
as source beside their PDF, saving builds, errors become marks in the editor, and
agents check their own work with `compile_typst`.

A Chimaera workbench plugin (plugin API 0.2): a Rust crate compiled to one portable
WebAssembly component (`plugin.wasm`) plus its manifest (`plugin.toml`). It is
**privileged**: it runs one program, `typst`, as jobs the Chimaera daemon starts
under its limits (time, memory, priority, output caps), and it can download the
official Typst binary into its own folder when you click Install. The component
itself cannot open files outside the workspace, run anything, or reach the network;
everything goes through the daemon.

## What it does

- **The document view.** A `.typ` file opens as a split: the editor on the left, the
  PDF on the right, the problems below it. **Text** is one click away.
- **Builds** on open (when there is no build yet), on save, and when an agent (or
  anything else) edits a file of an open document. One build per document at a
  time; a change during a build queues one rebuild.
- **Errors** from Typst's short diagnostics become editor marks and a problems list
  with **Go to** and **Ask agent**.
- **Build output stays out of your project**: the PDF is in the plugin's output
  folder; **Save PDF beside source** copies it next to the `.typ` on your click.
- **Multi-file documents**: once a document builds, its `#include`d files know their
  document, so saving a chapter builds the whole report.
- **Typst on one click**: the host's `typst` (whatever your terminals find, including
  the environment prelude) is used first; where there is none, the view offers
  **Install Typst (17 MB)**, which downloads the pinned official release, checks its
  sha256 and keeps it in the plugin's own folder. A setting uses the plugin's copy
  even when the host has one.

## For agents

- `compile_typst {path}` builds the document (the file, or the document it is part
  of), waits for the build, and returns every problem as `file:line:col: severity:
  message`.
- `typst_guide` explains how to write reports in Typst here.

## Settings

Build on save, build on open, build when an agent edits (all on), use the plugin's
Typst (off), and the build time limit (60 s).

## Develop

```sh
cargo test                                            # the pure logic, natively
cargo build --release --target wasm32-wasip2          # the component
chimaera plugin add --path <dir with plugin.wasm and plugin.toml>
```

`src/diag.rs` (Typst's diagnostics) and `src/doc.rs` (main files, build folders,
words) are plain Rust with native tests; `src/lib.rs` is the glue to the host. The
host functions and the manifest are documented in Chimaera's
[plugin authoring guide](https://github.com/martinappberg/chimaera/blob/main/docs/agent-guides/plugins.md).

## Release

Bump `version` in both `Cargo.toml` and `plugin.toml`, commit, and push a tag
`vX.Y.Z` (or run the release workflow by hand on `main`, which tags that version
itself). The release workflow publishes `plugin.wasm`, `plugin.toml` and
`SHA256SUMS`. A new Typst version is a new plugin release: update the four
`[[tools.artifacts]]` (URL, size and the sha256 taken from each file).
