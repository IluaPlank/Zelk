# Server install and maintenance

For whoever installs Zelk on the machine that will hold the code graph.

## Prerequisites

- Windows 10 or 11, 64-bit.
- For the database in a container: Docker Desktop, started before the install. Without Docker you need PostgreSQL 15 or newer already installed.
- Free ports: 8765 (panel), 9020 (MCP), 5433 (database in the container).
- For a server other computers connect to: a TLS certificate and key.

## Install wizard

Run `Zelk_mcp-setup.exe`. By default Zelk is installed into `%LOCALAPPDATA%\Zelk`.

1. **Install type.** «Полная установка» (Full install) — server, database and the Zelk window. «Только клиент» (Client only) — only the window, when the server already runs on another machine (see [Client install](client-install.md)).
2. **First administrator.** Login (default `admin`) and a password of at least 8 characters without spaces. You use it to sign in to the Zelk window and to Server settings. There is no shared panel password any more.
3. **Writer and reader names.** PostgreSQL roles `graph_writer` and `graph_reader` with random passwords. Usually nothing to change.
4. **Password note.** Folder for the `Zelk-пароли.txt` file. Empty field — the file goes into the install folder, readable only by you. The file is plain text, do not put it in a shared folder.
5. **Who connects.** «На этой машине» (This machine) — the server listens on `127.0.0.1` only. «Сервер для других компьютеров» (Server for other computers) — needs a network address and a certificate.
6. **Server address** (other computers only): address, panel port, MCP port.
7. **Where to keep the graph.** «Контейнер на этом компьютере» (Container on this computer, Docker) or «Уже установленный PostgreSQL» (Existing PostgreSQL).
8. **Container:** database port (5433), database name (`code_graph`), database administrator (`postgres`) and password. Empty password — a random one is generated. **Or PostgreSQL:** address, administrator, password, port, database name.
9. **PostgreSQL version** (container only): 16, 17, 18 or 19, default 18. The custom image tag field is for a non-standard image. Versions above 18 are not yet covered by the Zelk test suite.
10. **Existing database volume** (container only). Matters on reinstall, see below.
11. **Certificate** (other computers only): certificate and key files.
12. **PostgreSQL root certificate**, if the database is on another machine.
13. **Additional tasks.** Desktop and Start menu shortcuts and «Запускать сервер при входе в Windows» (Start the server at Windows sign-in). We recommend enabling autostart.

At the end the wizard writes the settings, starts the database and the server and creates the first administrator. If something goes wrong, a window shows the reason: see [Troubleshooting](troubleshooting.md).

## What is in the install folder

| File | What it is |
| --- | --- |
| `config.toml` | Server settings. Change them through Server settings rather than by hand |
| `.env` | PostgreSQL administrator name and password in the container. Needed to maintain the database |
| `docker-compose.yml` | Database container definition |
| `Zelk-пароли.txt` | Password note |
| `*.bak` | Copies of `config.toml` and `.env` before the last overwrite |
| `panel.log` | Server log |
| `blobs/`, `data/` | File texts, GitLab mirrors and secrets |

## Zelk-service: start, stop and maintenance

Open PowerShell in the install folder. All commands run on the server machine.

```powershell
cd "$env:LOCALAPPDATA\Zelk"
.\Zelk-service.exe status
```

| Command | What it does |
| --- | --- |
| `status` | Shows whether the container is running and whether the database, panel and MCP respond |
| `start` | Starts the database and the server |
| `stop` | Stops the server and the database |
| `restart` | Restarts the server; needed after changing the address or ports in the settings |
| `db-start` | Starts only the database, creates the database and schema if missing. Does not start the server |
| `db-stop` | Stops the database. The server stops first: it cannot work without the database |
| `create-admin --login admin` | Creates the first Zelk administrator if there is none. Asks for the password |
| `reset-admin-password --login admin` | Sets a new password for a Zelk user. Asks for the password |
| `reset-db-password` | Resets the PostgreSQL administrator password via `docker exec` and writes it into `.env`. Data is kept |
| `recreate-db` | Deletes the database container and volume and creates them again. **All data is lost** |
| `upgrade-db --to 19` | Moves the database to another PostgreSQL version: `pg_dump` copy, new volume, restore, rollback on error |

Commands that delete or change data ask for confirmation: type `yes`.

If PostgreSQL is installed without Docker, `db-stop`, `reset-db-password` and `recreate-db` refuse to run: Zelk does not manage someone else's PostgreSQL service.

## Reinstall and upgrade

Install the new version over the old one into the same folder. The installer:

- carries over database passwords, ports and other settings from the existing `.env` and `config.toml`: the wizard shows the previous database, panel and MCP ports. The database port cannot match the panel or MCP port;
- saves `*.bak` copies before overwriting;
- if a database volume exists, starts a container on it and checks the password.

If the password from `.env` does not fit the volume, choose on the «Существующий том базы» (Existing database volume) page:

- **Enter the password manually**, if you know it (on the «Контейнер» page);
- **Reset the password via docker exec**: data is kept, the password becomes the one on the «Контейнер» page;
- **Wipe the volume**: the database starts from scratch, **all projects are lost**.

On uninstall the wizard asks whether to keep the database data and `.env`. If you keep the volume, keep `.env` too: it holds the database password.

## Autostart

If «Запускать сервер при входе в Windows» was selected, the Startup folder gets the shortcut «Zelk — запуск сервера». It starts the database and the server. Autostart errors are written to `%TEMP%\zelk-autostart-error.txt`.

## Backup

The simple way is a PostgreSQL dump from the container:

```powershell
docker exec code-graph-postgres pg_dump -U postgres -Fc -f /tmp/zelk-backup.dump code_graph
docker cp code-graph-postgres:/tmp/zelk-backup.dump .\zelk-backup.dump
```

Replace `code_graph` with your database name if you changed it during install. Do not use PowerShell `>` redirection for the dump: it corrupts the binary file.

Keep `.env`, `config.toml` and the `blobs` and `data` folders with it.
