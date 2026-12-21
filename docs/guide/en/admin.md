# Zelk administrator

For whoever connects projects and decides who sees them. The first administrator is created during install; if there is none, run `Zelk-service create-admin` on the server machine (see [Server install](install-server.md)).

The administrator works in two windows:

- **The Zelk window** (Desktop) — connecting folders and GitLab repositories, indexing.
- **Server settings** (`Zelk-settings`) — users, grants, tokens, server settings, journal.

## Connect a project

1. Open the Zelk window and sign in as administrator. A regular user does not see the «Открыть папку» (Open folder) button.
2. Click **«Открыть папку»**.
3. Either **«Выбрать папку»** (Choose folder) in the dialog, or **«Открыть по пути»** (Open by path) with a path on the server machine. Set «Имя в списке» (Display name).
4. The server reads the sources and builds the graph. It never changes the files. Indexing progress is shown on the project card.

The folder must be reachable by the **server**. If the server listens on `127.0.0.1` only, any folder on that machine works. If the server is open to other computers, allowed folders are listed in Server settings, section «GitLab и каталоги» (GitLab and folders).

### GitLab repository

In the «Открыть папку» window click **«Подключить репозиторий GitLab»** (Connect GitLab repository): repository URL, branch, read token and display name. The server makes a mirror and indexes the branch. To update the graph after every push, set «Новый секрет webhook» (New webhook secret) in «GitLab и каталоги» and add a GitLab webhook `https://<server>:8765/api/webhooks/gitlab/<project id>` with that secret and the Push event.

### Project context menu

Right-click a project in the list: «Перечитать каталог» (Reread folder) and «Удалить из списка» (Remove from list). Removing deletes the project's graph from the database, the files are not touched.

## Server settings

Shortcut «Настройки сервера» or `Zelk-settings.exe`. The window connects to the server as a client: it has no access to files or Docker.

1. **Sign in:** server address (`http://127.0.0.1:8765` on the same machine), administrator login and password.
   - "Server does not respond" — run `Zelk-service start` on the server machine.
   - "No administrator yet" — run `Zelk-service create-admin`.
2. Sections on the left, «Обновить» (Refresh) and «Выйти» (Sign out) on top, «Сохранить» (Save) and «Отменить» (Cancel) at the bottom.

| Section | Contents |
| --- | --- |
| Сервер и панель (Server and panel) | Panel address and port. Applied after `Zelk-service restart` |
| База данных (Database) | Mode, PostgreSQL server version, chosen image. «Сменить версию…» (Change version) only records the choice; `Zelk-service upgrade-db` moves the data |
| MCP | MCP port, BSL language server file |
| GitLab и каталоги (GitLab and folders) | Webhook secret, allowed folders (one per line) |
| Лимиты и очистка (Limits and cleanup) | MCP request timeout, heavy requests per project, how many graph versions to keep |
| Пользователи (Users) | Users, project grants, MCP tokens |
| Журнал (Journal) | Who accessed projects and when, database operations |

Database passwords are never sent to this window. After «Сохранить» the server rewrites `config.toml` itself (with a `.bak` copy). If the address or ports changed, run `Zelk-service restart`.

## Users

Section **«Пользователи»**.

- **New user:** login, name, password of at least 8 characters, the «Администратор» (Administrator) checkbox for a server administrator. Button «Создать» (Create).
- **«Выключить» / «Включить»** (Disable / Enable) on a user row. Disabling immediately ends their sessions and MCP tokens.
- **Password reset:** login and new password, button «Сменить пароль» (Change password). «Удалить пользователя» (Delete user) is there too.

If you forgot the administrator password yourself, on the server machine: `Zelk-service reset-admin-password --login admin`.

## Project grants

Without a grant a regular user sees no projects. A server administrator sees all of them.

1. Connect the project in the Zelk window. In Server settings, section «Пользователи», the **«Подключённые проекты»** (Connected projects) list shows the name, path and ID.
2. In **«Право на проект»** (Project grant) pick the login and project from the lists, choose a role, then click «Выдать право» (Grant).

| Role | Gives |
| --- | --- |
| чтение (read) | See the project, search, view versions and quality, issue an own MCP token |
| разработчик (developer) | Plus reread the folder, move and roll back a version, configure quality |
| администратор проекта (project admin) | Same as developer. No extra abilities yet |

Revoke a grant with «Снять право» (Revoke grant) on that grant row. Revoking immediately disables that user's MCP tokens for the project.

## MCP tokens

Usually a developer issues a token in the Zelk window (see [Developer](developer.md)). An administrator can issue one on a user's behalf, for example for a service account or an IDE on another machine:

1. Block **«Токен MCP»** (MCP token): login and project from the lists, label (for example "Ivan's laptop"). Button «Выпустить токен» (Issue token).
2. The token is shown **once**. Hand it to the owner securely.
3. Below is the token list with labels and an «Отозвать» (Revoke) button.

Tokens owned by `local` were issued before personal logins existed (for example by `Zelk_mcp connect`). They still work, but it is better to replace them with personal ones and revoke.

## Journal

Section **«Журнал»**: project access by tokens and operations on service tables from the Zelk window.
