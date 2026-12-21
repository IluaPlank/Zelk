# Zelk — a code graph for AI agents over MCP

[Русский](README.md) · [Getting started](docs/guide/en/getting-started.md) · [Guides](docs/guide/en/README.md) · [C4 architecture](docs/architecture/zelk-c4-architecture.html) · License [AGPL-3.0](LICENSE)

**Zelk gives the agent in Cursor, Claude, Codex and other IDEs an exact map of your code instead of text search.** The indexer parses the project, stores symbols and relations in PostgreSQL, and the agent asks over MCP (Model Context Protocol) in a single call: where a method is declared, who calls it, what a change will break.

Zelk is strongest on **1C:Enterprise (1С:Предприятие)**: Designer and EDT exports, BSL modules, metadata, forms, event subscriptions, extensions and the platform reference. Python, Go and Rust are supported too.

> Keywords: MCP server, Model Context Protocol, code graph, code intelligence, 1C, 1С, BSL, EDT, Cursor, Claude, Claude Code, Codex, AI agent, PostgreSQL, Rust, SCIP, tree-sitter, impact analysis, call graph.

## Why

Without a graph the agent reads whole files and guesses relations with `grep`. On a large 1C configuration that means tens of thousands of tokens per question and missed calls. With Zelk the agent asks the graph:

- **`brief`** — one call before an edit: declaration, callers, contents, what the change affects.
- **`symbol_impact`** and **`call_graph`** — impact of a change and the call tree to the depth you need.
- **`source`** — symbol text from disk, only if the file matches the graph snapshot; otherwise an honest `stale` instead of outdated code.
- **`code`** — a small JavaScript program that makes up to 8 graph queries and returns only the result to the agent. Fewer calls, fewer tokens.

## Features

- **Up to 22 MCP tools**: symbol search, dossiers, incoming and outgoing calls, references split into reads and writes, impact, integrity audit between versions, literal file search, file claims between agents.
- **1C without running the platform**: the platform reference is read from the syntax helper (`sdk_search`, `sdk_info`, `sdk_members`); diagnostics and hints for `.bsl` via BSL Language Server.
- **Graph versions**: every pass publishes a snapshot; the agent reads the last ready version while indexing runs. Incremental reindexing rewrites only the affected groups.
- **Team work**: a shared baseline with developer layers on top, GitLab repositories with webhooks.
- **Users and roles**: personal logins, project grants (`read-only`, `developer`, `admin`), personal MCP tokens, access journal.
- **Zelk window** (Tauri, React): projects, search, versions, parse quality, IDE connection with a checkbox.
- **Windows installer**: PostgreSQL 16–19 in Docker, first administrator, autostart, reinstall over an existing database.

## Languages

| Language | What is parsed | Call precision |
| --- | --- | --- |
| 1C | Designer (`Configuration.xml`) and EDT (`.mdo`, `.form`): BSL modules, metadata, attributes, tabular sections, forms, rights, event subscriptions, scheduled jobs, HTTP and web services, extensions (`&Перед`, `&После`, `&Вместо`, `&ИзменениеИКонтроль`) | Own resolver: exact module calls, candidates by method name, metadata edges, table reads and writes in queries |
| Python | Modules, classes, functions, imports, calls (tree-sitter) | Syntax, or exact calls via `scip-python` |
| Go | Packages, types, functions, methods, calls (tree-sitter) | Syntax or `scip-go` |
| Rust | Crates, modules, types, functions, macros, calls (tree-sitter) | Syntax or `rust-analyzer scip` |

## Quick start

You need Windows 10/11 and Docker Desktop.

The Zelk window is in Russian, so button names are given in Russian with a translation.

1. Run `Zelk_mcp-setup.exe` → full install, set the first administrator's login and password.
2. Check: `Zelk-service.exe status` in the install folder (`%LOCALAPPDATA%\Zelk`).
3. Open the Zelk window, sign in, click «Открыть папку» (Open folder) and pick your project.
4. «Настройки» (Settings) → «Программы» (Programs) → tick your IDE, then «Записать токен в выбранный проект» (Write token to the selected project).
5. Restart the IDE and ask the agent: "Call status from Zelk".

In detail, with users and grants: [Getting started](docs/guide/en/getting-started.md).

## Connecting an IDE

