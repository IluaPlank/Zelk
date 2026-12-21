# Developer

For whoever writes code and wants the agent in Cursor, Codex or Claude Desktop to understand the project through the Zelk graph rather than `grep`.

You need a login and password from the administrator and a grant on the project. If the Zelk window is not on your machine, see [Client install](client-install.md).

## Sign in

1. Open the Zelk window (shortcut «Zelk»).
2. Enter your login and password. The session lasts 12 hours and is kept in the Windows credential store.
3. On the left is **«Ваши проекты»** (Your projects): only those you have a grant on. «Папок пока нет» (No folders yet) means you have no grants yet: ask the administrator.

After 5 failed attempts sign-in is blocked for 15 minutes.

## Working with a project

| Section | Contents |
| --- | --- |
| Поиск (Search) | Symbols by name, a symbol card with relations: who calls and what it calls |
| Версии (Versions) | Published graph versions. «Сравнить» (Compare) two ticked versions, «Сделать текущей» (Make current), pin a version |
| Качество (Quality) | How the current version was parsed per language; SCIP indexers, Python, «Доверять проекту» (Trust project) for Rust, C# and Java |

With the developer grant you get **«Перечитать каталог»** (Reread folder, in the right-click menu or on the project screen), moving a GitLab branch layer and rolling back a version. Zelk never changes project files: a rollback only moves the graph pointer.

## Connect the agent to an IDE

### Option 1. Through the Zelk window (recommended)

1. In the Zelk window open **«Настройки»** (Settings) → section **«Программы»** (Programs).
2. Tick your programs: **Cursor**, **Codex**, **Claude Desktop**. Zelk adds an MCP server with the key `Zelk` to their settings, which runs `zelk-desktop.exe --bridge`. One entry per machine.
3. Select the project in the list and click **«Записать токен в выбранный проект»** (Write token to the selected project). The project folder gets:
   - `.mcpgraph/token` — your personal token (excluded from Git automatically);
   - `.cursor/mcp.json` — the MCP address, `Authorization: Bearer` and `x-project-id`. If a Zelk or `1c` entry is already there, the button fills in the token and leaves other servers alone. If `.cursor/mcp.json` is already in Git, the token is not written into it: it stays in `.mcpgraph/mcp.env`;
   - `.cursor/rules/Zelk_mcp.mdc` — a rule for the agent: when and which tools to use.
4. Restart the IDE and open the project folder.

The bridge finds `.mcpgraph/token` in the open folder or its parents and talks to the server on your behalf. Without a token the agent sees an empty tool list.

The button writes the token into the project path **on the server**. If you work on another machine and your folder is at a different path, see [Client install](client-install.md#token-on-another-machine).

### Option 2. No bridge, directly over HTTP

For IDEs that support MCP over HTTP. You need a token (issue it with the button above and copy the `token=` line from `.mcpgraph/token`, or ask the administrator). Example for `.cursor/mcp.json`:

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

Claude Code:

```bash
claude mcp add --transport http Zelk http://127.0.0.1:9020/mcp --header "Authorization: Bearer cg_your_token"
```

Do not commit such a file with a token. If `mcp.json` is in the repository, keep the token in an environment variable.

## Check that the agent sees Zelk

Ask the agent in chat:

> Call the status tool from Zelk and find a symbol you know in this project with workspace_symbols.

The `status` answer contains the graph version, languages, file and symbol counts. Useful tools:

| Tool | Why |
| --- | --- |
| `workspace_symbols` | Find a symbol by name |
| `brief` | Everything about a symbol in one call: definition, callers, callees, impact |
| `incoming_calls`, `outgoing_calls`, `call_graph` | Calls |
| `symbol_impact` | What a change affects |
| `source` | Symbol text with a freshness check |
| `search_text` | Full-text search over the project |
| `code` | A small JS program over the graph: several queries in one call |
| `sdk_search`, `sdk_info`, `sdk_members` | 1C platform reference, if the dictionary is loaded |

## When a token stops working

- The administrator disabled your account or revoked the project grant.
- The token was revoked in Server settings.

Issue a new one with «Записать токен в выбранный проект».

## `.mcpgraphignore`

A file in the project root in `.gitignore` syntax: what to leave out of the graph (generated code, large exports). Changes apply on the next folder read.
