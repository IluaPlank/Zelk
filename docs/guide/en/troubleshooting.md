# Troubleshooting

The first step is almost always the same: on the server machine run

```powershell
cd "$env:LOCALAPPDATA\Zelk"
.\Zelk-service.exe status
```

It shows whether the database container is running and whether the database, panel and MCP respond.

## "No connection to the server" / "Server does not respond"

The panel is not running or the address is wrong.

- `status` says the panel does not respond: run `Zelk-service start`.
- The panel responds but the window does not connect: check the address in the window (in Desktop «Настройки» → «Для отладки», in Server settings on the sign-in screen). On the same machine the address is `http://127.0.0.1:8765`.
- The start fails: see `panel.log` in the install folder.

## "Administrator not created yet"

The database has no administrator, so the server refuses working requests. This happens after an upgrade from an old version or if the install stopped before the last step.

```powershell
.\Zelk-service.exe create-admin --login admin
```

## Signed in, but no «Открыть папку» button

You signed in as a user without the «Администратор» flag. In the Zelk window «Настройки» → «Вход» (Sign-in) → «Выйти» (Sign out) and sign in as administrator. A regular user sees only projects they have a grant on.

## «Папок пока нет» (No folders yet) for a user

The user has no grant on any project. See [Project grants](admin.md#project-grants).

## Sign-in blocked

5 failed attempts within 15 minutes block sign-in for that login and address. Wait 15 minutes or reset the password: `Zelk-service reset-admin-password --login NAME`.

## "The password in .env does not fit the existing volume"

The database volume remains from a previous install, but `.env` has a different password (for example `.env` was deleted with the program).

- You know the old password: reinstall and choose "Enter the password manually".
- You do not know it and need the data: `Zelk-service reset-db-password` or "Reset the password via docker exec" in the wizard. Data is kept.
- You do not need the data: "Wipe the volume" in the wizard or `Zelk-service recreate-db`.

## "Database in the container does not respond"

The container did not start or is still starting.

- Start Docker Desktop and wait until it loads.
- `Zelk-service db-start`, then `status`.
- `docker logs code-graph-postgres --tail 30` shows the reason.

## "PostgreSQL did not start on the existing volume"

Most often the volume was created by another major PostgreSQL version (for example data from 18 with image 19 selected). One major version cannot open another's data directory.

- Choose the previous version in the install wizard (the «Версия PostgreSQL» page).
- To move to the new version with the data: `Zelk-service upgrade-db --to 19`.

## "Port in use"

Something already listens on port 8765, 9020 or 5433.

```powershell
netstat -ano | findstr ":8765 :9020 :5433"
```

Stop the other program or change the port: panel and MCP in Server settings (then `Zelk-service restart`), the database on reinstall on the «Контейнер» page.

## The agent does not see Zelk tools

- Your IDE is ticked in the Zelk window «Настройки» → «Программы», and the IDE was restarted after that.
- The open folder (or a parent) contains `.mcpgraph/token`. If not, click «Записать токен в выбранный проект».
- The token is not revoked, the account is enabled, the project grant exists.
- Server over HTTPS with an internal certificate: `ca.pem` lies next to `zelk-desktop.exe`, see [Client install](client-install.md#internal-certificate).

## Tool answer "stale"

The file on disk changed after the last indexing. Reread the folder (developer grant needed) or wait for automatic indexing of a GitLab project after a push.