**Cursor, Codex, Claude Desktop** — a checkbox in the Zelk window («Настройки» → «Программы», Settings → Programs). The IDE gets a `Zelk` server that runs `zelk-desktop.exe --bridge` and reads the token from `.mcpgraph/token` in the open folder.

**Claude Code:**

```bash
claude mcp add --transport http Zelk http://127.0.0.1:9020/mcp --header "Authorization: Bearer cg_your_token"
```

**VS Code** (`.vscode/mcp.json`):

```json
{
  "servers": {
    "Zelk": {
      "type": "http",
      "url": "http://127.0.0.1:9020/mcp",
      "headers": { "Authorization": "Bearer cg_your_token" }
    }
  }
}
```

**Cursor over HTTP and other MCP clients** (`.cursor/mcp.json`):

```json
{
  "mcpServers": {
    "Zelk": {
      "url": "http://127.0.0.1:9020/mcp",
      "headers": { "Authorization": "Bearer cg_your_token" }
    }
  }
}
```

A token is issued in the Zelk window or by an administrator in the server settings window (`Zelk-settings`). Do not commit files with tokens. In detail: [Developer](docs/guide/en/developer.md).

## Roles and security

| Role | Can |
| --- | --- |
| Server administrator | Everything: connect folders and GitLab, delete projects, manage users, grants, tokens, settings, journal |
| Project developer | Reread the project, move and roll back versions, issue their own MCP token |
| Read-only | See the project, search, view versions and quality, issue their own MCP token for the agent |

- Passwords are stored as Argon2 hashes, a session lasts 12 hours, 5 failed logins within 15 minutes block further attempts.
- The database keeps only SHA-256 of tokens. A token is bound to a project and a user and can be revoked in one click.
- PostgreSQL roles are separated: the indexer writes, MCP only reads.
- By default the server listens on `127.0.0.1` only; a network address requires TLS.
- `source` and `search_text` do not read secrets or files listed in `.mcpgraphignore`.

## Architecture

```mermaid
flowchart LR
  IDE["IDE with agent"] -- "MCP" --> Bridge["zelk-desktop --bridge"]
  IDE -- "MCP over HTTP" --> Server
  Bridge --> Server["Zelk_mcp-server<br/>panel :8765, MCP :9020"]
  Window["Zelk window"] -- "HTTP" --> Server
  Server --> PG[("PostgreSQL in Docker")]
  Indexer["Indexer"] --> PG
```

Rust (Axum, tokio-postgres), Tauri 2 and React, egui, tree-sitter, SCIP. The full C4 model with scenarios (in Russian): [docs/architecture/zelk-c4-architecture.html](docs/architecture/zelk-c4-architecture.html). Decisions: [docs/decisions](docs/decisions).
## Documentation

- [Getting started](docs/guide/en/getting-started.md)
- [Server install](docs/guide/en/install-server.md)
- [Administrator](docs/guide/en/admin.md)
- [Developer](docs/guide/en/developer.md)
- [Read-only](docs/guide/en/read-only.md)
- [Client install](docs/guide/en/client-install.md)
- [Troubleshooting](docs/guide/en/troubleshooting.md)

## Building from source

You need Rust (edition 2024), Node.js, Docker Desktop; Inno Setup 6 for the installer.

```powershell
cargo build --workspace
cargo test --workspace

# Zelk window
cd apps/desktop
npm ci
npm run build
cd src-tauri
cargo build --release

# everything plus the installer into the Сборка folder
powershell -ExecutionPolicy Bypass -File .\build-release.ps1
```

For development without the installer: create `.env` with `POSTGRES_PASSWORD=...`, start the database with `docker compose up -d`, copy `config.example.toml` to `config.toml` and apply the schema with `cargo run -p graph-indexer -- init-db`.

## License

Zelk is distributed under the [GNU AGPL-3.0](LICENSE). You may use, modify and distribute it, including inside a company. If you let users access a modified version over a network, you must publish the source of your changes under the same license.

Need a license without these terms (closed-source product, SaaS without publishing changes)? Get in touch about a commercial license.

Want to help? See [CONTRIBUTING.md](CONTRIBUTING.md) (it includes the contributor agreement).

## Contact

Ilya Plank — [hubzelk@gmail.com](mailto:hubzelk@gmail.com)

Copyright (c) 2026 Ilya Plank. See [NOTICE](NOTICE).
