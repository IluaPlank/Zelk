# Zelk guides

[Русский](../ru/README.md)

Start with [Getting started](getting-started.md): the whole path from install to the agent's first answer.

The Zelk windows and installer are in Russian. Button and menu names are given in Russian «in quotes» with an English translation.

| You are | Read |
| --- | --- |
| Installing Zelk on the machine that will hold the graph | [Server install and maintenance](install-server.md) |
| Managing users, grants and projects | [Zelk administrator](admin.md) |
| Writing code and connecting an agent in Cursor, Codex or Claude | [Developer](developer.md) |
| Given a read-only grant | [Read-only](read-only.md) |
| The server runs on another machine, you only need the Zelk window | [Client install](client-install.md) |
| Something does not start or does not let you in | [Troubleshooting](troubleshooting.md) |

## What Zelk consists of

| Program | Where it runs | What for |
| --- | --- | --- |
| `Zelk_mcp-server.exe` | server machine | The server: panel for the Zelk window on port 8765 and MCP for agents on port 9020 |
| PostgreSQL | server machine, usually in Docker | Stores the code graph, users, grants and tokens |
| `Zelk-service.exe` | server machine, console | Start and stop the server and database, first administrator, password resets |
| `Zelk-settings.exe` (shortcut «Настройки сервера», Server settings) | any machine | Administrator window: users, grants, tokens, server settings |
| `zelk-desktop.exe` (shortcut «Zelk») | user's machine | The Zelk window: projects, search, versions, quality; MCP bridge for IDEs |
| `Zelk_mcp-setup.exe` | server machine | Applies the install wizard answers and starts the server at Windows sign-in |

## Roles

| Role | Set by | Can |
| --- | --- | --- |
| Server administrator | the "Administrator" flag on a user | Everything: open folders, connect GitLab, delete projects, manage users, grants, tokens and settings |
| Project administrator | project grant | Same as developer in their project. No extra abilities yet |
| Developer | project grant | See the project, reread the folder, move and roll back versions, issue their own MCP token |
| Read | project grant | See the project, search, view versions and quality, issue their own MCP token |
